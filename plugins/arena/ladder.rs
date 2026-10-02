//! The arena ladder, as pure functions: who plays whom, who moves up and
//! down, which round type an arena plays, and how a timed-out arena is
//! decided. No game access here; `round.rs` feeds it and applies the result.
//!
//! Players are `Pid`s (SteamID64, or a per-slot id for bots). The ladder is a
//! ranked list: positions 0 and 1 play in arena 1 (the top), 2 and 3 in arena
//! 2, and so on; whoever doesn't fit waits.

use serde::{Deserialize, Serialize};

pub type Pid = u64;

/// What an arena plays this round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RoundType {
    Rifle,
    Pistol,
    Awp,
    Knife,
}

impl RoundType {
    pub const ALL: [RoundType; 4] = [RoundType::Rifle, RoundType::Pistol, RoundType::Awp, RoundType::Knife];

    pub fn as_str(self) -> &'static str {
        match self {
            RoundType::Rifle => "rifle",
            RoundType::Pistol => "pistol",
            RoundType::Awp => "awp",
            RoundType::Knife => "knife",
        }
    }

    pub fn parse(s: &str) -> Option<RoundType> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rifle" | "rifles" => Some(RoundType::Rifle),
            "pistol" | "pistols" | "deagle" => Some(RoundType::Pistol),
            "awp" | "sniper" => Some(RoundType::Awp),
            "knife" | "knives" => Some(RoundType::Knife),
            _ => None,
        }
    }

    /// Parses a list, skipping unknown names and duplicates.
    pub fn parse_list(list: &[String]) -> Vec<RoundType> {
        let mut out: Vec<RoundType> = Vec::new();
        for t in list.iter().filter_map(|s| RoundType::parse(s)) {
            if !out.contains(&t) {
                out.push(t);
            }
        }
        out
    }
}

/// Keeps the ladder's order for the players who are still here and adds the
/// newcomers at the bottom (late joiners start in the last arena).
pub fn sync(ladder: &[Pid], present: &[Pid]) -> Vec<Pid> {
    let mut out: Vec<Pid> = ladder.iter().copied().filter(|p| present.contains(p)).collect();
    for p in present {
        if !out.contains(p) {
            out.push(*p);
        }
    }
    out
}

/// Pairs the ladder into at most `arenas` arenas, top first. Returns the
/// pairs and the players who wait this round (an odd one out, or more
/// players than arenas).
pub fn pair(ladder: &[Pid], arenas: usize) -> (Vec<(Pid, Pid)>, Vec<Pid>) {
    let fit = (ladder.len() / 2).min(arenas);
    let pairs = (0..fit).map(|i| (ladder[2 * i], ladder[2 * i + 1])).collect();
    (pairs, ladder[2 * fit..].to_vec())
}

/// The ladder after a round. `winners[i]` is the winner of arena `i` (None:
/// undecided or a draw, and the arena keeps its order). Winners move up an
/// arena and losers down; the top winner stays in arena 1 and the bottom
/// loser in the last one. Players who waited go ahead of the bottom loser, so
/// the same person doesn't sit out twice in a row.
pub fn advance(pairs: &[(Pid, Pid)], winners: &[Option<Pid>], waiting: &[Pid]) -> Vec<Pid> {
    let n = pairs.len();
    let wl = |i: usize| -> (Pid, Pid) {
        let (a, b) = pairs[i];
        match winners.get(i).copied().flatten() {
            Some(w) if w == b => (b, a),
            _ => (a, b),
        }
    };
    let mut flat: Vec<Pid> = Vec::with_capacity(2 * n + waiting.len());
    if n == 1 {
        let (w, l) = wl(0);
        flat.extend([w, l]);
    } else if n > 1 {
        flat.extend([wl(0).0, wl(1).0]);
        for i in 1..n - 1 {
            flat.extend([wl(i - 1).1, wl(i + 1).0]);
        }
        flat.extend([wl(n - 2).1, wl(n - 1).1]);
    }
    if waiting.is_empty() {
        return flat;
    }
    match flat.pop() {
        Some(bottom) => {
            flat.extend_from_slice(waiting);
            flat.push(bottom);
        }
        None => flat.extend_from_slice(waiting),
    }
    flat
}

/// The round type of an arena: one both players accept and the server
/// allows, picked with `seed`; `fallback` when they share none.
pub fn pick_type(a: &[RoundType], b: &[RoundType], allowed: &[RoundType], fallback: RoundType, seed: u64) -> RoundType {
    let common: Vec<RoundType> = RoundType::ALL.iter().copied().filter(|t| a.contains(t) && b.contains(t) && allowed.contains(t)).collect();
    if common.is_empty() {
        return fallback;
    }
    common[(mix(seed) % common.len() as u64) as usize]
}

/// Who wins an arena that ran out of time: more health left (index 0 = the
/// first player, 1 = the second); None for a tie.
pub fn timeout_winner(hp_a: i32, hp_b: i32) -> Option<usize> {
    match hp_a.cmp(&hp_b) {
        std::cmp::Ordering::Greater => Some(0),
        std::cmp::Ordering::Less => Some(1),
        std::cmp::Ordering::Equal => None,
    }
}

/// A well-spread number from a seed (splitmix64).
pub fn mix(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;
    use RoundType::*;

    #[test]
    fn syncs_and_adds_late_joiners_at_the_bottom() {
        assert_eq!(sync(&[1, 2, 3, 4], &[9, 4, 2, 1]), vec![1, 2, 4, 9]);
        assert_eq!(sync(&[], &[5, 6]), vec![5, 6]);
    }

    #[test]
    fn pairs_top_down() {
        let (p, w) = pair(&[1, 2, 3, 4, 5], 8);
        assert_eq!(p, vec![(1, 2), (3, 4)]);
        assert_eq!(w, vec![5]);
        // More players than arenas: the bottom waits.
        let (p, w) = pair(&[1, 2, 3, 4, 5, 6], 2);
        assert_eq!(p, vec![(1, 2), (3, 4)]);
        assert_eq!(w, vec![5, 6]);
        let (p, w) = pair(&[1], 3);
        assert!(p.is_empty());
        assert_eq!(w, vec![1]);
        assert_eq!(pair(&[1, 2], 0).1, vec![1, 2]);
    }

    #[test]
    fn winners_move_up_losers_down() {
        // Arena 1: 1 v 2, arena 2: 3 v 4, arena 3: 5 v 6. Winners 2, 3, 6.
        let pairs = [(1, 2), (3, 4), (5, 6)];
        let next = advance(&pairs, &[Some(2), Some(3), Some(6)], &[]);
        // Arena 1: both top winners; arena 2: arena 1's loser and arena 3's winner;
        // arena 3: arena 2's loser and arena 3's loser.
        assert_eq!(next, vec![2, 3, 1, 6, 4, 5]);
        // Undecided arenas keep their order.
        assert_eq!(advance(&pairs, &[None, None, None], &[]), vec![1, 3, 2, 5, 4, 6]);
        // One arena: the winner goes first.
        assert_eq!(advance(&[(1, 2)], &[Some(2)], &[]), vec![2, 1]);
        // Two arenas.
        assert_eq!(advance(&[(1, 2), (3, 4)], &[Some(1), Some(4)], &[]), vec![1, 4, 2, 3]);
        // Nobody played.
        assert_eq!(advance(&[], &[], &[7]), vec![7]);
    }

    #[test]
    fn waiting_players_go_ahead_of_the_bottom_loser() {
        let next = advance(&[(1, 2), (3, 4)], &[Some(1), Some(3)], &[5]);
        assert_eq!(next, vec![1, 3, 2, 5, 4]);
        // Next round 5 plays and 4 (bottom loser) waits.
        let (p, w) = pair(&next, 8);
        assert_eq!(p, vec![(1, 3), (2, 5)]);
        assert_eq!(w, vec![4]);
    }

    #[test]
    fn a_full_ladder_keeps_everyone() {
        let mut ladder: Vec<Pid> = (1..=9).collect();
        for round in 0..20u64 {
            let (pairs, waiting) = pair(&ladder, 3);
            let winners: Vec<Option<Pid>> = pairs.iter().enumerate().map(|(i, p)| Some(if mix(round * 7 + i as u64) % 2 == 0 { p.0 } else { p.1 })).collect();
            ladder = advance(&pairs, &winners, &waiting);
            let mut sorted = ladder.clone();
            sorted.sort();
            assert_eq!(sorted, (1..=9).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_best_player_climbs_to_arena_one() {
        // Player 1 always wins and starts at the bottom of 8.
        let mut ladder: Vec<Pid> = vec![2, 3, 4, 5, 6, 7, 8, 1];
        for _ in 0..4 {
            let (pairs, waiting) = pair(&ladder, 4);
            let winners: Vec<Option<Pid>> = pairs.iter().map(|p| Some(if p.1 == 1 { 1 } else { p.0 })).collect();
            ladder = advance(&pairs, &winners, &waiting);
        }
        assert!(ladder[..2].contains(&1), "{ladder:?}");
    }

    #[test]
    fn round_types() {
        assert_eq!(RoundType::parse("AWP"), Some(Awp));
        assert_eq!(RoundType::parse("x"), None);
        assert_eq!(RoundType::parse_list(&["rifle".into(), "bad".into(), "Rifle".into(), "knife".into()]), vec![Rifle, Knife]);
        for t in RoundType::ALL {
            assert_eq!(RoundType::parse(t.as_str()), Some(t));
        }
        // Only what both accept and the server allows.
        for seed in 0..50 {
            let t = pick_type(&[Rifle, Awp, Knife], &[Awp, Knife, Pistol], &[Rifle, Pistol, Awp], Rifle, seed);
            assert_eq!(t, Awp);
        }
        assert_eq!(pick_type(&[Awp], &[Knife], &RoundType::ALL, Rifle, 3), Rifle);
        assert_eq!(pick_type(&[Knife], &[Knife], &[Rifle], Pistol, 3), Pistol);
        // Both shared types come up.
        let seen: std::collections::BTreeSet<RoundType> = (0..64).map(|s| pick_type(&RoundType::ALL, &[Pistol, Awp], &RoundType::ALL, Rifle, s)).collect();
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), vec![Pistol, Awp]);
    }

    #[test]
    fn timeouts() {
        assert_eq!(timeout_winner(80, 20), Some(0));
        assert_eq!(timeout_winner(0, 1), Some(1));
        assert_eq!(timeout_winner(50, 50), None);
    }
}
