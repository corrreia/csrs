//! Kills, deaths, headshots and streaks for a session (a deathmatch, a game
//! of GunGame...), and the numbers shown from them, computed one way for every
//! plugin: [`hs_percent`] (rounded) and [`kd`].
//!
//! - [`Session`]: each player's [`Stats`] by [`crate::teams::stable_key`],
//!   kept in the plugin's kv (it survives hot reloads): [`Session::load`],
//!   [`Session::save`]; [`Session::kill`] / [`Session::death`] return the
//!   streak reached / ended; [`Session::top`] / [`Session::rank`] are the
//!   leaderboard.
//! - [`milestone`]: whether a streak is worth announcing.
//!
//! ```ignore
//! let mut s = stats::Session::load(ctx, "stats");
//! let streak = s.kill(teams::stable_key(killer), &killer.name(), ev.headshot());
//! s.death(teams::stable_key(victim), &victim.name());
//! s.save(ctx, "stats");
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Ctx;

/// Share of kills that were headshots, 0-100, rounded to the nearest (0 without kills).
pub fn hs_percent(headshots: u32, kills: u32) -> u32 {
    if kills == 0 { 0 } else { ((u64::from(headshots) * 100 + u64::from(kills) / 2) / u64::from(kills)) as u32 }
}

/// Kills per death (the kills when there are no deaths).
pub fn kd(kills: u32, deaths: u32) -> f64 {
    f64::from(kills) / f64::from(deaths.max(1))
}

/// [`kd`] with two decimals ("1.50").
pub fn kd_text(kills: u32, deaths: u32) -> String {
    format!("{:.2}", kd(kills, deaths))
}

/// One player's numbers this session.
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
    pub fn hs_percent(&self) -> u32 {
        hs_percent(self.headshots, self.kills)
    }

    /// [`kd_text`].
    pub fn kd(&self) -> String {
        kd_text(self.kills, self.deaths)
    }
}

/// Everyone's stats this session, by player key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub players: BTreeMap<u64, Stats>,
}

impl Session {
    /// The session kept under `kv_key` (empty if there is none).
    pub fn load(ctx: &Ctx, kv_key: &str) -> Session {
        ctx.kv().get(kv_key).unwrap_or_default()
    }

    pub fn save(&self, ctx: &Ctx, kv_key: &str) {
        if let Err(e) = ctx.kv().set(kv_key, self) {
            crate::warn!("stats not kept: {}", e.message());
        }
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

    /// One rounding rule: to the nearest whole percent.
    #[test]
    fn percentages_round() {
        assert_eq!(hs_percent(1, 3), 33);
        assert_eq!(hs_percent(2, 3), 67);
        assert_eq!(hs_percent(1, 8), 13);
        assert_eq!(hs_percent(5, 5), 100);
        assert_eq!(hs_percent(3, 0), 0);
        assert_eq!(kd_text(3, 2), "1.50");
        assert_eq!(kd_text(3, 0), "3.00");
        assert_eq!(kd(u32::MAX, 1), f64::from(u32::MAX));
        assert_eq!(hs_percent(u32::MAX, u32::MAX), 100, "no overflow");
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
