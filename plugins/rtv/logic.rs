//! Pure rules (unit tested): how many players must rock the vote, time and
//! rounds left on the map, when the end-of-map vote starts, which maps a vote
//! offers.

/// Players needed to rock the vote: `ratio` of the `humans` (rounded up), at
/// least one and never more than there are.
pub fn rtv_needed(humans: usize, ratio: f32) -> usize {
    let raw = (humans as f64 * ratio.clamp(0.0, 1.0) as f64 - 1e-4).ceil();
    (raw.max(1.0) as usize).min(humans.max(1))
}

/// Seconds left of `mp_timelimit` (minutes) after `elapsed` seconds; `None`
/// without a time limit.
pub fn time_left(timelimit_min: f32, elapsed: f32) -> Option<f32> {
    (timelimit_min > 0.0).then(|| (timelimit_min * 60.0 - elapsed).max(0.0))
}

/// Rounds left including the one being played (`played` = rounds completed),
/// `None` without `mp_maxrounds`. With `mp_match_can_clinch`, a team that
/// leads with `best` wins can end it earlier: it needs `maxrounds / 2 + 1`.
pub fn rounds_left(maxrounds: i32, played: u32, clinch: bool, best: u32) -> Option<u32> {
    if maxrounds <= 0 {
        return None;
    }
    let max = maxrounds as u32;
    let mut left = max.saturating_sub(played);
    if clinch {
        left = left.min((max / 2 + 1).saturating_sub(best));
    }
    Some(left)
}

/// Whether the end-of-map vote should start now.
pub fn end_vote_due(time_left: Option<f32>, rounds_left: Option<u32>, secs: u32, rounds: u32) -> bool {
    time_left.is_some_and(|t| t <= secs as f32) || rounds_left.is_some_and(|r| r <= rounds)
}

/// "12:05" / "1:02:03".
pub fn fmt_clock(secs: f32) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The maps of a vote: the nominations first (in order), then maps of `pool`
/// that aren't `excluded` (shuffled with `seed`), `count` in all.
pub fn vote_maps(nominated: &[String], pool: &[String], excluded: impl Fn(&str) -> bool, count: usize, seed: u64) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |out: &mut Vec<String>, m: &str| {
        if out.len() < count && !m.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(m)) {
            out.push(m.to_string());
        }
    };
    for m in nominated {
        add(&mut out, m);
    }
    let mut rest: Vec<&String> = pool.iter().filter(|m| !excluded(m)).collect();
    shuffle(&mut rest, seed);
    for m in rest {
        add(&mut out, m);
    }
    out
}

/// Fisher-Yates with splitmix64 steps.
pub fn shuffle<T>(v: &mut [T], seed: u64) {
    let mut s = seed;
    for i in (1..v.len()).rev() {
        s = crate::vote::splitmix(s);
        v.swap(i, (s % (i as u64 + 1)) as usize);
    }
}

/// Map options a vote can hold next to its special option (extend / don't change).
pub fn map_slots(vote_maps: u32, special: bool) -> usize {
    let max = crate::vote::MAX_OPTIONS - usize::from(special);
    (vote_maps as usize).clamp(1, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtv_thresholds() {
        assert_eq!(rtv_needed(0, 0.6), 1);
        assert_eq!(rtv_needed(1, 0.6), 1);
        assert_eq!(rtv_needed(2, 0.6), 2);
        assert_eq!(rtv_needed(5, 0.6), 3, "exactly 60%");
        assert_eq!(rtv_needed(10, 0.6), 6);
        assert_eq!(rtv_needed(7, 0.5), 4);
        assert_eq!(rtv_needed(4, 1.0), 4);
        assert_eq!(rtv_needed(4, 0.0), 1);
        assert_eq!(rtv_needed(3, 2.0), 3, "clamped");
    }

    #[test]
    fn time_and_rounds() {
        assert_eq!(time_left(0.0, 100.0), None);
        assert_eq!(time_left(20.0, 60.0), Some(1140.0));
        assert_eq!(time_left(1.0, 100.0), Some(0.0));
        assert_eq!(rounds_left(0, 3, true, 2), None);
        assert_eq!(rounds_left(24, 0, false, 0), Some(24));
        assert_eq!(rounds_left(24, 22, false, 0), Some(2));
        assert_eq!(rounds_left(24, 30, false, 0), Some(0));
        // 24 rounds with clinch: 13 wins end it. 11-0 after 11 rounds: 2 left at most.
        assert_eq!(rounds_left(24, 11, true, 11), Some(2));
        assert_eq!(rounds_left(24, 11, true, 6), Some(7));
        assert!(end_vote_due(Some(150.0), None, 180, 2));
        assert!(!end_vote_due(Some(200.0), Some(5), 180, 2));
        assert!(end_vote_due(None, Some(2), 180, 2));
        assert!(!end_vote_due(None, None, 180, 2));
        assert_eq!(fmt_clock(65.4), "1:05");
        assert_eq!(fmt_clock(3725.0), "1:02:05");
        assert_eq!(fmt_clock(-3.0), "0:00");
    }

    #[test]
    fn maps_of_a_vote() {
        let s = |v: &[&str]| v.iter().map(|m| m.to_string()).collect::<Vec<_>>();
        let pool = s(&["a", "b", "c", "d", "e", "f"]);
        // Nominations first, then the pool without excluded or repeated maps.
        let got = vote_maps(&s(&["x", "b"]), &pool, |m| m == "a" || m == "c", 4, 7);
        assert_eq!(&got[..2], &["x", "b"]);
        assert_eq!(got.len(), 4);
        assert!(got[2..].iter().all(|m| ["d", "e", "f"].contains(&m.as_str())));
        // More nominations than room: the first ones.
        assert_eq!(vote_maps(&s(&["x", "y", "z"]), &pool, |_| false, 2, 1), s(&["x", "y"]));
        // A small pool gives fewer options.
        assert_eq!(vote_maps(&[], &s(&["a", "b"]), |m| m == "a", 4, 1), s(&["b"]));
        // Shuffling depends on the seed but keeps every element.
        let mut v: Vec<u32> = (0..10).collect();
        shuffle(&mut v, 42);
        let mut sorted = v.clone();
        sorted.sort();
        assert_eq!(sorted, (0..10).collect::<Vec<_>>());
        assert_eq!(map_slots(4, true), 4);
        assert_eq!(map_slots(9, true), 4);
        assert_eq!(map_slots(9, false), 5);
        assert_eq!(map_slots(0, false), 1);
    }
}
