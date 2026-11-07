//! How ranks and stats read: rank names (translated or as configured), point
//! changes, and a player's summary (rank, place, next rank) for the commands,
//! the views and the exports.

use csrs::prelude::*;

use crate::config::{RankDef, cfg};
use crate::stats::{self, Stats};

/// A rank's name for `viewer`: its configured name, else the `rank_<id>`
/// translation, else its id. `None` = unranked.
pub fn rank_name(ctx: &Ctx, viewer: Option<Player>, rank: Option<&RankDef>) -> String {
    let Some(r) = rank else { return ctx.t(viewer, "rank_unranked", &[]) };
    if !r.name.trim().is_empty() {
        return r.name.clone();
    }
    let key = format!("rank_{}", r.id);
    let t = ctx.t(viewer, &key, &[]);
    if t == key { r.id.clone() } else { t }
}

/// The rank's name in its chat colour.
pub fn rank_chat(ctx: &Ctx, viewer: Option<Player>, rank: Option<&RankDef>) -> String {
    let name = rank_name(ctx, viewer, rank);
    match rank.map(|r| r.color.trim()).filter(|c| !c.is_empty()) {
        Some(c) => format!("{c}{name}{{default}}"),
        None => name,
    }
}

/// `+5` / `-3` / `0`.
pub fn signed(n: i64) -> String {
    if n > 0 { format!("+{n}") } else { n.to_string() }
}

/// "+5 (kill) · 1005 points", coloured.
pub fn points_line(ctx: &Ctx, p: Player, delta: i64, reason: &str, total: i64) -> String {
    let key = if delta >= 0 { "points_gain" } else { "points_loss" };
    ctx.t(Some(p), key, &[("points", &signed(delta)), ("reason", reason), ("total", &total.to_string())])
}

pub fn kd(s: &Stats) -> String {
    csrs::stats::kd_text(s.kills, s.deaths)
}

/// A player's standing in a scope: what !rank says and the exports return.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

/// A player's standing (`None`: no stats in this scope).
pub fn info(ctx: &Ctx, scope: &str, sid: u64) -> Option<RankInfo> {
    let s = stats::get(ctx, scope, sid)?;
    let c = cfg();
    let level = stats::level(&c.ranks, s.points, s.kills, c.min_kills);
    let (position, ranked) = stats::position(ctx, scope, sid, c.min_kills);
    let next = match level {
        Some(i) => c.ranks.get(i + 1),
        // Unranked: the rank they get once ranked (more kills, or the lowest).
        None => stats::level(&c.ranks, s.points, 0, 0).and_then(|i| c.ranks.get(i)).or(c.ranks.first()),
    };
    Some(RankInfo {
        steamid: sid,
        scope: scope.into(),
        rank_id: level.map(|i| c.ranks[i].id.clone()).unwrap_or_default(),
        level: level.map(|i| i as i64).unwrap_or(-1),
        rank: rank_name(ctx, None, level.map(|i| &c.ranks[i])),
        position: position.unwrap_or(0),
        ranked,
        next_rank_id: next.map(|r| r.id.clone()).unwrap_or_default(),
        next_points: next.map(|r| r.points).unwrap_or(0),
        stats: s,
    })
}

/// The rank of an info, as a definition.
pub fn rank_of(info: &RankInfo) -> Option<RankDef> {
    let c = cfg();
    usize::try_from(info.level).ok().and_then(|i| c.ranks.get(i).cloned())
}

/// The next rank of an info, as a definition.
pub fn next_of(info: &RankInfo) -> Option<RankDef> {
    cfg().ranks.iter().find(|r| r.id == info.next_rank_id && !info.next_rank_id.is_empty()).cloned()
}
