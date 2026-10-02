//! Player ratings (Elo) and win/loss records, kept in the plugin store.
//!
//! Self-contained (depends only on the csrs SDK), so it can move into a
//! shared library plugin (ranks, arena, duels, retakes all keep "a number per
//! player and a leaderboard").
//!
//! API:
//! - [`expected`]`(ra, rb)`, [`elo`]`(ra, rb, score_a, k) -> (ra', rb')`: pure.
//! - [`Record`]: name, rating, wins, losses, best (lowest) rank, last seen.
//! - [`Book`]`{ key, start }`: all records under one store key: `load`,
//!   `save`, `get`, `reset`; [`leaderboard`] and [`position`] on a loaded map.

use std::collections::BTreeMap;

use csrs::prelude::*;

/// Chance that a player rated `ra` beats one rated `rb` (0..1).
pub fn expected(ra: f64, rb: f64) -> f64 {
    1.0 / (1.0 + 10f64.powf((rb - ra) / 400.0))
}

/// New ratings after a game: `score_a` is 1 (a won), 0 (b won) or 0.5 (draw).
pub fn elo(ra: f64, rb: f64, score_a: f64, k: f64) -> (f64, f64) {
    let ea = expected(ra, rb);
    let delta = k * (score_a - ea);
    (ra + delta, rb - delta)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub name: String,
    pub rating: f64,
    pub wins: u32,
    pub losses: u32,
    /// Best rank reached (1 = top), 0 = none yet.
    pub best: u32,
    /// Unix seconds.
    pub last_seen: u64,
}

impl Default for Record {
    fn default() -> Self {
        Record { name: String::new(), rating: 1000.0, wins: 0, losses: 0, best: 0, last_seen: 0 }
    }
}

impl Record {
    pub fn fresh(name: &str, start: f64) -> Record {
        Record { name: name.to_string(), rating: start, ..Record::default() }
    }
    /// Notes a rank reached this round.
    pub fn reached(&mut self, rank: u32) {
        if rank > 0 && (self.best == 0 || rank < self.best) {
            self.best = rank;
        }
    }
}

/// Every record under one store key.
pub struct Book {
    pub key: &'static str,
    pub start: f64,
}

impl Book {
    pub fn load(&self, ctx: &Ctx) -> BTreeMap<u64, Record> {
        ctx.store().get(self.key).unwrap_or_default()
    }
    pub fn save(&self, ctx: &Ctx, all: &BTreeMap<u64, Record>) -> Result<()> {
        ctx.store().set(self.key, all)
    }
    /// One player's record (a fresh one if they have none).
    pub fn get(&self, ctx: &Ctx, id: u64, name: &str) -> Record {
        self.load(ctx).remove(&id).unwrap_or_else(|| Record::fresh(name, self.start))
    }
    /// Forgets everyone; returns how many records there were.
    pub fn reset(&self, ctx: &Ctx) -> usize {
        let n = self.load(ctx).len();
        ctx.store().remove(self.key);
        n
    }
}

/// Records by rating, best first (ties: more wins, then id).
pub fn leaderboard(all: &BTreeMap<u64, Record>) -> Vec<(u64, &Record)> {
    let mut v: Vec<(u64, &Record)> = all.iter().map(|(k, r)| (*k, r)).collect();
    v.sort_by(|a, b| b.1.rating.total_cmp(&a.1.rating).then(b.1.wins.cmp(&a.1.wins)).then(a.0.cmp(&b.0)));
    v
}

/// 1-based place of `id` on the leaderboard.
pub fn position(all: &BTreeMap<u64, Record>, id: u64) -> Option<usize> {
    leaderboard(all).iter().position(|e| e.0 == id).map(|i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elo_moves_points() {
        assert!((expected(1000.0, 1000.0) - 0.5).abs() < 1e-9);
        let (a, b) = elo(1000.0, 1000.0, 1.0, 32.0);
        assert!((a - 1016.0).abs() < 1e-9 && (b - 984.0).abs() < 1e-9);
        // Beating a much stronger player is worth more than beating a weaker one.
        let up = elo(1000.0, 1400.0, 1.0, 32.0).0 - 1000.0;
        let down = elo(1400.0, 1000.0, 1.0, 32.0).0 - 1400.0;
        assert!(up > 25.0 && down < 5.0, "{up} {down}");
        // Points are conserved, and a draw between equals changes nothing.
        let (a, b) = elo(1234.0, 987.0, 0.0, 24.0);
        assert!((a + b - 2221.0).abs() < 1e-9);
        assert_eq!(elo(1000.0, 1000.0, 0.5, 32.0), (1000.0, 1000.0));
    }

    #[test]
    fn board_order() {
        let mut all = BTreeMap::new();
        all.insert(1, Record { rating: 1100.0, ..Record::fresh("a", 1000.0) });
        all.insert(2, Record { rating: 1200.0, ..Record::fresh("b", 1000.0) });
        all.insert(3, Record { rating: 1100.0, wins: 5, ..Record::fresh("c", 1000.0) });
        let ids: Vec<u64> = leaderboard(&all).iter().map(|e| e.0).collect();
        assert_eq!(ids, vec![2, 3, 1]);
        assert_eq!(position(&all, 1), Some(3));
        assert_eq!(position(&all, 9), None);
        let mut r = Record::default();
        r.reached(4);
        r.reached(7);
        r.reached(2);
        assert_eq!(r.best, 2);
    }

    #[test]
    fn book_in_the_store() {
        let t = csrs::testing::TestServer::start();
        let book = Book { key: "test_ratings", start: 1500.0 };
        t.run(|ctx| {
            assert_eq!(book.get(ctx, 7, "x").rating, 1500.0);
            let mut all = book.load(ctx);
            all.insert(7, Record::fresh("x", 1600.0));
            book.save(ctx, &all).unwrap();
            assert_eq!(book.get(ctx, 7, "x").rating, 1600.0);
            assert_eq!(book.reset(ctx), 1);
            assert!(book.load(ctx).is_empty());
        });
    }
}
