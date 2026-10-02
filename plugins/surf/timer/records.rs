//! Personal bests and records, per map and track: one time per player (their
//! best), sorted fastest first, plus the best time of each stage. Persisted in
//! the plugin's store (MessagePack, named fields) under one key per map and
//! track, so a new version reads what an old one saved.

use serde::{Deserialize, Serialize};

use super::zones::{Track, safe_map};

/// A player's best run on a track.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Time {
    pub steamid: u64,
    pub name: String,
    /// Milliseconds.
    pub ms: u64,
    /// Unix seconds when it was set.
    pub at: u64,
    /// How long each stage took in this run (ms).
    pub stages: Vec<u64>,
    /// (checkpoint number, ms since start).
    pub checkpoints: Vec<(u32, u64)>,
}

impl Time {
    /// Time at which this run reached stage `stage` (2..), from its stage durations.
    pub fn stage_split(&self, stage: u32) -> Option<u64> {
        let n = (stage as usize).checked_sub(1)?;
        (n >= 1 && n <= self.stages.len()).then(|| self.stages[..n].iter().sum())
    }

    pub fn checkpoint(&self, number: u32) -> Option<u64> {
        self.checkpoints.iter().find(|c| c.0 == number).map(|c| c.1)
    }
}

/// The best time of one stage, by anyone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StageBest {
    pub steamid: u64,
    pub name: String,
    pub ms: u64,
}

/// All times of one track of one map.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackTimes {
    /// One per player, fastest first.
    pub times: Vec<Time>,
    /// `stages[i]`: the record of stage i+1.
    pub stages: Vec<Option<StageBest>>,
    /// Finished runs, PBs or not.
    pub completions: u64,
}

/// What a finished run did to the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submitted {
    /// The player's place after this run (1 = record).
    pub rank: usize,
    /// Players with a time.
    pub total: usize,
    /// The player's best before (None: first finish).
    pub previous_pb: Option<u64>,
    /// Faster than their old best (or their first finish).
    pub improved: bool,
    /// The record before this run (it may have been the player's own).
    pub previous_record: Option<Time>,
    /// This run is the new record.
    pub new_record: bool,
}

impl TrackTimes {
    pub fn record(&self) -> Option<&Time> {
        self.times.first()
    }

    /// (place, time) of a player.
    pub fn pb(&self, steamid: u64) -> Option<(usize, &Time)> {
        self.times.iter().position(|t| t.steamid == steamid).map(|i| (i + 1, &self.times[i]))
    }

    /// The `n` fastest.
    pub fn top(&self, n: usize) -> &[Time] {
        &self.times[..n.min(self.times.len())]
    }

    /// Place a time of `ms` would get (1-based), not counting `steamid`'s own entry.
    pub fn place_for(&self, ms: u64, steamid: u64) -> usize {
        self.times.iter().filter(|t| t.steamid != steamid && t.ms <= ms).count() + 1
    }

    /// Records a finished run. Keeps at most `keep` times (0 = all): the
    /// slowest drop off.
    pub fn submit(&mut self, run: Time, keep: usize) -> Submitted {
        self.completions += 1;
        let previous_record = self.record().cloned();
        let old = self.times.iter().position(|t| t.steamid == run.steamid);
        let previous_pb = old.map(|i| self.times[i].ms);
        let improved = previous_pb.is_none_or(|pb| run.ms < pb);
        if improved {
            if let Some(i) = old {
                self.times.remove(i);
            }
            // After equal times: whoever got there first keeps the place.
            let at = self.times.partition_point(|t| t.ms <= run.ms);
            self.times.insert(at, run.clone());
            if keep > 0 && self.times.len() > keep {
                self.times.truncate(keep);
            }
        } else if let Some(i) = old {
            // Same best, but keep the name current.
            self.times[i].name = run.name.clone();
        }
        let rank = self.pb(run.steamid).map(|(r, _)| r).unwrap_or(self.times.len() + 1);
        let new_record = improved && rank == 1 && previous_record.as_ref().is_none_or(|r| run.ms < r.ms || r.steamid == run.steamid);
        Submitted { rank, total: self.times.len(), previous_pb, improved, previous_record, new_record }
    }

    /// A stage time. Returns `Some(previous record)` if it is the new stage record.
    pub fn submit_stage(&mut self, stage: u32, steamid: u64, name: &str, ms: u64) -> Option<Option<StageBest>> {
        let i = (stage as usize).checked_sub(1)?;
        if self.stages.len() <= i {
            self.stages.resize(i + 1, None);
        }
        let old = self.stages[i].clone();
        if old.as_ref().is_some_and(|o| o.ms <= ms) {
            return None;
        }
        self.stages[i] = Some(StageBest { steamid, name: name.into(), ms });
        Some(old)
    }

    pub fn stage_record(&self, stage: u32) -> Option<&StageBest> {
        self.stages.get((stage as usize).checked_sub(1)?)?.as_ref()
    }

    /// Removes a player's time. True if there was one.
    pub fn remove(&mut self, steamid: u64) -> bool {
        let n = self.times.len();
        self.times.retain(|t| t.steamid != steamid);
        for s in self.stages.iter_mut() {
            if s.as_ref().is_some_and(|b| b.steamid == steamid) {
                *s = None;
            }
        }
        n != self.times.len()
    }
}

/// Store key of a track's times.
pub fn store_key(map: &str, track: Track) -> String {
    format!("times/{}/{}", safe_map(map), track.key())
}

/// Reads a track's times from a store (empty if none).
pub fn load(store: &csrs::Kv, map: &str, track: Track) -> TrackTimes {
    store.get(&store_key(map, track)).unwrap_or_default()
}

pub fn save(store: &csrs::Kv, map: &str, track: Track, times: &TrackTimes) -> csrs::Result<()> {
    store.set(&store_key(map, track), times)
}

/// Store key of the list of tracks that have times on a map.
pub fn tracks_key(map: &str) -> String {
    format!("tracks/{}", safe_map(map))
}

/// Tracks of a map that have times, sorted (main first).
pub fn known_tracks(store: &csrs::Kv, map: &str) -> Vec<Track> {
    store.get(&tracks_key(map)).unwrap_or_default()
}

/// Notes that `track` has times on `map`.
pub fn add_track(store: &csrs::Kv, map: &str, track: Track) -> csrs::Result<()> {
    let mut v = known_tracks(store, map);
    if !v.contains(&track) {
        v.push(track);
        v.sort();
        store.set(&tracks_key(map), &v)?;
    }
    Ok(())
}

/// Unix seconds now.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(steamid: u64, ms: u64) -> Time {
        Time { steamid, name: format!("p{steamid}"), ms, ..Time::default() }
    }

    #[test]
    fn first_time_is_the_record() {
        let mut tt = TrackTimes::default();
        let s = tt.submit(t(1, 5000), 0);
        assert_eq!(s, Submitted { rank: 1, total: 1, previous_pb: None, improved: true, previous_record: None, new_record: true });
        assert_eq!(tt.record().unwrap().ms, 5000);
    }

    #[test]
    fn personal_bests_and_ranks() {
        let mut tt = TrackTimes::default();
        tt.submit(t(1, 5000), 0);
        let s = tt.submit(t(2, 6000), 0);
        assert_eq!((s.rank, s.total, s.improved, s.new_record), (2, 2, true, false));
        // Slower than their PB: nothing changes but the count.
        let s = tt.submit(t(2, 7000), 0);
        assert_eq!((s.rank, s.improved, s.previous_pb), (2, false, Some(6000)));
        assert_eq!(tt.pb(2).unwrap().1.ms, 6000);
        // Beats the record.
        let s = tt.submit(t(2, 4000), 0);
        assert!(s.improved && s.new_record);
        assert_eq!(s.previous_record.unwrap().steamid, 1);
        assert_eq!(s.previous_pb, Some(6000));
        assert_eq!(tt.times.iter().map(|x| x.steamid).collect::<Vec<_>>(), vec![2, 1]);
        // The holder improving their own record is a new record too.
        let s = tt.submit(t(2, 3900), 0);
        assert!(s.new_record);
        assert_eq!(tt.completions, 5);
        assert_eq!(tt.times.len(), 2);
    }

    #[test]
    fn ties_keep_the_first() {
        let mut tt = TrackTimes::default();
        tt.submit(t(1, 5000), 0);
        let s = tt.submit(t(2, 5000), 0);
        assert_eq!(s.rank, 2);
        assert!(!s.new_record);
        assert_eq!(tt.place_for(5000, 3), 3);
        assert_eq!(tt.place_for(4999, 3), 1);
        assert_eq!(tt.place_for(5000, 1), 2);
    }

    #[test]
    fn keeps_at_most_n() {
        let mut tt = TrackTimes::default();
        for i in 1..=5 {
            tt.submit(t(i, i * 1000), 3);
        }
        assert_eq!(tt.times.len(), 3);
        assert_eq!(tt.top(10).len(), 3);
        assert_eq!(tt.top(2).iter().map(|x| x.ms).collect::<Vec<_>>(), vec![1000, 2000]);
        // Too slow to be kept: rank past the end.
        let s = tt.submit(t(9, 9000), 3);
        assert_eq!(s.rank, 4);
        assert!(tt.remove(1));
        assert!(!tt.remove(1));
        assert_eq!(tt.record().unwrap().steamid, 2);
    }

    #[test]
    fn stages() {
        let mut tt = TrackTimes::default();
        assert_eq!(tt.submit_stage(2, 1, "a", 3000), Some(None));
        assert_eq!(tt.submit_stage(2, 2, "b", 3500), None);
        assert_eq!(tt.submit_stage(2, 2, "b", 2500).unwrap().unwrap().steamid, 1);
        assert_eq!(tt.stage_record(2).unwrap().ms, 2500);
        assert_eq!(tt.stage_record(1), None);
        assert_eq!(tt.submit_stage(0, 1, "a", 1), None);
        let run = Time { stages: vec![1000, 2000, 3000], checkpoints: vec![(1, 500)], ..t(1, 6000) };
        assert_eq!(run.stage_split(2), Some(1000));
        assert_eq!(run.stage_split(3), Some(3000));
        assert_eq!(run.stage_split(4), Some(6000));
        assert_eq!(run.stage_split(5), None);
        assert_eq!(run.stage_split(1), None);
        assert_eq!(run.checkpoint(1), Some(500));
        tt.remove(2);
        assert_eq!(tt.stage_record(2), None);
    }

    #[test]
    fn saved_form_reads_back() {
        let mut tt = TrackTimes::default();
        tt.submit(Time { stages: vec![1, 2], checkpoints: vec![(1, 1)], ..t(1, 3) }, 0);
        tt.submit_stage(2, 1, "a", 2);
        let bytes = rmp_serde::to_vec_named(&tt).unwrap();
        assert_eq!(rmp_serde::from_slice::<TrackTimes>(&bytes).unwrap(), tt);
        assert_eq!(store_key("workshop/1/surf_A", Track::Bonus(2)), "times/surf_a/b2");
    }
}
