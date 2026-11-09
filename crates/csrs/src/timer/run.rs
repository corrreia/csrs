//! One player's run: a small state machine fed with zone events and the
//! current server tick, answering with what happened ([`Effect`]). No game
//! access: the plugin keeps a `Run` per player (in `player.data()`, so it
//! survives hot reloads) and turns effects into chat lines and records.
//!
//! The clock counts ticks (`ctx.tick()`), pauses left out; every time it
//! reports is in milliseconds.
//!
//! - Surf and bhop: `Enter(Start)` resets, `Leave(Start)` starts, stage and
//!   checkpoint zones split, `Enter(End)` finishes.
//! - KZ: buttons `Press(Start)` (starts at once) and `Press(End)`; [`Run::pause`],
//!   [`Run::resume`], [`Run::save_checkpoint`] and [`Run::teleport`] count what
//!   the PRO/TP boards need.
//! - A style (`"normal"`, `"sideways"`, ...) is the plugin's: it is kept
//!   across runs and comes back in [`Finish::style`].

use serde::{Deserialize, Serialize};

use super::ticks_to_ms;
use super::zones::{Track, ZoneKind};

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Phase {
    /// Not timing (just joined, teleported, died, stopped).
    #[default]
    Idle,
    /// Standing in a start zone: leaving it starts the timer.
    InStart,
    /// The timer runs (or is paused: [`Run::is_paused`]).
    Running,
    /// Reached the end; stays until the next start.
    Finished,
}

/// A zone event for one player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ZoneEvent {
    /// Walked into a zone (a trigger's `OnStartTouch`, a drawn box).
    Enter(ZoneKind),
    /// Walked out of a zone (`OnEndTouch`, a drawn box).
    Leave(ZoneKind),
    /// Pressed a zone button (`func_button` `OnPressed`): a start starts the
    /// timer at once (restarting a run), anything else acts like entering it.
    Press(ZoneKind),
}

/// A finished run. Times are milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Finish {
    /// The track it was on.
    pub track: Track,
    /// The time, pauses left out.
    pub ms: u64,
    /// `stages[i]`: how long stage i+1 took (one entry on a linear main
    /// course, none on a bonus).
    pub stages: Vec<u64>,
    /// Checkpoint zone splits: (checkpoint number, time since the start).
    pub splits: Vec<(u32, u64)>,
    /// Checkpoints the player saved (`!cp`).
    pub saves: u32,
    /// Times the player went back to a checkpoint (`!tp`).
    pub teleports: u32,
    /// The run's style ([`Run::style`]).
    pub style: String,
}

/// What a zone event did to the run. Times are milliseconds since the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Entered a start zone: the run was reset and waits for them to leave.
    EnteredStart {
        /// The start's track.
        track: Track,
        /// A run was going (it is gone now).
        was_running: bool,
    },
    /// The timer runs (left the start zone, or pressed a start button).
    Started {
        /// The run's track.
        track: Track,
        /// A run was going and was restarted (a start button pressed mid-run).
        restarted: bool,
    },
    /// Reached the start of stage `stage`. `segment` is how long stage
    /// `prev_stage` took (stage numbers can skip: then it is the time since
    /// the last stage).
    Stage {
        /// The stage reached.
        stage: u32,
        /// Time since the start.
        at: u64,
        /// The stage left.
        prev_stage: u32,
        /// Time spent in `prev_stage`.
        segment: u64,
    },
    /// Passed checkpoint zone `number` (once per run).
    Checkpoint {
        /// The checkpoint.
        number: u32,
        /// Time since the start.
        at: u64,
    },
    /// Reached the end.
    Finished(Finish),
}

/// One player's run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    /// Where the run is.
    pub phase: Phase,
    /// The track being run (or waited for, in a start zone).
    pub track: Track,
    /// The plugin's style for this player's runs (kept by [`Run::reset`] and new starts).
    pub style: String,
    /// Tick the timer started.
    pub start_tick: i64,
    /// Set while paused: the tick it was paused at.
    pub paused_since: Option<i64>,
    /// Ticks spent paused before the current pause.
    pub paused_ticks: i64,
    /// Current stage (1-based).
    pub stage: u32,
    /// Clock time (ms) the current stage began at.
    pub stage_started: u64,
    /// Durations of the stages finished so far (ms).
    pub stages: Vec<u64>,
    /// Checkpoint zone splits: (number, ms since the start).
    pub splits: Vec<(u32, u64)>,
    /// Checkpoints saved during this run.
    pub saves: u32,
    /// Teleports to a checkpoint during this run.
    pub teleports: u32,
    /// The last finished time (ms), kept to show until the next run finishes.
    pub last_time: Option<u64>,
}

impl Run {
    /// An idle run with a style.
    pub fn with_style(style: &str) -> Run {
        Run { style: style.into(), ..Run::default() }
    }

    /// Stops timing (teleports, death, noclip, leaving the mode). Keeps the
    /// style and the last time.
    pub fn reset(&mut self) {
        *self = Run { style: std::mem::take(&mut self.style), last_time: self.last_time, ..Run::default() };
    }

    /// Whether the timer runs (paused or not).
    pub fn is_running(&self) -> bool {
        self.phase == Phase::Running
    }

    pub fn is_paused(&self) -> bool {
        self.is_running() && self.paused_since.is_some()
    }

    /// Ticks on the clock while running, pauses left out.
    pub fn elapsed_ticks(&self, now: i64) -> Option<i64> {
        self.is_running().then(|| self.clock_ticks(now))
    }

    /// Time on the clock (ms) while running, pauses left out.
    pub fn elapsed(&self, now: i64) -> Option<u64> {
        self.elapsed_ticks(now).map(ticks_to_ms)
    }

    fn clock_ticks(&self, now: i64) -> i64 {
        let end = self.paused_since.unwrap_or(now);
        (end - self.start_tick - self.paused_ticks).max(0)
    }

    fn clock(&self, now: i64) -> u64 {
        ticks_to_ms(self.clock_ticks(now))
    }

    /// Stops the clock. False if not running or already paused.
    pub fn pause(&mut self, now: i64) -> bool {
        if !self.is_running() || self.paused_since.is_some() {
            return false;
        }
        self.paused_since = Some(now);
        true
    }

    /// Starts the clock again. False if it wasn't paused.
    pub fn resume(&mut self, now: i64) -> bool {
        let Some(since) = self.paused_since.take() else { return false };
        self.paused_ticks += (now - since).max(0);
        true
    }

    /// The player saved a checkpoint.
    pub fn save_checkpoint(&mut self) {
        self.saves = self.saves.saturating_add(1);
    }

    /// The player went back to a checkpoint (or teleported some other way
    /// the mode counts). A running run counts it. Standing in a start zone, it
    /// cancels the pending start (back to idle): a teleport out of the zone
    /// must not start the timer where the player lands. Otherwise nothing.
    pub fn teleport(&mut self) {
        match self.phase {
            Phase::Running => self.teleports = self.teleports.saturating_add(1),
            Phase::InStart => self.reset(),
            Phase::Idle | Phase::Finished => {}
        }
    }

    /// Starts the timer on `track` now (a start button, a command), whatever
    /// the run was doing.
    pub fn start(&mut self, track: Track, now: i64) -> Effect {
        let restarted = self.is_running();
        *self = Run { phase: Phase::Running, track, start_tick: now, stage: 1, style: std::mem::take(&mut self.style), last_time: self.last_time, ..Run::default() };
        Effect::Started { track, restarted }
    }

    /// Feeds one zone event at tick `now`.
    pub fn handle(&mut self, ev: ZoneEvent, now: i64) -> Option<Effect> {
        match ev {
            ZoneEvent::Enter(ZoneKind::Start(track)) => {
                let was_running = self.is_running();
                *self = Run { phase: Phase::InStart, track, stage: 1, style: std::mem::take(&mut self.style), last_time: self.last_time, ..Run::default() };
                Some(Effect::EnteredStart { track, was_running })
            }
            ZoneEvent::Leave(ZoneKind::Start(track)) => {
                if self.phase != Phase::InStart || self.track != track {
                    return None;
                }
                Some(self.start(track, now))
            }
            ZoneEvent::Press(ZoneKind::Start(track)) => Some(self.start(track, now)),
            ZoneEvent::Leave(_) => None,
            ZoneEvent::Enter(kind) | ZoneEvent::Press(kind) => {
                if !self.is_running() || self.paused_since.is_some() {
                    return None;
                }
                self.reach(kind, now)
            }
        }
    }

    /// A zone other than a start, reached while the clock runs.
    fn reach(&mut self, kind: ZoneKind, now: i64) -> Option<Effect> {
        let at = self.clock(now);
        match kind {
            ZoneKind::End(track) => {
                if self.track != track {
                    return None;
                }
                if track == Track::Main {
                    self.stages.push(at.saturating_sub(self.stage_started));
                }
                self.phase = Phase::Finished;
                self.last_time = Some(at);
                Some(Effect::Finished(Finish {
                    track,
                    ms: at,
                    stages: self.stages.clone(),
                    splits: self.splits.clone(),
                    saves: self.saves,
                    teleports: self.teleports,
                    style: self.style.clone(),
                }))
            }
            ZoneKind::Stage(n) => {
                if self.track != Track::Main || n <= self.stage {
                    return None;
                }
                let segment = at.saturating_sub(self.stage_started);
                let prev_stage = self.stage;
                self.stages.push(segment);
                self.stage = n;
                self.stage_started = at;
                Some(Effect::Stage { stage: n, at, prev_stage, segment })
            }
            ZoneKind::Checkpoint(n) => {
                if self.splits.iter().any(|c| c.0 == n) {
                    return None;
                }
                self.splits.push((n, at));
                Some(Effect::Checkpoint { number: n, at })
            }
            ZoneKind::Start(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ZoneEvent::{Enter, Leave, Press};

    const START: ZoneKind = ZoneKind::Start(Track::Main);
    const END: ZoneKind = ZoneKind::End(Track::Main);
    use crate::timer::secs_to_ticks as t;

    #[test]
    fn linear_run() {
        let mut r = Run::default();
        assert_eq!(r.handle(Enter(END), t(1.0)), None, "not running");
        assert_eq!(r.handle(Enter(START), t(1.0)), Some(Effect::EnteredStart { track: Track::Main, was_running: false }));
        assert_eq!(r.elapsed(t(2.0)), None);
        assert_eq!(r.handle(Leave(START), t(2.0)), Some(Effect::Started { track: Track::Main, restarted: false }));
        assert_eq!(r.elapsed(t(3.5)), Some(1500));
        assert_eq!(r.handle(Enter(ZoneKind::Checkpoint(1)), t(5.0)), Some(Effect::Checkpoint { number: 1, at: 3000 }));
        assert_eq!(r.handle(Enter(ZoneKind::Checkpoint(1)), t(6.0)), None, "a checkpoint counts once");
        let Some(Effect::Finished(f)) = r.handle(Enter(END), t(12.25)) else { panic!() };
        assert_eq!(f, Finish { track: Track::Main, ms: 10250, stages: vec![10250], splits: vec![(1, 3000)], ..Finish::default() });
        assert_eq!(r.phase, Phase::Finished);
        assert_eq!(r.handle(Enter(END), t(13.0)), None, "finishes once");
        assert_eq!(r.last_time, Some(10250));
    }

    #[test]
    fn staged_run() {
        let mut r = Run::default();
        r.handle(Enter(START), 0);
        r.handle(Leave(START), t(1.0));
        assert_eq!(r.handle(Enter(ZoneKind::Stage(2)), t(11.0)), Some(Effect::Stage { stage: 2, at: 10000, prev_stage: 1, segment: 10000 }));
        assert_eq!(r.handle(Enter(ZoneKind::Stage(2)), t(12.0)), None, "re-entering a stage start");
        assert_eq!(r.handle(Enter(ZoneKind::Stage(1)), t(12.0)), None);
        assert_eq!(r.handle(Enter(ZoneKind::Stage(4)), t(31.0)), Some(Effect::Stage { stage: 4, at: 30000, prev_stage: 2, segment: 20000 }));
        let Some(Effect::Finished(f)) = r.handle(Enter(END), t(36.0)) else { panic!() };
        assert_eq!(f.ms, 35000);
        assert_eq!(f.stages, vec![10000, 20000, 5000]);
        // Odd tick counts: the stages still add up to the time exactly.
        let mut r = Run::default();
        r.start(Track::Main, 0);
        r.handle(Enter(ZoneKind::Stage(2)), 1);
        r.handle(Enter(ZoneKind::Stage(3)), 3);
        let Some(Effect::Finished(f)) = r.handle(Enter(END), 5) else { panic!() };
        assert_eq!(f.stages.iter().sum::<u64>(), f.ms);
    }

    #[test]
    fn restarting_and_tracks() {
        let mut r = Run::default();
        r.handle(Enter(START), 0);
        r.handle(Leave(START), t(1.0));
        assert_eq!(r.handle(Enter(START), t(5.0)), Some(Effect::EnteredStart { track: Track::Main, was_running: true }));
        assert_eq!(r.phase, Phase::InStart);
        assert_eq!(r.handle(Leave(ZoneKind::Start(Track::Bonus(1))), t(6.0)), None, "leaving another start");
        // Bonus run: the main end doesn't finish it, and no stages.
        let b = ZoneKind::Start(Track::Bonus(1));
        r.handle(Enter(b), t(7.0));
        r.handle(Leave(b), t(8.0));
        assert_eq!(r.handle(Enter(END), t(9.0)), None);
        assert_eq!(r.handle(Enter(ZoneKind::Stage(2)), t(9.0)), None);
        let Some(Effect::Finished(f)) = r.handle(Enter(ZoneKind::End(Track::Bonus(1))), t(10.5)) else { panic!() };
        assert_eq!((f.track, f.ms, f.stages), (Track::Bonus(1), 2500, vec![]));
        // reset() keeps the last time for the HUD.
        r.reset();
        assert_eq!(r.phase, Phase::Idle);
        assert_eq!(r.last_time, Some(2500));
        assert_eq!(r.handle(Leave(START), t(11.0)), None, "leaving a start without having entered it");
    }

    #[test]
    fn buttons_pauses_and_counts() {
        let mut r = Run::with_style("pro");
        assert!(!r.pause(0), "nothing to pause");
        assert_eq!(r.handle(Press(START), 100), Some(Effect::Started { track: Track::Main, restarted: false }));
        assert_eq!(r.elapsed_ticks(164), Some(64));
        assert!(r.pause(200));
        assert!(!r.pause(210));
        assert!(r.is_paused());
        assert_eq!(r.elapsed_ticks(1000), Some(100), "paused: the clock stands still");
        assert_eq!(r.handle(Press(END), 1000), None, "no finishing while paused");
        assert!(r.resume(300));
        assert!(!r.resume(301));
        assert_eq!(r.elapsed_ticks(364), Some(164));
        r.save_checkpoint();
        r.save_checkpoint();
        r.teleport();
        let Some(Effect::Finished(f)) = r.handle(Press(END), 424) else { panic!() };
        assert_eq!((f.ms, f.saves, f.teleports, f.style.as_str()), (3500, 2, 1, "pro"));
        // A start button mid-run restarts it with fresh counts, same style.
        r.start(Track::Bonus(2), 500);
        r.teleport();
        assert_eq!(r.handle(Press(ZoneKind::Start(Track::Bonus(2))), 600), Some(Effect::Started { track: Track::Bonus(2), restarted: true }));
        assert_eq!((r.teleports, r.style.as_str(), r.start_tick), (0, "pro", 600));
        r.reset();
        assert_eq!(r.style, "pro", "the style stays");
        assert_eq!(Run { phase: Phase::Running, start_tick: 50, ..Run::default() }.elapsed_ticks(10), Some(0), "never negative");
    }

    /// A teleport while standing in a start zone (to a checkpoint in the end
    /// zone) starts no run: the tracker's Leave(Start) and Enter(End) on the
    /// next tick do nothing (finding
    /// plugins/kz/actions.rs:go_to:instart-teleport-uncounted).
    #[test]
    fn a_teleport_out_of_the_start_cancels_it() {
        let mut r = Run::with_style("pro");
        assert!(matches!(r.handle(Enter(START), 100), Some(Effect::EnteredStart { .. })));
        r.teleport();
        assert_eq!((r.phase, r.style.as_str()), (Phase::Idle, "pro"));
        assert_eq!(r.handle(Leave(START), 101), None);
        assert_eq!(r.handle(Enter(END), 101), None);
        // Walking back into the start and out of it starts a run as usual.
        r.handle(Enter(START), 200);
        assert_eq!(r.handle(Leave(START), 210), Some(Effect::Started { track: Track::Main, restarted: false }));
        // Idle or finished: nothing to count.
        let mut idle = Run::default();
        idle.teleport();
        assert_eq!(idle, Run::default());
    }

}
