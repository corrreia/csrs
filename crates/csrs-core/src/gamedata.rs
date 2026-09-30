//! Gamedata: vtable offsets and function signatures that change with CS2 updates.
//! Stored in `addons/csrs/gamedata/gamedata.json`:
//! `{ "offsets": { "Name": { "linux": 1, "windows": 2 } },
//!    "signatures": { "Name": { "library": "server", "linux": "55 48 ..." } } }`
//! A missing entry disables the feature that needs it; it never aborts the load.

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

#[derive(Default)]
pub struct GameData {
    offsets: HashMap<String, i32>,
    signatures: HashMap<String, (String, String)>,
    resolved: HashMap<String, Option<usize>>,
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
            resolved: HashMap::new(),
        })
    }

    pub fn offset(&self, name: &str) -> Option<i32> {
        self.offsets.get(name).copied()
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
