//! One player's run: a small state machine fed with zone enter/leave events
//! and the current time, answering with what happened ([`Effect`]). No game
//! access: the caller keeps a `Run` per player (e.g. in `player.data()`).

use serde::{Deserialize, Serialize};

use super::zones::{Track, ZoneKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Phase {
    /// Not timing (just joined, teleported, used a checkpoint).
    #[default]
    Idle,
    /// Standing in a start zone: leaving it starts the timer.
    InStart,
    Running,
    /// Reached the end; stays until the next start.
    Finished,
}

/// A zone event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneEvent {
    Enter(ZoneKind),
    Leave(ZoneKind),
}

/// What a zone event did to the run. Times are milliseconds since the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Entered a start zone (the run was reset).
    EnteredStart { track: Track, was_running: bool },
    /// Left the start zone: the timer runs.
    Started { track: Track },
    /// Reached stage `stage`; `segment` is how long stage `stage - 1` took
    /// (stage numbers can skip: then it is the time since the last stage).
    Stage { stage: u32, at: u64, prev_stage: u32, segment: u64 },
    Checkpoint { number: u32, at: u64 },
    /// Reached the end. `stages[i]` is how long stage i+1 took (one entry for
    /// a linear course); `checkpoints` are (number, time) splits.
    Finished { track: Track, time: u64, stages: Vec<u64>, checkpoints: Vec<(u32, u64)> },
}

/// One player's run.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub phase: Phase,
    pub track: Track,
    /// Game time the timer started (seconds).
    pub started: f64,
    /// Current stage (1-based) and when it began.
    pub stage: u32,
    pub stage_started: f64,
    /// Durations of the stages finished so far (ms).
    pub stages: Vec<u64>,
    /// (checkpoint number, ms since start).
    pub checkpoints: Vec<(u32, u64)>,
    /// The last finished time (ms), shown until the next run starts.
    pub last_time: Option<u64>,
}

/// Seconds -> whole milliseconds (never negative).
pub fn ms(secs: f64) -> u64 {
    (secs.max(0.0) * 1000.0).round() as u64
}

impl Run {
    /// Stops timing (teleports, checkpoints, death).
    pub fn reset(&mut self) {
        *self = Run { last_time: self.last_time, ..Run::default() };
    }

    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }

    /// Time on the clock (ms), while running.
    pub fn elapsed(&self, now: f64) -> Option<u64> {
        self.is_running().then(|| ms(now - self.started))
    }

    /// Feeds one zone event at game time `now` (seconds).
    pub fn handle(&mut self, ev: ZoneEvent, now: f64) -> Option<Effect> {
        match ev {
            ZoneEvent::Enter(ZoneKind::Start(track)) => {
                let was_running = self.is_running();
                *self = Run { phase: Phase::InStart, track, stage: 1, last_time: self.last_time, ..Run::default() };
                Some(Effect::EnteredStart { track, was_running })
            }
            ZoneEvent::Leave(ZoneKind::Start(track)) => {
                if self.phase != Phase::InStart || self.track != track {
                    return None;
                }
                self.phase = Phase::Running;
                self.started = now;
                self.stage = 1;
                self.stage_started = now;
                Some(Effect::Started { track })
            }
            ZoneEvent::Enter(ZoneKind::End(track)) => {
                if !self.is_running() || self.track != track {
                    return None;
                }
                let time = ms(now - self.started);
                if track == Track::Main {
                    self.stages.push(ms(now - self.stage_started));
                }
                self.phase = Phase::Finished;
                self.last_time = Some(time);
                Some(Effect::Finished { track, time, stages: self.stages.clone(), checkpoints: self.checkpoints.clone() })
            }
            ZoneEvent::Enter(ZoneKind::Stage(n)) => {
                if !self.is_running() || self.track != Track::Main || n <= self.stage {
                    return None;
                }
                let segment = ms(now - self.stage_started);
                let prev_stage = self.stage;
                self.stages.push(segment);
                self.stage = n;
                self.stage_started = now;
                Some(Effect::Stage { stage: n, at: ms(now - self.started), prev_stage, segment })
            }
            ZoneEvent::Enter(ZoneKind::Checkpoint(n)) => {
                if !self.is_running() || self.checkpoints.iter().any(|c| c.0 == n) {
                    return None;
                }
                let at = ms(now - self.started);
                self.checkpoints.push((n, at));
                Some(Effect::Checkpoint { number: n, at })
            }
            ZoneEvent::Leave(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ZoneEvent::{Enter, Leave};

    const START: ZoneKind = ZoneKind::Start(Track::Main);
    const END: ZoneKind = ZoneKind::End(Track::Main);

    #[test]
    fn linear_run() {
        let mut r = Run::default();
        assert_eq!(r.handle(Enter(END), 1.0), None, "not running");
        assert_eq!(r.handle(Enter(START), 1.0), Some(Effect::EnteredStart { track: Track::Main, was_running: false }));
        assert_eq!(r.elapsed(2.0), None);
        assert_eq!(r.handle(Leave(START), 2.0), Some(Effect::Started { track: Track::Main }));
        assert_eq!(r.elapsed(3.5), Some(1500));
        assert_eq!(r.handle(Enter(ZoneKind::Checkpoint(1)), 5.0), Some(Effect::Checkpoint { number: 1, at: 3000 }));
        assert_eq!(r.handle(Enter(ZoneKind::Checkpoint(1)), 6.0), None, "a checkpoint counts once");
        let fin = r.handle(Enter(END), 12.25).unwrap();
        assert_eq!(fin, Effect::Finished { track: Track::Main, time: 10250, stages: vec![10250], checkpoints: vec![(1, 3000)] });
        assert_eq!(r.phase, Phase::Finished);
        assert_eq!(r.handle(Enter(END), 13.0), None, "finishes once");
        assert_eq!(r.last_time, Some(10250));
    }

    #[test]
    fn staged_run() {
        let mut r = Run::default();
        r.handle(Enter(START), 0.0);
        r.handle(Leave(START), 1.0);
        assert_eq!(r.handle(Enter(ZoneKind::Stage(2)), 11.0), Some(Effect::Stage { stage: 2, at: 10000, prev_stage: 1, segment: 10000 }));
        assert_eq!(r.handle(Enter(ZoneKind::Stage(2)), 12.0), None, "re-entering a stage start");
        assert_eq!(r.handle(Enter(ZoneKind::Stage(1)), 12.0), None);
        assert_eq!(r.handle(Enter(ZoneKind::Stage(4)), 31.0), Some(Effect::Stage { stage: 4, at: 30000, prev_stage: 2, segment: 20000 }));
        let Some(Effect::Finished { time, stages, .. }) = r.handle(Enter(END), 36.0) else { panic!() };
        assert_eq!(time, 35000);
        assert_eq!(stages, vec![10000, 20000, 5000]);
    }

    #[test]
    fn restarting_and_tracks() {
        let mut r = Run::default();
        r.handle(Enter(START), 0.0);
        r.handle(Leave(START), 1.0);
        assert_eq!(r.handle(Enter(START), 5.0), Some(Effect::EnteredStart { track: Track::Main, was_running: true }));
        assert_eq!(r.phase, Phase::InStart);
        // Leaving a different start does nothing.
        assert_eq!(r.handle(Leave(ZoneKind::Start(Track::Bonus(1))), 6.0), None);
        // Bonus run: the main end doesn't finish it, and no stages.
        let b = ZoneKind::Start(Track::Bonus(1));
        r.handle(Enter(b), 7.0);
        r.handle(Leave(b), 8.0);
        assert_eq!(r.handle(Enter(END), 9.0), None);
        assert_eq!(r.handle(Enter(ZoneKind::Stage(2)), 9.0), None);
        let Some(Effect::Finished { track, time, stages, .. }) = r.handle(Enter(ZoneKind::End(Track::Bonus(1))), 10.5) else { panic!() };
        assert_eq!((track, time, stages), (Track::Bonus(1), 2500, vec![]));
        // reset() keeps the last time for the HUD.
        r.reset();
        assert_eq!(r.phase, Phase::Idle);
        assert_eq!(r.last_time, Some(2500));
        assert_eq!(r.handle(Leave(START), 11.0), None, "leaving start without having entered it");
    }

    #[test]
    fn round_trips() {
        let mut r = Run::default();
        r.handle(Enter(START), 0.0);
        r.handle(Leave(START), 1.0);
        r.handle(Enter(ZoneKind::Checkpoint(2)), 2.0);
        let bytes = rmp_serde::to_vec_named(&r).unwrap();
        assert_eq!(rmp_serde::from_slice::<Run>(&bytes).unwrap(), r);
        assert_eq!(ms(-1.0), 0);
        assert_eq!(ms(1.25), 1250);
    }
}
