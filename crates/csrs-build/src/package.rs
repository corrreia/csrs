//! Turning a plugin's sources into a cargo package.
//!
//! A plugin is a single `name.rs` (its Cargo.toml in a leading
//! ```` ```cargo ```` doc block) or a folder (`plugin.rs`, `lib.rs` or
//! `src/lib.rs`, and an optional Cargo.toml). Either way a throwaway package
//! is generated: only `[package]` (including `[package.metadata.csrs]`) and
//! `[dependencies]` come from the plugin, `csrs` is forced to the SDK, and the
//! library is a `cdylib` built with unwinding panics.

use std::path::{Path, PathBuf};

/// Linker flags every plugin needs: plugins bind their own TLS-destructor
/// hook (see `csrs::__private`), without which they can't be unloaded.
pub const RUSTFLAGS: &str = "-C link-arg=-Wl,-Bsymbolic";

/// What kind of plugin a path is.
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

/// Options of the generated package.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Leave out debug info (smaller files, backtraces without file/line).
    pub strip: bool,
    /// Turn on the SDK's `testing` feature (`csrs::testing`), for `cargo test`.
    pub testing: bool,
    /// A member of the builds workspace ([`workspace_manifest`]): no
    /// `[workspace]` or `[profile]` of its own (the workspace root has them).
    pub workspace: bool,
}

/// Entry source file of a folder plugin.
pub fn folder_entry(dir: &Path) -> Option<PathBuf> {
    ["src/lib.rs", "plugin.rs", "lib.rs"].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

/// Prebuilt library inside a folder plugin.
pub fn folder_library(dir: &Path, key: &str) -> Option<PathBuf> {
    [format!("{key}.so"), "plugin.so".to_string()].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

/// What kind of plugin `path` is, if any.
pub fn source_kind(path: &Path, key: &str) -> Option<SourceKind> {
    if path.is_dir() {
        if folder_entry(path).is_some() {
            Some(SourceKind::Folder)
        } else if folder_library(path, key).is_some() {
            Some(SourceKind::FolderSo)
        } else {
            None
        }
    } else {
        match path.extension().and_then(|x| x.to_str()) {
            Some("so") => Some(SourceKind::So),
            Some("rs") => Some(SourceKind::SingleFile),
            _ => None,
        }
    }
}

/// Every plugin in a `plugins/` folder: id → (path, kind). For one name a
/// folder beats a prebuilt `.so`, which beats a single `.rs`.
/// `plugins/disabled/` and dot files are skipped.
pub fn discover(dir: &Path) -> std::collections::HashMap<String, (PathBuf, SourceKind)> {
    let mut out: std::collections::HashMap<String, (PathBuf, SourceKind)> = std::collections::HashMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    let rank = |k: SourceKind| match k {
        SourceKind::Folder | SourceKind::FolderSo => 3,
        SourceKind::So => 2,
        SourceKind::SingleFile => 1,
    };
    for e in rd.flatten() {
        let path = e.path();
        let Some(key) = plugin_key(&path) else { continue };
        if key.starts_with('.') || key == "disabled" {
            continue;
        }
        if let Some(kind) = source_kind(&path, &key)
            && out.get(&key).is_none_or(|(_, k)| rank(*k) < rank(kind))
        {
            out.insert(key, (path, kind));
        }
    }
    out
}

/// Plugin id of a path: the file or folder name without extension.
pub fn plugin_key(path: &Path) -> Option<String> {
    path.file_stem().and_then(|s| s.to_str()).map(str::to_string)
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

/// The plugin's own Cargo.toml text: a folder's Cargo.toml, or the ```cargo
/// block of the file (a single file, or a folder's entry without Cargo.toml).
pub fn plugin_manifest_text(path: &Path, kind: SourceKind) -> Result<String, String> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    match kind {
        SourceKind::SingleFile => Ok(manifest_block(&read(path)?).unwrap_or_default()),
        SourceKind::Folder => match std::fs::read_to_string(path.join("Cargo.toml")) {
            Ok(text) => Ok(text),
            Err(_) => {
                let entry = folder_entry(path).ok_or("folder has no plugin.rs, lib.rs or src/lib.rs")?;
                Ok(manifest_block(&read(&entry)?).unwrap_or_default())
            }
        },
        SourceKind::So | SourceKind::FolderSo => Err("a prebuilt library has no sources".into()),
    }
}

/// Library crate name for a plugin id.
pub fn crate_name(key: &str) -> String {
    let mut s: String = key.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        s.insert_str(0, "plugin_");
    }
    s
}

/// The generated package's Cargo.toml for plugin `key` whose code starts at
/// `entry`; `manifest` is the plugin's own Cargo.toml text (may be empty), and
/// `sdk` the directory holding the `csrs` crate.
pub fn package_manifest(key: &str, entry: &Path, manifest: &str, sdk: &Path, opts: &Options) -> Result<String, String> {
    let mut doc: toml::Table = toml::from_str(manifest).map_err(|e| format!("invalid cargo manifest: {e}"))?;
    // Only [package] metadata (including the csrs manifest) and dependencies
    // are taken from the plugin's manifest.
    doc.retain(|k, _| k == "package" || k == "dependencies");
    if let Some(p) = doc.get_mut("package").and_then(|p| p.as_table_mut()) {
        p.retain(|k, _| matches!(k, "version" | "edition" | "authors" | "description" | "license" | "repository" | "homepage" | "metadata"));
    }
    let package = doc.entry("package").or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let package = package.as_table_mut().ok_or("[package] must be a table")?;
    package.insert("name".into(), toml::Value::String(crate_name(key)));
    package.entry("version").or_insert_with(|| toml::Value::String("0.1.0".into()));
    package.entry("edition").or_insert_with(|| toml::Value::String("2024".into()));

    let mut lib = toml::Table::new();
    lib.insert("path".into(), toml::Value::String(entry.to_string_lossy().into_owned()));
    lib.insert("crate-type".into(), toml::Value::Array(vec![toml::Value::String("cdylib".into())]));
    doc.insert("lib".into(), toml::Value::Table(lib));

    let deps = doc.entry("dependencies").or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let deps = deps.as_table_mut().ok_or("[dependencies] must be a table")?;
    let mut sdk_dep = toml::Table::new();
    sdk_dep.insert("path".into(), toml::Value::String(sdk.join("csrs").to_string_lossy().into_owned()));
    if opts.testing {
        sdk_dep.insert("features".into(), toml::Value::Array(vec![toml::Value::String("testing".into())]));
    }
    deps.insert("csrs".into(), toml::Value::Table(sdk_dep));
    // `#[derive(Serialize, Deserialize)]` (re-exported in the prelude) expands
    // to paths in the `serde` crate, so plugins get it by default.
    if !deps.contains_key("serde") {
        let mut serde = toml::Table::new();
        serde.insert("version".into(), toml::Value::String("1".into()));
        serde.insert("features".into(), toml::Value::Array(vec![toml::Value::String("derive".into())]));
        deps.insert("serde".into(), toml::Value::Table(serde));
    }

    if !opts.workspace {
        // Standalone package (not part of any parent workspace).
        doc.insert("workspace".into(), toml::Value::Table(toml::Table::new()));
        doc.insert("profile".into(), toml::Value::Table(release_profile(opts.strip)));
    }
    toml::to_string(&doc).map_err(|e| e.to_string())
}

/// `[profile]` with the release settings every plugin is built with.
fn release_profile(strip: bool) -> toml::Table {
    let mut release = toml::Table::new();
    release.insert("panic".into(), toml::Value::String("unwind".into()));
    if strip {
        release.insert("debug".into(), toml::Value::Integer(0));
        release.insert("strip".into(), toml::Value::String("debuginfo".into()));
    } else {
        // Line tables: readable backtraces when a plugin crashes.
        release.insert("debug".into(), toml::Value::Integer(1));
    }
    // An edited plugin recompiles only what changed.
    release.insert("incremental".into(), toml::Value::Boolean(true));
    let mut profile = toml::Table::new();
    profile.insert("release".into(), toml::Value::Table(release));
    profile
}

/// The root `Cargo.toml` of the builds workspace: every plugin package
/// (`members`, folders next to it, written with `Options::workspace`) builds
/// in one cargo run, so the SDK compiles once and the plugins in parallel.
pub fn workspace_manifest(members: &[String], strip: bool) -> String {
    let mut ws = toml::Table::new();
    ws.insert("resolver".into(), toml::Value::String("3".into()));
    ws.insert("members".into(), toml::Value::Array(members.iter().map(|m| toml::Value::String(m.clone())).collect()));
    let mut doc = toml::Table::new();
    doc.insert("workspace".into(), toml::Value::Table(ws));
    doc.insert("profile".into(), toml::Value::Table(release_profile(strip)));
    toml::to_string(&doc).unwrap_or_default()
}

/// Writes the generated package for the plugin at `path` into `dir`
/// (unchanged files are left alone, so cargo doesn't rebuild). Returns the
/// path of its Cargo.toml and the library's file name (`lib<name>.so`).
pub fn write_package(key: &str, path: &Path, kind: SourceKind, sdk: &Path, dir: &Path, opts: &Options) -> Result<(PathBuf, String), String> {
    let entry = match kind {
        SourceKind::SingleFile => path.to_path_buf(),
        SourceKind::Folder => folder_entry(path).ok_or("folder has no plugin.rs, lib.rs or src/lib.rs")?,
        SourceKind::So | SourceKind::FolderSo => return Err("a prebuilt library is not built".into()),
    };
    let text = package_manifest(key, &entry, &plugin_manifest_text(path, kind)?, sdk, opts)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest = dir.join("Cargo.toml");
    if std::fs::read_to_string(&manifest).ok().as_deref() != Some(text.as_str()) {
        std::fs::write(&manifest, text).map_err(|e| e.to_string())?;
    }
    Ok((manifest, format!("lib{}.so", crate_name(key))))
}

/// The plugin's own `Cargo.lock` (folder plugins ship it next to Cargo.toml):
/// the exact dependency versions its author built and tested with.
pub fn plugin_lock(path: &Path, kind: SourceKind) -> Option<PathBuf> {
    (kind == SourceKind::Folder).then(|| path.join("Cargo.lock")).filter(|p| p.is_file())
}

/// Puts the plugin's Cargo.lock into the generated package (`dir`) so cargo
/// uses those versions; returns whether there was one (then build `--locked`).
pub fn use_lock(path: &Path, kind: SourceKind, dir: &Path) -> bool {
    match plugin_lock(path, kind) {
        Some(lock) => std::fs::copy(lock, dir.join("Cargo.lock")).is_ok(),
        None => false,
    }
}

/// Did cargo refuse because the lock file doesn't fit the package any more?
pub fn lock_outdated(cargo_stderr: &str) -> bool {
    cargo_stderr.contains("Cargo.lock") && (cargo_stderr.contains("needs to be updated") || cargo_stderr.contains("--locked"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery() {
        let dir = std::env::temp_dir().join(format!("csrs-discover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("a/plugin.rs"), "").unwrap();
        std::fs::write(dir.join("a.rs"), "").unwrap();
        std::fs::write(dir.join("b.so"), "").unwrap();
        std::fs::write(dir.join("b.rs"), "").unwrap();
        std::fs::write(dir.join("c.rs"), "").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        std::fs::create_dir_all(dir.join("disabled")).unwrap();
        std::fs::write(dir.join("disabled/d.rs"), "").unwrap();
        let d = discover(&dir);
        assert_eq!(d["a"].1, SourceKind::Folder, "a folder beats a file of the same name");
        assert_eq!(d["b"].1, SourceKind::So, "a prebuilt .so beats a .rs of the same name");
        assert_eq!(d["c"].1, SourceKind::SingleFile);
        let mut keys: Vec<&String> = d.keys().collect();
        keys.sort();
        assert_eq!(keys, ["a", "b", "c"], "disabled/ and other files are skipped");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn lock_files() {
        let dir = std::env::temp_dir().join(format!("csrs-lock-{}", std::process::id()));
        let (plugin, pkg) = (dir.join("p"), dir.join("pkg"));
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        assert!(!use_lock(&plugin, SourceKind::Folder, &pkg));
        std::fs::write(plugin.join("Cargo.lock"), "version = 4\n").unwrap();
        assert!(use_lock(&plugin, SourceKind::Folder, &pkg));
        assert_eq!(std::fs::read_to_string(pkg.join("Cargo.lock")).unwrap(), "version = 4\n");
        assert!(!use_lock(&plugin.join("x.rs"), SourceKind::SingleFile, &pkg));
        assert!(lock_outdated("error: the lock file /x/Cargo.lock needs to be updated but --locked was passed to prevent this"));
        assert!(!lock_outdated("error[E0425]: cannot find value"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_manifest_block() {
        let src = "//! My plugin\n//! ```cargo\n//! [dependencies]\n//! rand = \"0.8\"\n//! ```\nuse x;\n";
        assert_eq!(manifest_block(src).unwrap(), "[dependencies]\nrand = \"0.8\"\n");
        assert!(manifest_block("fn main() {}").is_none());
        let m = package_manifest("my-plugin", Path::new("/p/my-plugin.rs"), &manifest_block(src).unwrap(), Path::new("/sdk"), &Options::default()).unwrap();
        let t: toml::Table = toml::from_str(&m).unwrap();
        assert_eq!(t["package"]["name"].as_str(), Some("my_plugin"));
        assert_eq!(t["dependencies"]["csrs"]["path"].as_str(), Some("/sdk/csrs"));
        assert!(t["dependencies"]["csrs"].get("features").is_none());
        assert_eq!(t["dependencies"]["rand"].as_str(), Some("0.8"));
        assert_eq!(t["lib"]["crate-type"][0].as_str(), Some("cdylib"));
        assert_eq!(t["dependencies"]["serde"]["version"].as_str(), Some("1"));
        assert_eq!(t["profile"]["release"]["debug"].as_integer(), Some(1));
    }

    #[test]
    fn keeps_the_csrs_manifest() {
        let manifest = "[package]\nname = \"ignored\"\nlicense = \"MIT\"\n[package.metadata.csrs]\ncapabilities = [\"kick\"]\n[lib]\nname = \"gone\"\n";
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), manifest, Path::new("/sdk"), &Options::default()).unwrap()).unwrap();
        assert_eq!(t["package"]["name"].as_str(), Some("k"));
        assert_eq!(t["package"]["license"].as_str(), Some("MIT"));
        assert_eq!(t["package"]["metadata"]["csrs"]["capabilities"][0].as_str(), Some("kick"));
        assert_eq!(t["lib"]["path"].as_str(), Some("/p/k.rs"));
    }

    #[test]
    fn options() {
        let opts = Options { strip: true, testing: true, workspace: false };
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), "", Path::new("/sdk"), &opts).unwrap()).unwrap();
        assert_eq!(t["profile"]["release"]["strip"].as_str(), Some("debuginfo"));
        assert_eq!(t["dependencies"]["csrs"]["features"][0].as_str(), Some("testing"));
    }

    #[test]
    fn names() {
        assert_eq!(crate_name("my-plugin"), "my_plugin");
        assert_eq!(crate_name("1v1"), "plugin_1v1");
        assert_eq!(plugin_key(Path::new("/x/retakes.rs")).as_deref(), Some("retakes"));
    }

    #[test]
    fn workspace_members_leave_workspace_and_profile_to_the_root() {
        let member = Options { workspace: true, ..Options::default() };
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), "", Path::new("/sdk"), &member).unwrap()).unwrap();
        assert!(t.get("workspace").is_none() && t.get("profile").is_none(), "{t:?}");
        let alone: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), "", Path::new("/sdk"), &Options::default()).unwrap()).unwrap();
        assert!(alone["workspace"].is_table() && alone["profile"]["release"]["incremental"].as_bool() == Some(true));
        let root: toml::Table = toml::from_str(&workspace_manifest(&["a".into(), "b".into()], false)).unwrap();
        assert_eq!(root["workspace"]["members"].as_array().unwrap().len(), 2);
        assert_eq!(root["profile"]["release"]["panic"].as_str(), Some("unwind"));
        assert_eq!(root["profile"]["release"]["debug"].as_integer(), Some(1));
    }
}