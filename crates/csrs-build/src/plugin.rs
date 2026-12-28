//! What a plugin is on disk: a single `name.rs` (its Cargo.toml in a leading
//! ```` ```cargo ```` doc block), a prebuilt `name.so`, or a folder (sources:
//! `plugin.rs`, `lib.rs` or `src/lib.rs` and an optional Cargo.toml; or a
//! prebuilt `name.so`), plus what the server keeps in the folder at runtime.
//! The core, the supervisor and the `csrs` tool all read plugins through this.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use csrs_abi::manifest::folder;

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

impl SourceKind {
    /// A library as it is, nothing to build.
    pub fn is_prebuilt(self) -> bool {
        matches!(self, SourceKind::So | SourceKind::FolderSo)
    }
}

/// Folders at the top of a folder plugin that are never its sources: build
/// output, and what the server and the plugin keep there at runtime (`data/`
/// stores, `lang/` texts, `cfg/` files).
pub const RUNTIME_DIRS: &[&str] = &["target", folder::DATA, folder::LANG, "cfg"];

/// Entry source file of a folder plugin.
pub fn folder_entry(dir: &Path) -> Option<PathBuf> {
    ["src/lib.rs", "plugin.rs", "lib.rs"].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

/// Prebuilt library inside a folder plugin.
pub fn folder_library(dir: &Path, key: &str) -> Option<PathBuf> {
    [format!("{key}.so"), "plugin.so".to_string()].iter().map(|f| dir.join(f)).find(|p| p.is_file())
}

/// The kind of plugin at `path` (named `key`); `None`: not a plugin.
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
/// `plugins/disabled/` and dot files are skipped. A missing folder has no
/// plugins; any other read error is returned, so a passing EACCES or EMFILE
/// never reads as "every plugin was removed".
pub fn discover(dir: &Path) -> std::io::Result<HashMap<String, (PathBuf, SourceKind)>> {
    let mut out: HashMap<String, (PathBuf, SourceKind)> = HashMap::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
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
    Ok(out)
}

/// Plugin id of a path: the file or folder name without extension.
pub fn plugin_key(path: &Path) -> Option<String> {
    path.file_name().and_then(|s| s.to_str()).map(|n| csrs_abi::manifest::plugin_key_of(n).to_string())
}

/// The types a plugin shares with others (exports' requests and replies,
/// signals' payloads), at the top of its folder: plugins that depend on it get
/// them as the crate `<id>_api` (`crate::package`). A compiled plugin ships it too.
pub const API_FILE: &str = "api.rs";

/// Does a change to this file (named `name`, `top`: at the top of the
/// plugin's folder) mean the plugin must be built again?
pub fn is_build_input(name: &str, top: bool) -> bool {
    name.ends_with(".rs") || name == "Cargo.toml" || name == "Cargo.lock" || name.ends_with(".so") || (top && name == folder::GAMEDATA)
}

/// May the folder `name` (`top`: at the top of the plugin's folder) hold sources?
pub fn is_source_dir(name: &str, top: bool) -> bool {
    !name.starts_with('.') && !(top && RUNTIME_DIRS.contains(&name))
}

/// Every `.rs` file of a plugin.
pub fn rust_files(path: &Path, kind: SourceKind) -> Vec<PathBuf> {
    fn walk(dir: &Path, top: bool, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if is_source_dir(name, top) {
                    walk(&p, false, out);
                }
            } else if name.ends_with(".rs") {
                out.push(p);
            }
        }
    }
    match kind {
        SourceKind::SingleFile => vec![path.to_path_buf()],
        SourceKind::Folder => {
            let mut out = Vec::new();
            walk(path, true, &mut out);
            out
        }
        SourceKind::So | SourceKind::FolderSo => Vec::new(),
    }
}

/// When the plugin's code last changed here (unix time): the newest of its
/// build inputs, by inode change time, since a copy often keeps the date the
/// file had where it came from.
pub fn changed_at(path: &Path, kind: SourceKind) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fn newest(dir: &Path, top: bool) -> Option<i64> {
        let entries = std::fs::read_dir(dir).ok()?.flatten();
        entries
            .filter_map(|e| {
                let name = e.file_name();
                let name = name.to_str()?;
                let meta = e.path().metadata().ok()?;
                match meta.is_dir() {
                    true if is_source_dir(name, top) => newest(&e.path(), false),
                    false if is_build_input(name, top) => Some(meta.ctime()),
                    _ => None,
                }
            })
            .max()
    }
    let at = match kind {
        SourceKind::Folder | SourceKind::FolderSo => newest(path, true),
        SourceKind::SingleFile | SourceKind::So => path.metadata().ok().map(|m| m.ctime()),
    };
    at.and_then(|t| u64::try_from(t).ok())
}

/// Does a built folder plugin carry this file or folder of its sources
/// (`lang/`, `cfg/`, `gamedata.json`, data files its code reads), next to its
/// library? Not code, not build files, not what the server writes at runtime.
pub fn shipped(name: &str, is_dir: bool) -> bool {
    if name.starts_with('.') {
        return false;
    }
    if is_dir {
        !matches!(name, "target" | "src" | folder::DATA)
    } else {
        !name.ends_with(".rs") && !name.ends_with(".so") && !matches!(name, "Cargo.toml" | "Cargo.lock" | folder::CONFIG)
    }
}

/// The ```cargo block from the leading `//!` doc comments of a single-file
/// plugin: `Ok(None)` without one. A block that is never closed, or a fence
/// that looks like a misspelled ```cargo, is an error: read as "no block",
/// the plugin would lose its dependencies and its capability list.
pub fn manifest_block(source: &str) -> Result<Option<String>, String> {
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
            if let Some(info) = rest.trim().strip_prefix("```") {
                let info = info.trim();
                if info == "cargo" {
                    inside = true;
                } else if info.to_ascii_lowercase().replace([' ', '-', '_'], "").starts_with("cargo") {
                    return Err(format!("```{info}: the manifest block is written ```cargo"));
                }
            }
        } else if rest.trim() == "```" {
            return Ok(Some(out));
        } else {
            out.push_str(rest);
            out.push('\n');
        }
    }
    if inside {
        return Err("the ```cargo block in the doc comment at the top has no closing ```".into());
    }
    Ok(None)
}

/// The plugin's own Cargo.toml text: a folder's Cargo.toml, or the ```cargo
/// block of the file (a single file, or a folder's entry without Cargo.toml).
pub fn plugin_manifest_text(path: &Path, kind: SourceKind) -> Result<String, String> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let block = |p: &Path| -> Result<String, String> { Ok(manifest_block(&read(p)?).map_err(|e| format!("{}: {e}", p.display()))?.unwrap_or_default()) };
    match kind {
        SourceKind::SingleFile => block(path),
        SourceKind::Folder => match std::fs::read_to_string(path.join("Cargo.toml")) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => block(&folder_entry(path).ok_or("folder has no plugin.rs, lib.rs or src/lib.rs")?),
            Err(e) => Err(format!("{}: {e}", path.join("Cargo.toml").display())),
        },
        SourceKind::So | SourceKind::FolderSo => Err("a prebuilt library has no sources".into()),
    }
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
        let d = discover(&dir).unwrap();
        assert_eq!(d["a"].1, SourceKind::Folder, "a folder beats a file of the same name");
        assert_eq!(d["b"].1, SourceKind::So, "a prebuilt .so beats a .rs of the same name");
        assert_eq!(d["c"].1, SourceKind::SingleFile);
        let mut keys: Vec<&String> = d.keys().collect();
        keys.sort();
        assert_eq!(keys, ["a", "b", "c"], "disabled/ and other files are skipped");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A read error on `plugins/` used to read as an empty folder, and the
    /// build watcher then unloaded every plugin of a live server.
    #[test]
    fn discovery_errors_are_not_an_empty_folder() {
        let dir = std::env::temp_dir().join(format!("csrs-discover-err-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(discover(&dir).unwrap().is_empty(), "a missing folder has no plugins");
        std::fs::write(&dir, "").unwrap();
        assert!(discover(&dir).is_err(), "a folder that can't be read is an error");
        std::fs::remove_file(&dir).ok();
    }

    #[test]
    fn parses_manifest_block() {
        let src = "//! My plugin\n//! ```cargo\n//! [dependencies]\n//! rand = \"0.8\"\n//! ```\nuse x;\n";
        assert_eq!(manifest_block(src).unwrap().unwrap(), "[dependencies]\nrand = \"0.8\"\n");
        assert_eq!(manifest_block("fn main() {}").unwrap(), None);
        assert_eq!(manifest_block("//! ```rust\n//! x\n//! ```\n").unwrap(), None, "other code blocks are no manifest");
    }

    /// A broken block used to read as "no manifest": the plugin then got every
    /// capability and lost its dependencies without a word.
    #[test]
    fn a_broken_manifest_block_is_an_error() {
        assert!(manifest_block("//! ```cargo\n//! [dependencies]\nuse x;\n").unwrap_err().contains("no closing"));
        assert!(manifest_block("//! ```Cargo\n//! [dependencies]\n//! ```\n").unwrap_err().contains("```cargo"));
        assert!(manifest_block("//! ``` cargo.toml\n//! ```\n").is_err());
        let dir = std::env::temp_dir().join(format!("csrs-block-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("p.rs"), "//! ```cargo\n//! [package]\n").unwrap();
        assert!(plugin_manifest_text(&dir.join("p.rs"), SourceKind::SingleFile).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn folder_anatomy() {
        assert!(shipped("lang", true) && shipped("gamedata.json", false) && shipped("cfg", true));
        assert!(!shipped("plugin.rs", false) && !shipped("data", true) && !shipped("config.toml", false) && !shipped("target", true));
        assert!(is_build_input("x.rs", false) && is_build_input("gamedata.json", true) && !is_build_input("gamedata.json", false) && !is_build_input("en.toml", true));
        assert!(!is_source_dir("data", true) && is_source_dir("data", false) && !is_source_dir(".git", false));
        let dir = std::env::temp_dir().join(format!("csrs-anatomy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in ["plugin.rs", "src/a.rs", "data/x.rs", "target/y.rs", "lang/en.toml"] {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), "").unwrap();
        }
        let files: Vec<String> = rust_files(&dir, SourceKind::Folder).iter().map(|p| p.strip_prefix(&dir).unwrap().display().to_string()).collect();
        assert_eq!(files, ["plugin.rs", "src/a.rs"]);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn names() {
        assert_eq!(plugin_key(Path::new("/x/retakes.rs")).as_deref(), Some("retakes"));
        assert!(SourceKind::FolderSo.is_prebuilt() && !SourceKind::Folder.is_prebuilt());
    }
}
