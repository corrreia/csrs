//! The running session (host memory: survives hot reloads) and the map's spawns.

use csrs::bombmode::Lineup;
use csrs::mapfile::{Loaded, MapData};
use csrs::prelude::*;
use csrs::spawns::{Markers, SpawnFile};
use csrs::weapons::alloc::RoundType;

const K_SESSION: &str = "session";
/// The spawn editor's beams (kv), while the editor is on.
pub const MARKERS: Markers = Markers::new("markers");
/// The map's spawns: the admins' `data/spawns/<map>.toml` over the one shipped
/// in `<plugin>/spawns/<map>.toml`, cached in kv.
pub const SPAWNS: MapData = MapData::new("spawns", "spawns").note(
    "The plugin ships spawns for this map (from B3none/cs2-retakes, see its spawns/SOURCES.md); this file replaces them.\nDelete it (or !retakeresetspawns) to use the bundled ones again.",
);
/// Tag of T spawns where the bomb is planted.
pub const PLANTER: &str = "planter";
/// The two bomb sites.
pub const SITES: [&str; 2] = ["A", "B"];
/// Namespace of players' weapon choices (`weapons::Prefs`): none, so the
/// store key stays `prefs.<steamid>`.
pub const PREFS: &str = "";

/// A retakes session (the mode's on flag is `csrs::modes::is_on`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Rounds set up on this map (round types count from here).
    pub rounds: u32,
    /// Who plays and how the teams rotate.
    #[serde(flatten)]
    pub lineup: Lineup,
    /// The site of the current round.
    pub site: Option<String>,
    pub round_type: Option<RoundType>,
    /// An admin forced this site ("A" / "B") for the next rounds.
    pub forced_site: Option<String>,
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
}

pub fn load(ctx: &Ctx) -> Session {
    ctx.kv().get(K_SESSION).unwrap_or_default()
}

pub fn save(ctx: &Ctx, s: &Session) {
    if let Err(e) = ctx.kv().set(K_SESSION, s) {
        error!("could not save the session: {e:?}");
    }
}

pub fn active(ctx: &Ctx) -> bool {
    csrs::modes::is_on(ctx)
}

/// This map's spawns, as last read (cached in kv; read again when a file changes).
pub fn spawns(ctx: &Ctx) -> Loaded<SpawnFile> {
    SPAWNS.get(ctx)
}

pub fn spawn_set(ctx: &Ctx) -> SpawnFile {
    spawns(ctx).data
}

/// Writes this map's spawns to the data folder (also an empty set: a map
/// whose bundled spawns were all deleted stays without spawns).
pub fn save_spawns(ctx: &Ctx, set: &SpawnFile) -> std::result::Result<(), String> {
    let header = format!(
        "Retake spawns for {}, made with !retakeaddspawn (csrs retakes plugin).\nteam: t / ct; group: the bomb site (A / B); tags: \"planter\" = the bomb is planted here.",
        ctx.map_name()
    );
    SPAWNS.save(ctx, set, &header)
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

/// "A" / "B" from what people type ("a", "b", "siteb"...).
pub fn parse_site(raw: &str) -> Option<String> {
    let s = raw.trim().to_ascii_uppercase();
    let s = s.trim_start_matches("SITE").trim();
    SITES.iter().find(|x| **x == s).map(|x| x.to_string())
}
