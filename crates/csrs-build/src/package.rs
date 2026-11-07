//! Turning a plugin's sources ([`crate::plugin`]) into a cargo package: only
//! `[package]` (including `[package.metadata.csrs]`) and `[dependencies]`
//! come from the plugin, `csrs` is forced to the SDK, and the library is a
//! `cdylib` built with unwinding panics.

use std::path::{Path, PathBuf};

use crate::plugin::{SourceKind, folder_entry, plugin_manifest_text};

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

/// The library crate name for plugin id `key`: lower case, `_` for anything
/// but letters and digits, `plugin_` in front of one that would start with a digit.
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
/// A lock that can't be copied is an error, not a silent unlocked build.
pub fn use_lock(path: &Path, kind: SourceKind, dir: &Path) -> Result<bool, String> {
    match plugin_lock(path, kind) {
        Some(lock) => std::fs::copy(&lock, dir.join("Cargo.lock")).map(|_| true).map_err(|e| format!("copying {}: {e}", lock.display())),
        None => Ok(false),
    }
}

/// What [`build_solo`] does when the plugin's Cargo.lock doesn't fit its
/// Cargo.toml or the SDK any more.
pub enum OutdatedLock<'a> {
    /// Fail with cargo's error (`csrs build`: the author makes a new lock).
    Fail,
    /// Call the function (to say so), then build again with the newest
    /// compatible versions (a server: the plugin still loads).
    Unlock(&'a dyn Fn()),
}

/// Builds the plugin at `path` alone, on its own package in `dir`
/// ([`write_package`]): with the versions of its Cargo.lock if it ships one
/// and `plugin_lock` is true, else the newest compatible ones (the package's
/// old copy of the lock is dropped). `cargo` runs `cargo build` of the
/// package's Cargo.toml into `target_dir` ([`crate::cargo::build`], `--locked`
/// when asked) and returns cargo's error output when it fails. Returns the
/// library's path.
#[allow(clippy::too_many_arguments)]
pub fn build_solo(
    key: &str,
    path: &Path,
    kind: SourceKind,
    sdk: &Path,
    dir: &Path,
    opts: &Options,
    target_dir: &Path,
    plugin_lock: bool,
    outdated: OutdatedLock,
    mut cargo: impl FnMut(&Path, bool) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let (manifest, lib_file) = write_package(key, path, kind, sdk, dir, opts)?;
    let locked = if plugin_lock {
        use_lock(path, kind, dir)?
    } else {
        let _ = std::fs::remove_file(dir.join("Cargo.lock"));
        false
    };
    match (cargo(&manifest, locked), outdated) {
        (Err(e), OutdatedLock::Unlock(warn)) if locked && crate::cargo::lock_outdated(&e) => {
            warn();
            cargo(&manifest, false)?;
        }
        (result, _) => result?,
    }
    Ok(crate::cargo::output_dir(target_dir).join(lib_file))
}

/// FNV-1a: a stable name for build folders (the same input, the same folder).
pub fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_files() {
        let dir = std::env::temp_dir().join(format!("csrs-lock-{}", std::process::id()));
        let (plugin, pkg) = (dir.join("p"), dir.join("pkg"));
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(&pkg).unwrap();
        assert!(!use_lock(&plugin, SourceKind::Folder, &pkg).unwrap());
        std::fs::write(plugin.join("Cargo.lock"), "version = 4\n").unwrap();
        assert!(use_lock(&plugin, SourceKind::Folder, &pkg).unwrap());
        assert_eq!(std::fs::read_to_string(pkg.join("Cargo.lock")).unwrap(), "version = 4\n");
        assert!(!use_lock(&plugin.join("x.rs"), SourceKind::SingleFile, &pkg).unwrap());
        // A lock that can't be copied: an error, not an unlocked build.
        assert!(use_lock(&plugin, SourceKind::Folder, &dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A solo build with the plugin's lock, without it (`--update`), and what
    /// an outdated lock does.
    #[test]
    fn solo_builds() {
        let dir = std::env::temp_dir().join(format!("csrs-solo-{}", std::process::id()));
        let (plugin, pkg, target) = (dir.join("solo-p"), dir.join("pkg"), dir.join("target"));
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("Cargo.toml"), "[package]\nname = \"solo-p\"\n").unwrap();
        std::fs::write(plugin.join("plugin.rs"), "").unwrap();
        std::fs::write(plugin.join("Cargo.lock"), "version = 4\n").unwrap();
        let build = |plugin_lock, outdated, runs: &mut Vec<bool>| {
            build_solo("solo-p", &plugin, SourceKind::Folder, Path::new("/sdk"), &pkg, &Options::default(), &target, plugin_lock, outdated, |manifest, locked| {
                assert_eq!(manifest, pkg.join("Cargo.toml"));
                runs.push(locked);
                if locked { Err("error: the lock file Cargo.lock needs to be updated but --locked was passed".into()) } else { Ok(()) }
            })
        };
        let mut runs = Vec::new();
        let warned = std::cell::Cell::new(false);
        let warn = || warned.set(true);
        assert_eq!(build(true, OutdatedLock::Unlock(&warn), &mut runs).unwrap(), crate::cargo::output_dir(&target).join("libsolo_p.so"));
        assert_eq!((runs.as_slice(), warned.get()), ([true, false].as_slice(), true), "again without the lock");
        runs.clear();
        assert!(build(true, OutdatedLock::Fail, &mut runs).unwrap_err().contains("needs to be updated"));
        assert_eq!(runs, [true]);
        runs.clear();
        assert!(pkg.join("Cargo.lock").exists());
        build(false, OutdatedLock::Fail, &mut runs).unwrap();
        assert_eq!(runs, [false]);
        assert!(!pkg.join("Cargo.lock").exists(), "the old copy is dropped");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn generated_manifest() {
        let block = "[dependencies]\nrand = \"0.8\"\n";
        let m = package_manifest("my-plugin", Path::new("/p/my-plugin.rs"), block, Path::new("/sdk"), &Options::default()).unwrap();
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
        // FNV-1a's published 64-bit test vectors: build folder names stay the same across csrs versions.
        assert_eq!(fnv1a(*b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(*b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(*b"foobar"), 0x8594_4171_f739_67e8);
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