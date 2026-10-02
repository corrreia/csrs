//! Personal bests and map records: per map, per course, one board per
//! [`RunKind`]. A board keeps each player's best time only, fastest first.

use std::collections::BTreeMap;

use csrs::prelude::*;
use serde::{Deserialize, Serialize};

use super::run::RunKind;

/// One player's best time on a board.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub steamid: u64,
    /// Name when the time was set.
    pub name: String,
    pub ticks: i64,
    pub checkpoints: u32,
    pub teleports: u32,
    /// Unix seconds.
    pub at: u64,
}

/// What submitting a time did to a board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submitted {
    /// The time is the player's new personal best (or their first).
    pub improved: bool,
    /// The player's best before this run.
    pub previous: Option<i64>,
    /// The player's rank on the board now (1 = record holder).
    pub rank: usize,
    /// Players on the board now.
    pub total: usize,
    /// The time is the new map record (fastest on the board).
    pub map_record: bool,
    /// The record before this run (if someone held it).
    pub previous_record: Option<Record>,
}

/// Fastest first, one entry per player.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    pub entries: Vec<Record>,
}

impl Board {
    /// The record holder.
    pub fn best(&self) -> Option<&Record> {
        self.entries.first()
    }

    /// A player's rank (1-based) and record.
    pub fn rank_of(&self, steamid: u64) -> Option<(usize, &Record)> {
        self.entries.iter().enumerate().find(|(_, r)| r.steamid == steamid).map(|(i, r)| (i + 1, r))
    }

    /// Adds a time. Only a player's best is kept; `max` (0 = no limit) drops the
    /// slowest players once the board is full. Equal times rank by who set it first.
    pub fn submit(&mut self, rec: Record, max: usize) -> Submitted {
        let previous_record = self.best().cloned();
        let previous = self.rank_of(rec.steamid).map(|(_, r)| r.ticks);
        let improved = previous.is_none_or(|p| rec.ticks < p);
        let steamid = rec.steamid;
        if improved {
            self.entries.retain(|r| r.steamid != steamid);
            let at = self.entries.partition_point(|r| r.ticks <= rec.ticks);
            self.entries.insert(at, rec);
            if max > 0 && self.entries.len() > max {
                self.entries.truncate(max);
            }
        }
        let rank = self.rank_of(steamid).map(|(r, _)| r).unwrap_or(self.entries.len() + 1);
        let map_record = improved && rank == 1;
        Submitted { improved, previous, rank, total: self.entries.len(), map_record, previous_record }
    }

    /// Removes a player's time. True if they had one.
    pub fn remove(&mut self, steamid: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|r| r.steamid != steamid);
        before != self.entries.len()
    }
}

/// The boards of one course.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CourseBoards {
    pub pro: Board,
    pub tp: Board,
}

impl CourseBoards {
    pub fn board(&self, kind: RunKind) -> &Board {
        match kind {
            RunKind::Pro => &self.pro,
            RunKind::Tp => &self.tp,
        }
    }

    pub fn board_mut(&mut self, kind: RunKind) -> &mut Board {
        match kind {
            RunKind::Pro => &mut self.pro,
            RunKind::Tp => &mut self.tp,
        }
    }
}

/// What a finished run did on each board it went on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunResult {
    pub pro: Option<Submitted>,
    pub tp: Option<Submitted>,
}

impl RunResult {
    /// The result on the run's own board.
    pub fn own(&self, kind: RunKind) -> Option<&Submitted> {
        match kind {
            RunKind::Pro => self.pro.as_ref(),
            RunKind::Tp => self.tp.as_ref(),
        }
    }
}

/// Every course's boards on one map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapRecords {
    pub courses: BTreeMap<u32, CourseBoards>,
}

impl MapRecords {
    pub fn board(&self, course: u32, kind: RunKind) -> Option<&Board> {
        self.courses.get(&course).map(|c| c.board(kind))
    }

    /// Adds a finished run: a PRO run goes on the PRO board, and also on the TP
    /// board when `tp_includes_pro` (the TP board is then the "overall" one, as
    /// on GOKZ); a TP run goes on the TP board.
    pub fn submit(&mut self, course: u32, kind: RunKind, rec: Record, tp_includes_pro: bool, max: usize) -> RunResult {
        let boards = self.courses.entry(course).or_default();
        match kind {
            RunKind::Pro => RunResult {
                tp: tp_includes_pro.then(|| boards.tp.submit(rec.clone(), max)),
                pro: Some(boards.pro.submit(rec, max)),
            },
            RunKind::Tp => RunResult { pro: None, tp: Some(boards.tp.submit(rec, max)) },
        }
    }

    /// Removes a player's times on every course and board. How many were removed.
    pub fn remove_player(&mut self, steamid: u64) -> usize {
        let mut n = 0;
        for c in self.courses.values_mut() {
            n += c.pro.remove(steamid) as usize + c.tp.remove(steamid) as usize;
        }
        self.courses.retain(|_, c| !c.pro.entries.is_empty() || !c.tp.entries.is_empty());
        n
    }

    /// Courses with at least one time, in order.
    pub fn course_list(&self) -> Vec<u32> {
        self.courses.keys().copied().collect()
    }
}

/// Store key of a map's records (`<prefix><map>`).
fn key(prefix: &str, map: &str) -> String {
    format!("{prefix}{}", map.to_ascii_lowercase())
}

/// A map's records from the plugin's persistent store.
pub fn load(ctx: &Ctx, prefix: &str, map: &str) -> MapRecords {
    ctx.store().get(&key(prefix, map)).unwrap_or_default()
}

pub fn save(ctx: &Ctx, prefix: &str, map: &str, recs: &MapRecords) -> Result<()> {
    ctx.store().set(&key(prefix, map), recs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(steamid: u64, ticks: i64) -> Record {
        Record { steamid, name: format!("p{steamid}"), ticks, ..Record::default() }
    }

    #[test]
    fn personal_bests_and_records() {
        let mut b = Board::default();
        let s = b.submit(rec(1, 1000), 0);
        assert!(s.improved && s.map_record && s.previous.is_none() && s.previous_record.is_none());
        assert_eq!((s.rank, s.total), (1, 1));

        let s = b.submit(rec(2, 1200), 0);
        assert!(s.improved && !s.map_record);
        assert_eq!((s.rank, s.total), (2, 2));
        assert_eq!(s.previous_record.as_ref().map(|r| r.steamid), Some(1));

        // Slower than their own best: nothing changes.
        let s = b.submit(rec(2, 1300), 0);
        assert!(!s.improved);
        assert_eq!(s.previous, Some(1200));
        assert_eq!(s.rank, 2);
        assert_eq!(b.rank_of(2).unwrap().1.ticks, 1200);

        // Beats the record: one entry per player, new holder first.
        let s = b.submit(rec(2, 900), 0);
        assert!(s.improved && s.map_record);
        assert_eq!(s.previous, Some(1200));
        assert_eq!(s.previous_record.unwrap().steamid, 1);
        assert_eq!(b.entries.iter().map(|r| r.steamid).collect::<Vec<_>>(), vec![2, 1]);

        // A tie doesn't take the record from whoever set it first.
        let s = b.submit(rec(3, 900), 0);
        assert!(s.improved && !s.map_record);
        assert_eq!(s.rank, 2);
    }

    #[test]
    fn full_boards_drop_the_slowest() {
        let mut b = Board::default();
        for (id, t) in [(1, 100), (2, 200), (3, 300)] {
            b.submit(rec(id, t), 3);
        }
        let s = b.submit(rec(4, 150), 3);
        assert_eq!(s.rank, 2);
        assert_eq!(b.entries.len(), 3);
        assert!(b.rank_of(3).is_none());
        let s = b.submit(rec(5, 999), 3);
        assert!(s.improved && s.rank == 4, "too slow for the board: ranked past the end");
        assert!(b.remove(1));
        assert!(!b.remove(1));
    }

    #[test]
    fn pro_runs_count_overall() {
        let mut m = MapRecords::default();
        let r = m.submit(0, RunKind::Tp, rec(1, 500), true, 0);
        assert!(r.pro.is_none() && r.tp.as_ref().unwrap().map_record);
        // A slower PRO run: PRO record, but not the overall (TP) record.
        let r = m.submit(0, RunKind::Pro, rec(2, 700), true, 0);
        assert!(r.own(RunKind::Pro).unwrap().map_record);
        assert!(!r.tp.as_ref().unwrap().map_record);
        assert_eq!(m.board(0, RunKind::Tp).unwrap().entries.len(), 2);
        // Separate boards.
        let r = m.submit(1, RunKind::Pro, rec(3, 10), false, 0);
        assert!(r.tp.is_none());
        assert!(m.board(1, RunKind::Tp).unwrap().entries.is_empty());
        assert_eq!(m.course_list(), vec![0, 1]);
        assert_eq!(m.remove_player(2), 2);
        assert_eq!(m.remove_player(3), 1);
        assert_eq!(m.course_list(), vec![0], "empty courses go");
    }

    #[test]
    fn survives_encoding() {
        let mut m = MapRecords::default();
        m.submit(0, RunKind::Pro, rec(1, 640), true, 0);
        let bytes = rmp_serde::to_vec_named(&m).unwrap();
        assert_eq!(rmp_serde::from_slice::<MapRecords>(&bytes).unwrap(), m);
    }
}
