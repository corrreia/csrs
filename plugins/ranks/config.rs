//! Settings (`config.toml`), and a copy of them for the hot paths (`player_death` fires a lot: no file checks
//! there). The copy is refreshed on load and on every settings change.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use csrs::prelude::*;
use csrs::ui::Image;

/// One rank: from `points` up to the next rank's points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankDef {
    /// Short id: names the translation `rank_<id>` and the events extensions get.
    pub id: String,
    /// Points needed for this rank.
    pub points: i64,
    /// Shown name ("" = the `rank_<id>` translation, or the id).
    #[serde(default)]
    pub name: String,
    /// Scoreboard clan tag for this rank ("" = no tag).
    #[serde(default)]
    pub tag: String,
    /// Chat colour tag the rank's name is shown in (`{gold}`, `{lime}`...; "" = none).
    #[serde(default)]
    pub color: String,
    /// Its picture in windows: "" = the game's own emblem for the ranks csrs
    /// comes with; else a picture name (`r-1` .. `r-18`, `i-trophy`, `c-<your own>`).
    #[serde(default)]
    pub image: String,
}

impl RankDef {
    fn new(id: &str, points: i64, tag: &str, color: &str) -> RankDef {
        RankDef { id: id.into(), points, name: String::new(), tag: tag.into(), color: color.into(), image: String::new() }
    }
}

/// The ranks csrs comes with (`rank_set`).
pub const BARCELOS: &str = "barcelos";
pub const CS2: &str = "cs2";

/// From egg to the painted rooster, with csrs's own pictures.
pub fn barcelos_ranks() -> Vec<RankDef> {
    [
        ("ovo", 0, "[OVO]", "{white}"),
        ("pinto", 1050, "[PINTO]", "{yellow}"),
        ("frango", 1150, "[FRANGO]", "{silver}"),
        ("galinha", 1300, "[GALINHA]", "{olive}"),
        ("capoeira", 1500, "[GALO C]", "{lime}"),
        ("madrugador", 1800, "[GALO M]", "{blue}"),
        ("briga", 2200, "[GALO BR]", "{lightred}"),
        ("barcelos", 2800, "[GALO B]", "{gold}"),
    ]
    .map(|(id, points, tag, color)| RankDef { image: Image::custom(&format!("galo_{id}")), ..RankDef::new(id, points, tag, color) })
    .into()
}

/// The game's competitive ranks, Silver I to The Global Elite, with its emblems.
pub fn cs2_ranks() -> Vec<RankDef> {
    vec![
        RankDef::new("s1", 0, "[S1]", "{grey}"),
        RankDef::new("s2", 1050, "[S2]", "{grey}"),
        RankDef::new("s3", 1100, "[S3]", "{grey}"),
        RankDef::new("s4", 1150, "[S4]", "{grey}"),
        RankDef::new("se", 1200, "[SE]", "{silver}"),
        RankDef::new("sem", 1300, "[SEM]", "{silver}"),
        RankDef::new("gn1", 1400, "[GN1]", "{gold}"),
        RankDef::new("gn2", 1500, "[GN2]", "{gold}"),
        RankDef::new("gn3", 1600, "[GN3]", "{gold}"),
        RankDef::new("gnm", 1700, "[GNM]", "{gold}"),
        RankDef::new("mg1", 1850, "[MG1]", "{blue}"),
        RankDef::new("mg2", 2000, "[MG2]", "{blue}"),
        RankDef::new("mge", 2150, "[MGE]", "{darkblue}"),
        RankDef::new("dmg", 2300, "[DMG]", "{darkblue}"),
        RankDef::new("le", 2500, "[LE]", "{magenta}"),
        RankDef::new("lem", 2700, "[LEM]", "{magenta}"),
        RankDef::new("smfc", 2900, "[SMFC]", "{lightred}"),
        RankDef::new("ge", 3200, "[GE]", "{red}"),
    ]
}

/// Player stats and ranks: points for kills, objectives and round wins (or an
/// ELO rating), rank names from point thresholds, !rank, !top and !stats.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Count stats at all (off: nothing is counted, the commands still work).
    pub enabled: bool,
    /// How kills and deaths move points: "fixed" (the points_* values) or "elo"
    /// (a rating: beating a stronger player gives more; objectives still add their fixed points).
    pub mode: String,
    /// ELO K-factor: the most points one kill can move (elo mode).
    pub elo_k: f64,
    /// Where stats are kept: "global" (one table for the server), "per_map" (one
    /// per map) or "mode" (one per running game mode, retakes, deathmatch...;
    /// "global" while none runs).
    pub scope: String,
    /// Keeps stats in a table of this name instead (a mode's cfg can set
    /// crs_ranks_scope_name retakes to keep its own). "" = from `scope`.
    pub scope_name: String,
    /// Points a new player starts with.
    pub start_points: i64,
    /// Start points of some scopes instead of `start_points`: scope name ->
    /// points (`arena = 1500`, `retakes = 0`). Scopes not listed use `start_points`.
    pub scope_start_points: BTreeMap<String, i64>,
    /// Points never go below this.
    pub min_points: i64,
    /// Points for a kill (fixed mode).
    pub points_kill: i64,
    /// Points lost by dying (fixed mode; negative takes points away).
    pub points_death: i64,
    /// Extra points for a headshot kill (both modes).
    pub points_headshot: i64,
    /// Points for an assist.
    pub points_assist: i64,
    /// Points for a flash assist.
    pub points_assist_flash: i64,
    /// Points for the round MVP.
    pub points_mvp: i64,
    /// Points for planting the bomb.
    pub points_bomb_plant: i64,
    /// Points for defusing the bomb.
    pub points_bomb_defuse: i64,
    /// Points for rescuing a hostage.
    pub points_hostage_rescue: i64,
    /// Points for each player of the team that wins a round.
    pub points_round_win: i64,
    /// Points for each player of the team that loses a round (negative takes points away).
    pub points_round_loss: i64,
    /// Points for killing a teammate (negative takes points away).
    pub points_teamkill: i64,
    /// Points for killing yourself or dying to the world (negative takes points away).
    pub points_suicide: i64,
    /// Count kills on and by bots (bots themselves have no stats).
    pub count_bots: bool,
    /// Count during warmup.
    pub count_warmup: bool,
    /// Humans needed on the server before anything counts.
    pub min_players: u32,
    /// Stats pause while one of these is true: "<plugin>.<export>" of other plugins
    /// that answer true or false (practice mode by default).
    pub pause_while: Vec<String>,
    /// Kills needed before a player gets a rank and a place in the top list.
    pub min_kills: u32,
    /// Players per page of !top.
    pub top_per_page: u32,
    /// Players in the top list of the Ranks page.
    pub top_on_page: u32,
    /// Tell everyone when someone ranks up (the player always gets a toast).
    pub announce_rank_up: bool,
    /// Tell a player when they drop a rank.
    pub announce_rank_down: bool,
    /// After each round, tell each player the points it gave or took.
    pub round_summary: bool,
    /// Tell players the points of each kill and objective right away (the round
    /// summary is quieter).
    pub point_messages: bool,
    /// Show the rank's tag as the scoreboard clan tag (not while `match` shows
    /// its ready-up tags). Off by default: the game may put the player's own tag back.
    pub clan_tag: bool,
    /// Seconds between saves when rounds don't end (deathmatch, surf...); saves also
    /// happen at each round end and map end.
    pub save_every_secs: u32,
    /// The ranks when `ranks` is empty: "barcelos" (eight, from Ovo to Galo de
    /// Barcelos, with their own pages), "cs2" (the game's 18) or "none".
    pub rank_set: String,
    /// Ranks of your own instead, lowest first (points = what the rank needs).
    pub ranks: Vec<RankDef>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            mode: "fixed".into(),
            elo_k: 24.0,
            scope: "global".into(),
            scope_name: String::new(),
            start_points: 1000,
            scope_start_points: BTreeMap::new(),
            min_points: 0,
            points_kill: 5,
            points_death: -3,
            points_headshot: 2,
            points_assist: 2,
            points_assist_flash: 1,
            points_mvp: 5,
            points_bomb_plant: 3,
            points_bomb_defuse: 4,
            points_hostage_rescue: 3,
            points_round_win: 2,
            points_round_loss: 0,
            points_teamkill: -10,
            points_suicide: -5,
            count_bots: false,
            count_warmup: false,
            min_players: 2,
            pause_while: vec!["practice.is_active".into()],
            min_kills: 0,
            top_per_page: 10,
            top_on_page: 5,
            announce_rank_up: true,
            announce_rank_down: true,
            round_summary: true,
            point_messages: false,
            clan_tag: false,
            save_every_secs: 60,
            rank_set: BARCELOS.into(),
            ranks: Vec::new(),
        }
    }
}

impl Settings {
    /// The ranks are the Barcelos ones: their pages wear the costume that goes with them.
    pub fn galos(&self) -> bool {
        !self.ranks.is_empty() && self.ranks.iter().all(|r| r.image.starts_with("c-galo_"))
    }

    pub fn elo(&self) -> bool {
        self.mode.eq_ignore_ascii_case("elo")
    }

    /// Where a new player of `scope` starts: its `scope_start_points`, else `start_points`.
    pub fn start_points_of(&self, scope: &str) -> i64 {
        self.scope_start_points.get(scope).copied().unwrap_or(self.start_points)
    }
}

static CACHED: Mutex<Option<Arc<Settings>>> = Mutex::new(None);

/// The current settings, without touching the file (refreshed by `reload`).
pub fn cfg() -> Arc<Settings> {
    CACHED.lock().unwrap_or_else(|p| p.into_inner()).clone().unwrap_or_default()
}

/// Reads the settings again (on load and when one changes). A broken file keeps
/// the defaults, so a typo never stops the counting.
pub fn reload(ctx: &Ctx) {
    let mut s: Settings = ctx.config_or_default();
    // A file from before `rank_set` lists the game's ranks as csrs wrote them:
    // nobody chose those.
    if s.ranks.is_empty() || s.ranks == cs2_ranks() {
        s.ranks = match s.rank_set.trim().to_ascii_lowercase().as_str() {
            CS2 => cs2_ranks(),
            "none" => Vec::new(),
            set => {
                if set != BARCELOS {
                    warn!("ranks: rank_set = \"{set}\" is not barcelos, cs2 or none: using barcelos");
                }
                barcelos_ranks()
            }
        };
    }
    // The file may list ranks in any order; the code wants them lowest first.
    s.ranks.sort_by_key(|r| r.points);
    // Scope names are store keys ("Arena" is "arena"): match them that way.
    s.scope_start_points = std::mem::take(&mut s.scope_start_points).into_iter().map(|(k, v)| (crate::stats::clean_scope(&k), v)).collect();
    *CACHED.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::new(s));
}
