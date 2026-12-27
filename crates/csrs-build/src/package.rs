//! Turning a plugin's sources ([`crate::plugin`]) into a cargo package: only
//! `[package]` (including `[package.metadata.csrs]`) and `[dependencies]`
//! come from the plugin, `csrs` is forced to the SDK (with the features the plugin asks for), and the library is a
//! `cdylib` built with unwinding panics.

use std::path::{Path, PathBuf};

use crate::plugin::{API_FILE, SourceKind, folder_entry, plugin_manifest_text};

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

/// The types another plugin shares ([`crate::plugin::API_FILE`]), as a crate
/// `<id>_api` this plugin can use.
#[derive(Debug, Clone, PartialEq)]
pub struct Api {
    /// The plugin whose types they are.
    pub id: String,
    pub file: PathBuf,
}

impl Api {
    /// The name plugins use it by (`ranks_api`).
    pub fn krate(&self) -> String {
        format!("{}_api", crate_name(&self.id))
    }

    /// Its package's name. Every plugin gets a package of its own: the builds
    /// workspace can't hold two of one name, and plugins may bring their own copy.
    fn package(&self, key: &str) -> String {
        format!("{}__{}", crate_name(key), self.krate())
    }
}

/// Where the shared types of `path`'s dependencies may be, in the order they
/// are looked for: the plugin's own copy (`api/<id>.rs`), then the plugin
/// itself, next to this one in `plugins/`.
pub fn api_candidates(path: &Path, kind: SourceKind) -> Vec<Api> {
    let Ok(text) = plugin_manifest_text(path, kind) else { return Vec::new() };
    let Ok(doc) = toml::from_str::<toml::Table>(&text) else { return Vec::new() };
    let Ok(Some(meta)) = csrs_abi::manifest::Metadata::of(&doc) else { return Vec::new() };
    let mut out = Vec::new();
    // An id is a file name in plugins/, never a path out of it.
    for id in meta.dependencies.into_iter().map(|d| d.id).filter(|id| !id.contains(['/', '\\']) && !id.starts_with('.')) {
        if kind == SourceKind::Folder {
            out.push(Api { file: path.join("api").join(format!("{id}.rs")), id: id.clone() });
        }
        if let Some(plugins) = path.parent() {
            out.push(Api { file: plugins.join(&id).join(API_FILE), id });
        }
    }
    out
}

/// The shared types there are, one per dependency that has them.
fn apis(path: &Path, kind: SourceKind) -> Vec<Api> {
    let mut out: Vec<Api> = Vec::new();
    for api in api_candidates(path, kind) {
        if api.file.is_file() && !out.iter().any(|a| a.id == api.id) {
            out.push(api);
        }
    }
    out
}

/// The Cargo.toml of a shared-types crate: the other plugin's file, with csrs and serde.
fn api_manifest(key: &str, api: &Api, sdk: &Path) -> String {
    let text = |s: &str| toml::Value::String(s.into());
    let package = toml::Table::from_iter([("name".into(), text(&api.package(key))), ("version".into(), text("0.0.0")), ("edition".into(), text("2024"))]);
    let lib = toml::Table::from_iter([("path".into(), text(&api.file.to_string_lossy()))]);
    let deps = toml::Table::from_iter([("csrs".to_string(), toml::Value::Table(sdk_dependency(sdk))), ("serde".into(), toml::Value::Table(serde_dependency()))]);
    // Its name (`arena__ranks_api`) isn't one rustc likes.
    let lints = toml::Table::from_iter([("rust".into(), toml::Value::Table(toml::Table::from_iter([("non_snake_case".into(), text("allow"))])))]);
    let doc = toml::Table::from_iter([("package".to_string(), package), ("lib".into(), lib), ("dependencies".into(), deps), ("lints".into(), lints)].map(|(k, t)| (k, toml::Value::Table(t))));
    toml::to_string(&doc).unwrap_or_default()
}

fn sdk_dependency(sdk: &Path) -> toml::Table {
    toml::Table::from_iter([("path".into(), toml::Value::String(sdk.join("csrs").to_string_lossy().into_owned()))])
}

fn serde_dependency() -> toml::Table {
    toml::Table::from_iter([
        ("version".into(), toml::Value::String("1".into())),
        ("features".into(), toml::Value::Array(vec![toml::Value::String("derive".into())])),
    ])
}

/// The generated package's Cargo.toml for plugin `key` whose code starts at
/// `entry`; `manifest` is the plugin's own Cargo.toml text (may be empty), and
/// `sdk` the directory holding the `csrs` crate. `apis`: the shared types of
/// its dependencies, whose packages are in `api/<id>/` next to it.
pub fn package_manifest(key: &str, entry: &Path, manifest: &str, sdk: &Path, apis: &[Api], opts: &Options) -> Result<String, String> {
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
    let mut sdk_dep = sdk_dependency(sdk);
    // The plugin's own `csrs` entry only says which optional parts of the SDK it wants (`sqlite`).
    let mut features: Vec<toml::Value> = deps.get("csrs").and_then(|c| c.get("features")).and_then(|f| f.as_array()).cloned().unwrap_or_default();
    if opts.testing {
        features.push(toml::Value::String("testing".into()));
    }
    if !features.is_empty() {
        sdk_dep.insert("features".into(), toml::Value::Array(features));
    }
    deps.insert("csrs".into(), toml::Value::Table(sdk_dep));
    // `#[derive(Serialize, Deserialize)]` (re-exported in the prelude) expands
    // to paths in the `serde` crate, so plugins get it by default.
    if !deps.contains_key("serde") {
        deps.insert("serde".into(), toml::Value::Table(serde_dependency()));
    }
    for api in apis {
        let dep = [("package", api.package(key)), ("path", format!("api/{}", api.id))];
        deps.insert(api.krate(), toml::Value::Table(dep.into_iter().map(|(k, v)| (k.to_string(), toml::Value::String(v))).collect()));
    }

    if !apis.is_empty() {
        // The API crates come from the plugin's dependencies, needed or not:
        // calling an export that takes a plain value uses none of its types.
        let lints = [("cargo", toml::Table::from_iter([("unused_dependencies".to_string(), toml::Value::String("allow".into()))]))];
        doc.insert("lints".into(), toml::Value::Table(lints.into_iter().map(|(k, v)| (k.to_string(), toml::Value::Table(v))).collect()));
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
    let apis = apis(path, kind);
    let text = package_manifest(key, &entry, &plugin_manifest_text(path, kind)?, sdk, &apis, opts)?;
    for api in &apis {
        write_manifest(&dir.join("api").join(&api.id), &api_manifest(key, api, sdk))?;
    }
    let manifest = write_manifest(dir, &text)?;
    Ok((manifest, format!("lib{}.so", crate_name(key))))
}

/// Writes `dir`'s Cargo.toml unless it already says `text`; returns its path.
fn write_manifest(dir: &Path, text: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let manifest = dir.join("Cargo.toml");
    if std::fs::read_to_string(&manifest).ok().as_deref() != Some(text) {
        std::fs::write(&manifest, text).map_err(|e| format!("{}: {e}", manifest.display()))?;
    }
    Ok(manifest)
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
        let m = package_manifest("my-plugin", Path::new("/p/my-plugin.rs"), block, Path::new("/sdk"), &[], &Options::default()).unwrap();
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
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), manifest, Path::new("/sdk"), &[], &Options::default()).unwrap()).unwrap();
        assert_eq!(t["package"]["name"].as_str(), Some("k"));
        assert_eq!(t["package"]["license"].as_str(), Some("MIT"));
        assert_eq!(t["package"]["metadata"]["csrs"]["capabilities"][0].as_str(), Some("kick"));
        assert_eq!(t["lib"]["path"].as_str(), Some("/p/k.rs"));
    }

    #[test]
    fn options() {
        let opts = Options { strip: true, testing: true, workspace: false };
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), "", Path::new("/sdk"), &[], &opts).unwrap()).unwrap();
        assert_eq!(t["profile"]["release"]["strip"].as_str(), Some("debuginfo"));
        assert_eq!(t["dependencies"]["csrs"]["features"][0].as_str(), Some("testing"));
        // What the plugin says about csrs: only its features count.
        let own = "[dependencies]\ncsrs = { path = \"/mine\", features = [\"sqlite\"] }\n";
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), own, Path::new("/sdk"), &[], &opts).unwrap()).unwrap();
        assert_eq!(t["dependencies"]["csrs"]["path"].as_str(), Some("/sdk/csrs"));
        assert_eq!(t["dependencies"]["csrs"]["features"].as_array().unwrap().len(), 2);
    }

    /// A dependency's `api.rs` becomes a crate `<id>_api`: from the plugin
    /// next to this one, or this one's own copy, which wins.
    #[test]
    fn shared_types() {
        let dir = std::env::temp_dir().join(format!("csrs-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (plugins, pkg) = (dir.join("plugins"), dir.join("pkg"));
        let (shop, ranks) = (plugins.join("my-shop"), plugins.join("ranks"));
        std::fs::create_dir_all(&shop).unwrap();
        std::fs::create_dir_all(&ranks).unwrap();
        std::fs::write(shop.join("plugin.rs"), "").unwrap();
        std::fs::write(shop.join("Cargo.toml"), "[package.metadata.csrs.dependencies]\nranks = \"1\"\nmatch = { optional = true }\n\"../up\" = \"1\"\n").unwrap();
        let write = || {
            write_package("my-shop", &shop, SourceKind::Folder, Path::new("/sdk"), &pkg, &Options::default()).unwrap();
            toml::from_str::<toml::Table>(&std::fs::read_to_string(pkg.join("Cargo.toml")).unwrap()).unwrap()
        };
        assert!(write()["dependencies"].get("ranks_api").is_none(), "ranks shares nothing");
        std::fs::write(ranks.join(API_FILE), "").unwrap();
        let t = write();
        assert_eq!(t["dependencies"]["ranks_api"]["package"].as_str(), Some("my_shop__ranks_api"));
        assert_eq!(t["dependencies"]["ranks_api"]["path"].as_str(), Some("api/ranks"));
        assert!(t["dependencies"].get("match_api").is_none());
        let api = || toml::from_str::<toml::Table>(&std::fs::read_to_string(pkg.join("api/ranks/Cargo.toml")).unwrap()).unwrap();
        assert_eq!(api()["package"]["name"].as_str(), Some("my_shop__ranks_api"));
        assert_eq!(api()["lib"]["path"].as_str(), ranks.join(API_FILE).to_str());
        std::fs::create_dir_all(shop.join("api")).unwrap();
        std::fs::write(shop.join("api/ranks.rs"), "").unwrap();
        write();
        assert_eq!(api()["lib"]["path"].as_str(), shop.join("api/ranks.rs").to_str());
        assert!(api_candidates(&shop, SourceKind::Folder).iter().all(|a| !a.id.contains("up")), "never outside plugins/");
        let _ = std::fs::remove_dir_all(dir);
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
        let t: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), "", Path::new("/sdk"), &[], &member).unwrap()).unwrap();
        assert!(t.get("workspace").is_none() && t.get("profile").is_none(), "{t:?}");
        let alone: toml::Table = toml::from_str(&package_manifest("k", Path::new("/p/k.rs"), "", Path::new("/sdk"), &[], &Options::default()).unwrap()).unwrap();
        assert!(alone["workspace"].is_table() && alone["profile"]["release"]["incremental"].as_bool() == Some(true));
        let root: toml::Table = toml::from_str(&workspace_manifest(&["a".into(), "b".into()], false)).unwrap();
        assert_eq!(root["workspace"]["members"].as_array().unwrap().len(), 2);
        assert_eq!(root["profile"]["release"]["panic"].as_str(), Some("unwind"));
        assert_eq!(root["profile"]["release"]["debug"].as_integer(), Some(1));
    }
}