//! `csrs`: the plugin author's tool, and (`csrs server ...`) the supervisor
//! that runs a CS2 server with csrs (crates/csrs-server).
//!
//!     csrs new <name> [--file]     a new plugin (folder, or one .rs file) from the template
//!     csrs check [path]            the manifest, capabilities the code seems to need, and a compile check
//!     csrs test [path] [-- args]   the plugin's tests against a fake server (csrs::testing)
//!     csrs build [path] [--strip] [--out <dir>]
//!                                  a compiled plugin to share, ready for a server's plugins/
//!
//! Plugins are built exactly the way a server builds them (the same generated
//! package, the same flags; see `csrs_build::package` and `csrs_build::cargo`), in a shared cache
//! (`$CSRS_CACHE`, default `~/.cache/csrs`) so the SDK compiles once.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use csrs_build::manifest::Manifest;
use csrs_build::package::{self, Options};
use csrs_build::plugin::{self, SourceKind};
use csrs_server::cli::Args;

mod scan;

const USAGE: &str = "csrs: build and test csrs plugins

usage:
  csrs new <name> [--file]                      create a plugin (a folder; --file: one .rs file)
  csrs check [path]                             check the manifest and the code; a folder of
                                                plugins: each of them, and the command names
                                                they share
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

struct Plugin {
    key: String,
    path: PathBuf,
    kind: SourceKind,
}

fn plugin_at(arg: Option<&String>) -> Result<Plugin, String> {
    let path = PathBuf::from(arg.map(String::as_str).unwrap_or("."));
    let path = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
    let key = plugin::plugin_key(&path).ok_or("can't tell the plugin's name from its path")?;
    match plugin::source_kind(&path, &key) {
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

/// Generates the plugin's package (as a server would) and returns its Cargo.toml and library file name.
fn prepare(p: &Plugin, a: &Args, opts: &Options) -> Result<(PathBuf, String), String> {
    package::write_package(&p.key, &p.path, p.kind, &sdk_dir(a)?, &package_dir(p), opts)
}

/// The plugin's generated package: one folder per plugin path, so two plugins
/// with the same name don't collide.
fn package_dir(p: &Plugin) -> PathBuf {
    cache_dir().join("pkg").join(format!("{}-{:x}", p.key, package::fnv1a(p.path.to_string_lossy().bytes())))
}

fn cargo_target_dir() -> PathBuf {
    cache_dir().join("target")
}

/// `cargo <sub>` on a plugin's package, in the shared target folder.
fn cargo(sub: &str, manifest: &Path) -> Command {
    csrs_build::cargo::command(&csrs_build::cargo::program(""), sub, manifest, &cargo_target_dir())
}

fn run_cargo(mut cmd: Command, rest: &[String], env: &[(&str, &std::ffi::OsStr)]) -> Result<(), String> {
    let sub = cmd.get_args().next().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if !rest.is_empty() {
        cmd.arg("--").args(rest);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let status = cmd.status().map_err(|e| csrs_build::cargo::not_runnable(Path::new(cmd.get_program()), &e))?;
    if status.success() { Ok(()) } else { Err(format!("cargo {sub} failed")) }
}

// ---------------------------------------------------------------------------
// new
// ---------------------------------------------------------------------------

fn new(args: &[String]) -> Result<(), String> {
    new_in(Path::new("."), args)
}

/// `csrs new` in the folder `base`.
fn new_in(base: &Path, args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &[]);
    let name = a.positional.first().ok_or("usage: csrs new <name> [--file]")?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-') {
        return Err("a plugin name is lowercase letters, digits, - and _ (it is also its id on servers)".into());
    }
    let title: String = name.split(['-', '_']).filter(|w| !w.is_empty()).map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ");
    let single = a.flag("file");
    let (this, config) = if single { ("this file", "`configs/plugins/{{name}}.toml` on the server") } else { ("this folder", "`config.toml` in the plugin folder") };
    let fill = |t: &str| t.replace("{{this}}", this).replace("{{config}}", config).replace("{{name}}", name).replace("{{title}}", &title);
    let manifest = fill(include_str!("../templates/Cargo.toml.tpl"));
    let code = fill(include_str!("../templates/plugin.rs.tpl"));
    if single {
        let file = base.join(format!("{name}.rs"));
        if file.exists() {
            return Err(format!("{} already exists", file.display()));
        }
        // One file: the manifest goes in the ```cargo block, texts stay in English in the code.
        let block: String = manifest.lines().map(|l| if l.is_empty() { "//!\n".to_string() } else { format!("//! {l}\n") }).collect();
        let code = code
            .replacen("use csrs::action::Outcome;", &format!("//!\n//! ```cargo\n{block}//! ```\nuse csrs::action::Outcome;"), 1)
            .replace("ctx.t(ctx.caller().player(), \"hello\", &[(\"name\", &who), (\"count\", &count.to_string())])", "format!(\"Hello, {who}! ({count} so far)\")")
            .replace("ctx.t(ctx.caller().player(), \"reset\", &[])", "\"The hello counter starts again.\"")
            .replace("ctx.announce(\"announced\", &[(\"name\", &who)])", "ctx.announce_with(None, |_| format!(\"{who} says hello\"))")
            .replace("        // Texts come from lang/<language>.toml, in each player's game language.\n", "");
        std::fs::write(&file, code).map_err(|e| e.to_string())?;
        println!("created {}\n  next: csrs test {0}", file.display());
        return Ok(());
    }
    let dir = base.join(name);
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    let lang = dir.join(csrs_abi::manifest::folder::LANG);
    std::fs::create_dir_all(&lang).map_err(|e| e.to_string())?;
    let files = [
        (dir.join("Cargo.toml"), manifest),
        (dir.join("plugin.rs"), code),
        (lang.join("en.toml"), fill(include_str!("../templates/en.toml.tpl"))),
        (lang.join("pt.toml"), fill(include_str!("../templates/pt.toml.tpl"))),
    ];
    for (path, text) in files {
        std::fs::write(path, text).map_err(|e| e.to_string())?;
    }
    println!("created {name}/ (Cargo.toml, plugin.rs, lang/)\n  next: cd {name} && csrs test");
    Ok(())
}

// ---------------------------------------------------------------------------
// check
// ---------------------------------------------------------------------------

fn check(args: &[String]) -> Result<(), String> {
    let a = Args::parse(args, &["sdk"]);
    let path = PathBuf::from(a.positional.first().map(String::as_str).unwrap_or("."));
    let is_plugin = plugin::plugin_key(&path.canonicalize().unwrap_or(path.clone())).is_some_and(|k| plugin::source_kind(&path, &k).is_some());
    if path.is_dir() && !is_plugin {
        return check_folder(&path, &a);
    }
    check_plugin(plugin_at(a.positional.first())?, &a)
}

/// `csrs check plugins/`: every plugin in it, then the command names several have.
fn check_folder(dir: &Path, a: &Args) -> Result<(), String> {
    let mut found: Vec<_> = plugin::discover(dir).map_err(|e| format!("{}: {e}", dir.display()))?.into_iter().collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let (sources, prebuilt): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, (_, kind))| matches!(kind, SourceKind::Folder | SourceKind::SingleFile));
    if sources.is_empty() {
        return Err(format!("no plugin sources in {}", dir.display()));
    }
    let mut failed = Vec::new();
    let mut commands = Vec::new();
    for (key, (path, kind)) in sources {
        commands.push((key.clone(), scan::commands(&path, kind)));
        // The full path: it names the plugin's build folder, as `csrs check <plugin>` does.
        let path = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
        if let Err(e) = check_plugin(Plugin { key: key.clone(), path, kind }, a) {
            println!("  error: {e}");
            failed.push(key);
        }
    }
    for (key, _) in &prebuilt {
        println!("{key}: compiled, not checked");
    }
    let shared = scan::shared_commands(&commands);
    for (name, keys) in &shared {
        let full: Vec<String> = keys.iter().map(|k| format!("!{k}.{name}")).collect();
        println!("shared command: !{name} is in {}; choose which gets it in configs/commands.toml ([owner] {name} = \"{}\"). Always reachable: {}", keys.join(", "), keys[0], full.join(", "));
    }
    if shared.is_empty() {
        println!("no command names to settle");
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("failed: {}", failed.join(", "))) }
}

fn check_plugin(p: Plugin, a: &Args) -> Result<(), String> {
    let text = plugin::plugin_manifest_text(&p.path, p.kind)?;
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
    // A mistake in these can take the whole server down; the compiler has no say.
    let raw = scan::unsafe_code(&p.path, p.kind);
    for (file, line, code) in &raw {
        println!("  unsafe: {}:{line}: {code}", file.strip_prefix(&p.path).ok().filter(|f| !f.as_os_str().is_empty()).unwrap_or(file).display());
    }
    if raw.iter().any(|(_, _, code)| code.contains("::from_entity(")) {
        println!("  note: `entity.cast::<CBeam>()` checks the class and needs no unsafe");
    }
    let (manifest, _) = prepare(&p, a, &Options { testing: true, ..Options::default() })?;
    let mut check = cargo("check", &manifest);
    check.args(["--all-targets", "--message-format=short"]);
    run_cargo(check, &[], &[])?;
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
    let a = Args::parse(args, &["sdk"]);
    let p = plugin_at(a.positional.first())?;
    let (manifest, _) = prepare(&p, &a, &Options { testing: true, ..Options::default() })?;
    // lang/ and other files are read from the plugin's own folder.
    let dir = if p.kind == SourceKind::Folder { p.path.clone() } else { p.path.parent().unwrap_or(Path::new(".")).to_path_buf() };
    run_cargo(cargo("test", &manifest), &a.rest, &[(csrs_abi::manifest::ENV_PLUGIN_DIR, dir.as_os_str()), (csrs_abi::manifest::ENV_PLUGIN_KEY, std::ffi::OsStr::new(&p.key))])
}

// ---------------------------------------------------------------------------
// build
// ---------------------------------------------------------------------------

fn copy_assets(from: &Path, to: &Path) -> Result<usize, String> {
    let mut n = 0;
    for e in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        if !plugin::shipped(&name, path.is_dir()) {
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
    let a = Args::parse(args, &["sdk", "out"]);
    let p = plugin_at(a.positional.first())?;
    let text = plugin::plugin_manifest_text(&p.path, p.kind)?;
    let m = Manifest::parse(&p.key, &text).map_err(|e| format!("manifest: {e}"))?;
    let pkg_dir = package_dir(&p);
    let opts = Options { strip: a.flag("strip"), testing: false, workspace: false };
    // With the plugin's Cargo.lock if it has one (`--update` makes a new one).
    let mut locked = false;
    let lib = package::build_solo(&p.key, &p.path, p.kind, &sdk_dir(&a)?, &pkg_dir, &opts, &cargo_target_dir(), !a.flag("update"), package::OutdatedLock::Fail, |manifest, lock| {
        locked = lock;
        let mut build = csrs_build::cargo::build(&csrs_build::cargo::program(""), manifest, &cargo_target_dir(), locked);
        build.arg("--message-format=short");
        run_cargo(build, &[], &[]).map_err(|e| if locked { format!("{e} (the plugin's Cargo.lock doesn't fit: `csrs build --update` makes a new one)") } else { e })
    })?;
    // Ship the exact versions: servers build with them (`--locked`).
    let mut wrote_lock = false;
    if p.kind == SourceKind::Folder
        && let Ok(lock) = std::fs::read(pkg_dir.join("Cargo.lock"))
        && std::fs::read(p.path.join("Cargo.lock")).ok().as_deref() != Some(lock.as_slice())
    {
        match std::fs::write(p.path.join("Cargo.lock"), lock) {
            Ok(()) => wrote_lock = true,
            Err(e) => println!("  warning: could not write {}: {e}; servers will build it with the newest compatible versions", p.path.join("Cargo.lock").display()),
        }
    }
    let bytes = std::fs::read(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;

    let out = PathBuf::from(a.value("out").unwrap_or("dist"));
    let shipped_at = if p.kind == SourceKind::Folder {
        let dir = out.join(&p.key);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{}.so", p.key)), &bytes).map_err(|e| e.to_string())?;
        let mut assets = copy_assets(&p.path, &dir)?;
        // The types it shares: plugins that depend on it build with them.
        let api = p.path.join(plugin::API_FILE);
        if api.is_file() {
            std::fs::copy(&api, dir.join(plugin::API_FILE)).map_err(|e| e.to_string())?;
            assets += 1;
        }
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
    println!("  install: copy {} into the server's instances/<name>/plugins/", shipped_at.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glibc() {
        assert_eq!(glibc_minor(b"..GLIBC_2.2.5\0GLIBC_2.34\0GLIBC_2.17\0"), Some(34));
        assert_eq!(glibc_minor(b"nothing"), None);
    }

    /// `csrs new` makes a folder plugin the server and `csrs check` read:
    /// every placeholder filled, a manifest, and the same texts in each language.
    #[test]
    fn a_new_folder_plugin_is_complete() {
        let base = std::env::temp_dir().join(format!("csrs-new-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        new_in(&base, &["hello-x".into()]).unwrap();
        let dir = base.join("hello-x");
        let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        for f in ["Cargo.toml", "plugin.rs", "lang/en.toml", "lang/pt.toml"] {
            assert!(!read(f).contains("{{"), "{f} has a placeholder left:\n{}", read(f));
        }
        let text = plugin::plugin_manifest_text(&dir, SourceKind::Folder).unwrap();
        assert!(Manifest::parse("hello-x", &text).unwrap().declared);
        let texts = |f: &str| toml::from_str::<std::collections::BTreeMap<String, String>>(&read(f)).unwrap();
        let (en, pt) = (texts("lang/en.toml"), texts("lang/pt.toml"));
        assert!(!en.is_empty());
        assert_eq!(en.keys().collect::<Vec<_>>(), pt.keys().collect::<Vec<_>>());
        assert!(new_in(&base, &["hello-x".into()]).is_err(), "never over an existing plugin");
        std::fs::remove_dir_all(&base).ok();
    }

    /// `csrs new --file` writes the ```cargo block the server reads back.
    #[test]
    fn a_new_single_file_plugin_has_a_readable_manifest() {
        let dir = std::env::temp_dir().join(format!("csrs-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello-x.rs");
        new_in(&dir, &["hello-x".into(), "--file".into()]).unwrap();
        let code = std::fs::read_to_string(&file).unwrap();
        let block = plugin::manifest_block(&code).unwrap().expect("a ```cargo block");
        assert!(Manifest::parse("hello-x", &block).unwrap().declared);
        // It has no lang/ folder: every text is written in the code.
        assert!(!code.contains("ctx.t(") && !code.contains("ctx.announce("), "a translated text is left:\n{code}");
        assert!(!code.contains("{{") && code.contains("configs/plugins/hello-x.toml"), "where its settings are: {code}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
