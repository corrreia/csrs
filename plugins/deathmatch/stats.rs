//! Session player stats, self-contained (no dependence on the rest of the
//! plugin) so it can move into a shared library plugin: deathmatch, gungame,
//! arena and ranks all count kills, deaths, headshots and streaks.
//!
//! - [`Session`]: stats per player key since the session started, kept in
//!   kv (survives hot reloads): [`Session::load`], [`Session::save`].
//! - [`Session::kill`] / [`Session::death`]: record one, returning the
//!   streak reached / ended.
//! - [`Session::top`] / [`Session::rank`]: the leaderboard.
//! - [`milestone`]: whether a streak is worth announcing.
//! - [`key`]: a stable key per player (SteamID, or the slot for bots).

use std::collections::BTreeMap;

use csrs::prelude::*;

/// One player's numbers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub name: String,
    pub kills: u32,
    pub deaths: u32,
    pub headshots: u32,
    pub streak: u32,
    pub best_streak: u32,
}

impl Stats {
    /// Headshot percentage of kills (0 without kills).
    pub fn hs_percent(&self) -> u32 {
        if self.kills == 0 { 0 } else { (self.headshots * 100 + self.kills / 2) / self.kills }
    }
    /// Kills per death, two decimals ("1.50"; kills when no deaths).
    pub fn kd(&self) -> String {
        format!("{:.2}", self.kills as f32 / self.deaths.max(1) as f32)
    }
}

/// Everyone's stats this session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub players: BTreeMap<u64, Stats>,
}

/// A stable key: the SteamID64, or one per slot for bots and unvalidated players.
pub fn key(p: Player) -> u64 {
    match p.steamid() {
        0 => u64::MAX - p.slot as u64,
        s => s,
    }
}

impl Session {
    pub fn load(ctx: &Ctx, kv_key: &str) -> Session {
        ctx.kv().get(kv_key).unwrap_or_default()
    }
    pub fn save(&self, ctx: &Ctx, kv_key: &str) {
        let _ = ctx.kv().set(kv_key, self);
    }

    fn entry(&mut self, who: u64, name: &str) -> &mut Stats {
        let s = self.players.entry(who).or_default();
        if !name.is_empty() {
            s.name = name.to_string();
        }
        s
    }

    /// A kill; returns the killer's streak now.
    pub fn kill(&mut self, killer: u64, name: &str, headshot: bool) -> u32 {
        let s = self.entry(killer, name);
        s.kills += 1;
        if headshot {
            s.headshots += 1;
        }
        s.streak += 1;
        s.best_streak = s.best_streak.max(s.streak);
        s.streak
    }

    /// A death; returns the streak it ended.
    pub fn death(&mut self, victim: u64, name: &str) -> u32 {
        let s = self.entry(victim, name);
        s.deaths += 1;
        std::mem::take(&mut s.streak)
    }

    pub fn get(&self, who: u64) -> Option<&Stats> {
        self.players.get(&who)
    }

    /// Best first: most kills, then fewest deaths, then most headshots.
    pub fn top(&self, n: usize) -> Vec<(u64, &Stats)> {
        let mut v: Vec<(u64, &Stats)> = self.players.iter().map(|(k, s)| (*k, s)).collect();
        v.sort_by(|a, b| b.1.kills.cmp(&a.1.kills).then(a.1.deaths.cmp(&b.1.deaths)).then(b.1.headshots.cmp(&a.1.headshots)).then(a.0.cmp(&b.0)));
        v.truncate(n);
        v
    }

    /// 1-based place on the leaderboard.
    pub fn rank(&self, who: u64) -> Option<usize> {
        self.top(usize::MAX).iter().position(|(k, _)| *k == who).map(|i| i + 1)
    }
}

/// True if `streak` is in `at`, or (past the last of them) a multiple of
/// `every` beyond it (`every` 0 = no repeats).
pub fn milestone(streak: u32, at: &[u32], every: u32) -> bool {
    if streak == 0 {
        return false;
    }
    if at.contains(&streak) {
        return true;
    }
    let last = at.iter().copied().max().unwrap_or(0);
    every > 0 && streak > last && (streak - last) % every == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaks() {
        let mut s = Session::default();
        assert_eq!(s.kill(1, "A", true), 1);
        assert_eq!(s.kill(1, "A", false), 2);
        assert_eq!(s.kill(1, "A", false), 3);
        assert_eq!(s.death(1, ""), 3);
        assert_eq!(s.kill(1, "A2", false), 1);
        let a = s.get(1).unwrap();
        assert_eq!((a.kills, a.deaths, a.headshots, a.streak, a.best_streak), (4, 1, 1, 1, 3));
        assert_eq!(a.name, "A2");
        assert_eq!(a.hs_percent(), 25);
        assert_eq!(a.kd(), "4.00");
        assert_eq!(Stats::default().hs_percent(), 0);
    }

    #[test]
    fn leaderboard() {
        let mut s = Session::default();
        s.kill(1, "A", false);
        s.kill(2, "B", false);
        s.kill(2, "B", false);
        s.kill(3, "C", false);
        s.death(3, "C");
        let top: Vec<u64> = s.top(10).into_iter().map(|e| e.0).collect();
        assert_eq!(top, vec![2, 1, 3]);
        assert_eq!(s.rank(3), Some(3));
        assert_eq!(s.rank(9), None);
        assert_eq!(s.top(1).len(), 1);
    }

    #[test]
    fn milestones() {
        let at = [3, 5, 10];
        assert!(!milestone(2, &at, 5));
        assert!(milestone(3, &at, 5));
        assert!(milestone(10, &at, 5));
        assert!(!milestone(12, &at, 5));
        assert!(milestone(15, &at, 5));
        assert!(milestone(20, &at, 5));
        assert!(!milestone(15, &at, 0));
        assert!(!milestone(0, &[], 1));
        assert!(milestone(1, &[], 1));
    }
}
