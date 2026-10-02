//! Gamedata: vtable offsets and function signatures that change with CS2 updates.
//! Stored in `addons/csrs/gamedata/gamedata.json`:
//! `{ "offsets": { "Name": { "linux": 1, "windows": 2 } },
//!    "signatures": { "Name": { "library": "server", "linux": "55 48 ..." } } }`
//! A missing entry disables the feature that needs it; it never aborts the load.
//!
//! When a signature isn't found at startup (a CS2 update changed the function),
//! the core fetches CounterStrikeSharp's published gamedata (`gamedata_feed` in
//! core.toml; same names and format as ours, checked against every CS2 build
//! by their CI) and takes a same-named signature only if it matches exactly
//! once in the running game. Fixes are kept in `gamedata/gamedata.feed.json`
//! for that CS2 build. Offsets can't be checked that way: differences are
//! reported (`cr_gamedata`), not applied.

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

use crate::memory::Module;

#[derive(Deserialize, Default)]
struct PlatformValue<T> {
    linux: Option<T>,
    #[allow(dead_code)]
    windows: Option<T>,
}

#[derive(Deserialize)]
struct SignatureEntry {
    #[serde(default = "default_library")]
    library: String,
    #[serde(flatten)]
    pattern: PlatformValue<String>,
}

fn default_library() -> String {
    "server".into()
}

#[derive(Deserialize, Default)]
struct File {
    #[serde(default)]
    offsets: HashMap<String, PlatformValue<i32>>,
    #[serde(default)]
    signatures: HashMap<String, SignatureEntry>,
}

/// CounterStrikeSharp's published, CI-checked gamedata.
pub const DEFAULT_FEED: &str = "https://gamedata.cssharp.dev/latest.json";

#[derive(Default)]
pub struct GameData {
    offsets: HashMap<String, i32>,
    signatures: HashMap<String, (String, String)>,
    resolved: HashMap<String, Option<usize>>,
    /// Signatures taken from the feed (name -> where from).
    pub from_feed: HashMap<String, String>,
    /// Offsets where the feed differs from ours: name -> (ours, feed's).
    pub offset_differences: HashMap<String, (i32, i32)>,
    /// Last feed attempt, for `cr_gamedata`.
    pub feed_status: String,
}

/// A feed entry: `{ "signatures": {library, linux} }` or `{ "offsets": {linux} }`.
#[derive(Deserialize, Default)]
struct FeedEntry {
    #[serde(default)]
    signatures: Option<SignatureEntry>,
    #[serde(default)]
    offsets: Option<PlatformValue<i32>>,
}

/// What the feed fixed: signatures (name -> (library, pattern)) and offset differences.
pub struct FeedResult {
    pub signatures: Vec<(String, String, String)>,
    pub rejected: Vec<(String, String)>,
    pub offset_differences: Vec<(String, i32, i32)>,
}

/// Fetches the feed and checks it against the running game: a missing
/// signature is taken only if the feed's pattern matches exactly once.
pub fn fetch_feed(url: &str, missing: &[(String, String)], ours: &HashMap<String, i32>) -> Result<FeedResult, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(10))).build().into();
    let body = agent.get(url).call().map_err(|e| e.to_string())?.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let feed: HashMap<String, FeedEntry> = serde_json::from_str(&body).map_err(|e| format!("not gamedata: {e}"))?;
    let mut out = FeedResult { signatures: Vec::new(), rejected: Vec::new(), offset_differences: Vec::new() };
    for (name, library) in missing {
        let Some(sig) = feed.get(name).and_then(|e| e.signatures.as_ref()) else {
            out.rejected.push((name.clone(), "not in the feed".into()));
            continue;
        };
        let (Some(pattern), lib) = (sig.pattern.linux.clone(), if sig.library.is_empty() { library.clone() } else { sig.library.clone() }) else {
            out.rejected.push((name.clone(), "no Linux pattern in the feed".into()));
            continue;
        };
        let matches = Module::find(&library_suffix(&lib)).map(|m| m.count_signature(&pattern, 2)).unwrap_or(0);
        match matches {
            1 => out.signatures.push((name.clone(), lib, pattern)),
            0 => out.rejected.push((name.clone(), "the feed's pattern isn't in this game either".into())),
            _ => out.rejected.push((name.clone(), "the feed's pattern matches several places".into())),
        }
    }
    for (name, entry) in &feed {
        if let (Some(feed_value), Some(&our)) = (entry.offsets.as_ref().and_then(|o| o.linux), ours.get(name))
            && feed_value != our
        {
            out.offset_differences.push((name.clone(), our, feed_value));
        }
    }
    out.offset_differences.sort();
    Ok(out)
}

/// The CS2 build id from Steam's app manifest (`?` if unknown).
pub fn cs2_build(root: &Path) -> String {
    // root = game/csgo/addons/csrs; steamapps/ is next to game/.
    root.ancestors()
        .nth(4)
        .map(|s| s.join("steamapps/appmanifest_730.acf"))
        .and_then(|m| std::fs::read_to_string(m).ok())
        .and_then(|t| t.lines().find(|l| l.contains("\"buildid\"")).and_then(|l| l.split('"').filter(|x| !x.trim().is_empty()).nth(1)).map(str::to_string))
        .unwrap_or_else(|| "?".into())
}

#[derive(serde::Serialize, Deserialize, Default)]
struct FeedCache {
    build: String,
    source: String,
    signatures: HashMap<String, (String, String)>,
    #[serde(default)]
    offset_differences: HashMap<String, (i32, i32)>,
}

impl GameData {
    pub fn load(path: &Path) -> Result<GameData, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file: File = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(GameData {
            offsets: file.offsets.into_iter().filter_map(|(k, v)| v.linux.map(|o| (k, o))).collect(),
            signatures: file
                .signatures
                .into_iter()
                .filter_map(|(k, v)| v.pattern.linux.map(|p| (k, (v.library, p))))
                .collect(),
            ..Default::default()
        })
    }

    pub fn offset(&self, name: &str) -> Option<i32> {
        self.offsets.get(name).copied()
    }

    /// Our offsets, by name.
    pub fn offsets_map(&self) -> HashMap<String, i32> {
        self.offsets.clone()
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
        missing.into_iter().map(|n| {
            let lib = self.signatures[&n].0.clone();
            (n, lib)
        }).collect()
    }

    /// Applies fixes learned for this CS2 build at an earlier start.
    pub fn apply_cache(&mut self, path: &Path, build: &str) -> usize {
        let Some(cache) = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<FeedCache>(&t).ok()) else { return 0 };
        if cache.build != build {
            return 0;
        }
        self.offset_differences = cache.offset_differences;
        let mut n = 0;
        for (name, (lib, pattern)) in cache.signatures {
            let ok = Module::find(&library_suffix(&lib)).is_some_and(|m| m.count_signature(&pattern, 2) == 1);
            if ok {
                self.set_signature(&name, &lib, &pattern, &cache.source);
                n += 1;
            }
        }
        n
    }

    /// Takes the feed's verified fixes and remembers them for this CS2 build.
    pub fn take_feed(&mut self, result: &FeedResult, source: &str, cache: &Path, build: &str) {
        for (name, lib, pattern) in &result.signatures {
            self.set_signature(name, lib, pattern, source);
        }
        self.offset_differences = result.offset_differences.iter().map(|(n, a, b)| (n.clone(), (*a, *b))).collect();
        let file = FeedCache {
            build: build.to_string(),
            source: source.to_string(),
            signatures: self.from_feed.keys().filter_map(|n| self.signatures.get(n).map(|v| (n.clone(), v.clone()))).collect(),
            offset_differences: self.offset_differences.clone(),
        };
        if let Ok(text) = serde_json::to_string_pretty(&file) {
            let _ = std::fs::write(cache, text);
        }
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
        if r.is_none() && self.signatures.contains_key(name) {
            crate::log::warn(&format!("gamedata signature '{name}' not found (outdated gamedata?)"));
        }
        self.resolved.insert(name.to_string(), r);
        r
    }
}

pub fn library_suffix(lib: &str) -> String {
    match lib {
        "server" => "csgo/bin/linuxsteamrt64/libserver.so".into(),
        "engine" => "bin/linuxsteamrt64/libengine2.so".into(),
        other => format!("lib{other}.so"),
    }
}

/// A feed check started by `cr_gamedata update`, finished on another thread.
static PENDING: std::sync::Mutex<Option<(String, Result<FeedResult, String>)>> = std::sync::Mutex::new(None);

/// `cr_gamedata [update]`.
pub fn command(args: &[String]) -> String {
    let update = args.first().is_some_and(|a| a.eq_ignore_ascii_case("update"));
    crate::state::with_core(|c| {
        if !update {
            return c.gamedata.describe();
        }
        let url = if c.config.gamedata_feed.is_empty() { DEFAULT_FEED.to_string() } else { c.config.gamedata_feed.clone() };
        let missing = c.gamedata.missing();
        let offsets = c.gamedata.offsets_map();
        let u = url.clone();
        std::thread::spawn(move || {
            let result = fetch_feed(&u, &missing, &offsets);
            *PENDING.lock().unwrap_or_else(|p| p.into_inner()) = Some((u, result));
        });
        format!("[csrs] checking {url} in the background; see cr_gamedata in a few seconds")
    })
    .unwrap_or_default()
}

/// Every second on the game thread: applies a finished `cr_gamedata update`.
pub fn poll() {
    let Some((url, result)) = PENDING.lock().unwrap_or_else(|p| p.into_inner()).take() else { return };
    crate::state::with_core(|c| match result {
        Ok(r) => {
            for (n, why) in &r.rejected {
                crate::log::warn(&format!("gamedata: {n} not fixed: {why}"));
            }
            let fixed = r.signatures.len();
            c.gamedata.feed_status = format!("{fixed} fixed, {} not, {} offset difference(s) (cr_gamedata update)", r.rejected.len(), r.offset_differences.len());
            let cache = c.paths.root.join("gamedata").join("gamedata.feed.json");
            let build = cs2_build(&c.paths.root);
            c.gamedata.take_feed(&r, &url, &cache, &build);
            crate::log::info(&format!(
                "gamedata: {}; {}",
                c.gamedata.feed_status,
                if fixed > 0 { "restart the server so every feature uses them" } else { "nothing to change" }
            ));
        }
        Err(e) => {
            c.gamedata.feed_status = format!("couldn't be read: {e}");
            crate::log::warn(&format!("gamedata: the feed couldn't be read: {e}"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_feed_format() {
        let text = r#"{"UTIL_Remove": {"signatures": {"library": "server", "windows": "48 85", "linux": "48 89 FE"}},
                       "GameEntitySystem": {"offsets": {"windows": 88, "linux": 80}}}"#;
        let feed: HashMap<String, FeedEntry> = serde_json::from_str(text).unwrap();
        assert_eq!(feed["UTIL_Remove"].signatures.as_ref().unwrap().pattern.linux.as_deref(), Some("48 89 FE"));
        assert_eq!(feed["GameEntitySystem"].offsets.as_ref().unwrap().linux, Some(80));
    }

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
}
