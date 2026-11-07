//! Gamedata: vtable offsets and function signatures that change with CS2 updates.
//! Stored in `addons/csrs/gamedata/gamedata.json` (format: `csrs-gamedata`),
//! and a plugin's own in `plugins/<name>/gamedata.json`.
//! A missing entry disables the feature that needs it; it never aborts the load.
//!
//! The supervisor checks every signature against the game files before it
//! launches the game, and where one no longer matches it takes the same-named
//! one from the file's own `feeds` or CounterStrikeSharp's published gamedata
//! if that matches exactly once. It writes the result to
//! `cache/gamedata.prepared.json`; the core uses the fixes made for the running
//! CS2 build (verifying each again in memory): its own at startup, a plugin's
//! when the plugin first asks (`for_plugin`; dropped when it unloads, so a
//! reload sees new fixes). The core itself never goes to the network. Offsets
//! can't be checked that way: differences are reported (`cr_gamedata`), not
//! applied.

use std::collections::HashMap;
use std::path::Path;

use csrs_gamedata::{CORE_LABEL, GamedataFile, PREPARED_FILE, PreparedFile, Source};
use csrs_ipc::layout::package;

use crate::memory::Module;
use crate::state::{Core, Paths};

pub use csrs_gamedata::library_suffix;

#[derive(Default)]
pub struct GameData {
    offsets: HashMap<String, i32>,
    signatures: HashMap<String, (String, String)>,
    resolved: HashMap<String, Option<usize>>,
    /// Signatures taken from the feed (name -> where from).
    pub from_feed: HashMap<String, String>,
    /// Offsets where the feed differs from ours: name -> (ours, feed's).
    pub offset_differences: HashMap<String, (i32, i32)>,
    /// What the supervisor prepared, for `cr_gamedata`.
    pub feed_status: String,
}

/// The CS2 build id (`?` if unknown); `root` = the core's folder in the game.
/// Read once, into `Paths::cs2_build`.
pub fn cs2_build(root: &Path) -> String {
    package::game_of_core(root).map(csrs_gamedata::build_id).unwrap_or_else(|| "?".into())
}

/// At core load: the package's gamedata with the supervisor's fixes for this CS2 build.
pub fn load_for_startup(paths: &Paths) -> GameData {
    let mut gamedata = GameData::load(&paths.root.join(package::GAMEDATA)).unwrap_or_else(|e| {
        crate::log::error(&format!("gamedata: {e}"));
        GameData::default()
    });
    let build = &paths.cs2_build;
    let prepared = paths.instance.cache().join(PREPARED_FILE);
    let fixed = gamedata.apply_prepared(&prepared, build, CORE_LABEL);
    if fixed > 0 {
        crate::log::info(&format!("gamedata: {fixed} signature(s) fixed for CS2 build {build} (prepared by the supervisor from the feed)"));
    }
    gamedata.warn_missing("gamedata");
    gamedata
}

/// Plugin `key`'s own `gamedata.json` (folder plugins), with the supervisor's
/// fixes for this CS2 build; loaded on first use. None without one.
pub fn for_plugin<'a>(core: &'a mut Core, key: &str) -> Option<&'a mut GameData> {
    if !core.plugin_gamedata.contains_key(key) {
        let path = crate::state::paths().plugin_folder(key)?.join(csrs_abi::manifest::folder::GAMEDATA);
        if !path.is_file() {
            return None;
        }
        let mut gd = GameData::load(&path).unwrap_or_else(|e| {
            crate::log::error(&format!("plugin '{key}' gamedata: {e}"));
            GameData::default()
        });
        let paths = crate::state::paths();
        let fixed = gd.apply_prepared(&paths.instance.cache().join(PREPARED_FILE), &paths.cs2_build, key);
        if fixed > 0 {
            crate::log::info(&format!("plugin '{key}' gamedata: {fixed} signature(s) fixed for this CS2 build (prepared by the supervisor)"));
        }
        gd.warn_missing(&format!("plugin '{key}' gamedata"));
        core.plugin_gamedata.insert(key.to_string(), gd);
    }
    core.plugin_gamedata.get_mut(key)
}

/// An offset for plugin `key` (None = the core asking): its own file first, then the core's.
pub fn offset(core: &mut Core, key: Option<&str>, name: &str) -> Option<i32> {
    key.and_then(|k| for_plugin(core, k)).and_then(|g| g.offset(name)).or_else(|| core.gamedata.offset(name))
}

/// A signature's address for plugin `key`: its own file first, then the core's.
pub fn address(core: &mut Core, key: Option<&str>, name: &str) -> Option<usize> {
    if let Some(g) = key.and_then(|k| for_plugin(core, k))
        && g.signatures.contains_key(name)
    {
        return g.address(name);
    }
    core.gamedata.address(name)
}

impl GameData {
    pub fn load(path: &Path) -> Result<GameData, String> {
        let file = GamedataFile::load(path)?;
        Ok(GameData {
            offsets: file.offsets.into_iter().collect(),
            signatures: file.signatures.into_iter().map(|(k, s)| (k, (s.library, s.pattern))).collect(),
            ..Default::default()
        })
    }

    pub fn offset(&self, name: &str) -> Option<i32> {
        self.offsets.get(name).copied()
    }

    /// Uses a signature (from the feed) instead of the file's.
    pub fn set_signature(&mut self, name: &str, library: &str, pattern: &str, source: &str) {
        self.signatures.insert(name.to_string(), (library.to_string(), pattern.to_string()));
        self.resolved.remove(name);
        self.from_feed.insert(name.to_string(), source.to_string());
    }

    /// Signatures not found in the running game: (name, library).
    pub fn missing(&mut self) -> Vec<(String, String)> {
        let mut names: Vec<String> = self.signatures.keys().cloned().collect();
        names.sort();
        let missing: Vec<String> = names.into_iter().filter(|n| self.address(n).is_none()).collect();
        missing
            .into_iter()
            .map(|n| {
                let lib = self.signatures[&n].0.clone();
                (n, lib)
            })
            .collect()
    }

    /// Uses the feed fixes the supervisor prepared for this CS2 build for the
    /// file `label` ([`CORE_LABEL`] or a plugin's folder name), each only if it matches
    /// exactly once in the running game too. Returns how many.
    pub fn apply_prepared(&mut self, path: &Path, build: &str, label: &str) -> usize {
        let Some(prepared) = PreparedFile::load(path) else {
            self.feed_status = "nothing prepared by the supervisor".into();
            return 0;
        };
        if prepared.build != build {
            self.feed_status = format!("prepared for CS2 build {}, not this one ({build}): not used", prepared.build);
            return 0;
        }
        let Some(file) = prepared.files.get(label) else { return 0 };
        self.offset_differences = file.offset_differences.clone().into_iter().collect();
        let source = |from: &str| if !from.is_empty() { from.to_string() } else if prepared.feed.is_empty() { "the feed".to_string() } else { prepared.feed.clone() };
        let mut n = 0;
        for (name, sig) in &file.signatures {
            if sig.source != Source::Feed {
                continue;
            }
            let ok = Module::find(&library_suffix(&sig.library)).is_some_and(|m| m.count_signature(&sig.pattern, 2) == 1);
            if ok {
                self.set_signature(name, &sig.library, &sig.pattern, &source(&sig.from));
                n += 1;
            } else {
                crate::log::warn(&format!("gamedata: the prepared fix for {name} doesn't match exactly once in memory; not used"));
            }
        }
        let missing = file.signatures.values().filter(|s| s.source == Source::Missing).count();
        self.feed_status = format!("prepared by the supervisor for this build: {n} fixed, {missing} missing");
        n
    }

    /// `cr_gamedata`: every signature and offset, and where fixes came from.
    pub fn describe(&mut self) -> String {
        let mut names: Vec<String> = self.signatures.keys().cloned().collect();
        names.sort();
        let mut out = String::from("[csrs] gamedata signatures:");
        for n in names {
            let state = match (self.address(&n), self.from_feed.get(&n)) {
                (Some(_), Some(src)) => format!("ok (fixed from {src})"),
                (Some(_), None) => "ok".into(),
                (None, _) => "MISSING (the feature using it is off)".into(),
            };
            out.push_str(&format!("\n  {n:<42} {state}"));
        }
        out.push_str(&format!("\n  offsets: {} (checked live by cr_selftest)", self.offsets.len()));
        let mut diffs: Vec<_> = self.offset_differences.iter().collect();
        diffs.sort();
        for (n, (ours, feed)) in diffs {
            out.push_str(&format!("\n  offset {n}: ours {ours}, the feed has {feed} (not applied: check, then fix gamedata.json)"));
        }
        if !self.feed_status.is_empty() {
            out.push_str(&format!("\n  feed: {}", self.feed_status));
        }
        out
    }

    /// Resolves (and caches) a signature address.
    pub fn address(&mut self, name: &str) -> Option<usize> {
        if let Some(r) = self.resolved.get(name) {
            return *r;
        }
        let r = self.signatures.get(name).and_then(|(lib, pattern)| {
            let module = Module::find(&library_suffix(lib))?;
            module.find_signature(pattern)
        });
        self.resolved.insert(name.to_string(), r);
        r
    }

    /// Resolves every signature once and says which aren't found (`what`: whose file).
    fn warn_missing(&mut self, what: &str) {
        let missing = self.missing();
        if !missing.is_empty() {
            let names: Vec<&str> = missing.iter().map(|(n, _)| n.as_str()).collect();
            crate::log::warn(&format!("{what}: {} signature(s) not found ({}; outdated gamedata?): the features using them are off", missing.len(), names.join(", ")));
        }
    }
}

/// The supervisor's check after an update or upgrade: every signature resolves.
pub fn check() -> csrs_ipc::CheckReport {
    crate::state::with_core(|c| {
        let missing = c.gamedata.missing().len();
        csrs_ipc::CheckReport { ok: missing == 0, text: c.gamedata.describe() }
    })
    .unwrap_or_else(|| csrs_ipc::CheckReport { ok: false, text: "the core isn't ready".into() })
}

/// `cr_gamedata [update]`.
pub fn command(args: &[String]) -> String {
    if args.first().is_some_and(|a| a.eq_ignore_ascii_case("update")) {
        return "[csrs] gamedata fixes come from the supervisor: it checks the game files and the feed before every start (`csrs server check`); restart the server to apply new ones".into();
    }
    crate::state::with_core(|c| c.gamedata.describe()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_id_from_the_manifest() {
        let root = std::env::temp_dir().join(format!("csrs-gd-{}", std::process::id()));
        let csrs = root.join("serverfiles/game/csgo/addons/csrs");
        std::fs::create_dir_all(&csrs).unwrap();
        std::fs::create_dir_all(root.join("serverfiles/steamapps")).unwrap();
        std::fs::write(root.join("serverfiles/steamapps/appmanifest_730.acf"), "\"AppState\"\n{\n\t\"buildid\"\t\t\"25640462\"\n}\n").unwrap();
        assert_eq!(cs2_build(&csrs), "25640462");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn prepared_for_another_build_is_ignored() {
        let dir = std::env::temp_dir().join(format!("csrs-gd-prep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(PREPARED_FILE);
        std::fs::write(&path, r#"{"build": "1", "feed": "x", "files": {"core": {"signatures": {}, "offset_differences": {"X": [1, 2]}}}}"#).unwrap();
        let mut g = GameData::default();
        assert_eq!(g.apply_prepared(&path, "2", "core"), 0);
        assert!(g.offset_differences.is_empty(), "nothing taken from another build's file");
        assert_eq!(g.apply_prepared(&path, "1", "core"), 0);
        assert_eq!(g.offset_differences.get("X"), Some(&(1, 2)), "this build's file is used");
        let _ = std::fs::remove_dir_all(dir);
    }
}
