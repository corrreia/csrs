//! Team queue and balance, as pure functions over player ids (any stable
//! `u64`: SteamID64, or a per-slot key for players without one).
//!
//! - [`Queue`]: a first-come waiting list with a player limit.
//! - [`target_t`]: how many of `n` players play T for a `t:ct` ratio.
//! - [`balance`], [`scramble`], [`rotate`]: the team changes between rounds.
//!   `rotate` is the retakes rule (B3none / splewis retakes): when CT wins,
//!   its best players move to T; while T keeps winning, nobody moves, and a
//!   long enough T streak scrambles everyone.
//!
//! Nothing here touches the game: the caller reads the teams, calls these and
//! moves players.

use serde::{Deserialize, Serialize};

use super::rng::Rng;

/// A playing side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    T,
    Ct,
}

impl Side {
    /// The game's team number (2 = T, 3 = CT).
    pub fn team_num(self) -> u8 {
        match self {
            Side::T => 2,
            Side::Ct => 3,
        }
    }
    pub fn from_team_num(n: u8) -> Option<Side> {
        match n {
            2 => Some(Side::T),
            3 => Some(Side::Ct),
            _ => None,
        }
    }
    /// "t" / "ct" (also accepts "terrorist", "counterterrorist", "2", "3").
    pub fn parse(raw: &str) -> Option<Side> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "t" | "tr" | "terrorist" | "terrorists" | "2" => Some(Side::T),
            "ct" | "counterterrorist" | "counter-terrorist" | "counterterrorists" | "3" => Some(Side::Ct),
            _ => None,
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Side::T => "t",
            Side::Ct => "ct",
        }
    }
    pub fn other(self) -> Side {
        match self {
            Side::T => Side::Ct,
            Side::Ct => Side::T,
        }
    }
}

/// T:CT ratio (e.g. 4:5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ratio {
    pub t: u32,
    pub ct: u32,
}

/// Players on T for `n` players at `ratio`: rounded, and with two or more
/// players at least one on each side.
pub fn target_t(n: usize, ratio: Ratio) -> usize {
    if n == 0 {
        return 0;
    }
    let total = (ratio.t + ratio.ct).max(1) as f64;
    let raw = (n as f64 * f64::from(ratio.t) / total).round() as usize;
    if n >= 2 { raw.clamp(1, n - 1) } else { raw.min(1) }
}

/// The two teams, each in a stable order (who joined first).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Teams {
    pub t: Vec<u64>,
    pub ct: Vec<u64>,
}

impl Teams {
    pub fn len(&self) -> usize {
        self.t.len() + self.ct.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn side_of(&self, id: u64) -> Option<Side> {
        if self.t.contains(&id) {
            Some(Side::T)
        } else if self.ct.contains(&id) {
            Some(Side::Ct)
        } else {
            None
        }
    }
    pub fn all(&self) -> Vec<u64> {
        self.t.iter().chain(self.ct.iter()).copied().collect()
    }
    fn remove(&mut self, id: u64) {
        self.t.retain(|x| *x != id);
        self.ct.retain(|x| *x != id);
    }
}

/// A first-come waiting list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub ids: Vec<u64>,
}

impl Queue {
    /// Adds `id` at the end (if not already there). Its 1-based position.
    pub fn push(&mut self, id: u64) -> usize {
        if let Some(i) = self.ids.iter().position(|x| *x == id) {
            return i + 1;
        }
        self.ids.push(id);
        self.ids.len()
    }
    /// Puts `id` at the front (e.g. someone moved out of a full game).
    pub fn push_front(&mut self, id: u64) {
        self.ids.retain(|x| *x != id);
        self.ids.insert(0, id);
    }
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.ids.len();
        self.ids.retain(|x| *x != id);
        before != self.ids.len()
    }
    /// 1-based position of `id`.
    pub fn position(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|x| *x == id).map(|i| i + 1)
    }
    pub fn len(&self) -> usize {
        self.ids.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
    /// Drops ids that `keep` rejects (players who left).
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.ids.retain(|x| keep(*x));
    }
    /// Takes players from the front while fewer than `max` play. The ones taken, in order.
    pub fn take_free_seats(&mut self, playing: usize, max: usize) -> Vec<u64> {
        let free = max.saturating_sub(playing).min(self.ids.len());
        self.ids.drain(..free).collect()
    }
}

/// Moves players between sides until T has [`target_t`] of them. Newcomers
/// and anyone moved to CT go to the end; who moves is decided by `score`:
/// the best CTs move to T, the weakest Ts move to CT (ties: the one who
/// joined the side last).
pub fn balance(mut teams: Teams, ratio: Ratio, score: &dyn Fn(u64) -> i64) -> Teams {
    let target = target_t(teams.len(), ratio);
    while teams.t.len() > target {
        // Weakest T (latest on ties).
        let (i, _) = teams.t.iter().enumerate().min_by_key(|(i, id)| (score(**id), std::cmp::Reverse(*i))).expect("t not empty");
        let id = teams.t.remove(i);
        teams.ct.push(id);
    }
    while teams.t.len() < target && !teams.ct.is_empty() {
        // Best CT (earliest on ties).
        let (i, _) = teams.ct.iter().enumerate().max_by_key(|(i, id)| (score(**id), std::cmp::Reverse(*i))).expect("ct not empty");
        let id = teams.ct.remove(i);
        teams.t.push(id);
    }
    teams
}

/// Everyone shuffled into new teams at `ratio`.
pub fn scramble(ids: &[u64], ratio: Ratio, rng: &mut Rng) -> Teams {
    let mut all = ids.to_vec();
    rng.shuffle(&mut all);
    let target = target_t(all.len(), ratio);
    let ct = all.split_off(target);
    Teams { t: all, ct }
}

/// The streak of `side` after a round won by `winner` (None: a draw or no result, unchanged).
pub fn next_streak(streak: u32, side: Side, winner: Option<Side>) -> u32 {
    match winner {
        Some(w) if w == side => streak + 1,
        Some(_) => 0,
        None => streak,
    }
}

/// What [`rotate`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Same teams (newcomers and the balance aside).
    Kept,
    /// The winning side's best players moved to the other side.
    Promoted,
    /// Everyone shuffled.
    Scrambled,
}

/// Retakes rotation between rounds.
#[derive(Debug, Clone, Copy)]
pub struct Rotation {
    pub ratio: Ratio,
    /// The side that "defends" (T in retakes): its streak scrambles the teams,
    /// and the other side's winners are promoted to it.
    pub defenders: Side,
    /// Scramble once the defenders have won this many rounds in a row (0 = never).
    pub scramble_after: u32,
}

/// The teams for the next round.
///
/// - `current`: who played last round (players who left already removed).
/// - `newcomers`: players joining from the queue; they start as attackers.
/// - `winner`: last round's winner; `defender_streak`: the defenders' streak
///   *after* that round (see [`next_streak`]).
/// - `force_scramble`: an admin asked for it.
/// - `score`: last round's points per player (who gets promoted, who balances).
///
/// When the attackers win, their best players become the defenders (as many
/// as the defenders need) and everyone else attacks. When the defenders win,
/// winners stay where they are.
pub fn rotate(current: &Teams, newcomers: &[u64], winner: Option<Side>, defender_streak: u32, rot: &Rotation, force_scramble: bool, score: &dyn Fn(u64) -> i64, rng: &mut Rng) -> (Teams, Change) {
    let mut cur = current.clone();
    for id in newcomers {
        cur.remove(*id);
    }
    let (def, att) = match rot.defenders {
        Side::T => (cur.t.clone(), cur.ct.clone()),
        Side::Ct => (cur.ct.clone(), cur.t.clone()),
    };
    let build = |defenders: Vec<u64>, attackers: Vec<u64>| -> Teams {
        match rot.defenders {
            Side::T => Teams { t: defenders, ct: attackers },
            Side::Ct => Teams { t: attackers, ct: defenders },
        }
    };
    let total = cur.len() + newcomers.len();
    let want_def = match rot.defenders {
        Side::T => target_t(total, rot.ratio),
        Side::Ct => total - target_t(total, rot.ratio),
    };

    if force_scramble || (rot.scramble_after > 0 && defender_streak >= rot.scramble_after) {
        let mut all = cur.all();
        all.extend_from_slice(newcomers);
        return (scramble(&all, rot.ratio, rng), Change::Scrambled);
    }

    if winner == Some(rot.defenders.other()) && !att.is_empty() {
        // Best attackers first (earliest joined on ties).
        let mut ranked: Vec<(usize, u64)> = att.iter().copied().enumerate().collect();
        ranked.sort_by_key(|(i, id)| (std::cmp::Reverse(score(*id)), *i));
        let promoted: Vec<u64> = ranked.iter().take(want_def).map(|(_, id)| *id).collect();
        let mut attackers: Vec<u64> = att.iter().copied().filter(|id| !promoted.contains(id)).collect();
        attackers.extend(def.iter().copied());
        attackers.extend_from_slice(newcomers);
        let teams = balance(build(promoted, attackers), rot.ratio, score);
        return (teams, Change::Promoted);
    }

    let mut attackers = att;
    attackers.extend_from_slice(newcomers);
    (balance(build(def, attackers), rot.ratio, score), Change::Kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    const R45: Ratio = Ratio { t: 4, ct: 5 };
    const ROT: Rotation = Rotation { ratio: R45, defenders: Side::T, scramble_after: 3 };

    fn no_score(_: u64) -> i64 {
        0
    }

    #[test]
    fn ratio_targets() {
        let t: Vec<usize> = (0..=10).map(|n| target_t(n, R45)).collect();
        assert_eq!(t, vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4]);
        assert_eq!(target_t(2, Ratio { t: 0, ct: 1 }), 1, "always one on each side");
        assert_eq!(target_t(9, Ratio { t: 0, ct: 0 }), 1);
    }

    #[test]
    fn queue_fills_free_seats_in_order() {
        let mut q = Queue::default();
        assert_eq!(q.push(10), 1);
        assert_eq!(q.push(11), 2);
        assert_eq!(q.push(10), 1, "no duplicates");
        q.push(12);
        assert_eq!(q.take_free_seats(7, 9), vec![10, 11]);
        assert_eq!(q.position(12), Some(1));
        assert!(q.take_free_seats(9, 9).is_empty());
        q.push_front(99);
        assert_eq!(q.ids, vec![99, 12]);
        q.retain(|id| id != 99);
        assert_eq!(q.ids, vec![12]);
    }

    #[test]
    fn balance_moves_weakest_t_and_best_ct() {
        let score = |id: u64| id as i64;
        let b = balance(Teams { t: vec![1, 2, 3, 4], ct: vec![5] }, R45, &score);
        assert_eq!(b.t.len(), 2);
        assert_eq!(b.t, vec![3, 4], "the weakest Ts moved");
        let b = balance(Teams { t: vec![], ct: vec![1, 2, 3, 4, 5, 6, 7, 8, 9] }, R45, &score);
        assert_eq!(b.t, vec![9, 8, 7, 6]);
        assert_eq!(b.ct.len(), 5);
    }

    #[test]
    fn ct_win_promotes_best_cts() {
        let cur = Teams { t: vec![1, 2, 3, 4], ct: vec![5, 6, 7, 8, 9] };
        let score = |id: u64| match id {
            7 => 100,
            9 => 80,
            5 => 50,
            6 => 50,
            _ => 0,
        };
        let (n, c) = rotate(&cur, &[], Some(Side::Ct), 0, &ROT, false, &score, &mut Rng::new(1));
        assert_eq!(c, Change::Promoted);
        assert_eq!(n.t, vec![7, 9, 5, 6], "best first, earliest on ties");
        assert_eq!(n.ct, vec![8, 1, 2, 3, 4]);
    }

    #[test]
    fn t_win_keeps_teams_and_newcomers_attack() {
        let cur = Teams { t: vec![1, 2], ct: vec![3, 4] };
        let (n, c) = rotate(&cur, &[5], Some(Side::T), 1, &ROT, false, &no_score, &mut Rng::new(1));
        assert_eq!(c, Change::Kept);
        assert_eq!(n, Teams { t: vec![1, 2], ct: vec![3, 4, 5] });
        // A newcomer that tips the ratio: the best CT (earliest on ties) moves to T.
        let cur = Teams { t: vec![1, 2], ct: vec![3, 4, 5] };
        let (n, _) = rotate(&cur, &[6, 7], Some(Side::T), 1, &ROT, false, &no_score, &mut Rng::new(1));
        assert_eq!(n.t, vec![1, 2, 3]);
        assert_eq!(n.ct, vec![4, 5, 6, 7]);
    }

    #[test]
    fn t_streak_scrambles() {
        let cur = Teams { t: vec![1, 2, 3, 4], ct: vec![5, 6, 7, 8, 9] };
        let (n, c) = rotate(&cur, &[], Some(Side::T), 3, &ROT, false, &no_score, &mut Rng::new(5));
        assert_eq!(c, Change::Scrambled);
        assert_eq!((n.t.len(), n.ct.len()), (4, 5));
        let mut all = n.all();
        all.sort();
        assert_eq!(all, (1..=9).collect::<Vec<_>>());
        let (_, c) = rotate(&cur, &[], Some(Side::T), 2, &ROT, true, &no_score, &mut Rng::new(5));
        assert_eq!(c, Change::Scrambled, "an admin's scramble");
        let never = Rotation { scramble_after: 0, ..ROT };
        let (_, c) = rotate(&cur, &[], Some(Side::T), 50, &never, false, &no_score, &mut Rng::new(5));
        assert_eq!(c, Change::Kept);
    }

    #[test]
    fn streaks() {
        assert_eq!(next_streak(2, Side::T, Some(Side::T)), 3);
        assert_eq!(next_streak(2, Side::T, Some(Side::Ct)), 0);
        assert_eq!(next_streak(2, Side::T, None), 2);
    }

    #[test]
    fn first_round_from_nobody() {
        let (n, _) = rotate(&Teams::default(), &[1, 2, 3], None, 0, &ROT, false, &no_score, &mut Rng::new(1));
        assert_eq!(n, Teams { t: vec![1], ct: vec![2, 3] });
    }

    #[test]
    fn sides() {
        assert_eq!(Side::parse("CT"), Some(Side::Ct));
        assert_eq!(Side::parse("2"), Some(Side::T));
        assert_eq!(Side::parse("spec"), None);
        assert_eq!(Side::from_team_num(Side::Ct.team_num()), Some(Side::Ct));
    }
}
