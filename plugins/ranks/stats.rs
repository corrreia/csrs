//! The player-stats layer: one record per player and scope, the leaderboard
//! of each scope, and the scoring maths. Everything else in the plugin (game
//! events, commands, the exports other plugins call) goes through here, so a
//! database can replace the storage by changing this file only.
//!
//! **Scopes.** Stats are kept per scope: a name for one table ("global", a map
//! name, or a mode's own like "arena"). The plugin's own counting uses the
//! scope from the settings ([`current_scope`]); other plugins name theirs.
//!
//! **Storage** (the plugin store, `data/store.json`; MessagePack with named
//! fields, so new fields only need `#[serde(default)]`):
//! - `p:<scope>:<steamid>`: a player's [`Stats`];
//! - `i:<scope>`: the scope's leaderboard, `[(steamid, points, kills)]`, best first;
//! - `scopes`: every scope that has data.
//!
//! **Cost.** Changes only touch memory ([`update`] is a hash-map lookup); they
//! reach the store in batches with [`flush`] (round end, map end, a timer,
//! unload), one small write per changed player plus the leaderboard. Records of
//! players who left are dropped from memory after a flush.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use csrs::prelude::*;
use csrs::time::unix_now;

use crate::config::{self, RankDef};

/// The scope used when the settings don't name another.
pub const GLOBAL: &str = "global";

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

impl Stats {
    pub fn new(points: i64, name: &str) -> Stats {
        let now = unix_now();
        Stats { name: name.into(), points, first_seen: now, last_seen: now, ..Default::default() }
    }

    pub fn hs_percent(&self) -> u32 {
        csrs::stats::hs_percent(self.headshots, self.kills)
    }
}

/// What a change did to a player's points (and kills, which decide being ranked).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Change {
    pub steamid: u64,
    pub before: i64,
    pub after: i64,
    pub kills_before: u32,
    pub kills_after: u32,
}

impl Change {
    pub fn delta(&self) -> i64 {
        self.after - self.before
    }
}

/// A place in a leaderboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    /// 1 = best.
    pub position: u32,
    pub steamid: u64,
    pub stats: Stats,
}

// ---------------------------------------------------------------------------
// Scoring
// ---------------------------------------------------------------------------

/// The chance (0-1) that a player rated `a` beats one rated `b` (ELO).
pub fn elo_expected(a: i64, b: i64) -> f64 {
    1.0 / (1.0 + 10f64.powf((b - a) as f64 / 400.0))
}

/// Points the winner takes from the loser: `k` times how unlikely the win
/// was, at least 1 (so every kill counts) when `k` is positive.
pub fn elo_delta(k: f64, winner: i64, loser: i64) -> i64 {
    if k <= 0.0 {
        return 0;
    }
    ((k * (1.0 - elo_expected(winner, loser))).round() as i64).max(1)
}

/// The rank (index into `ranks`, lowest first) for these points, or `None`
/// (unranked: fewer kills than `min_kills`, or below the lowest rank).
pub fn level(ranks: &[RankDef], points: i64, kills: u32, min_kills: u32) -> Option<usize> {
    if kills < min_kills {
        return None;
    }
    ranks.iter().rposition(|r| points >= r.points)
}

// ---------------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------------

/// (steamid, points, kills): one leaderboard line.
type Entry = (u64, i64, u32);

#[derive(Default)]
struct Scope {
    /// Records in memory: online players, and anyone changed since the last flush.
    stats: HashMap<u64, Stats>,
    /// Changed since the last flush.
    dirty: HashSet<u64>,
    /// The leaderboard, loaded on first use.
    index: Option<Vec<Entry>>,
    /// Records changed since the index was last brought up to date.
    stale: HashSet<u64>,
    /// Records of a reset still in the store, waiting for [`remove_records`]:
    /// they read as missing (a player who plays before their batch is removed
    /// starts again, instead of the old record coming back).
    doomed: HashSet<u64>,
    /// Resets whose records are still being removed (the scope stays in memory until then).
    resets: u32,
    /// Records the store can't read (another version wrote them): they don't
    /// change, and are never saved over.
    unreadable: HashSet<u64>,
    /// The stored leaderboard can't be read: the one in memory is never saved over it.
    index_unreadable: bool,
}

#[derive(Default)]
struct Cache {
    scopes: HashMap<String, Scope>,
    /// Scopes known to have data (`scopes` key), loaded on first use.
    known: Option<HashSet<String>>,
    /// The stored list of scopes can't be read: never saved over.
    known_unreadable: bool,
}

/// Plugin memory: wiped on reload, so [`flush`] runs on unload and everything
/// else is loaded again on demand.
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Starts with empty memory (on load: a test server, unlike a reload, keeps statics).
pub fn clear_memory() {
    *CACHE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(Cache::default))
}

fn key(scope: &str, sid: u64) -> String {
    format!("p:{scope}:{sid}")
}

fn index_key(scope: &str) -> String {
    format!("i:{scope}")
}

const K_SCOPES: &str = "scopes";

fn sort(index: &mut [Entry]) {
    index.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
}

impl Scope {
    fn load<'a>(&'a mut self, ctx: &Ctx, scope: &str, sid: u64) -> Option<&'a mut Stats> {
        if !self.stats.contains_key(&sid) {
            if self.doomed.remove(&sid) {
                ctx.store().remove(&key(scope, sid));
                return None;
            }
            if self.unreadable.contains(&sid) {
                return None;
            }
            let s: Stats = match ctx.store().try_get(&key(scope, sid)) {
                Ok(s) => s?,
                Err(e) => {
                    error!("ranks: {}: the player's stats don't change", e.message());
                    self.unreadable.insert(sid);
                    return None;
                }
            };
            self.stats.insert(sid, s);
        }
        self.stats.get_mut(&sid)
    }

    fn index<'a>(&'a mut self, ctx: &Ctx, scope: &str) -> &'a mut Vec<Entry> {
        if self.index.is_none() {
            let stored = ctx.store().try_get(&index_key(scope)).unwrap_or_else(|e| {
                error!("ranks: {}: the {scope} leaderboard isn't saved", e.message());
                self.index_unreadable = true;
                None
            });
            let mut v: Vec<Entry> = stored.unwrap_or_default();
            sort(&mut v);
            self.index = Some(v);
        }
        // Bring the changed records in (one pass, then one sort).
        if !self.stale.is_empty() {
            let changed: HashMap<u64, (i64, u32)> = self.stale.drain().filter_map(|sid| self.stats.get(&sid).map(|s| (sid, (s.points, s.kills)))).collect();
            let index = self.index.as_mut().unwrap();
            let mut seen = HashSet::new();
            for e in index.iter_mut() {
                if let Some((p, k)) = changed.get(&e.0) {
                    (e.1, e.2) = (*p, *k);
                    seen.insert(e.0);
                }
            }
            index.extend(changed.iter().filter(|(sid, _)| !seen.contains(*sid)).map(|(sid, (p, k))| (*sid, *p, *k)));
            sort(index);
        }
        self.index.as_mut().unwrap()
    }

    /// Writes the leaderboard (brought up to date), unless the stored one isn't readable.
    fn save_index(&mut self, ctx: &Ctx, scope: &str) {
        self.index(ctx, scope);
        if !self.index_unreadable
            && let Some(index) = &self.index
        {
            store_set(ctx, &index_key(scope), index);
        }
    }
}

// ---------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------

/// The running game mode (another plugin's key, `csrs::modes::active`), asked
/// at most every two seconds: the scope is read on every kill, and asking
/// means a call to each plugin. [`forget_mode`] asks again next time.
static MODE: Mutex<Option<(f32, Option<String>)>> = Mutex::new(None);

fn running_mode(ctx: &Ctx) -> Option<String> {
    let now = ctx.curtime();
    let mut g = MODE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, mode)) = g.as_ref()
        && now >= *at
        && now - at < 2.0
    {
        return mode.clone();
    }
    let mode = csrs::modes::active(ctx);
    *g = Some((now, mode.clone()));
    mode
}

/// Asks for the running mode again on the next scope lookup (a round started,
/// the map changed, players came or went, settings changed).
pub fn forget_mode() {
    *MODE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// The scope the plugin's own counting uses, from the settings: `scope_name`,
/// else the map for "per_map", the running mode for "mode", else "global".
pub fn current_scope(ctx: &Ctx) -> String {
    let c = config::cfg();
    scope_for(&c, &ctx.map_name(), || running_mode(ctx))
}

/// [`current_scope`] without the game: `mode` is only asked for the "mode" scope.
pub fn scope_for(c: &config::Settings, map: &str, mode: impl FnOnce() -> Option<String>) -> String {
    let name = c.scope_name.trim();
    if !name.is_empty() {
        return clean_scope(name);
    }
    if c.scope.eq_ignore_ascii_case("per_map") && !map.trim().is_empty() {
        // A Workshop map's name can be a path: the SDK keeps the last part.
        return csrs::maps::safe_name(map);
    }
    if c.scope.eq_ignore_ascii_case("mode")
        && let Some(mode) = mode()
    {
        return clean_scope(&mode);
    }
    GLOBAL.into()
}

/// Scope names are store keys (`csrs::maps::safe_key`: lowercase letters,
/// digits, `_`, `-`; at most 64), "global" when empty.
pub fn clean_scope(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return GLOBAL.into();
    }
    let mut s = csrs::maps::safe_key(raw);
    s.truncate(64);
    s
}

/// A player's stats (memory, else the store). `None`: never seen in this scope.
pub fn get(ctx: &Ctx, scope: &str, sid: u64) -> Option<Stats> {
    if sid == 0 {
        return None;
    }
    with(|c| c.scopes.entry(scope.into()).or_default().load(ctx, scope, sid).cloned())
}

/// Changes a player's stats in memory (created with the scope's start points
/// when new, `Settings::start_points_of`):
/// `f` edits them, then points are kept at or above `min_points`, the name is
/// updated (when given) and the record is saved at the next [`flush`].
/// SteamID 0 (bots) has no stats: nothing happens.
pub fn update(ctx: &Ctx, scope: &str, sid: u64, name: &str, f: impl FnOnce(&mut Stats)) -> Change {
    if sid == 0 {
        return Change::default();
    }
    let c = config::cfg();
    with(|cache| {
        let sc = cache.scopes.entry(scope.into()).or_default();
        if sc.load(ctx, scope, sid).is_none() {
            if sc.unreadable.contains(&sid) {
                return Change::default();
            }
            sc.stats.insert(sid, Stats::new(c.start_points_of(scope), name));
        }
        let s = sc.stats.get_mut(&sid).unwrap();
        let (before, kills_before) = (s.points, s.kills);
        f(s);
        s.points = s.points.max(c.min_points);
        if !name.is_empty() {
            s.name = name.into();
        }
        s.last_seen = unix_now();
        let ch = Change { steamid: sid, before, after: s.points, kills_before, kills_after: s.kills };
        sc.dirty.insert(sid);
        sc.stale.insert(sid);
        ch
    })
}

/// Adds (or takes away, when negative) points.
pub fn add_points(ctx: &Ctx, scope: &str, sid: u64, name: &str, points: i64) -> Change {
    update(ctx, scope, sid, name, |s| s.points = s.points.saturating_add(points))
}

/// Sets the points (a rating another plugin keeps here).
pub fn set_points(ctx: &Ctx, scope: &str, sid: u64, name: &str, points: i64) -> Change {
    update(ctx, scope, sid, name, |s| s.points = points)
}

/// A player joined: their record is loaded (or made), with their current name.
pub fn touch(ctx: &Ctx, scope: &str, sid: u64, name: &str) {
    if sid == 0 {
        return;
    }
    let known = get(ctx, scope, sid);
    if known.as_ref().is_none_or(|s| s.name != name) {
        update(ctx, scope, sid, name, |_| {});
    }
}

/// The points of a player (the scope's start points when they have none yet).
pub fn points(ctx: &Ctx, scope: &str, sid: u64) -> i64 {
    get(ctx, scope, sid).map(|s| s.points).unwrap_or_else(|| config::cfg().start_points_of(scope))
}

/// Writes every changed record and the leaderboards they are in, then drops
/// from memory the records of players not in `online`. Returns how many
/// records were written.
pub fn flush(ctx: &Ctx, online: &HashSet<u64>) -> usize {
    let mut written = 0;
    let mut new_scopes = Vec::new();
    with(|cache| {
        for (name, sc) in cache.scopes.iter_mut() {
            if !sc.dirty.is_empty() {
                for sid in std::mem::take(&mut sc.dirty) {
                    if let Some(s) = sc.stats.get(&sid) {
                        if let Err(e) = ctx.store().set(&key(name, sid), s) {
                            error!("ranks: could not save {sid}: {}", e.message());
                        }
                        written += 1;
                    }
                }
                sc.save_index(ctx, name);
                new_scopes.push(name.clone());
            }
            sc.stats.retain(|sid, _| online.contains(sid) || sc.dirty.contains(sid));
        }
        // Leaderboards of scopes nobody plays now don't need to stay in memory.
        cache.scopes.retain(|_, sc| !sc.stats.is_empty() || !sc.dirty.is_empty() || sc.resets > 0);
        if !new_scopes.is_empty() {
            let known = known_scopes(ctx, cache);
            let before = known.len();
            known.extend(new_scopes);
            if known.len() != before {
                save_scopes(ctx, cache);
            }
        }
    });
    written
}

/// Writes one store key; a failure is logged.
fn store_set<T: Serialize + ?Sized>(ctx: &Ctx, key: &str, value: &T) {
    if let Err(e) = ctx.store().set(key, value) {
        error!("ranks: could not save {key}: {}", e.message());
    }
}

fn known_scopes<'a>(ctx: &Ctx, cache: &'a mut Cache) -> &'a mut HashSet<String> {
    if cache.known.is_none() {
        let stored = ctx.store().try_get::<Vec<String>>(K_SCOPES).unwrap_or_else(|e| {
            error!("ranks: {}: the list of scopes isn't saved", e.message());
            cache.known_unreadable = true;
            None
        });
        cache.known = Some(stored.unwrap_or_default().into_iter().collect());
    }
    cache.known.as_mut().unwrap()
}

/// Writes the list of scopes, unless the stored one isn't readable.
fn save_scopes(ctx: &Ctx, cache: &mut Cache) {
    if cache.known_unreadable {
        return;
    }
    let mut list: Vec<&String> = known_scopes(ctx, cache).iter().collect();
    list.sort();
    store_set(ctx, K_SCOPES, &list);
}

/// Every scope with data, sorted.
pub fn scopes(ctx: &Ctx) -> Vec<String> {
    with(|cache| {
        let mut all: HashSet<String> = known_scopes(ctx, cache).clone();
        all.extend(cache.scopes.iter().filter(|(_, s)| !s.dirty.is_empty()).map(|(n, _)| n.clone()));
        let mut v: Vec<String> = all.into_iter().collect();
        v.sort();
        v
    })
}

/// Players with at least `min_kills`, best first: how many there are, and the
/// `count` from `offset` (0-based) with their stats.
pub fn top(ctx: &Ctx, scope: &str, offset: usize, count: usize, min_kills: u32) -> (Vec<Placed>, u32) {
    with(|cache| {
        let sc = cache.scopes.entry(scope.into()).or_default();
        let ranked: Vec<u64> = sc.index(ctx, scope).iter().filter(|e| e.2 >= min_kills).map(|e| e.0).collect();
        let total = ranked.len() as u32;
        let page = ranked
            .iter()
            .enumerate()
            .skip(offset)
            .take(count)
            .filter_map(|(i, sid)| {
                // Not kept in memory: a page is a handful of store reads.
                let stats = sc.stats.get(sid).cloned().or_else(|| ctx.store().get(&key(scope, *sid)))?;
                Some(Placed { position: i as u32 + 1, steamid: *sid, stats })
            })
            .collect();
        (page, total)
    })
}

/// A player's place among the players with at least `min_kills`, and how many
/// there are; `None` if they aren't one of them.
pub fn position(ctx: &Ctx, scope: &str, sid: u64, min_kills: u32) -> (Option<u32>, u32) {
    with(|cache| {
        let sc = cache.scopes.entry(scope.into()).or_default();
        let mut place = None;
        let mut total = 0;
        for e in sc.index(ctx, scope).iter().filter(|e| e.2 >= min_kills) {
            total += 1;
            if e.0 == sid {
                place = Some(total);
            }
        }
        (place, total)
    })
}

/// How many players of a scope have at least `min_kills` (the size of its top list).
pub fn ranked(ctx: &Ctx, scope: &str, min_kills: u32) -> u32 {
    with(|cache| cache.scopes.entry(scope.into()).or_default().index(ctx, scope).iter().filter(|e| e.2 >= min_kills).count() as u32)
}

/// Deletes a player's stats in every scope. True if there were any.
pub fn remove_player(ctx: &Ctx, sid: u64) -> bool {
    let all = scopes(ctx);
    with(|cache| {
        let mut found = false;
        for scope in &all {
            let sc = cache.scopes.entry(scope.clone()).or_default();
            found |= sc.stats.remove(&sid).is_some();
            sc.dirty.remove(&sid);
            sc.stale.remove(&sid);
            sc.unreadable.remove(&sid);
            found |= ctx.store().remove(&key(scope, sid));
            let index = sc.index(ctx, scope);
            if let Some(i) = index.iter().position(|e| e.0 == sid) {
                index.remove(i);
                found = true;
                sc.save_index(ctx, scope);
            }
        }
        found
    })
}

/// Forgets everything at once (memory, leaderboards, the list of scopes).
/// Returns how many records there were, and the player records still in the
/// store, by scope, for the caller to remove a batch at a time
/// ([`remove_records`]): until then they read as missing, and those of
/// everyone in `online` are removed right away.
pub fn wipe(ctx: &Ctx, online: &HashSet<u64>) -> (usize, Vec<(String, Vec<u64>)>) {
    let mut n = 0;
    let mut left = Vec::new();
    for scope in scopes(ctx) {
        let (had, rest) = wipe_scope(ctx, &scope, online);
        n += had;
        left.push((scope, rest));
    }
    with(|cache| {
        cache.known = Some(HashSet::new());
        cache.known_unreadable = false;
        ctx.store().remove(K_SCOPES);
    });
    (n, left)
}

/// [`wipe`] for one scope: its memory and leaderboard go, and it leaves the
/// list of scopes. Returns how many players it had, and the records still in
/// the store (every player of the scope but those in `online`) for
/// [`remove_records`], which must be called with `last` once they are all
/// removed (unless none are left).
pub fn wipe_scope(ctx: &Ctx, scope: &str, online: &HashSet<u64>) -> (usize, Vec<u64>) {
    with(|cache| {
        let mut sc = cache.scopes.remove(scope).unwrap_or_default();
        // The leaderboard has every saved record (brought up to date with the unsaved ones).
        let mut sids: Vec<u64> = sc.index(ctx, scope).iter().map(|e| e.0).collect();
        let had = sids.len();
        sids.retain(|sid| {
            if online.contains(sid) {
                ctx.store().remove(&key(scope, *sid));
                false
            } else {
                true
            }
        });
        ctx.store().remove(&index_key(scope));
        // An empty leaderboard, so nothing reads the old one; the old records
        // read as missing (with those of a reset still being removed).
        let mut fresh = Scope { index: Some(Vec::new()), doomed: std::mem::take(&mut sc.doomed), resets: sc.resets, ..Default::default() };
        if !sids.is_empty() {
            fresh.doomed.extend(sids.iter().copied());
            fresh.resets += 1;
        }
        if fresh.resets > 0 {
            cache.scopes.insert(scope.to_string(), fresh);
        }
        if known_scopes(ctx, cache).remove(scope) {
            save_scopes(ctx, cache);
        }
        (had, sids)
    })
}

/// Removes these players' records of a scope from the store (a batch of what
/// [`wipe_scope`] returned; `last` with the last batch): those still waiting
/// since the reset, as a player who played since has a new record. If the
/// plugin reloaded since, memory doesn't know which wait: all of them.
pub fn remove_records(ctx: &Ctx, scope: &str, sids: &[u64], last: bool) {
    with(|cache| {
        let mut sc = cache.scopes.get_mut(scope).filter(|sc| sc.resets > 0);
        for sid in sids {
            if sc.as_mut().is_none_or(|sc| sc.doomed.remove(sid)) {
                ctx.store().remove(&key(scope, *sid));
            }
        }
        if last && let Some(sc) = sc {
            sc.resets -= 1;
        }
    });
}

/// Every record of a scope (from the store, with unsaved changes), best first.
/// Reads the whole scope: for exports, not for game events.
pub fn all(ctx: &Ctx, scope: &str) -> Vec<(u64, Stats)> {
    with(|cache| {
        let sc = cache.scopes.entry(scope.into()).or_default();
        let sids: Vec<u64> = sc.index(ctx, scope).iter().map(|e| e.0).collect();
        sids.into_iter().filter_map(|sid| sc.stats.get(&sid).cloned().or_else(|| ctx.store().get(&key(scope, sid))).map(|s| (sid, s))).collect()
    })
}

/// Writes records into a scope (replacing those players' stats), straight to
/// the store, with the leaderboard.
pub fn put_records(ctx: &Ctx, scope: &str, records: Vec<(u64, Stats)>) {
    if records.is_empty() {
        return;
    }
    with(|cache| {
        let sc = cache.scopes.entry(scope.into()).or_default();
        for (sid, s) in records.into_iter().filter(|(sid, _)| *sid != 0) {
            store_set(ctx, &key(scope, sid), &s);
            if let Some(cached) = sc.stats.get_mut(&sid) {
                *cached = s;
            } else {
                // Only so the leaderboard picks it up; dropped at the next flush.
                sc.stats.insert(sid, s);
            }
            sc.dirty.remove(&sid);
            sc.stale.insert(sid);
            // Imported after a reset of the scope: no longer one to remove.
            sc.doomed.remove(&sid);
            sc.unreadable.remove(&sid);
        }
        sc.save_index(ctx, scope);
        if known_scopes(ctx, cache).insert(scope.to_string()) {
            save_scopes(ctx, cache);
        }
    });
}

// ---------------------------------------------------------------------------
// Export / import (JSON)
// ---------------------------------------------------------------------------

/// An export file: `data/exports/<scope>-<time>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub version: u32,
    pub scope: String,
    pub exported_at: u64,
    pub players: Vec<ExportedPlayer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExportedPlayer {
    /// SteamID64 as text (JSON numbers lose precision in many tools).
    pub steamid: String,
    #[serde(flatten)]
    pub stats: Stats,
}

pub fn export(ctx: &Ctx, scope: &str) -> Export {
    Export {
        version: 1,
        scope: scope.into(),
        exported_at: unix_now(),
        players: all(ctx, scope).into_iter().map(|(sid, stats)| ExportedPlayer { steamid: sid.to_string(), stats }).collect(),
    }
}

impl Export {
    /// The records, without unreadable SteamIDs.
    pub fn records(self) -> Vec<(u64, Stats)> {
        self.players.into_iter().filter_map(|p| p.steamid.trim().parse::<u64>().ok().filter(|s| *s != 0).map(|sid| (sid, p.stats))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, points: i64) -> RankDef {
        RankDef { id: id.into(), points, name: String::new(), tag: String::new(), color: String::new() }
    }

    #[test]
    fn elo() {
        assert!((elo_expected(1000, 1000) - 0.5).abs() < 1e-9);
        assert_eq!(elo_delta(24.0, 1000, 1000), 12);
        // Beating someone much stronger is worth more than beating someone weaker.
        assert!(elo_delta(24.0, 1000, 1400) > 20);
        assert_eq!(elo_delta(24.0, 1400, 1000), 2);
        // Always at least a point; nothing with k = 0.
        assert_eq!(elo_delta(24.0, 3000, 0), 1);
        assert_eq!(elo_delta(0.0, 1000, 1000), 0);
        // The two sides add up to k.
        let (a, b) = (1100, 950);
        assert!((elo_expected(a, b) + elo_expected(b, a) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn levels() {
        let ranks = [r("a", 0), r("b", 100), r("c", 250)];
        assert_eq!(level(&ranks, 0, 0, 0), Some(0));
        assert_eq!(level(&ranks, 99, 0, 0), Some(0));
        assert_eq!(level(&ranks, 100, 0, 0), Some(1));
        assert_eq!(level(&ranks, 10_000, 0, 0), Some(2));
        assert_eq!(level(&ranks, -5, 0, 0), None, "below the lowest rank");
        assert_eq!(level(&ranks, 300, 4, 5), None, "not enough kills yet");
        assert_eq!(level(&ranks, 300, 5, 5), Some(2));
        assert_eq!(level(&[], 300, 5, 0), None);
    }

    #[test]
    fn ratios() {
        let s = Stats { kills: 10, deaths: 4, headshots: 3, ..Default::default() };
        assert_eq!(s.hs_percent(), 30);
        assert_eq!(Stats::default().hs_percent(), 0);
    }

    #[test]
    fn leaderboard_order() {
        let mut v = vec![(3, 100, 1), (1, 200, 0), (2, 100, 5), (4, 100, 5)];
        sort(&mut v);
        assert_eq!(v.iter().map(|e| e.0).collect::<Vec<_>>(), [1, 2, 4, 3], "points, then kills, then steamid");
    }

    #[test]
    fn scope_names() {
        assert_eq!(clean_scope("De_Dust2"), "de_dust2");
        assert_eq!(clean_scope("p:x y/z"), "p_x_y_z");
        assert_eq!(clean_scope("  "), "global");
    }

    #[test]
    fn scopes_from_settings() {
        let mut c = config::Settings::default();
        let no_mode = || None;
        let retakes = || Some("Retakes".to_string());
        assert_eq!(scope_for(&c, "de_dust2", retakes), "global", "global ignores modes");
        c.scope = "per_map".into();
        assert_eq!(scope_for(&c, "workshop/123/De_Vertigo", no_mode), "de_vertigo");
        assert_eq!(scope_for(&c, "", no_mode), "global");
        c.scope = "mode".into();
        assert_eq!(scope_for(&c, "de_dust2", retakes), "retakes");
        assert_eq!(scope_for(&c, "de_dust2", no_mode), "global", "no mode running");
        c.scope_name = "Arena".into();
        assert_eq!(scope_for(&c, "de_dust2", retakes), "arena", "scope_name wins");
    }

    #[test]
    fn records_survive_versions() {
        // An older record without the newer fields still reads.
        #[derive(Serialize)]
        struct Old {
            name: &'static str,
            points: i64,
            kills: u32,
        }
        let bytes = rmp_serde::to_vec_named(&Old { name: "a", points: 1200, kills: 3 }).unwrap();
        let s: Stats = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!((s.points, s.kills, s.deaths), (1200, 3, 0));
    }

    /// The export file admins keep and import: its field names are a contract.
    #[test]
    fn export_files_read() {
        let file = r#"{"version": 1, "scope": "global", "exported_at": 5, "players": [{"steamid": "76561198000000001", "name": "a", "points": 1200, "kills": 3, "last_seen": 9}]}"#;
        let e: Export = serde_json::from_str(file).unwrap();
        let want = Stats { name: "a".into(), points: 1200, kills: 3, last_seen: 9, ..Default::default() };
        assert_eq!(e.records(), vec![(76561198000000001, want)]);
    }
}
