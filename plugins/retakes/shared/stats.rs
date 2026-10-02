//! Player points and stats for a session (pure; the plugin feeds it game
//! events). Two scopes: the session totals and the current round's points
//! (cleared with [`Board::new_round`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Points per thing a player does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rules {
    pub kill: i64,
    pub headshot: i64,
    pub assist: i64,
    /// Teamkill (usually negative).
    pub teamkill: i64,
    /// The objective (defuse, plant...).
    pub objective: i64,
    pub round_win: i64,
}

/// One player's totals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub name: String,
    pub points: i64,
    pub kills: u32,
    pub deaths: u32,
    pub assists: u32,
    pub objectives: u32,
    pub rounds_won: u32,
}

/// Everyone's totals plus this round's points.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    pub lines: BTreeMap<u64, Line>,
    pub round: BTreeMap<u64, i64>,
}

impl Board {
    fn add(&mut self, id: u64, points: i64) {
        self.lines.entry(id).or_default().points += points;
        *self.round.entry(id).or_default() += points;
    }

    /// Remembers the name to show for `id`.
    pub fn name(&mut self, id: u64, name: &str) {
        let line = self.lines.entry(id).or_default();
        if line.name != name {
            line.name = name.to_string();
        }
    }

    /// A kill: `attacker` killed `victim` (None: the world, a fall...).
    /// `same_team`: a teamkill.
    pub fn kill(&mut self, r: &Rules, attacker: Option<u64>, victim: u64, assister: Option<u64>, headshot: bool, same_team: bool) {
        self.lines.entry(victim).or_default().deaths += 1;
        match attacker {
            Some(a) if a != victim && same_team => self.add(a, r.teamkill),
            Some(a) if a != victim => {
                self.lines.entry(a).or_default().kills += 1;
                self.add(a, r.kill + if headshot { r.headshot } else { 0 });
            }
            _ => {}
        }
        if let Some(s) = assister.filter(|s| Some(*s) != attacker && *s != victim && !same_team) {
            self.lines.entry(s).or_default().assists += 1;
            self.add(s, r.assist);
        }
    }

    pub fn objective(&mut self, r: &Rules, id: u64) {
        self.lines.entry(id).or_default().objectives += 1;
        self.add(id, r.objective);
    }

    pub fn round_won(&mut self, r: &Rules, ids: &[u64]) {
        for id in ids {
            self.lines.entry(*id).or_default().rounds_won += 1;
            self.add(*id, r.round_win);
        }
    }

    pub fn new_round(&mut self) {
        self.round.clear();
    }

    pub fn points(&self, id: u64) -> i64 {
        self.lines.get(&id).map(|l| l.points).unwrap_or(0)
    }

    pub fn round_points(&self, id: u64) -> i64 {
        self.round.get(&id).copied().unwrap_or(0)
    }

    /// Ids by points, best first (ties: more kills, then the lower id).
    pub fn ranking(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.lines.keys().copied().collect();
        ids.sort_by_key(|id| {
            let l = &self.lines[id];
            (std::cmp::Reverse(l.points), std::cmp::Reverse(l.kills), *id)
        });
        ids
    }

    /// (1-based rank, players ranked) of `id`, among `among` (e.g. who is online) if given.
    pub fn rank(&self, id: u64, among: Option<&[u64]>) -> Option<(usize, usize)> {
        let ranked: Vec<u64> = self.ranking().into_iter().filter(|x| among.is_none_or(|a| a.contains(x))).collect();
        ranked.iter().position(|x| *x == id).map(|i| (i + 1, ranked.len()))
    }

    pub fn get(&self, id: u64) -> Option<&Line> {
        self.lines.get(&id)
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.round.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rules = Rules { kill: 50, headshot: 10, assist: 25, teamkill: -50, objective: 100, round_win: 20 };

    #[test]
    fn kills_assists_and_rounds() {
        let mut b = Board::default();
        b.kill(&R, Some(1), 2, Some(3), true, false);
        b.kill(&R, Some(2), 1, None, false, false);
        b.kill(&R, Some(1), 4, None, false, true);
        b.kill(&R, None, 3, None, false, false);
        b.kill(&R, Some(3), 3, None, false, false);
        b.objective(&R, 3);
        b.round_won(&R, &[1, 3]);
        assert_eq!(b.points(1), 60 - 50 + 20);
        assert_eq!(b.points(2), 50);
        assert_eq!(b.points(3), 25 + 100 + 20);
        assert_eq!(b.get(3).unwrap().deaths, 2);
        assert_eq!(b.get(1).unwrap().kills, 1, "teamkills aren't kills");
        assert_eq!(b.round_points(3), 145);
        assert_eq!(b.ranking(), vec![3, 2, 1, 4]);
        assert_eq!(b.rank(1, None), Some((3, 4)));
        assert_eq!(b.rank(1, Some(&[1, 2])), Some((2, 2)));
        assert_eq!(b.rank(9, None), None);
        b.new_round();
        assert_eq!(b.round_points(3), 0);
        assert_eq!(b.points(3), 145);
    }
}
