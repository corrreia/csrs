//! What ranks shares with other plugins: the requests and replies of its
//! exports (`exports.rs`) and its signals. A plugin that depends on ranks uses
//! them as the crate `ranks_api`:
//!
//! ```ignore
//! use ranks_api::{Duel, DuelResult, RankChanged};
//!
//! let r: DuelResult = ctx.call("ranks", "duel", &Duel { winner, loser, ..Default::default() })?;
//!
//! #[on_signal("ranks", "rank_changed")]
//! fn on_rank(ctx: &mut Ctx, ev: RankChanged) { ... }
//! ```
//!
//! Every field has a default, so a plugin built with an older copy of this
//! file still understands ranks, and the other way round: add fields, don't
//! rename or remove them.
//!
//! A request with a `scope` uses ranks' current scope when it is left out.

use serde::{Deserialize, Serialize};

/// The signal [`RankChanged`] comes with.
pub const RANK_CHANGED: &str = "rank_changed";

/// A player's rank went up or down (signal `rank_changed`), in the scope ranks counts in now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RankChanged {
    pub steamid: u64,
    pub scope: String,
    /// Up or down.
    pub up: bool,
    /// The new rank's id ("" = unranked) and its index, lowest first (-1 = unranked).
    pub rank_id: String,
    pub level: i64,
    pub previous_rank_id: String,
    pub points: i64,
}

/// One player's stats in one scope.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    /// The name last seen.
    pub name: String,
    /// Points (fixed mode) or rating (elo mode).
    pub points: i64,
    pub kills: u32,
    pub deaths: u32,
    pub headshots: u32,
    pub assists: u32,
    pub mvps: u32,
    pub bomb_plants: u32,
    pub bomb_defuses: u32,
    pub hostages_rescued: u32,
    pub rounds_won: u32,
    pub rounds_lost: u32,
    pub teamkills: u32,
    pub suicides: u32,
    /// Unix time of the first and the last change.
    pub first_seen: u64,
    pub last_seen: u64,
}

/// A player's standing in a scope: what !rank says and the exports return.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RankInfo {
    pub steamid: u64,
    pub scope: String,
    /// The rank's id ("" = unranked) and its index, lowest first (-1 = unranked).
    pub rank_id: String,
    pub level: i64,
    /// The rank's name in the server's language.
    pub rank: String,
    /// Place among ranked players (0 = not ranked) and how many are ranked.
    pub position: u32,
    pub ranked: u32,
    /// The next rank's id and the points it needs ("" / 0 at the top).
    pub next_rank_id: String,
    pub next_points: i64,
    pub stats: Stats,
}

/// Which player, in which scope (`rating`, `stats`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatsReq {
    pub steamid: u64,
    pub scope: Option<String>,
}

/// `add_points`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AddPoints {
    pub steamid: u64,
    /// Negative takes points away (never below `min_points`).
    pub points: i64,
    /// Shown to the player in chat when not empty ("+3 (streak)"); "" = silent.
    pub reason: String,
    pub scope: Option<String>,
}

/// `set_rating`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRating {
    pub steamid: u64,
    pub rating: i64,
    pub scope: Option<String>,
}

/// `duel`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Duel {
    pub winner: u64,
    pub loser: u64,
    pub scope: Option<String>,
    /// ELO K-factor (default: the `elo_k` setting).
    pub k: Option<f64>,
    /// Also count a kill for the winner and a death for the loser.
    pub count_kill: bool,
}

/// What `duel` answers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DuelResult {
    pub winner_rating: i64,
    pub loser_rating: i64,
    /// What the winner took from the loser.
    pub delta: i64,
}

/// A page of `top`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopReq {
    pub scope: Option<String>,
    /// From this place (0 = the best).
    pub offset: u32,
    /// How many (default 10, at most 100).
    pub count: u32,
}

/// One line of `top`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopEntry {
    pub position: u32,
    pub steamid: u64,
    pub name: String,
    pub points: i64,
    pub kills: u32,
    pub deaths: u32,
}

/// `count`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CountReq {
    pub scope: Option<String>,
}
