//! The running session (host memory: survives hot reloads), the spawn cache
//! and message helpers.

use csrs::prelude::*;
use csrs::spawns::{self, Markers, SpawnFile};
use csrs::teams::{Roster, Side, Streak, stable_key};
use csrs::weapons::alloc::RoundType;

use crate::stats::Board;

const K_SESSION: &str = "session";
const K_SPAWNS: &str = "spawns";
/// The spawn editor's beams (kv), while the editor is on.
pub const MARKERS: Markers = Markers::new("markers");
/// Spawn files live in `data/spawns/<map>.toml` (the admins'), and the ones
/// shipped with the plugin in `<plugin>/spawns/<map>.toml`.
pub const SPAWN_FOLDER: &str = "spawns";
/// Tag of T spawns where the bomb is planted.
pub const PLANTER: &str = "planter";
/// The two bomb sites.
pub const SITES: [&str; 2] = ["A", "B"];
/// Namespace of players' weapon choices (`weapons::Prefs`): none, so the
/// store key stays `prefs.<steamid>`.
pub const PREFS: &str = "";

/// A retakes session.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub active: bool,
    /// Rounds set up on this map (round types count from here).
    pub rounds: u32,
    /// Wins in a row (the T streak scrambles the teams).
    pub streak: Streak,
    /// Last round's winner (decides the rotation at the next round).
    pub last_winner: Option<Side>,
    /// The site of the current round.
    pub site: Option<String>,
    pub round_type: Option<RoundType>,
    /// An admin forced this site ("A" / "B") for the next rounds.
    pub forced_site: Option<String>,
    /// An admin asked for a scramble at the next round.
    pub scramble_next: bool,
    /// Who plays (T and CT), who waits and who chose to watch.
    pub roster: Roster<u64>,
    /// The planter of the current round.
    pub planter: Option<u64>,
    /// Bumped at every round start: timers of an old round do nothing.
    pub round_id: u64,
    /// Players were placed and equipped this round.
    pub set_up: bool,
    /// The bomb was planted this round.
    pub planted: bool,
    /// The round has both teams (setup ran with enough players).
    pub live: bool,
    pub stats: Board,
}

pub fn load(ctx: &Ctx) -> Session {
    ctx.kv().get(K_SESSION).unwrap_or_default()
}

pub fn save(ctx: &Ctx, s: &Session) {
    if let Err(e) = ctx.kv().set(K_SESSION, s) {
        error!("retakes: could not save the session: {e:?}");
    }
}

pub fn active(ctx: &Ctx) -> bool {
    load(ctx).active
}

/// The connected player with this id ([`stable_key`]).
pub fn player(ctx: &Ctx, id: u64) -> Option<Player> {
    ctx.players().find(|p| stable_key(*p) == id)
}

// ---------------------------------------------------------------------------
// Spawns (cached per map so rounds and menus never read the disk)
// ---------------------------------------------------------------------------

/// Where this map's spawns come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Source {
    /// Neither the data folder nor the plugin has a file for this map.
    #[default]
    None,
    /// The plugin's own file (`<plugin>/spawns/<map>.toml`), shipped with it.
    Bundled,
    /// The data folder's file (`data/spawns/<map>.toml`): made or changed on
    /// this server. It wins over the bundled one, even when it is empty.
    Edited,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Cached {
    map: String,
    set: SpawnFile,
    /// The file couldn't be read: shown to admins.
    error: Option<String>,
    source: Source,
    /// The plugin ships spawns for this map (`!retakeresetspawns` can go back to them).
    has_bundled: bool,
    /// The files it was read from, as they were then: a change on disk (a
    /// hand edit, bundled files added by an update) is read again.
    stamp: Stamp,
}

/// Modified time (ns) and size of a file, None if it isn't there.
fn file_stamp(path: &std::path::Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
    Some((modified, m.len()))
}

/// What the data folder's and the bundled file of a map look like on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    data: Option<(u64, u64)>,
    bundled: Option<(u64, u64)>,
}

/// The current [`Stamp`] of `map`'s spawn files (two stats, no reads).
pub fn stamp(ctx: &Ctx, map: &str) -> Stamp {
    let name = spawns::file_name(SPAWN_FOLDER, map);
    Stamp { data: ctx.files().path(&name).ok().and_then(|p| file_stamp(&p)), bundled: file_stamp(&ctx.plugin_dir().join(&name)) }
}

/// This map's spawns (read from disk once per map).
pub fn spawn_set(ctx: &Ctx) -> SpawnFile {
    cached(ctx).set
}

/// The error from reading this map's spawn file, if any.
pub fn spawn_error(ctx: &Ctx) -> Option<String> {
    cached(ctx).error
}

/// Where this map's spawns come from, and whether the plugin ships some for it.
pub fn spawn_source(ctx: &Ctx) -> (Source, bool) {
    let c = cached(ctx);
    (c.source, c.has_bundled)
}

/// The spawns shipped in `plugin_dir` for `map` (`spawns/<map>.toml`), None
/// if there are none.
pub fn bundled_in(plugin_dir: &std::path::Path, map: &str) -> std::result::Result<Option<SpawnFile>, String> {
    let name = spawns::file_name(SPAWN_FOLDER, map);
    match std::fs::read_to_string(plugin_dir.join(&name)) {
        Ok(text) => {
            let mut set = SpawnFile::parse(&text).map_err(|e| format!("{name} (bundled): {e}"))?;
            set.map = map.to_string();
            Ok(Some(set))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{name} (bundled): {e}")),
    }
}

/// The spawns the plugin ships for `map`.
pub fn bundled(ctx: &Ctx, map: &str) -> std::result::Result<Option<SpawnFile>, String> {
    bundled_in(&ctx.plugin_dir(), map)
}

/// Whether the data folder has a file for `map` (an admin's, even an empty one).
pub fn edited(ctx: &Ctx, map: &str) -> bool {
    ctx.files().exists(&spawns::file_name(SPAWN_FOLDER, map))
}

fn cached(ctx: &Ctx) -> Cached {
    let map = ctx.map_name();
    // The cache lives in kv (it survives hot reloads): only while the files
    // are the ones it was read from.
    let stamp = stamp(ctx, &map);
    if let Some(c) = ctx.kv().get::<Cached>(K_SPAWNS).filter(|c| c.map == map && c.stamp == stamp) {
        return c;
    }
    // The admins' file first; the bundled one only when there is none.
    let bundled = bundled(ctx, &map);
    let has_bundled = matches!(bundled, Ok(Some(_)));
    let read = if edited(ctx, &map) { spawns::load(&ctx.files(), SPAWN_FOLDER, &map).map(|set| (set, Source::Edited)) } else { bundled.map(|b| b.map_or_else(|| (SpawnFile::new(&map), Source::None), |set| (set, Source::Bundled))) };
    let c = match read {
        Ok((set, source)) => Cached { map, set, error: None, source, has_bundled, stamp },
        Err(e) => {
            warn!("retakes: {e}");
            Cached { set: SpawnFile::new(&map), map, error: Some(e), source: Source::None, has_bundled, stamp }
        }
    };
    let _ = ctx.kv().set(K_SPAWNS, &c);
    c
}

/// Writes this map's spawns to the data folder (also an empty set: a map
/// whose bundled spawns were all deleted stays without spawns) and updates
/// the cache.
pub fn save_spawns(ctx: &Ctx, set: &SpawnFile) -> std::result::Result<(), String> {
    let map = ctx.map_name();
    let has_bundled = cached(ctx).has_bundled;
    let mut header = format!("Retake spawns for {map}, made with !retakeaddspawn (csrs retakes plugin).\nteam: t / ct; group: the bomb site (A / B); tags: \"planter\" = the bomb is planted here.");
    if has_bundled {
        header.push_str("\nThe plugin ships spawns for this map (from B3none/cs2-retakes, see its spawns/SOURCES.md); this file replaces them.\nDelete it (or !retakeresetspawns) to use the bundled ones again.");
    }
    spawns::save(&ctx.files(), SPAWN_FOLDER, &map, set, &header)?;
    let stamp = stamp(ctx, &map);
    let _ = ctx.kv().set(K_SPAWNS, &Cached { map, set: set.clone(), error: None, source: Source::Edited, has_bundled, stamp });
    Ok(())
}

/// Goes back to the bundled spawns of this map: deletes the data folder's
/// file and returns the bundled set. None (and nothing deleted) if the
/// plugin ships no spawns for this map: that would delete them all.
pub fn reset_spawns(ctx: &Ctx) -> std::result::Result<Option<SpawnFile>, String> {
    let map = ctx.map_name();
    let Some(set) = bundled(ctx, &map)? else { return Ok(None) };
    spawns::delete(&ctx.files(), SPAWN_FOLDER, &map)?;
    forget_spawns(ctx);
    Ok(Some(set))
}

/// Forgets the cache (a new map, or the file was edited by hand).
pub fn forget_spawns(ctx: &Ctx) {
    ctx.kv().remove(K_SPAWNS);
}

/// Sites that can be played: at least one planter spawn and one CT spawn.
pub fn playable_sites(set: &SpawnFile) -> Vec<String> {
    SITES
        .iter()
        .filter(|site| set.of(site, Some(Team::Terrorist)).iter().any(|s| s.has_tag(PLANTER)) && !set.of(site, Some(Team::CounterTerrorist)).is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// The spawn editor is on. Not `MARKERS.is_shown`: an editor turned on for
/// a map without spawns has no markers yet but must show the first one added.
pub fn editor_on(ctx: &Ctx) -> bool {
    ctx.kv().get::<Vec<u32>>(MARKERS.key).is_some()
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// Text in the language of whoever runs the current action.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Chat to every human in their language.
pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    announce_except(ctx, None, key, args);
}

/// Like [`announce`], but not to `except` (who gets the action's result instead).
pub fn announce_except(ctx: &Ctx, except: Option<Player>, key: &str, args: &[(&str, &str)]) {
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != except) {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// Chat to one player in their language.
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// "A" / "B" from what people type ("a", "b", "siteb"...).
pub fn parse_site(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_uppercase();
    let s = s.trim_start_matches("SITE").trim();
    SITES.iter().find(|x| **x == s).map(|x| x.to_string())
}

/// The plugin's key (its folder name), as other plugins and `csrs::modes` know it.
pub fn plugin_key(ctx: &Ctx) -> String {
    ctx.plugin_dir().file_name().and_then(|n| n.to_str()).map(str::to_string).filter(|n| !n.is_empty()).unwrap_or_else(|| "retakes".into())
}
