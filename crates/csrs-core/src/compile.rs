//! Background compilation of `.rs` single-file plugins and cargo-project plugins.
//!
//! A single-file plugin may start with a cargo manifest block:
//! ```text
//! //! ```cargo
//! //! [dependencies]
//! //! rand = "0.8"
//! //! ```
//! ```
//! The host generates a throwaway package in `cache/src/<name>/` that points at
//! the file, forces `csrs` to the bundled SDK, and builds it as a cdylib with
//! a shared target dir so the SDK and common dependencies compile only once.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use crate::state::Paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// `plugins/name.so`
    So,
    /// `plugins/name.rs`
    SingleFile,
    /// `plugins/name/` with sources (plugin.rs, lib.rs or src/lib.rs; optional Cargo.toml,
    /// else the entry file's ```cargo block)
    Folder,
    /// `plugins/name/` containing only a prebuilt `name.so` / `plugin.so`
    FolderSo,
}

/// Entry source file of a folder plugin.
pub fn folder_entry(dir: &Path) -> Option<PathBuf> {
    ["src/lib.rs", "plugin.rs", "lib.rs"].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

/// Prebuilt library inside a folder plugin.
pub fn folder_library(dir: &Path, key: &str) -> Option<PathBuf> {
    [format!("{key}.so"), "plugin.so".to_string()].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

pub struct Job {
    pub key: String,
    pub source: PathBuf,
    pub kind: SourceKind,
    pub paths: Paths,
    pub cargo: PathBuf,
    /// Build without debug info (`strip_plugins` in core.toml).
    pub strip: bool,
}

pub struct Done {
    pub key: String,
    pub source: PathBuf,
    pub result: Result<PathBuf, String>,
    pub seconds: f32,
}

pub struct Compiler {
    tx: Option<Sender<Job>>,
    rx: Receiver<Done>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Compiler {
    pub fn spawn() -> Compiler {
        let (tx, job_rx) = channel::<Job>();
        let (done_tx, rx) = channel::<Done>();
        let thread = std::thread::Builder::new()
            .name("csrs-compiler".into())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let start = Instant::now();
                    let result = build(&job);
                    let _ = done_tx.send(Done { key: job.key, source: job.source, result, seconds: start.elapsed().as_secs_f32() });
                }
            })
            .expect("spawn compiler thread");
        Compiler { tx: Some(tx), rx, thread: Some(thread) }
    }

    pub fn submit(&self, job: Job) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }

    pub fn poll(&self) -> Vec<Done> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn find_cargo(configured: Option<&str>) -> PathBuf {
    if let Some(c) = configured {
        return PathBuf::from(c);
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home).join(".cargo/bin/cargo");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("cargo")
}

/// Extracts the ```cargo block from leading `//!` doc comments.
pub fn manifest_block(source: &str) -> Option<String> {
    let mut inside = false;
    let mut out = String::new();
    for line in source.lines() {
        let Some(rest) = line.trim_start().strip_prefix("//!") else {
            if line.trim().is_empty() {
                continue;
            }
            break;
        };
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        if !inside {
            if rest.trim() == "```cargo" {
                inside = true;
            }
        } else if rest.trim() == "```" {
            return Some(out);
        } else {
            out.push_str(rest);
            out.push('\n');
        }
    }
    None
}

fn crate_name(key: &str) -> String {
    let mut s: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        s.insert_str(0, "plugin_");
    }
    s
}

/// Builds the Cargo.toml for a single-file plugin. `strip` leaves out debug info.
pub fn single_file_manifest(key: &str, source_path: &Path, source: &str, sdk: &Path, strip: bool) -> Result<String, String> {
    let mut doc: toml::Table = match manifest_block(source) {
        Some(block) => toml::from_str(&block).map_err(|e| format!("invalid cargo manifest: {e}"))?,
        None => toml::Table::new(),
    };
    // Only [package] metadata (including the csrs manifest) and dependencies
    // are taken from the user's manifest.
    doc.retain(|k, _| k == "package" || k == "dependencies");
    if let Some(p) = doc.get_mut("package").and_then(|p| p.as_table_mut()) {
        p.retain(|k, _| matches!(k, "version" | "edition" | "authors" | "description" | "license" | "repository" | "homepage" | "metadata"));
    }
    let name = crate_name(key);
    let package = doc.entry("package").or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let package = package.as_table_mut().ok_or("[package] must be a table")?;
    package.insert("name".into(), toml::Value::String(name.clone()));
    package.entry("version").or_insert_with(|| toml::Value::String("0.1.0".into()));
    package.entry("edition").or_insert_with(|| toml::Value::String("2024".into()));

    let mut lib = toml::Table::new();
    lib.insert("path".into(), toml::Value::String(source_path.to_string_lossy().into_owned()));
    lib.insert("crate-type".into(), toml::Value::Array(vec![toml::Value::String("cdylib".into())]));
    doc.insert("lib".into(), toml::Value::Table(lib));

    let deps = doc.entry("dependencies").or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let deps = deps.as_table_mut().ok_or("[dependencies] must be a table")?;
    let mut sdk_dep = toml::Table::new();
    sdk_dep.insert("path".into(), toml::Value::String(sdk.join("csrs").to_string_lossy().into_owned()));
    deps.insert("csrs".into(), toml::Value::Table(sdk_dep));
    // `#[derive(Serialize, Deserialize)]` (re-exported in the prelude) expands
    // to paths in the `serde` crate, so single-file plugins get it by default.
    if !deps.contains_key("serde") {
        let mut serde = toml::Table::new();
        serde.insert("version".into(), toml::Value::String("1".into()));
        serde.insert("features".into(), toml::Value::Array(vec![toml::Value::String("derive".into())]));
        deps.insert("serde".into(), toml::Value::Table(serde));
    }

    // Standalone package (not part of any parent workspace).
    doc.insert("workspace".into(), toml::Value::Table(toml::Table::new()));
    let mut release = toml::Table::new();
    release.insert("panic".into(), toml::Value::String("unwind".into()));
    if strip {
        release.insert("debug".into(), toml::Value::Integer(0));
        release.insert("strip".into(), toml::Value::String("debuginfo".into()));
    } else {
        // Line tables: readable backtraces when a plugin crashes.
        release.insert("debug".into(), toml::Value::Integer(1));
    }
    let mut profile = toml::Table::new();
    profile.insert("release".into(), toml::Value::Table(release));
    doc.insert("profile".into(), toml::Value::Table(profile));

    toml::to_string(&doc).map_err(|e| e.to_string())
}

fn lib_name_from_manifest(manifest: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let doc: toml::Table = toml::from_str(&text).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let lib_name = doc.get("lib").and_then(|l| l.get("name")).and_then(|n| n.as_str());
    let pkg_name = doc.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str());
    lib_name.or(pkg_name).map(|n| n.replace('-', "_")).ok_or_else(|| "Cargo.toml has no package name".into())
}

fn build(job: &Job) -> Result<PathBuf, String> {
    let target_dir = job.paths.cache.join("target");
    let manifest = match job.kind {
        SourceKind::SingleFile => {
            let source = std::fs::read_to_string(&job.source).map_err(|e| format!("{}: {e}", job.source.display()))?;
            let dir = job.paths.cache.join("src").join(&job.key);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let text = single_file_manifest(&job.key, &job.source, &source, &job.paths.sdk, job.strip)?;
            let path = dir.join("Cargo.toml");
            if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
                std::fs::write(&path, text).map_err(|e| e.to_string())?;
            }
            path
        }
        SourceKind::Folder => {
            let entry = folder_entry(&job.source).ok_or("folder has no plugin.rs, lib.rs or src/lib.rs")?;
            // The folder's Cargo.toml only contributes dependencies and metadata;
            // without one, the entry file's ```cargo block (like a single file).
            let block = match std::fs::read_to_string(job.source.join("Cargo.toml")) {
                Ok(manifest) => format!("//! ```cargo\n{}\n//! ```\n", manifest.lines().map(|l| format!("//! {l}")).collect::<Vec<_>>().join("\n")),
                Err(_) => std::fs::read_to_string(&entry).unwrap_or_default(),
            };
            let dir = job.paths.cache.join("src").join(&job.key);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let text = single_file_manifest(&job.key, &entry, &block, &job.paths.sdk, job.strip)?;
            let path = dir.join("Cargo.toml");
            if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
                std::fs::write(&path, text).map_err(|e| e.to_string())?;
            }
            path
        }
        SourceKind::So | SourceKind::FolderSo => return Ok(job.source.clone()),
    };
    let lib_name = lib_name_from_manifest(&manifest)?;

    let mut cargo = Command::new(&job.cargo);
    // Compiling uses every core for a minute; the game thread must never wait
    // for it (players lag and get dropped), so rustc only gets idle CPU time.
    unsafe {
        use std::os::unix::process::CommandExt;
        cargo.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            let param = libc::sched_param { sched_priority: 0 };
            libc::sched_setscheduler(0, libc::SCHED_IDLE, &param);
            Ok(())
        });
    }
    let output = cargo
        .arg("build")
        .arg("--release")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target_dir)
        .arg("--message-format=short")
        .env("CARGO_TERM_COLOR", "never")
        // Plugins bind their own TLS-destructor hook (see csrs::__private::tls).
        .env("RUSTFLAGS", "-C link-arg=-Wl,-Bsymbolic")
        .output()
        .map_err(|e| format!("could not run {} ({e}); install Rust with rustup or set `cargo` in core.toml", job.cargo.display()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = stderr
            .lines()
            .filter(|l| !l.trim_start().starts_with("Compiling") && !l.trim_start().starts_with("Updating") && !l.trim_start().starts_with("Locking"))
            .collect();
        let tail = lines.iter().rev().take(40).rev().cloned().collect::<Vec<_>>().join("\n");
        return Err(tail);
    }
    let lib = target_dir.join("release").join(format!("lib{lib_name}.so"));
    if !lib.exists() {
        return Err(format!("build succeeded but {} is missing (is crate-type = [\"cdylib\"] set?)", lib.display()));
    }
    Ok(lib)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest_block() {
        let src = "//! My plugin\n//! ```cargo\n//! [dependencies]\n//! rand = \"0.8\"\n//! ```\nuse x;\n";
        assert_eq!(manifest_block(src).unwrap(), "[dependencies]\nrand = \"0.8\"\n");
        assert!(manifest_block("fn main() {}").is_none());
        let m = single_file_manifest("my-plugin", Path::new("/p/my-plugin.rs"), src, Path::new("/sdk"), false).unwrap();
        let t: toml::Table = toml::from_str(&m).unwrap();
        assert_eq!(t["package"]["name"].as_str(), Some("my_plugin"));
        assert_eq!(t["dependencies"]["csrs"]["path"].as_str(), Some("/sdk/csrs"));
        assert_eq!(t["dependencies"]["rand"].as_str(), Some("0.8"));
        assert_eq!(t["lib"]["crate-type"][0].as_str(), Some("cdylib"));
        assert_eq!(t["dependencies"]["serde"]["version"].as_str(), Some("1"));
    }

    #[test]
    fn keeps_the_csrs_manifest() {
        let src = "//! ```cargo\n//! [package]\n//! name = \"ignored\"\n//! license = \"MIT\"\n//! [package.metadata.csrs]\n//! capabilities = [\"kick\"]\n//! ```\n";
        let m = single_file_manifest("k", Path::new("/p/k.rs"), src, Path::new("/sdk"), false).unwrap();
        let t: toml::Table = toml::from_str(&m).unwrap();
        assert_eq!(t["profile"]["release"]["debug"].as_integer(), Some(1));
        let stripped: toml::Table = toml::from_str(&single_file_manifest("k", Path::new("/p/k.rs"), src, Path::new("/sdk"), true).unwrap()).unwrap();
        assert_eq!(stripped["profile"]["release"]["strip"].as_str(), Some("debuginfo"));
        assert_eq!(t["package"]["name"].as_str(), Some("k"));
        assert_eq!(t["package"]["license"].as_str(), Some("MIT"));
        assert_eq!(t["package"]["metadata"]["csrs"]["capabilities"][0].as_str(), Some("kick"));
    }
}
