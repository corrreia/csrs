//! Ratings and win/loss records, kept by the `ranks` plugin (a required
//! dependency) in its scope "arena": a `duel` for each decided arena (the
//! winner's kill and the loser's death are the arena record), `stats` /
//! `rating` to read, `top` for the leaderboard. Bots are steamid 0 to ranks:
//! they have no record and play at ranks' start rating.
//!
//! The request and reply types copy the ones `plugins/ranks/exports.rs`
//! documents (MessagePack with named fields; only the fields arena uses):
//! plugins share types by copy, and `mock_ranks` (the tests' stand-in for
//! ranks) answers with them.
//! The best arena a player reached is arena's own (ranks has no field for
//! it): `best.<steamid>` in the plugin store, with the list of who has one
//! (`best_ids`) so a reset can find them. `!arenareset` resets both: ranks'
//! `reset_scope("arena")` and the best arenas.
//!
//! Where a new player starts is ranks' setting: `scope_start_points.arena`,
//! else its `start_points` (arena has no start rating of its own).

use csrs::prelude::*;

use csrs::teams::{is_slot_key, stable_key};

use crate::ladder::Pid;

const RANKS: &str = "ranks";
/// The ranks scope (table) of the arena ladder.
pub const SCOPE: &str = "arena";
/// A rating to show when ranks can't be asked (its default start).
const FALLBACK: i64 = 1000;
/// Best-arena records removed per frame by a reset.
const BATCH: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatsReq {
    pub steamid: u64,
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub name: String,
    pub points: i64,
    pub kills: u32,
    pub deaths: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RankInfo {
    /// Place among ranked players (0 = not ranked).
    pub position: u32,
    pub stats: Stats,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Duel {
    pub winner: u64,
    pub loser: u64,
    pub scope: Option<String>,
    pub k: Option<f64>,
    pub count_kill: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DuelResult {
    pub winner_rating: i64,
    pub loser_rating: i64,
    pub delta: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopReq {
    pub scope: Option<String>,
    pub offset: u32,
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CountReq {
    pub scope: Option<String>,
}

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

/// The steamid ranks knows a ladder id by (0 for bots).
fn sid(id: Pid) -> u64 {
    if is_slot_key(id) { 0 } else { id }
}

fn req(id: Pid) -> StatsReq {
    StatsReq { steamid: sid(id), scope: Some(SCOPE.into()) }
}

/// A player's rating (ranks' start rating if they have none).
pub fn rating(ctx: &Ctx, id: Pid) -> i64 {
    ctx.call(RANKS, "rating", &req(id)).unwrap_or(FALLBACK)
}

/// What the info panel and the preferences show about a player.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Standing {
    pub rating: i64,
    pub wins: u32,
    pub losses: u32,
    /// Leaderboard place (0 = not on it).
    pub place: u32,
}

pub fn standing(ctx: &Ctx, id: Pid) -> Standing {
    match ctx.call::<_, Option<RankInfo>>(RANKS, "stats", &req(id)) {
        Ok(Some(r)) => Standing { rating: r.stats.points, wins: r.stats.kills, losses: r.stats.deaths, place: r.position },
        _ => Standing { rating: rating(ctx, id), ..Standing::default() },
    }
}

/// `winner` beat `loser` in an arena: an Elo exchange with factor `k`, and a
/// win and a loss on their records. None if ranks refused.
pub fn duel(ctx: &Ctx, winner: Pid, loser: Pid, k: f64) -> Option<DuelResult> {
    let d = Duel { winner: sid(winner), loser: sid(loser), scope: Some(SCOPE.into()), k: Some(k), count_kill: true };
    ctx.call(RANKS, "duel", &d).map_err(|e| warn!("arena: ranks didn't take the result: {}", e.message())).ok()
}

/// A leaderboard page (players ranks hasn't ranked yet are left out).
pub fn top(ctx: &Ctx, offset: u32, count: u32) -> Vec<TopEntry> {
    ctx.call(RANKS, "top", &TopReq { scope: Some(SCOPE.into()), offset, count }).unwrap_or_default()
}

/// How many players the leaderboard has (None: ranks can't say).
pub fn count(ctx: &Ctx) -> Option<usize> {
    ctx.call(RANKS, "count", &CountReq { scope: Some(SCOPE.into()) }).ok()
}

fn best_key(id: Pid) -> String {
    format!("best.{id}")
}

/// Plugin store: every player with a `best.<id>` record.
const K_BEST_IDS: &str = "best_ids";

/// The best (lowest) arena a player won or lost a rated fight in (0 = none yet).
pub fn best(ctx: &Ctx, id: Pid) -> u32 {
    ctx.store().get(&best_key(id)).unwrap_or(0)
}

/// Notes a rated fight in `arena` (1 = the top).
pub fn reached(ctx: &Ctx, id: Pid, arena: u32) {
    let was = best(ctx, id);
    if arena > 0 && (was == 0 || arena < was) && !is_slot_key(id) {
        if let Err(e) = ctx.store().set(&best_key(id), &arena) {
            warn!("arena: {id}'s best arena isn't kept: {}", e.message());
        } else if was == 0
            && let Err(e) = ctx.store().update(K_BEST_IDS, |ids: &mut Vec<Pid>| ids.push(id))
        {
            warn!("arena: a reset won't clear {id}'s best arena: {}", e.message());
        }
    }
}

/// Resets every rating and record (ranks' scope "arena", after ranks wrote a
/// backup of it) and the best arenas. Returns how many players had a rating.
pub fn reset(ctx: &Ctx) -> Result<usize> {
    let n: usize = ctx.call(RANKS, "reset_scope", &SCOPE.to_string())?;
    let mut ids: Vec<Pid> = ctx.store().get(K_BEST_IDS).unwrap_or_default();
    ctx.store().remove(K_BEST_IDS);
    // Who is here may fight before a batch reaches them: theirs go now.
    let online: Vec<Pid> = ctx.players().map(stable_key).collect();
    ids.retain(|id| {
        if online.contains(id) {
            ctx.store().remove(&best_key(*id));
            false
        } else {
            true
        }
    });
    if !ids.is_empty() {
        clear_best_later(ctx, ids);
    }
    Ok(n)
}

/// Queues the removal of these best-arena records; if that fails they are
/// listed again, so the next reset clears them.
fn clear_best_later(ctx: &Ctx, ids: Vec<Pid>) {
    let Err(e) = ctx.post("clear_best_batch", &ids) else { return };
    warn!("arena: {} best arenas are left for the next reset: {}", ids.len(), e.message());
    if let Err(e) = ctx.store().update(K_BEST_IDS, |listed: &mut Vec<Pid>| listed.extend(&ids)) {
        warn!("arena: {} best arenas won't be cleared by a reset: {}", ids.len(), e.message());
    }
}

/// Removes best-arena records a batch per frame, so a big reset never stalls the server.
#[handler]
fn clear_best_batch(ctx: &mut Ctx, mut ids: Vec<Pid>) {
    let rest = ids.split_off(ids.len().min(BATCH));
    for id in ids {
        ctx.store().remove(&best_key(id));
    }
    if !rest.is_empty() {
        clear_best_later(ctx, rest);
    }
}

/// A stand-in for ranks in tests: ratings move 16 per duel, every duel is kept;
/// `count`, and `reset_scope` (which empties it), too.
#[cfg(test)]
pub fn mock_ranks(t: &csrs::testing::TestServer) -> std::sync::Arc<std::sync::Mutex<Vec<Duel>>> {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    let duels: Arc<Mutex<Vec<Duel>>> = Arc::default();
    let table: Arc<Mutex<BTreeMap<u64, Stats>>> = Arc::default();
    let get = |table: &Arc<Mutex<BTreeMap<u64, Stats>>>, sid: u64| table.lock().unwrap().get(&sid).cloned();
    let (d, tb) = (duels.clone(), table.clone());
    t.mock_export(RANKS, "duel", move |req: Duel| {
        d.lock().unwrap().push(req.clone());
        let mut tb = tb.lock().unwrap();
        for (sid, delta) in [(req.winner, 16), (req.loser, -16)].into_iter().filter(|e| e.0 != 0) {
            let s = tb.entry(sid).or_insert(Stats { points: FALLBACK, ..Stats::default() });
            s.points += delta;
            if delta > 0 { s.kills += 1 } else { s.deaths += 1 }
        }
        DuelResult { winner_rating: FALLBACK + 16, loser_rating: FALLBACK - 16, delta: 16 }
    });
    let tb = table.clone();
    t.mock_export(RANKS, "rating", move |req: StatsReq| get(&tb, req.steamid).map(|s| s.points).unwrap_or(FALLBACK));
    let tb = table.clone();
    t.mock_export(RANKS, "stats", move |req: StatsReq| get(&tb, req.steamid).map(|stats| RankInfo { position: 1, stats }));
    let tb = table.clone();
    t.mock_export(RANKS, "count", move |_: CountReq| tb.lock().unwrap().len());
    let tb = table.clone();
    t.mock_export(RANKS, "reset_scope", move |scope: String| {
        assert_eq!(scope, SCOPE);
        std::mem::take(&mut *tb.lock().unwrap()).len()
    });
    let tb = table;
    t.mock_export(RANKS, "top", move |req: TopReq| {
        let mut all: Vec<(u64, Stats)> = tb.lock().unwrap().iter().map(|(k, v)| (*k, v.clone())).collect();
        all.sort_by(|a, b| b.1.points.cmp(&a.1.points));
        let page = all.into_iter().enumerate().skip(req.offset as usize).take(req.count as usize);
        page.map(|(i, (steamid, s))| TopEntry { position: i as u32 + 1, steamid, name: s.name, points: s.points, kills: s.kills, deaths: s.deaths }).collect::<Vec<_>>()
    });
    duels
}
