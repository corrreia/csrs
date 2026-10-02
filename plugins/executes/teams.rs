//! Team queue and balance for round-based modes where one side attacks and the
//! other defends (executes, retakes): who plays, who waits, and which side
//! everyone is on next round.
//!
//! Self-contained (serde only, no game access): pure functions over player
//! keys (`K`, e.g. a slot number), so it can move into a shared library
//! plugin. The caller maps keys to players and applies the result.
//!
//! - [`Roster`]: players who play this round and the waiting queue (with
//!   priority places), [`Roster::fill`] seats the queue up to a maximum.
//! - [`sizes`]: how many attackers and defenders for `n` players.
//! - [`next_sides`]: next round's sides. When the attackers win, their best
//!   players (by round points) move to defense and the beaten defenders attack;
//!   when the defenders win, teams stay (sizes are rebalanced). Newcomers attack.
//! - [`Streak`]: consecutive wins of one side, and when to scramble.

use serde::{Deserialize, Serialize};

/// Attacking or defending side (executes: T attack; retakes: CT attack).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    Attack,
    Defense,
}

/// One waiting player.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiter<K> {
    pub key: K,
    /// Priority players (e.g. VIPs) are seated before everyone else.
    #[serde(default)]
    pub priority: bool,
}

/// Who plays and who waits, in the order they came.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Roster<K> {
    pub playing: Vec<K>,
    pub waiting: Vec<Waiter<K>>,
}

impl<K> Default for Roster<K> {
    fn default() -> Self {
        Roster { playing: Vec::new(), waiting: Vec::new() }
    }
}

/// What [`Roster::join`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joined {
    /// Already playing.
    Playing,
    /// In the queue at this place (1 = next).
    Waiting(usize),
}

impl<K: PartialEq + Clone> Roster<K> {
    pub fn is_playing(&self, k: &K) -> bool {
        self.playing.contains(k)
    }

    /// Place in the queue (1 = next), if waiting.
    pub fn position(&self, k: &K) -> Option<usize> {
        self.waiting.iter().position(|w| &w.key == k).map(|i| i + 1)
    }

    /// Puts `k` in the queue (priority players go after the other priority
    /// players, before everyone else). Players already playing stay.
    pub fn join(&mut self, k: K, priority: bool) -> Joined {
        if self.is_playing(&k) {
            return Joined::Playing;
        }
        if let Some(pos) = self.position(&k) {
            return Joined::Waiting(pos);
        }
        let at = if priority { self.waiting.iter().take_while(|w| w.priority).count() } else { self.waiting.len() };
        self.waiting.insert(at, Waiter { key: k, priority });
        Joined::Waiting(at + 1)
    }

    /// Seats `k` right away (taken out of the queue).
    pub fn seat(&mut self, k: K) {
        self.waiting.retain(|w| w.key != k);
        if !self.is_playing(&k) {
            self.playing.push(k);
        }
    }

    /// Takes `k` out of the game and the queue. True if it was in either.
    pub fn leave(&mut self, k: &K) -> bool {
        let before = self.playing.len() + self.waiting.len();
        self.playing.retain(|p| p != k);
        self.waiting.retain(|w| &w.key != k);
        before != self.playing.len() + self.waiting.len()
    }

    /// Keeps only the keys for which `keep` is true (e.g. still connected).
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.playing.retain(&mut keep);
        self.waiting.retain(|w| keep(&w.key));
    }

    /// Seats waiting players until `max` play (0 = no limit). Returns who was seated.
    pub fn fill(&mut self, max: usize) -> Vec<K> {
        let mut seated = Vec::new();
        while !self.waiting.is_empty() && (max == 0 || self.playing.len() < max) {
            let w = self.waiting.remove(0);
            self.playing.push(w.key.clone());
            seated.push(w.key);
        }
        seated
    }

    /// Moves players beyond `max` (the last to come) back to the front of the queue.
    pub fn trim(&mut self, max: usize) -> Vec<K> {
        let mut out = Vec::new();
        while max > 0 && self.playing.len() > max {
            if let Some(k) = self.playing.pop() {
                self.waiting.insert(0, Waiter { key: k.clone(), priority: false });
                out.push(k);
            }
        }
        out
    }
}

/// Attackers and defenders for `n` players: `round(n * attack_ratio)`
/// attackers, at least one on each side once there are two players.
pub fn sizes(n: usize, attack_ratio: f32) -> (usize, usize) {
    match n {
        0 => (0, 0),
        1 => (1, 0),
        _ => {
            let ratio = if attack_ratio.is_finite() { attack_ratio.clamp(0.0, 1.0) } else { 0.5 };
            let a = ((n as f32) * ratio).round() as usize;
            let a = a.clamp(1, n - 1);
            (a, n - a)
        }
    }
}

/// A playing player as [`next_sides`] sees them.
#[derive(Debug, Clone, PartialEq)]
pub struct Seat<K> {
    pub key: K,
    /// Their side this round (`None` = just seated).
    pub side: Option<Side>,
    /// What they did this round (kills, damage...): decides who moves.
    pub points: i32,
}

/// Next round's side for every seat, in the order given.
///
/// - `scramble`: random sides (from `seed`).
/// - attackers won: the best attackers (by points) defend next; the beaten
///   defenders and the rest attack.
/// - otherwise: defenders keep defending; if defense needs more players,
///   the best attackers move there; if fewer, the weakest defenders attack.
/// - Newcomers fill the attack.
pub fn next_sides<K: Clone>(seats: &[Seat<K>], attack_ratio: f32, winner: Option<Side>, scramble: bool, seed: u64) -> Vec<(K, Side)> {
    let (_, defense) = sizes(seats.len(), attack_ratio);
    let mut order: Vec<usize> = (0..seats.len()).collect();
    if scramble {
        order = shuffled(seats.len(), seed);
    } else {
        // Rank: the side that gets defense first (best first), then the other, then newcomers.
        let first = if winner == Some(Side::Attack) { Side::Attack } else { Side::Defense };
        let rank = |s: &Seat<K>| match s.side {
            Some(side) if side == first => 0,
            Some(_) => 1,
            None => 2,
        };
        order.sort_by(|&a, &b| rank(&seats[a]).cmp(&rank(&seats[b])).then(seats[b].points.cmp(&seats[a].points)));
    }
    let mut sides = vec![Side::Attack; seats.len()];
    for &i in order.iter().take(defense) {
        sides[i] = Side::Defense;
    }
    seats.iter().zip(sides).map(|(s, side)| (s.key.clone(), side)).collect()
}

/// Consecutive round wins of one side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Streak {
    pub side: Option<Side>,
    pub wins: u32,
}

impl Streak {
    /// Counts a round won by `winner`; returns the streak length.
    pub fn record(&mut self, winner: Side) -> u32 {
        if self.side == Some(winner) {
            self.wins += 1;
        } else {
            *self = Streak { side: Some(winner), wins: 1 };
        }
        self.wins
    }

    /// True when `side` has won `after` rounds in a row (0 = never).
    pub fn reached(&self, side: Side, after: u32) -> bool {
        after > 0 && self.side == Some(side) && self.wins >= after
    }

    pub fn reset(&mut self) {
        *self = Streak::default();
    }
}

/// A permutation of 0..n (Fisher-Yates with a small xorshift generator).
pub fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for i in (1..n).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat(key: i32, side: Option<Side>, points: i32) -> Seat<i32> {
        Seat { key, side, points }
    }

    fn defenders(v: &[(i32, Side)]) -> Vec<i32> {
        let mut d: Vec<i32> = v.iter().filter(|(_, s)| *s == Side::Defense).map(|(k, _)| *k).collect();
        d.sort();
        d
    }

    #[test]
    fn team_sizes() {
        assert_eq!(sizes(0, 0.55), (0, 0));
        assert_eq!(sizes(1, 0.55), (1, 0));
        assert_eq!(sizes(2, 0.55), (1, 1));
        assert_eq!(sizes(5, 0.55), (3, 2));
        assert_eq!(sizes(9, 0.55), (5, 4));
        assert_eq!(sizes(10, 0.5), (5, 5));
        // Never an empty side with two or more players.
        assert_eq!(sizes(3, 1.0), (2, 1));
        assert_eq!(sizes(3, 0.0), (1, 2));
        assert_eq!(sizes(4, f32::NAN), (2, 2));
    }

    #[test]
    fn queue_order_and_priority() {
        let mut r: Roster<i32> = Roster::default();
        assert_eq!(r.join(1, false), Joined::Waiting(1));
        assert_eq!(r.join(2, false), Joined::Waiting(2));
        assert_eq!(r.join(3, true), Joined::Waiting(1), "priority goes first");
        assert_eq!(r.join(4, true), Joined::Waiting(2), "after earlier priority players");
        assert_eq!(r.join(1, false), Joined::Waiting(3), "joining twice keeps the place");
        assert_eq!(r.fill(3), vec![3, 4, 1]);
        assert_eq!(r.position(&2), Some(1));
        assert_eq!(r.join(3, false), Joined::Playing);
        assert!(r.leave(&4));
        assert!(!r.leave(&4));
        assert_eq!(r.fill(0), vec![2]);
        assert_eq!(r.playing, vec![3, 1, 2]);
        assert_eq!(r.trim(2), vec![2]);
        assert_eq!(r.position(&2), Some(1));
        r.retain(|k| *k != 3);
        assert_eq!(r.playing, vec![1]);
        r.seat(2);
        assert_eq!(r.playing, vec![1, 2]);
        assert!(r.waiting.is_empty());
    }

    #[test]
    fn attackers_win_best_attackers_defend() {
        // 5 attackers (10..14) beat 4 defenders (20..23).
        let mut seats: Vec<Seat<i32>> = (10..15).map(|k| seat(k, Some(Side::Attack), k - 10)).collect();
        seats.extend((20..24).map(|k| seat(k, Some(Side::Defense), 3)));
        let next = next_sides(&seats, 0.55, Some(Side::Attack), false, 1);
        assert_eq!(defenders(&next), vec![11, 12, 13, 14], "the four best attackers defend");
        assert_eq!(next.len(), 9);
    }

    #[test]
    fn defenders_win_teams_stay() {
        let mut seats: Vec<Seat<i32>> = (10..15).map(|k| seat(k, Some(Side::Attack), 0)).collect();
        seats.extend((20..24).map(|k| seat(k, Some(Side::Defense), 1)));
        let next = next_sides(&seats, 0.55, Some(Side::Defense), false, 1);
        assert_eq!(defenders(&next), vec![20, 21, 22, 23]);
    }

    #[test]
    fn newcomers_attack_and_sizes_rebalance() {
        // 2 defenders, 1 attacker, 3 newcomers: 6 players -> 3 attack, 3 defend.
        let seats = vec![
            seat(1, Some(Side::Defense), 0),
            seat(2, Some(Side::Defense), 2),
            seat(3, Some(Side::Attack), 5),
            seat(4, None, 0),
            seat(5, None, 0),
            seat(6, None, 0),
        ];
        let next = next_sides(&seats, 0.5, Some(Side::Defense), false, 1);
        assert_eq!(defenders(&next), vec![1, 2, 3], "the best attacker fills defense, newcomers attack");
        // Fewer defenders needed: the weakest defender attacks.
        let seats = vec![seat(1, Some(Side::Defense), 0), seat(2, Some(Side::Defense), 3), seat(3, Some(Side::Attack), 0)];
        let next = next_sides(&seats, 0.67, None, false, 1);
        assert_eq!(defenders(&next), vec![2]);
    }

    #[test]
    fn scramble_mixes_with_the_right_sizes() {
        let seats: Vec<Seat<i32>> = (0..10).map(|k| seat(k, Some(if k < 5 { Side::Attack } else { Side::Defense }), 0)).collect();
        let a = next_sides(&seats, 0.5, Some(Side::Defense), true, 7);
        let b = next_sides(&seats, 0.5, Some(Side::Defense), true, 8);
        assert_eq!(defenders(&a).len(), 5);
        assert_ne!(defenders(&a), defenders(&b), "different seeds, different teams");
        assert_ne!(defenders(&a), vec![5, 6, 7, 8, 9]);
    }

    #[test]
    fn streaks() {
        let mut s = Streak::default();
        assert_eq!(s.record(Side::Defense), 1);
        assert_eq!(s.record(Side::Defense), 2);
        assert!(!s.reached(Side::Defense, 3));
        assert_eq!(s.record(Side::Defense), 3);
        assert!(s.reached(Side::Defense, 3));
        assert!(!s.reached(Side::Attack, 3));
        assert!(!s.reached(Side::Defense, 0), "0 = never");
        assert_eq!(s.record(Side::Attack), 1);
        s.reset();
        assert_eq!(s, Streak::default());
    }

    #[test]
    fn shuffles_are_permutations() {
        for seed in [0, 1, 42, u64::MAX] {
            let mut v = shuffled(10, seed);
            v.sort();
            assert_eq!(v, (0..10).collect::<Vec<_>>());
        }
        assert!(shuffled(0, 3).is_empty());
    }
}
