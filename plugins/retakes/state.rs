//! The running session (host memory: survives hot reloads), the spawn cache,
//! players' preferences (persistent store) and message helpers.

use csrs::prelude::*;

use crate::shared::loadout::{Prefs, RoundType};
use crate::shared::spawns::{self, SpawnSet};
use crate::shared::stats::Board;
use crate::shared::teams::{Queue, Side};

const K_SESSION: &str = "session";
const K_SPAWNS: &str = "spawns";
const K_MARKERS: &str = "markers";
/// Spawn files live in `data/spawns/<map>.toml`.
pub const SPAWN_FOLDER: &str = "spawns";
/// Tag of T spawns where the bomb is planted.
pub const PLANTER: &str = "planter";
/// The two bomb sites.
pub const SITES: [&str; 2] = ["A", "B"];

/// A retakes session.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub active: bool,
    /// Rounds set up on this map (round types count from here).
    pub rounds: u32,
    /// Ts' wins in a row.
    pub t_streak: u32,
    /// Last round's winner (decides the rotation at the next round).
    pub last_winner: Option<Side>,
    /// The site of the current round.
    pub site: Option<String>,
    pub round_type: Option<RoundType>,
    /// An admin forced this site ("A" / "B") for the next rounds.
    pub forced_site: Option<String>,
    /// An admin asked for a scramble at the next round.
    pub scramble_next: bool,
    /// Who plays (T and CT), in the order they joined.
    pub playing: Vec<u64>,
    pub queue: Queue,
    /// Players who chose to watch (not queued automatically).
    pub sitting_out: Vec<u64>,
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

/// Stable id of a player: SteamID64, or a per-slot key without one (bots, LAN).
pub fn key(p: Player) -> u64 {
    match p.steamid() {
        0 => u64::MAX - p.slot as u64,
        s => s,
    }
}

/// The connected player with this id.
pub fn player(ctx: &Ctx, id: u64) -> Option<Player> {
    ctx.players().find(|p| key(*p) == id)
}

pub fn side(p: Player) -> Option<Side> {
    Side::from_team_num(p.team() as u8)
}

// ---------------------------------------------------------------------------
// Spawns (cached per map so rounds and menus never read the disk)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Cached {
    map: String,
    set: SpawnSet,
    /// The file couldn't be read: shown to admins.
    error: Option<String>,
}

/// This map's spawns (read from disk once per map).
pub fn spawn_set(ctx: &Ctx) -> SpawnSet {
    cached(ctx).set
}

/// The error from reading this map's spawn file, if any.
pub fn spawn_error(ctx: &Ctx) -> Option<String> {
    cached(ctx).error
}

fn cached(ctx: &Ctx) -> Cached {
    let map = ctx.map_name();
    if let Some(c) = ctx.kv().get::<Cached>(K_SPAWNS).filter(|c| c.map == map) {
        return c;
    }
    let c = match spawns::load(ctx, SPAWN_FOLDER, &map) {
        Ok(set) => Cached { map, set, error: None },
        Err(e) => {
            warn!("retakes: {e}");
            Cached { map, set: SpawnSet::default(), error: Some(e) }
        }
    };
    let _ = ctx.kv().set(K_SPAWNS, &c);
    c
}

/// Writes this map's spawns and updates the cache.
pub fn save_spawns(ctx: &Ctx, set: &SpawnSet) -> std::result::Result<(), String> {
    let map = ctx.map_name();
    let header = format!("Retake spawns for {map}, made with !retakeaddspawn (csrs retakes plugin).\nteam: t / ct; group: the bomb site (A / B); tags: \"planter\" = the bomb is planted here.");
    spawns::save(ctx, SPAWN_FOLDER, &map, set, &header)?;
    let _ = ctx.kv().set(K_SPAWNS, &Cached { map, set: set.clone(), error: None });
    Ok(())
}

/// Forgets the cache (a new map, or the file was edited by hand).
pub fn forget_spawns(ctx: &Ctx) {
    ctx.kv().remove(K_SPAWNS);
}

/// Sites that can be played: at least one planter spawn and one CT spawn.
pub fn playable_sites(set: &SpawnSet) -> Vec<String> {
    SITES
        .iter()
        .filter(|site| set.of(site, "t").iter().any(|s| s.has_tag(PLANTER)) && !set.of(site, "ct").is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// Spawn editor beams (handles), while the editor is on.
pub fn markers(ctx: &Ctx) -> Option<Vec<u32>> {
    ctx.kv().get(K_MARKERS)
}

pub fn set_markers(ctx: &Ctx, handles: Option<Vec<u32>>) {
    match handles {
        Some(h) => {
            let _ = ctx.kv().set(K_MARKERS, &h);
        }
        None => {
            ctx.kv().remove(K_MARKERS);
        }
    }
}

// ---------------------------------------------------------------------------
// Preferences (persistent, per SteamID)
// ---------------------------------------------------------------------------

fn prefs_key(id: u64) -> String {
    format!("prefs.{id}")
}

pub fn prefs(ctx: &Ctx, id: u64) -> Prefs {
    ctx.store().get(&prefs_key(id)).unwrap_or_default()
}

pub fn set_prefs(ctx: &Ctx, id: u64, p: &Prefs) {
    if let Err(e) = ctx.store().set(&prefs_key(id), p) {
        error!("retakes: could not save preferences: {e:?}");
    }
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
