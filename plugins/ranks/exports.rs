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
//! The types are in `api.rs`: a plugin that depends on ranks has them as the
//! crate `ranks_api`.

use csrs::prelude::*;

use crate::api::*;
use crate::config::cfg;
use crate::game;
use crate::stats::{self, Change};
use crate::text;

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

/// Sets a player's rating (points) in a scope; returns it (after `min_points`).
#[export]
pub fn set_rating(ctx: &mut Ctx, req: SetRating) -> Result<i64> {
    let scope = scope_or_current(ctx, &req.scope);
    let ch = stats::set_points(ctx, &scope, req.steamid, &name_of(ctx, req.steamid), req.rating);
    after(ctx, &scope, ch);
    Ok(ch.after)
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
