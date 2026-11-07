//! csrs gamedata: vtable offsets and function signatures that change with CS2
//! updates, and the tools to check them.
//!
//! - [`GamedataFile`]: the format of `gamedata/gamedata.json` (the core's) and
//!   `plugins/<name>/gamedata.json` (a plugin's own):
//!   `{ "feeds": ["https://..."],
//!      "offsets": { "Name": { "linux": 1, "windows": 2 } },
//!      "signatures": { "Name": { "library": "server", "linux": "55 48 ..." } } }`
//!   (`feeds`, optional: where upstream publishes fixes for this file, in the
//!   feed format; tried before `[gamedata] feed`)
//! - [`Pattern`]: IDA-style patterns, used for the core's in-memory scan and
//!   for the on-disk checks, so both agree on what "matches exactly once" means.
//! - [`check`]: every signature against the game's binaries on disk, without
//!   running the game (each must match exactly once in its library's code).
//! - [`prepare`]: what the supervisor runs before launching the game: the check,
//!   plus same-named fixes from the file's own feeds and CounterStrikeSharp's
//!   published gamedata ([`feed`]) where ours no longer match, written to
//!   `gamedata.prepared.json` for the core (and through it the plugins) to use.

pub mod check;
pub mod elf;
pub mod feed;
pub mod pattern;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub use check::{Entry, FileResult, Prepared, PreparedFile, PreparedGamedata, PreparedSignature, Report, Source, Status, check, prepare};
pub use elf::Library;
pub use pattern::{Pattern, find_bytes};

/// CounterStrikeSharp's published, CI-checked gamedata.
pub const DEFAULT_FEED: &str = "https://gamedata.cssharp.dev/latest.json";

/// File name of what [`prepare`] writes (in the data root's `cache/`).
pub const PREPARED_FILE: &str = "gamedata.prepared.json";

/// The label of the core's own gamedata file in a [`PreparedFile`]; a
/// plugin's file has the plugin's folder name.
pub const CORE_LABEL: &str = "core";

/// A signature: the library it lives in and its Linux pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub library: String,
    pub pattern: String,
}

/// One gamedata file (Linux values only; Windows ones are ignored).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamedataFile {
    /// Where upstream publishes fixes for this file (feed format), tried first.
    pub feeds: Vec<String>,
    pub offsets: BTreeMap<String, i32>,
    pub signatures: BTreeMap<String, Signature>,
}

/// `{ "linux": ..., "windows": ... }`; only the Linux value is read.
#[derive(Deserialize, Default)]
pub(crate) struct PlatformValue<T> {
    pub linux: Option<T>,
}

/// A signature entry; `library` may be left out (in our files it then means `server`).
#[derive(Deserialize)]
pub(crate) struct SignatureEntry {
    #[serde(default)]
    pub library: Option<String>,
    #[serde(flatten)]
    pub pattern: PlatformValue<String>,
}

/// The library of a signature entry of our own files that names none.
const DEFAULT_LIBRARY: &str = "server";

/// An offset: `{ "linux": 1, "windows": 2 }`, or a plain number (plugins' files).
#[derive(Deserialize)]
#[serde(untagged)]
enum RawOffset {
    Plain(i32),
    Platform(PlatformValue<i32>),
}

/// A signature entry; anything else under "signatures" is ignored.
#[derive(Deserialize)]
#[serde(untagged)]
enum RawSignature {
    Entry(SignatureEntry),
    Other(#[allow(dead_code)] serde_json::Value),
}

#[derive(Deserialize, Default)]
struct RawFile {
    #[serde(default)]
    feeds: Vec<String>,
    #[serde(default)]
    offsets: BTreeMap<String, RawOffset>,
    #[serde(default)]
    signatures: BTreeMap<String, RawSignature>,
}

impl GamedataFile {
    pub fn parse(text: &str) -> Result<GamedataFile, String> {
        let raw: RawFile = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Ok(GamedataFile {
            feeds: raw.feeds,
            offsets: raw
                .offsets
                .into_iter()
                .filter_map(|(k, v)| match v {
                    RawOffset::Plain(o) => Some((k, o)),
                    RawOffset::Platform(p) => p.linux.map(|o| (k, o)),
                })
                .collect(),
            signatures: raw
                .signatures
                .into_iter()
                .filter_map(|(k, v)| match v {
                    RawSignature::Entry(e) => e.pattern.linux.map(|pattern| (k, Signature { library: e.library.unwrap_or_else(|| DEFAULT_LIBRARY.into()), pattern })),
                    RawSignature::Other(_) => None,
                })
                .collect(),
        })
    }

    pub fn load(path: &Path) -> Result<GamedataFile, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The libraries whose place under the game folder is known: (name, path).
const LIBRARIES: &[(&str, &str)] = &[("server", "csgo/bin/linuxsteamrt64/libserver.so"), ("engine", "bin/linuxsteamrt64/libengine2.so")];

fn known_library(lib: &str) -> Option<&'static str> {
    LIBRARIES.iter().find(|(name, _)| *name == lib).map(|(_, path)| *path)
}

/// How the path of a loaded library ends (to find it among the process's modules).
pub fn library_suffix(lib: &str) -> String {
    known_library(lib).map_or_else(|| format!("lib{lib}.so"), str::to_string)
}

/// Where a library lives under the game folder (the one holding `bin/` and `csgo/`).
pub fn library_file(game: &Path, lib: &str) -> Option<PathBuf> {
    let candidates: Vec<String> = match known_library(lib) {
        Some(path) => vec![path.into()],
        None => vec![format!("bin/linuxsteamrt64/lib{lib}.so"), format!("csgo/bin/linuxsteamrt64/lib{lib}.so")],
    };
    candidates.into_iter().map(|rel| game.join(rel)).find(|p| p.is_file())
}

/// CS2's Steam app id.
pub const CS2_APP: u32 = 730;

/// CS2's version in a game folder (the one holding `bin/` and `csgo/`):
/// `PatchVersion` in `csgo/steam.inf`, what Steam's UpToDateCheck takes.
pub fn patch_version(game: &Path) -> Option<String> {
    let text = std::fs::read_to_string(game.join("csgo/steam.inf")).ok()?;
    text.lines().find_map(|l| l.trim().strip_prefix("PatchVersion=")).map(|v| v.trim().to_string())
}

/// SteamCMD's build id of app `app` installed with a game folder
/// (`steamapps/appmanifest_<app>.acf`, inside it or next to it).
pub fn steam_build(game: &Path, app: u32) -> Option<String> {
    let manifest = [game.join("steamapps"), game.parent().map(|p| p.join("steamapps")).unwrap_or_default()]
        .into_iter()
        .map(|d| d.join(format!("appmanifest_{app}.acf")))
        .find_map(|m| std::fs::read_to_string(m).ok())?;
    manifest.lines().find_map(|l| l.trim().strip_prefix("\"buildid\"")).map(|v| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
}

/// The CS2 build gamedata fixes are prepared for (the supervisor) and looked
/// up by (the core): [`steam_build`] of [`CS2_APP`] (the core doesn't know
/// `[steamcmd] app`), else `patch <version>`, else `?`.
pub fn build_id(game: &Path) -> String {
    steam_build(game, CS2_APP).or_else(|| patch_version(game).map(|v| format!("patch {v}"))).unwrap_or_else(|| "?".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_format() {
        let f = GamedataFile::parse(
            r#"{"_comment": "x", "feeds": ["https://a/b.json"], "offsets": {"A": {"linux": 7, "windows": 8}, "W": {"windows": 1}, "P": 29},
                "signatures": {"S": {"library": "engine2", "linux": "55 48"}, "D": {"linux": "90"}, "Win": {"windows": "90"}}}"#,
        )
        .unwrap();
        assert_eq!(f.feeds, ["https://a/b.json"]);
        assert_eq!(f.offsets.get("A"), Some(&7));
        assert!(!f.offsets.contains_key("W"));
        assert_eq!(f.offsets.get("P"), Some(&29), "plain numbers (plugins' files)");
        assert_eq!(f.signatures["S"], Signature { library: "engine2".into(), pattern: "55 48".into() });
        assert_eq!(f.signatures["D"].library, "server");
        assert!(!f.signatures.contains_key("Win"));
        assert_eq!(GamedataFile::parse("{}").unwrap(), GamedataFile::default());
    }

    #[test]
    fn build_ids() {
        let root = std::env::temp_dir().join(format!("csrs-gd-build-{}", std::process::id()));
        let game = root.join("serverfiles/game");
        std::fs::create_dir_all(game.join("csgo")).unwrap();
        assert_eq!(build_id(&game), "?");
        std::fs::write(game.join("csgo/steam.inf"), "ClientVersion=1\nPatchVersion=1.41.8.8\n").unwrap();
        assert_eq!(build_id(&game), "patch 1.41.8.8");
        assert_eq!(patch_version(&game).as_deref(), Some("1.41.8.8"));
        std::fs::create_dir_all(root.join("serverfiles/steamapps")).unwrap();
        std::fs::write(root.join("serverfiles/steamapps/appmanifest_730.acf"), "\"AppState\"\n{\n\t\"buildid\"\t\t\"25640462\"\n}\n").unwrap();
        assert_eq!(build_id(&game), "25640462");
        assert_eq!(steam_build(&game, CS2_APP).as_deref(), Some("25640462"), "the supervisor's status reads the same file");
        assert_eq!(steam_build(&game, 740), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
