//! Personal bests and records. A [`Board`] holds the times of one map, track
//! and style: one time per player (their best), fastest first, the best time
//! of each stage, and how many runs finished. The style is the plugin's
//! (`""` for modes without any; kz uses `"pro"` and `"tp"`, and puts a PRO
//! run on both boards when the TP board is the "overall" one).
//!
//! Each board is one key in the plugin's persistent store (MessagePack with
//! named fields, so a new version reads what an old one wrote):
//!
//! - `times/<map>/<track>` (no style) or `times/<map>/<track>/<style>`: a [`Board`];
//! - `boards/<map>`: the [`BoardId`]s with times on the map (for listings and
//!   removing a player everywhere).
//!
//! `<map>` is [`crate::maps::safe_name`], `<track>` is [`Track::key`]. [`Records`]
//! keeps the current map's boards in memory, loading each the first time.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::run::Finish;
use super::zones::Track;
use crate::maps::{safe_key, safe_name as safe_map};
use crate::Kv;

/// A player's best run on a board.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Time {
    /// SteamID64.
    pub steamid: u64,
    /// Their name when they set it (kept current by later runs).
    pub name: String,
    /// Milliseconds.
    pub ms: u64,
    /// Unix seconds when it was set.
    pub at: u64,
    /// How long each stage took in this run (ms).
    pub stages: Vec<u64>,
    /// Checkpoint zone splits: (number, ms since the start).
    #[serde(rename = "checkpoints")]
    pub splits: Vec<(u32, u64)>,
    /// Checkpoints saved during the run.
    pub saves: u32,
    /// Teleports to a checkpoint during the run.
    pub teleports: u32,
}

impl Time {
    /// The entry for a finished run by `steamid`, set at `at` (unix seconds).
    pub fn from_finish(f: &Finish, steamid: u64, name: &str, at: u64) -> Time {
        Time { steamid, name: name.into(), ms: f.ms, at, stages: f.stages.clone(), splits: f.splits.clone(), saves: f.saves, teleports: f.teleports }
    }

    /// Time at which this run reached stage `stage` (2..), from its stage durations.
    pub fn stage_split(&self, stage: u32) -> Option<u64> {
        let n = (stage as usize).checked_sub(1)?;
        (n >= 1 && n <= self.stages.len()).then(|| self.stages[..n].iter().sum())
    }

    /// Time at which this run passed checkpoint zone `number`.
    pub fn split(&self, number: u32) -> Option<u64> {
        self.splits.iter().find(|c| c.0 == number).map(|c| c.1)
    }
}

/// The best time of one stage, by anyone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageBest {
    /// SteamID64.
    pub steamid: u64,
    /// Their name then.
    pub name: String,
    /// Milliseconds.
    pub ms: u64,
}

/// What submitting a time did to a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submitted {
    /// The player's place after this run (1 = record; past the end when the
    /// board is full and the time too slow to stay).
    pub rank: usize,
    /// Players with a time on the board.
    pub total: usize,
    /// The player's best before (None: their first finish).
    pub previous_pb: Option<u64>,
    /// Faster than their old best (or their first finish).
    pub improved: bool,
    /// The record before this run (it may have been the player's own).
    pub previous_record: Option<Time>,
    /// This run is the new record (a tie leaves it to whoever was first).
    pub new_record: bool,
}

/// The times of one map, track and style.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    /// One per player, fastest first; equal times by who set it first.
    pub times: Vec<Time>,
    /// `stages[i]`: the record of stage i+1.
    pub stages: Vec<Option<StageBest>>,
    /// Finished runs, best times or not.
    pub completions: u64,
}

impl Board {
    /// The record.
    pub fn record(&self) -> Option<&Time> {
        self.times.first()
    }

    /// A player's place (1-based) and best time.
    pub fn pb(&self, steamid: u64) -> Option<(usize, &Time)> {
        self.times.iter().position(|t| t.steamid == steamid).map(|i| (i + 1, &self.times[i]))
    }

    /// The `n` fastest.
    pub fn top(&self, n: usize) -> &[Time] {
        &self.times[..n.min(self.times.len())]
    }

    /// The place a time of `ms` would get (1-based), not counting `steamid`'s own entry.
    pub fn place_for(&self, ms: u64, steamid: u64) -> usize {
        self.times.iter().filter(|t| t.steamid != steamid && t.ms <= ms).count() + 1
    }

    /// Whether nothing is on it.
    pub fn is_empty(&self) -> bool {
        self.times.is_empty() && self.stages.iter().all(Option::is_none) && self.completions == 0
    }

    /// Records a finished run. Keeps at most `keep` players (0 = all): the
    /// slowest drop off.
    pub fn submit(&mut self, run: Time, keep: usize) -> Submitted {
        self.completions += 1;
        let previous_record = self.record().cloned();
        let old = self.times.iter().position(|t| t.steamid == run.steamid);
        let previous_pb = old.map(|i| self.times[i].ms);
        let improved = previous_pb.is_none_or(|pb| run.ms < pb);
        let steamid = run.steamid;
        if improved {
            if let Some(i) = old {
                self.times.remove(i);
            }
            let ms = run.ms;
            let at = self.times.partition_point(|t| t.ms <= ms);
            self.times.insert(at, run);
            if keep > 0 && self.times.len() > keep {
                self.times.truncate(keep);
            }
        } else if let Some(i) = old {
            // Same best, but keep the name current.
            self.times[i].name = run.name;
        }
        let rank = self.pb(steamid).map(|(r, _)| r).unwrap_or(self.times.len() + 1);
        let new_record = improved && rank == 1;
        Submitted { rank, total: self.times.len(), previous_pb, improved, previous_record, new_record }
    }

    /// A stage time (stage 1..). `Some(previous record)` if it is the new stage record.
    pub fn submit_stage(&mut self, stage: u32, steamid: u64, name: &str, ms: u64) -> Option<Option<StageBest>> {
        let i = (stage as usize).checked_sub(1)?;
        if self.stages.len() <= i {
            self.stages.resize(i + 1, None);
        }
        if self.stages[i].as_ref().is_some_and(|o| o.ms <= ms) {
            return None;
        }
        Some(self.stages[i].replace(StageBest { steamid, name: name.into(), ms }))
    }

    /// The record of stage `stage` (1..).
    pub fn stage_record(&self, stage: u32) -> Option<&StageBest> {
        self.stages.get((stage as usize).checked_sub(1)?)?.as_ref()
    }

    /// Removes a player's time and stage records. True if they had any.
    pub fn remove(&mut self, steamid: u64) -> bool {
        let n = self.times.len();
        self.times.retain(|t| t.steamid != steamid);
        let mut changed = n != self.times.len();
        for s in self.stages.iter_mut() {
            if s.as_ref().is_some_and(|b| b.steamid == steamid) {
                *s = None;
                changed = true;
            }
        }
        changed
    }
}

/// Which board: a track and a style (`""` = the mode has no styles).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardId {
    /// The track.
    pub track: Track,
    /// The plugin's style key.
    pub style: String,
}

impl BoardId {
    /// The board of `track` and `style`.
    pub fn new(track: Track, style: &str) -> BoardId {
        BoardId { track, style: style.into() }
    }
}

// ---------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------

/// Store key of a board: `times/<map>/<track>` or `times/<map>/<track>/<style>`.
pub fn key(map: &str, track: Track, style: &str) -> String {
    if style.is_empty() { format!("times/{}/{}", safe_map(map), track.key()) } else { format!("times/{}/{}/{}", safe_map(map), track.key(), safe_key(style)) }
}

/// Store key of a map's list of boards: `boards/<map>`.
pub fn index_key(map: &str) -> String {
    format!("boards/{}", safe_map(map))
}

/// Reads a board (empty if none).
pub fn load(store: &Kv, map: &str, track: Track, style: &str) -> Board {
    store.get(&key(map, track, style)).unwrap_or_default()
}

/// Writes a board (an empty one is removed) and keeps the map's list current.
pub fn save(store: &Kv, map: &str, track: Track, style: &str, board: &Board) -> crate::Result<()> {
    let id = BoardId::new(track, style);
    let mut index = boards(store, map);
    if board.is_empty() {
        store.remove(&key(map, track, style));
        if index.contains(&id) {
            index.retain(|b| *b != id);
            store.set(&index_key(map), &index)?;
        }
        return Ok(());
    }
    store.set(&key(map, track, style), board)?;
    if !board.times.is_empty() && !index.contains(&id) {
        index.push(id);
        index.sort();
        store.set(&index_key(map), &index)?;
    }
    Ok(())
}

/// The boards of a map that have times, sorted (main first).
pub fn boards(store: &Kv, map: &str) -> Vec<BoardId> {
    store.get(&index_key(map)).unwrap_or_default()
}

/// The current map's boards, loaded from the store the first time each is
/// used and kept in memory (the HUD reads [`Records::cached`], never the store).
#[derive(Debug, Clone, Default)]
pub struct Records {
    map: String,
    boards: HashMap<BoardId, Board>,
}

impl Records {
    /// An empty cache for `map`.
    pub fn new(map: &str) -> Records {
        Records { map: map.into(), boards: HashMap::new() }
    }

    /// The map it is for.
    pub fn map(&self) -> &str {
        &self.map
    }

    /// A board, read from the store the first time.
    pub fn board(&mut self, store: &Kv, track: Track, style: &str) -> &mut Board {
        let map = &self.map;
        self.boards.entry(BoardId::new(track, style)).or_insert_with(|| load(store, map, track, style))
    }

    /// A board only if already loaded (no store access).
    pub fn cached(&self, track: Track, style: &str) -> Option<&Board> {
        self.boards.get(&BoardId::new(track, style))
    }

    /// Writes a loaded board back.
    pub fn save(&self, store: &Kv, track: Track, style: &str) -> crate::Result<()> {
        match self.cached(track, style) {
            Some(b) => save(store, &self.map, track, style, b),
            None => Ok(()),
        }
    }

    /// Submits a finished run to a board and saves it when the player
    /// improved (the completion count is saved with the next improvement).
    pub fn submit(&mut self, store: &Kv, track: Track, style: &str, time: Time, keep: usize) -> crate::Result<Submitted> {
        let s = self.board(store, track, style).submit(time, keep);
        if s.improved {
            self.save(store, track, style)?;
        }
        Ok(s)
    }

    /// Submits a stage time (`time`: who and how long); saves when it is the
    /// new stage record (`Some(previous)`).
    pub fn submit_stage(&mut self, store: &Kv, track: Track, style: &str, stage: u32, time: StageBest) -> crate::Result<Option<Option<StageBest>>> {
        let out = self.board(store, track, style).submit_stage(stage, time.steamid, &time.name, time.ms);
        if out.is_some() {
            self.save(store, track, style)?;
        }
        Ok(out)
    }

    /// Removes a player's time from one board. True if they had one.
    pub fn remove(&mut self, store: &Kv, track: Track, style: &str, steamid: u64) -> crate::Result<bool> {
        let removed = self.board(store, track, style).remove(steamid);
        if removed {
            self.save(store, track, style)?;
        }
        Ok(removed)
    }

    /// Removes a player from every board of the map. How many boards had them.
    pub fn remove_player(&mut self, store: &Kv, steamid: u64) -> crate::Result<usize> {
        let mut ids = boards(store, &self.map);
        ids.extend(self.boards.keys().cloned());
        ids.sort();
        ids.dedup();
        let mut n = 0;
        for id in ids {
            if self.remove(store, id.track, &id.style, steamid)? {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Forgets the loaded boards (they are read again when used).
    pub fn clear(&mut self) {
        self.boards.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(steamid: u64, ms: u64) -> Time {
        Time { steamid, name: format!("p{steamid}"), ms, ..Time::default() }
    }

    #[test]
    fn first_time_is_the_record() {
        let mut b = Board::default();
        let s = b.submit(t(1, 5000), 0);
        assert_eq!(s, Submitted { rank: 1, total: 1, previous_pb: None, improved: true, previous_record: None, new_record: true });
        assert_eq!(b.record().unwrap().ms, 5000);
    }

    #[test]
    fn personal_bests_and_ranks() {
        let mut b = Board::default();
        b.submit(t(1, 5000), 0);
        let s = b.submit(t(2, 6000), 0);
        assert_eq!((s.rank, s.total, s.improved, s.new_record), (2, 2, true, false));
        assert_eq!(s.previous_record.as_ref().map(|r| r.steamid), Some(1));
        // Slower than their PB: nothing changes but the count and the name.
        let s = b.submit(Time { name: "renamed".into(), ..t(2, 7000) }, 0);
        assert_eq!((s.rank, s.improved, s.previous_pb), (2, false, Some(6000)));
        assert_eq!(b.pb(2).unwrap().1.ms, 6000);
        assert_eq!(b.pb(2).unwrap().1.name, "renamed");
        // Beats the record.
        let s = b.submit(t(2, 4000), 0);
        assert!(s.improved && s.new_record);
        assert_eq!(s.previous_record.unwrap().steamid, 1);
        assert_eq!(s.previous_pb, Some(6000));
        assert_eq!(b.times.iter().map(|x| x.steamid).collect::<Vec<_>>(), vec![2, 1]);
        // The holder improving their own record is a new record too.
        assert!(b.submit(t(2, 3900), 0).new_record);
        assert_eq!(b.completions, 5);
        assert_eq!(b.times.len(), 2);
    }

    #[test]
    fn ties_keep_the_first() {
        let mut b = Board::default();
        b.submit(t(1, 5000), 0);
        let s = b.submit(t(2, 5000), 0);
        assert_eq!(s.rank, 2);
        assert!(s.improved && !s.new_record);
        assert_eq!(b.place_for(5000, 3), 3);
        assert_eq!(b.place_for(4999, 3), 1);
        assert_eq!(b.place_for(5000, 1), 2);
    }

    #[test]
    fn keeps_at_most_n() {
        let mut b = Board::default();
        for i in 1..=5 {
            b.submit(t(i, i * 1000), 3);
        }
        assert_eq!(b.times.len(), 3);
        assert_eq!(b.top(10).len(), 3);
        assert_eq!(b.top(2).iter().map(|x| x.ms).collect::<Vec<_>>(), vec![1000, 2000]);
        let s = b.submit(t(9, 9000), 3);
        assert!(s.improved && s.rank == 4, "too slow to be kept: ranked past the end");
        assert!(b.remove(1));
        assert!(!b.remove(1));
        assert_eq!(b.record().unwrap().steamid, 2);
    }

    #[test]
    fn stages_and_splits() {
        let mut b = Board::default();
        assert_eq!(b.submit_stage(2, 1, "a", 3000), Some(None));
        assert_eq!(b.submit_stage(2, 2, "b", 3500), None);
        assert_eq!(b.submit_stage(2, 2, "b", 2500).unwrap().unwrap().steamid, 1);
        assert_eq!(b.stage_record(2).unwrap().ms, 2500);
        assert_eq!(b.stage_record(1), None);
        assert_eq!(b.submit_stage(0, 1, "a", 1), None);
        let f = Finish { ms: 6000, stages: vec![1000, 2000, 3000], splits: vec![(1, 500)], teleports: 2, ..Finish::default() };
        let run = Time::from_finish(&f, 1, "a", 99);
        assert_eq!((run.ms, run.teleports, run.at), (6000, 2, 99));
        assert_eq!(run.stage_split(2), Some(1000));
        assert_eq!(run.stage_split(3), Some(3000));
        assert_eq!(run.stage_split(4), Some(6000));
        assert_eq!(run.stage_split(5), None);
        assert_eq!(run.stage_split(1), None);
        assert_eq!(run.split(1), Some(500));
        assert!(b.remove(2), "a stage record is a time too");
        assert_eq!(b.stage_record(2), None);
    }

    #[test]
    fn tp_board_includes_pro() {
        // kz: a PRO run goes on the PRO board and on the TP ("overall") board.
        let (mut pro, mut tp) = (Board::default(), Board::default());
        assert!(tp.submit(t(1, 500), 0).new_record);
        let run = t(2, 700);
        assert!(pro.submit(run.clone(), 0).new_record);
        assert!(!tp.submit(run, 0).new_record, "PRO record, not the overall one");
        assert_eq!(tp.times.len(), 2);
    }

    #[test]
    fn keys_and_saved_form() {
        assert_eq!(key("workshop/1/surf_A", Track::Bonus(2), ""), "times/surf_a/b2");
        assert_eq!(key("kz_x", Track::Main, "TP"), "times/kz_x/main/tp");
        assert_eq!(index_key("kz_x"), "boards/kz_x");
        let mut b = Board::default();
        b.submit(Time { stages: vec![1, 2], splits: vec![(1, 1)], ..t(1, 3) }, 0);
        b.submit_stage(2, 1, "a", 2);
        let bytes = rmp_serde::to_vec_named(&b).unwrap();
        assert_eq!(rmp_serde::from_slice::<Board>(&bytes).unwrap(), b);
        assert!(!b.is_empty());
        assert!(Board::default().is_empty());
        let mut ids = [BoardId::new(Track::Bonus(1), ""), BoardId::new(Track::Main, "tp"), BoardId::new(Track::Main, "pro")];
        ids.sort();
        assert_eq!(ids[0], BoardId::new(Track::Main, "pro"), "main first");
    }

    #[test]
    fn reads_surf_times_written_before() {
        // The surf plugin's `TrackTimes` / `Time`, as it saved them.
        #[derive(Serialize)]
        struct OldTime {
            steamid: u64,
            name: String,
            ms: u64,
            at: u64,
            stages: Vec<u64>,
            checkpoints: Vec<(u32, u64)>,
        }
        #[derive(Serialize)]
        struct OldTimes {
            times: Vec<OldTime>,
            stages: Vec<Option<StageBest>>,
            completions: u64,
        }
        let old = OldTimes {
            times: vec![OldTime { steamid: 7, name: "x".into(), ms: 1234, at: 5, stages: vec![1234], checkpoints: vec![(1, 600)] }],
            stages: vec![None, Some(StageBest { steamid: 7, name: "x".into(), ms: 900 })],
            completions: 3,
        };
        let b: Board = rmp_serde::from_slice(&rmp_serde::to_vec_named(&old).unwrap()).unwrap();
        assert_eq!(b.record().unwrap().split(1), Some(600));
        assert_eq!(b.record().unwrap().ms, 1234);
        assert_eq!(b.stage_record(2).unwrap().ms, 900);
        assert_eq!(b.completions, 3);
    }
}
