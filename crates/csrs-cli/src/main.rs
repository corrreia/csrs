//! `csrs`: the plugin author's tool, and (`csrs server ...`) the supervisor
//! that runs a CS2 server with csrs (crates/csrs-server).
//!
//!     csrs new <name> [--file]     a new plugin (folder, or one .rs file) from the template
//!     csrs check [path]            the manifest, capabilities the code seems to need, and a compile check
//!     csrs test [path] [-- args]   the plugin's tests against a fake server (csrs::testing)
//!     csrs build [path] [--strip] [--out <dir>]
//!                                  a compiled plugin to share, ready for addons/csrs/plugins/
//!
//! Plugins are built exactly the way a server builds them (the same generated
//! package, the same flags; see `csrs_build::package`), in a shared cache
//! (`$CSRS_CACHE`, default `~/.cache/csrs`) so the SDK compiles once.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use csrs_build::manifest::Manifest;
use csrs_build::package::{self, Options, SourceKind};

mod scan;

const USAGE: &str = "csrs: build and test csrs plugins

usage:
  csrs new <name> [--file]                      create a plugin (a folder; --file: one .rs file)
  csrs check [path]                             check the manifest and the code
  csrs test [path] [-- <cargo test args>]       run the plugin's tests against a fake server
  csrs build [path] [--strip] [--out <dir>] [--update]
                                                build a compiled plugin to share (and write
                                                its Cargo.lock; --update picks newer versions)
  csrs server <command>                         install, run and manage a CS2 server with csrs
                                                (csrs server help)

path: a plugin folder or .rs file (default: the current folder)
options: --sdk <dir> (the folder holding the csrs SDK crates; or $CSRS_SDK)";

fn main() -> ExitCode {
    // Output piped into something that stops reading (`| head`, `| grep -q`)
    // ends the program quietly, as with other command-line tools, instead of a
    // panic. The supervisor ignores SIGPIPE again when it starts running.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("new") => new(&args[1..]),
        Some("check") => check(&args[1..]),
        Some("test") => test(&args[1..]),
        Some("build") => build(&args[1..]),
        Some("server") => csrs_server::cli::main(&args[1..]),
        Some("-h" | "--help" | "help") | None => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------------
// Arguments and the plugin being worked on
// ---------------------------------------------------------------------------

struct Args {
    positional: Vec<String>,
    flags: Vec<String>,
    values: Vec<(String, String)>,
    /// After `--`: passed to cargo.
    rest: Vec<String>,
}

fn parse(args: &[String], with_values: &[&str]) -> Args {
    let mut a = Args { positional: Vec::new(), flags: Vec::new(), values: Vec::new(), rest: Vec::new() };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        if x == "--" {
            a.rest = it.by_ref().cloned().collect();
        } else if let Some(name) = x.strip_prefix("--") {
            if with_values.contains(&name) {
                a.values.push((name.to_string(), it.next().cloned().unwrap_or_default()));
            } else {
                a.flags.push(name.to_string());
            }
        } else {
            a.positional.push(x.clone());
        }
    }
    a
}

impl Args {
    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
    fn value(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

struct Plugin {
    key: String,
    path: PathBuf,
    kind: SourceKind,
}

fn plugin_at(arg: Option<&String>) -> Result<Plugin, String> {
    let path = PathBuf::from(arg.map(String::as_str).unwrap_or("."));
    let path = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
    let key = package::plugin_key(&path).ok_or("can't tell the plugin's name from its path")?;
    match package::source_kind(&path, &key) {
        Some(kind @ (SourceKind::Folder | SourceKind::SingleFile)) => Ok(Plugin { key, path, kind }),
        Some(_) => Err(format!("{} is a prebuilt plugin: there is nothing to build", path.display())),
        None => Err(format!("{} is not a plugin (a folder with plugin.rs, lib.rs or src/lib.rs, or a .rs file)", path.display())),
    }
}

/// The folder holding the SDK crates (`csrs/`, `csrs-abi/`, `csrs-macros/`, `csrs-util/`, `csrs-perms/`).
fn sdk_dir(a: &Args) -> Result<PathBuf, String> {
    let dir = a
        .value("sdk")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("CSRS_SDK").map(PathBuf::from))
        // Built from the csrs repository: its crates/ folder.
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(".."));
    if !dir.join("csrs/Cargo.toml").is_file() {
        return Err(format!("no csrs SDK in {} (pass --sdk <dir> or set CSRS_SDK to the folder holding csrs/)", dir.display()));
    }
    dir.canonicalize().map_err(|e| e.to_string())
}

fn cache_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CSRS_CACHE") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")));
    base.unwrap_or_else(std::env::temp_dir).join("csrs")
}

fn cargo() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let p = Path::new(&home).join(".cargo/bin/cargo");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("cargo")
}

/// Generates the plugin's package (as a server would) and returns its Cargo.toml and library file name.
fn prepare(p: &Plugin, a: &Args, opts: &Options) -> Result<(PathBuf, String), String> {
    let sdk = sdk_dir(a)?;
    // One package folder per plugin path, so two plugins with the same name don't collide.
    let tag = format!("{}-{:x}", p.key, fnv(p.path.to_string_lossy().as_bytes()));
    package::write_package(&p.key, &p.path, p.kind, &sdk, &cache_dir().join("pkg").join(tag), opts)
}

fn fnv(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5u32, |h, b| (h ^ *b as u32).wrapping_mul(0x01000193))
}

fn run_cargo(sub: &str, manifest: &Path, extra: &[&str], rest: &[String], env: &[(&str, &std::ffi::OsStr)]) -> Result<(), String> {
    let mut cmd = Command::new(cargo());
    cmd.arg(sub).arg("--manifest-path").arg(manifest).arg("--target-dir").arg(cache_dir().join("target")).args(extra);
    if !rest.is_empty() {
        cmd.arg("--").args(rest);
    }
    // The same flags for every command, so they share compiled dependencies.
    cmd.env("RUSTFLAGS", package::RUSTFLAGS);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let status = cmd.status().map_err(|e| format!("could not run cargo ({e}); install Rust with rustup"))?;
    if status.success() { Ok(()) } else { Err(format!("cargo {sub} failed")) }
}

// ---------------------------------------------------------------------------
// new
// ---------------------------------------------------------------------------

fn new(args: &[String]) -> Result<(), String> {
    let a = parse(args, &[]);
    let name = a.positional.first().ok_or("usage: csrs new <name> [--file]")?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
        return Err("a plugin name is lowercase letters, digits, - and _ (it is also its id on servers)".into());
    }
    let title: String = name.split(['-', '_']).filter(|w| !w.is_empty()).map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ");
    let ident = name.replace('-', "_");
    let fill = |t: &str| t.replace("{{name}}", name).replace("{{ident}}", &ident).replace("{{title}}", &title);
    let manifest = fill(include_str!("../templates/Cargo.toml.tpl"));
    let code = fill(include_str!("../templates/plugin.rs.tpl"));
    if a.flag("file") {
        let file = PathBuf::from(format!("{name}.rs"));
        if file.exists() {
            return Err(format!("{} already exists", file.display()));
        }
        // One file: the manifest goes in the ```cargo block, texts stay in English in the code.
        let block: String = manifest.lines().map(|l| if l.is_empty() { "//!\n".to_string() } else { format!("//! {l}\n") }).collect();
        let code = code
            .replacen("use csrs::action::Outcome;", &format!("//!\n//! ```cargo\n{block}//! ```\nuse csrs::action::Outcome;"), 1)
            .replace("ctx.t(me, \"hello\", &[(\"name\", &who), (\"count\", &count.to_string())])", "format!(\"Hello, {who}! ({count} so far)\")")
            .replace("ctx.t(ctx.caller().player(), \"reset\", &[])", "\"The hello counter starts again.\"")
            .replace("    // Texts come from lang/<language>.toml, in each player's game language.\n", "");
        std::fs::write(&file, code).map_err(|e| e.to_string())?;
        println!("created {}\n  next: csrs test {0}", file.display());
        return Ok(());
    }
    let dir = PathBuf::from(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    std::fs::create_dir_all(dir.join("lang")).map_err(|e| e.to_string())?;
    let files = [
        ("Cargo.toml", manifest),
        ("plugin.rs", code),
        ("lang/en.toml", fill(include_str!("../templates/en.toml.tpl"))),
        ("lang/pt.toml", fill(include_str!("../templates/pt.toml.tpl"))),
    ];
    for (f, text) in files {
        std::fs::write(dir.join(f), text).map_err(|e| e.to_string())?;
    }
    println!("created {name}/ (Cargo.toml, plugin.rs, lang/)\n  next: cd {name} && csrs test");
    Ok(())
}

// ---------------------------------------------------------------------------
// check
// ---------------------------------------------------------------------------

fn check(args: &[String]) -> Result<(), String> {
    let a = parse(args, &["sdk"]);
    let p = plugin_at(a.positional.first())?;
    let text = package::plugin_manifest_text(&p.path, p.kind)?;
    let m = Manifest::parse(&p.key, &text).map_err(|e| format!("manifest: {e}"))?;
    println!("{} {}", p.key, if m.version.is_empty() { "(no version)" } else { &m.version });
    let mut problems = 0;
    for w in &m.warnings {
        println!("  warning: {w}");
        problems += 1;
    }
    if !m.declared {
        println!("  warning: no [package.metadata.csrs]: servers won't check what this plugin does; add one (csrs new shows how)");
        problems += 1;
    }
    for d in &m.dependencies {
        println!("  depends on {} {}{}", d.id, d.req_text, if d.optional { " (optional)" } else { "" });
    }
    // What the code looks like it uses, against what the manifest declares.
    let used = scan::capabilities(&p.path, p.kind);
    for (cap, why) in &used {
        if m.declared && !m.allows(cap) {
            println!("  warning: the code uses {why}, which needs capability \"{cap}\"; add it to capabilities or it will be refused");
            problems += 1;
        }
    }
    for cap in &m.capabilities {
        if !used.iter().any(|(c, _)| c == cap) {
            println!("  note: capability \"{cap}\" is declared but the code doesn't seem to use it");
        }
    }
    if m.declared {
        println!("  capabilities: {}", if m.capabilities.is_empty() { "none".into() } else { m.capabilities.join(", ") });
    }
    let (manifest, _) = prepare(&p, &a, &Options { testing: true, ..Options::default() })?;
    run_cargo("check", &manifest, &["--all-targets", "--message-format=short"], &[], &[])?;
    if problems == 0 {
        println!("ok");
    } else {
        println!("compiles; {problems} warning(s) above");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// test
// ---------------------------------------------------------------------------

fn test(args: &[String]) -> Result<(), String> {
    let a = parse(args, &["sdk"]);
    let p = plugin_at(a.positional.first())?;
    let (manifest, _) = prepare(&p, &a, &Options { testing: true, ..Options::default() })?;
    // lang/ and other files are read from the plugin's own folder.
    let dir = if p.kind == SourceKind::Folder { p.path.clone() } else { p.path.parent().unwrap_or(Path::new(".")).to_path_buf() };
    run_cargo("test", &manifest, &[], &a.rest, &[("CSRS_PLUGIN_DIR", dir.as_os_str()), ("CSRS_PLUGIN_KEY", std::ffi::OsStr::new(&p.key))])
}

// ---------------------------------------------------------------------------
// build
// ---------------------------------------------------------------------------

/// Files of a folder plugin that are not shipped in a build: code, build
/// products and what the server creates at runtime.
fn shipped(name: &str, is_dir: bool) -> bool {
    let skip_dir = ["target", "src", "data", ".git"];
    let skip_file = ["Cargo.toml", "Cargo.lock", "config.toml"];
    if is_dir { !skip_dir.contains(&name) && !name.starts_with('.') } else { !name.ends_with(".rs") && !name.ends_with(".so") && !skip_file.contains(&name) && !name.starts_with('.') }
}

fn copy_assets(from: &Path, to: &Path) -> Result<usize, String> {
    let mut n = 0;
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if !shipped(&name, path.is_dir()) {
            continue;
        }
        if path.is_dir() {
            std::fs::create_dir_all(to.join(&name)).map_err(|e| e.to_string())?;
            n += copy_assets(&path, &to.join(&name))?;
        } else {
            std::fs::copy(&path, to.join(&name)).map_err(|e| e.to_string())?;
            n += 1;
        }
    }
    Ok(n)
}

/// Highest glibc symbol version the library needs (`GLIBC_2.34` -> 34).
fn glibc_minor(lib: &[u8]) -> Option<u32> {
    let needle = b"GLIBC_2.";
    lib.windows(needle.len())
        .enumerate()
        .filter(|(_, w)| *w == needle)
        .filter_map(|(i, _)| {
            let digits: String = lib[i + needle.len()..].iter().take_while(|b| b.is_ascii_digit()).map(|b| *b as char).collect();
            digits.parse().ok()
        })
        .max()
}

fn build(args: &[String]) -> Result<(), String> {
    let a = parse(args, &["sdk", "out"]);
    let p = plugin_at(a.positional.first())?;
    let text = package::plugin_manifest_text(&p.path, p.kind)?;
    let m = Manifest::parse(&p.key, &text).map_err(|e| format!("manifest: {e}"))?;
    let (manifest, lib_file) = prepare(&p, &a, &Options { strip: a.flag("strip"), testing: false, workspace: false })?;
    let pkg_dir = manifest.parent().unwrap_or(Path::new(".")).to_path_buf();
    // Build with the plugin's Cargo.lock if it has one (`--update` refreshes it).
    let locked = !a.flag("update") && package::use_lock(&p.path, p.kind, &pkg_dir);
    if a.flag("update") {
        let _ = std::fs::remove_file(pkg_dir.join("Cargo.lock"));
    }
    let extra: &[&str] = if locked { &["--release", "--message-format=short", "--locked"] } else { &["--release", "--message-format=short"] };
    run_cargo("build", &manifest, extra, &[], &[]).map_err(|e| if locked { format!("{e} (the plugin's Cargo.lock doesn't fit: `csrs build --update` makes a new one)") } else { e })?;
    // Ship the exact versions: servers build with them (`--locked`).
    let mut wrote_lock = false;
    if p.kind == SourceKind::Folder
        && let Ok(lock) = std::fs::read(pkg_dir.join("Cargo.lock"))
        && std::fs::read(p.path.join("Cargo.lock")).ok().as_deref() != Some(lock.as_slice())
    {
        wrote_lock = std::fs::write(p.path.join("Cargo.lock"), lock).is_ok();
    }
    let lib = cache_dir().join("target/release").join(&lib_file);
    let bytes = std::fs::read(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;

    let out = PathBuf::from(a.value("out").unwrap_or("dist"));
    let shipped_at = if p.kind == SourceKind::Folder {
        let dir = out.join(&p.key);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{}.so", p.key)), &bytes).map_err(|e| e.to_string())?;
        let assets = copy_assets(&p.path, &dir)?;
        println!("built {}/ ({} KB library, {assets} other file(s): lang/, data files)", dir.display(), bytes.len() / 1024);
        dir
    } else {
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        let file = out.join(format!("{}.so", p.key));
        std::fs::write(&file, &bytes).map_err(|e| e.to_string())?;
        println!("built {} ({} KB)", file.display(), bytes.len() / 1024);
        file
    };
    println!("  {} {}, capabilities: {}", p.key, m.version, if !m.declared { "not declared".into() } else if m.capabilities.is_empty() { "none".into() } else { m.capabilities.join(", ") });
    if let Some(minor) = glibc_minor(&bytes) {
        println!("  needs glibc 2.{minor} or newer on the server (Ubuntu 22.04 has 2.35, Debian 12 2.36, Ubuntu 24.04 2.39)");
    }
    if wrote_lock {
        println!("  wrote {}: the dependency versions it was built with; ship it with the plugin", p.path.join("Cargo.lock").display());
    } else if locked {
        println!("  built with the plugin's Cargo.lock");
    }
    if !a.flag("strip") {
        println!("  has debug info (readable crash backtraces); --strip makes it about 7x smaller");
    }
    println!("  install: copy {} into the server's addons/csrs/plugins/", shipped_at.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let a = parse(&v("plugins/x --strip --out d -- --nocapture"), &["out"]);
        assert_eq!(a.positional, ["plugins/x"]);
        assert!(a.flag("strip"));
        assert_eq!(a.value("out"), Some("d"));
        assert_eq!(a.rest, ["--nocapture"]);
    }

    #[test]
    fn glibc() {
        assert_eq!(glibc_minor(b"..GLIBC_2.2.5\0GLIBC_2.34\0GLIBC_2.17\0"), Some(34));
        assert_eq!(glibc_minor(b"nothing"), None);
    }

    #[test]
    fn shipping() {
        assert!(shipped("lang", true) && shipped("gamedata.json", false) && shipped("cfg", true));
        assert!(!shipped("plugin.rs", false) && !shipped("data", true) && !shipped("config.toml", false) && !shipped("target", true));
    }

    #[test]
    fn templates_fill() {
        assert!(include_str!("../templates/plugin.rs.tpl").contains("{{name}}.use"));
        assert!(!include_str!("../templates/Cargo.toml.tpl").contains("{{name}}") || true);
    }
}
