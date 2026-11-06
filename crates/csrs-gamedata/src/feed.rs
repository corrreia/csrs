//! CounterStrikeSharp's published gamedata (`https://gamedata.cssharp.dev/latest.json`,
//! [roflmuffin/CS2-Gamedata](https://github.com/roflmuffin/CS2-Gamedata), MIT,
//! checked against every CS2 build by their CI). Same names and format as
//! ours, one entry per name:
//! `{ "Name": { "signatures": { "library": "server", "linux": "..." } }, "Other": { "offsets": { "linux": 80 } } }`.
//! Fetching it needs the `feed` feature.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use crate::{PlatformValue, Signature, SignatureEntry};

#[derive(Deserialize, Default)]
struct FeedEntry {
    #[serde(default)]
    signatures: Option<SignatureEntry>,
    #[serde(default)]
    offsets: Option<PlatformValue<i32>>,
}

/// A parsed feed.
#[derive(Default)]
pub struct Feed {
    entries: HashMap<String, FeedEntry>,
}

impl Feed {
    pub fn parse(text: &str) -> Result<Feed, String> {
        let entries = serde_json::from_str(text).map_err(|e| format!("not gamedata: {e}"))?;
        Ok(Feed { entries })
    }

    /// The feed's Linux signature for `name`. An entry without a library keeps
    /// `default_library` (the library of our own entry of that name).
    pub fn signature(&self, name: &str, default_library: &str) -> Result<Signature, &'static str> {
        let sig = self.entries.get(name).and_then(|e| e.signatures.as_ref()).ok_or("not in the feed")?;
        let pattern = sig.pattern.linux.clone().ok_or("no Linux pattern in the feed")?;
        let library = sig.library.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| default_library.to_string());
        Ok(Signature { library, pattern })
    }

    pub fn offset(&self, name: &str) -> Option<i32> {
        self.entries.get(name).and_then(|e| e.offsets.as_ref()).and_then(|o| o.linux)
    }

    /// Offsets where the feed has another value than ours: (name, ours, the feed's), sorted.
    pub fn offset_differences(&self, ours: &BTreeMap<String, i32>) -> Vec<(String, i32, i32)> {
        let mut out: Vec<(String, i32, i32)> = ours.iter().filter_map(|(n, &o)| self.offset(n).filter(|&f| f != o).map(|f| (n.clone(), o, f))).collect();
        out.sort();
        out
    }
}

/// Downloads the feed (10 s timeout).
#[cfg(feature = "feed")]
pub fn fetch(url: &str) -> Result<Feed, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(10))).build().into();
    let body = agent.get(url).call().map_err(|e| e.to_string())?.body_mut().read_to_string().map_err(|e| e.to_string())?;
    Feed::parse(&body)
}

#[cfg(not(feature = "feed"))]
pub fn fetch(_url: &str) -> Result<Feed, String> {
    Err("built without the `feed` feature".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_feed_format() {
        let feed = Feed::parse(
            r#"{"UTIL_Remove": {"signatures": {"library": "server", "windows": "48 85", "linux": "48 89 FE"}},
                "WinOnly": {"signatures": {"windows": "48"}},
                "GameEntitySystem": {"offsets": {"windows": 88, "linux": 80}}}"#,
        )
        .unwrap();
        assert_eq!(feed.signature("UTIL_Remove", "server").unwrap().pattern, "48 89 FE");
        let engine = Feed::parse(r#"{"Engine": {"signatures": {"linux": "55"}}}"#).unwrap();
        assert_eq!(engine.signature("Engine", "engine2").unwrap().library, "engine2", "no library in the feed: ours");
        assert_eq!(feed.signature("WinOnly", "server"), Err("no Linux pattern in the feed"));
        assert_eq!(feed.signature("Nope", "server"), Err("not in the feed"));
        assert_eq!(feed.offset("GameEntitySystem"), Some(80));
        let ours = BTreeMap::from([("GameEntitySystem".to_string(), 88), ("Other".to_string(), 1)]);
        assert_eq!(feed.offset_differences(&ours), vec![("GameEntitySystem".to_string(), 88, 80)]);
        assert!(Feed::parse("[]").is_err());
    }
}
