//! Leaderboards: a [`Board`] keeps one score per player in the plugin's store
//! and their order in memory.
//!
//! ```ignore
//! static CREDITS: Board = Board::new("credits");
//! static TIMES: Board = Board::lowest("times");          // the lowest score is the best
//!
//! CREDITS.add(ctx, p.steamid(), 50)?;                    // the new score
//! TIMES.improve(ctx, p.steamid(), ticks)?;               // kept only if it is better
//! for r in CREDITS.page(ctx, 0, 10) { /* r.place, r.name, r.score */ }
//! let place = CREDITS.place(ctx, p.steamid());
//! ```
//!
//! Every score is its own key in `ctx.store()` (`board:<name>:<steamid>`), so
//! a change writes one small line. The order is worked out the first time it
//! is asked for, from the store, and then kept up to date. Bots (steamid 0)
//! have no score.
//!
//! [`Ranking`] is that order alone, for plugins that keep their records
//! themselves (ranks does).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::{Ctx, Result};

/// Players in order, best first: the highest score, then the lowest steamid.
/// Changing a score is a map insert; the list is sorted again when it is read.
#[derive(Debug, Clone)]
pub struct Ranking<S> {
    list: Vec<(u64, S)>,
    /// Changed since `list` was last sorted.
    changed: HashMap<u64, S>,
}

impl<S> Default for Ranking<S> {
    fn default() -> Self {
        Ranking { list: Vec::new(), changed: HashMap::new() }
    }
}

impl<S: Ord + Copy> Ranking<S> {
    /// From players and their scores, in any order; one listed twice keeps the last.
    pub fn new(scores: impl IntoIterator<Item = (u64, S)>) -> Ranking<S> {
        Ranking { list: Vec::new(), changed: scores.into_iter().collect() }
    }

    pub fn set(&mut self, steamid: u64, score: S) {
        self.changed.insert(steamid, score);
    }

    /// Takes a player out; false if they weren't in it.
    pub fn remove(&mut self, steamid: u64) -> bool {
        let changed = self.changed.remove(&steamid).is_some();
        let at = self.list.iter().position(|e| e.0 == steamid);
        if let Some(i) = at {
            self.list.remove(i);
        }
        changed || at.is_some()
    }

    /// Everyone, best first.
    pub fn list(&mut self) -> &[(u64, S)] {
        if !self.changed.is_empty() {
            for (id, score) in &mut self.list {
                if let Some(new) = self.changed.remove(id) {
                    *score = new;
                }
            }
            self.list.extend(self.changed.drain());
            // Not the unstable sort: this one is fast on a list that is nearly in order.
            self.list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        &self.list
    }

    /// A player's place (1 = the best).
    pub fn place(&mut self, steamid: u64) -> Option<u32> {
        self.list().iter().position(|e| e.0 == steamid).map(|i| i as u32 + 1)
    }
}

/// One line of a [`Board`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    /// 1 = the best.
    pub place: u32,
    pub steamid: u64,
    /// The name they last had here ("" if they were never on the server when their score changed).
    pub name: String,
    pub score: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    name: String,
    score: i64,
}

/// A leaderboard kept in the plugin's store (see the module). Make one
/// `static` per board: its name says where the scores are.
#[derive(Debug, Clone, Copy)]
pub struct Board {
    name: &'static str,
    lowest: bool,
}

/// The order of the boards used since the plugin loaded, by name.
static ORDERS: Mutex<Option<HashMap<&'static str, Ranking<i64>>>> = Mutex::new(None);

/// Starts without any (a test server, unlike a reload, keeps statics).
#[cfg(feature = "testing")]
pub(crate) fn reset() {
    *ORDERS.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// A name with `:` could read another board's scores: a `static` with one doesn't compile.
const fn check_name(name: &str) {
    let bytes = name.as_bytes();
    assert!(!bytes.is_empty(), "a board needs a name");
    let mut i = 0;
    while i < bytes.len() {
        assert!(bytes[i] != b':', "a board's name can't have a ':'");
        i += 1;
    }
}

impl Board {
    /// The highest score is the best.
    pub const fn new(name: &'static str) -> Board {
        check_name(name);
        Board { name, lowest: false }
    }

    /// The lowest score is the best (times, attempts).
    pub const fn lowest(name: &'static str) -> Board {
        check_name(name);
        Board { name, lowest: true }
    }

    fn prefix(&self) -> String {
        format!("board:{}:", self.name)
    }

    fn key(&self, steamid: u64) -> String {
        format!("board:{}:{steamid}", self.name)
    }

    /// A score as [`Ranking`] orders it (higher is better), and back.
    fn order(&self, score: i64) -> i64 {
        if self.lowest { !score } else { score }
    }

    fn with<R>(&self, ctx: &Ctx, f: impl FnOnce(&mut Ranking<i64>) -> R) -> R {
        let mut orders = ORDERS.lock().unwrap_or_else(|p| p.into_inner());
        let ranking = orders.get_or_insert_with(HashMap::new).entry(self.name).or_insert_with(|| {
            let prefix = self.prefix();
            let records = ctx.store().entries::<Record>(&prefix);
            Ranking::new(records.into_iter().filter_map(|(k, r)| Some((k[prefix.len()..].parse().ok()?, self.order(r.score)))))
        });
        f(ranking)
    }

    /// Changes a player's record with `f` (`None`: they have none yet), which
    /// says the new score, or `None` to leave it. Returns the score they have after.
    fn change(&self, ctx: &Ctx, steamid: u64, f: impl FnOnce(Option<i64>) -> Option<i64>) -> Result<Option<i64>> {
        if steamid == 0 {
            return Ok(None);
        }
        let key = self.key(steamid);
        // An `Err` (another version wrote it) is passed on: never saved over.
        let old: Option<Record> = ctx.store().try_get(&key)?;
        let Some(score) = f(old.as_ref().map(|r| r.score)) else { return Ok(old.map(|r| r.score)) };
        let name = ctx.player_by_steamid(steamid).map(|p| p.name()).or_else(|| old.as_ref().map(|r| r.name.clone())).unwrap_or_default();
        let new = Record { name, score };
        if old.as_ref() != Some(&new) {
            ctx.store().set(&key, &new)?;
            self.with(ctx, |r| r.set(steamid, self.order(score)));
        }
        Ok(Some(score))
    }

    /// Sets a player's score.
    pub fn set(&self, ctx: &Ctx, steamid: u64, score: i64) -> Result<()> {
        self.change(ctx, steamid, |_| Some(score)).map(|_| ())
    }

    /// Adds to a player's score (from 0 if they have none); the new score.
    pub fn add(&self, ctx: &Ctx, steamid: u64, by: i64) -> Result<i64> {
        Ok(self.change(ctx, steamid, |old| Some(old.unwrap_or(0).saturating_add(by)))?.unwrap_or(0))
    }

    /// Sets a player's score only if it is their first or better than the one
    /// they have; true if it was.
    pub fn improve(&self, ctx: &Ctx, steamid: u64, score: i64) -> Result<bool> {
        let mut better = false;
        self.change(ctx, steamid, |old| {
            better = old.is_none_or(|old| self.order(score) > self.order(old));
            better.then_some(score)
        })?;
        Ok(better && steamid != 0)
    }

    /// A player's score.
    pub fn get(&self, ctx: &Ctx, steamid: u64) -> Option<i64> {
        ctx.store().get::<Record>(&self.key(steamid)).map(|r| r.score)
    }

    /// A player's place (1 = the best).
    pub fn place(&self, ctx: &Ctx, steamid: u64) -> Option<u32> {
        self.with(ctx, |r| r.place(steamid))
    }

    /// How many players have a score.
    pub fn len(&self, ctx: &Ctx) -> usize {
        self.with(ctx, |r| r.list().len())
    }

    pub fn is_empty(&self, ctx: &Ctx) -> bool {
        self.len(ctx) == 0
    }

    /// `count` players from place `offset` + 1 on, best first.
    pub fn page(&self, ctx: &Ctx, offset: usize, count: usize) -> Vec<Placed> {
        let page: Vec<(u64, i64)> = self.with(ctx, |r| r.list().iter().skip(offset).take(count).copied().collect());
        let line = |(i, (steamid, order)): (usize, (u64, i64))| Placed {
            place: (offset + i) as u32 + 1,
            steamid,
            name: ctx.store().get::<Record>(&self.key(steamid)).map(|r| r.name).unwrap_or_default(),
            score: self.order(order),
        };
        page.into_iter().enumerate().map(line).collect()
    }

    /// Takes a player off the board; false if they weren't on it.
    pub fn remove(&self, ctx: &Ctx, steamid: u64) -> bool {
        self.with(ctx, |r| r.remove(steamid));
        ctx.store().remove(&self.key(steamid))
    }

    /// Takes everyone off; returns how many there were. Each is one write: for
    /// a board of many thousands, not in the middle of a round.
    pub fn clear(&self, ctx: &Ctx) -> usize {
        let keys = ctx.store().keys(&self.prefix());
        for k in &keys {
            ctx.store().remove(k);
        }
        self.with(ctx, |r| *r = Ranking::default());
        keys.len()
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::testing::TestServer;

    static CREDITS: Board = Board::new("credits");
    static TIMES: Board = Board::lowest("times");

    #[test]
    fn ranking_order() {
        let mut r = Ranking::new([(3, (100, 1)), (1, (200, 0)), (2, (100, 5)), (4, (100, 5))]);
        assert_eq!(r.list().iter().map(|e| e.0).collect::<Vec<_>>(), [1, 2, 4, 3]);
        r.set(3, (300, 0));
        r.set(5, (0, 0));
        assert_eq!((r.place(3), r.place(5), r.place(9)), (Some(1), Some(5), None));
        assert!(r.remove(3) && !r.remove(3));
        r.set(6, (1, 1));
        assert!(r.remove(6), "not in the list yet");
        assert_eq!(r.list().iter().map(|e| e.0).collect::<Vec<_>>(), [1, 2, 4, 5]);
    }

    #[test]
    fn a_board() {
        let t = TestServer::start();
        let (a, b, bot) = (t.player("Ana"), t.player("Bob"), t.bot("Bot"));
        t.run(|ctx| {
            assert_eq!(CREDITS.add(ctx, a.steamid(), 50).unwrap(), 50);
            assert_eq!(CREDITS.add(ctx, b.steamid(), 80).unwrap(), 80);
            CREDITS.set(ctx, 7, 60).unwrap();
            assert_eq!(CREDITS.add(ctx, bot.steamid(), 5).unwrap(), 0, "bots have none");
            let line = |r: &Placed| (r.place, r.name.clone(), r.score);
            let page = CREDITS.page(ctx, 0, 10);
            assert_eq!(page.iter().map(line).collect::<Vec<_>>(), [(1, "Bob".into(), 80), (2, "".into(), 60), (3, "Ana".into(), 50)]);
            CREDITS.add(ctx, a.steamid(), 100).unwrap();
            assert_eq!((CREDITS.place(ctx, a.steamid()), CREDITS.get(ctx, a.steamid())), (Some(1), Some(150)));
            assert_eq!(CREDITS.page(ctx, 1, 1).iter().map(line).collect::<Vec<_>>(), [(2, "Bob".into(), 80)]);
            // As after a reload: the order comes from the store again.
            reset();
            assert_eq!((CREDITS.len(ctx), CREDITS.place(ctx, 7)), (3, Some(3)));
            assert!(CREDITS.remove(ctx, 7) && !CREDITS.remove(ctx, 7));
            assert_eq!((CREDITS.clear(ctx), CREDITS.len(ctx), CREDITS.get(ctx, a.steamid())), (2, 0, None));
        });
    }

    #[test]
    fn the_lowest_score_first() {
        let t = TestServer::start();
        t.run(|ctx| {
            for (id, time) in [(1, 900), (2, 700)] {
                assert!(TIMES.improve(ctx, id, time).unwrap());
            }
            assert!(!TIMES.improve(ctx, 2, 800).unwrap());
            assert!(TIMES.improve(ctx, 1, 600).unwrap());
            assert_eq!(TIMES.page(ctx, 0, 5).iter().map(|r| (r.steamid, r.score)).collect::<Vec<_>>(), [(1, 600), (2, 700)]);
        });
    }

    #[test]
    fn a_score_another_version_wrote_stays() {
        let t = TestServer::start();
        t.run(|ctx| {
            ctx.store().set("board:credits:9", "text").unwrap();
            assert!(CREDITS.add(ctx, 9, 5).is_err());
            assert_eq!(ctx.store().get::<String>("board:credits:9").as_deref(), Some("text"));
            assert_eq!(CREDITS.len(ctx), 0);
        });
    }
}
