//! The shared player-stats API for other plugins (`ctx.call("ranks", ...)`),
//! so modes keep their ratings and scores here instead of each keeping its own
//! store. Every request with a `scope` uses the plugin's current scope when it
//! is left out; a mode with its own table names one ("arena", "surf_kitsune").
//!
//! ```ignore
//! // arena: a duel ended
//! let r: ranks::DuelResult = ctx.call("ranks", "duel", &Duel { winner, loser, scope: Some("arena".into()), ..Default::default() })?;
//! // deathmatch: a bonus
//! let points: i64 = ctx.call("ranks", "add_points", &AddPoints { steamid, points: 3, reason: "streak".into(), ..Default::default() })?;
//! ```
//!
//! Requests are MessagePack with named fields: another plugin declares the
//! same structs (only the fields it uses; the rest default).

use csrs::prelude::*;

use crate::config::cfg;
use crate::game;
use crate::stats::{self, Change};
use crate::text::{self, RankInfo};

fn scope_or_current(ctx: &Ctx, scope: &Option<String>) -> String {
    match scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => stats::clean_scope(s),
        None => stats::current_scope(ctx),
    }
}

/// A change made through the API: in the current scope it counts like a game
/// event (round tally, rank ups, clan tag).
fn after(ctx: &Ctx, scope: &str, ch: Change) {
    if scope == stats::current_scope(ctx) {
        game::changed(ctx, ctx.player_by_steamid(ch.steamid), ch);
    }
}

fn name_of(ctx: &Ctx, sid: u64) -> String {
    ctx.player_by_steamid(sid).map(|p| p.name()).unwrap_or_default()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StatsReq {
    pub steamid: u64,
    pub scope: Option<String>,
}

/// The scope the plugin counts in now ("global", the map, or `scope_name`).
#[export]
pub fn current_scope(ctx: &mut Ctx, _req: ()) -> Result<String> {
    Ok(stats::current_scope(ctx))
}

/// A player's points in the current scope (its start points if they have none).
#[export]
pub fn points(ctx: &mut Ctx, steamid: u64) -> Result<i64> {
    Ok(stats::points(ctx, &stats::current_scope(ctx), steamid))
}

/// A player's standing and stats (`None`: no stats in that scope).
#[export]
pub fn stats(ctx: &mut Ctx, req: StatsReq) -> Result<Option<RankInfo>> {
    let scope = scope_or_current(ctx, &req.scope);
    Ok(text::info(ctx, &scope, req.steamid))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AddPoints {
    pub steamid: u64,
    /// Negative takes points away (never below `min_points`).
    pub points: i64,
    /// Shown to the player in chat when not empty ("+3 (streak)"); "" = silent.
    pub reason: String,
    pub scope: Option<String>,
}

/// Adds points; returns the player's new points.
#[export]
pub fn add_points(ctx: &mut Ctx, req: AddPoints) -> Result<i64> {
    let scope = scope_or_current(ctx, &req.scope);
    let ch = stats::add_points(ctx, &scope, req.steamid, &name_of(ctx, req.steamid), req.points);
    if !req.reason.trim().is_empty()
        && let Some(p) = ctx.player_by_steamid(req.steamid)
    {
        p.print_chat(text::points_line(ctx, p, ch.delta(), req.reason.trim(), ch.after));
    }
    after(ctx, &scope, ch);
    Ok(ch.after)
}

/// A player's rating (points) in a scope.
#[export]
pub fn rating(ctx: &mut Ctx, req: StatsReq) -> Result<i64> {
    let scope = scope_or_current(ctx, &req.scope);
    Ok(stats::points(ctx, &scope, req.steamid))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SetRating {
    pub steamid: u64,
    pub rating: i64,
    pub scope: Option<String>,
}

/// Sets a player's rating (points) in a scope; returns it (after `min_points`).
#[export]
pub fn set_rating(ctx: &mut Ctx, req: SetRating) -> Result<i64> {
    let scope = scope_or_current(ctx, &req.scope);
    let ch = stats::set_points(ctx, &scope, req.steamid, &name_of(ctx, req.steamid), req.rating);
    after(ctx, &scope, ch);
    Ok(ch.after)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DuelResult {
    pub winner_rating: i64,
    pub loser_rating: i64,
    /// What the winner took from the loser.
    pub delta: i64,
}

/// One player beat another: an ELO exchange of their ratings in a scope.
#[export]
pub fn duel(ctx: &mut Ctx, req: Duel) -> Result<DuelResult> {
    if req.winner == req.loser {
        return Err(Error::msg("winner and loser are the same player"));
    }
    let scope = scope_or_current(ctx, &req.scope);
    let k = req.k.unwrap_or(cfg().elo_k);
    let d = stats::elo_delta(k, stats::points(ctx, &scope, req.winner), stats::points(ctx, &scope, req.loser));
    let kill = req.count_kill as u32;
    let w = stats::update(ctx, &scope, req.winner, &name_of(ctx, req.winner), |s| {
        s.points += d;
        s.kills += kill;
    });
    let l = stats::update(ctx, &scope, req.loser, &name_of(ctx, req.loser), |s| {
        s.points -= d;
        s.deaths += kill;
    });
    after(ctx, &scope, w);
    after(ctx, &scope, l);
    Ok(DuelResult { winner_rating: w.after, loser_rating: l.after, delta: d })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TopReq {
    pub scope: Option<String>,
    /// From this place (0 = the best).
    pub offset: u32,
    /// How many (default 10, at most 100).
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TopEntry {
    pub position: u32,
    pub steamid: u64,
    pub name: String,
    pub points: i64,
    pub kills: u32,
    pub deaths: u32,
}

/// The best players of a scope (players with fewer than `min_kills` left out).
#[export]
pub fn top(ctx: &mut Ctx, req: TopReq) -> Result<Vec<TopEntry>> {
    let scope = scope_or_current(ctx, &req.scope);
    let count = if req.count == 0 { 10 } else { req.count.min(100) };
    let (page, _) = stats::top(ctx, &scope, req.offset as usize, count as usize, cfg().min_kills);
    Ok(page
        .into_iter()
        .map(|p| TopEntry { position: p.position, steamid: p.steamid, name: p.stats.name, points: p.stats.points, kills: p.stats.kills, deaths: p.stats.deaths })
        .collect())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CountReq {
    pub scope: Option<String>,
}

/// How many players a scope's top list has (those with `min_kills`, like
/// `top`). A `TopReq` reads as a `CountReq` too, so a caller can send the
/// request of its `top` page.
#[export]
pub fn count(ctx: &mut Ctx, req: CountReq) -> Result<usize> {
    let scope = scope_or_current(ctx, &req.scope);
    Ok(stats::ranked(ctx, &scope, cfg().min_kills) as usize)
}

/// Deletes every player's stats in one scope (a mode resetting its ratings),
/// after writing a backup export of it to `data/exports/`; returns how many
/// players it had. The scope must be named ("" is refused, never the current
/// one by accident).
#[export]
pub fn reset_scope(ctx: &mut Ctx, scope: String) -> Result<usize> {
    if scope.trim().is_empty() {
        return Err(Error::msg("name the scope to reset"));
    }
    let (n, _) = crate::actions::reset_scope(ctx, &stats::clean_scope(&scope));
    Ok(n)
}
