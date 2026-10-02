//! One timed attempt at a course, counted in server ticks.

use serde::{Deserialize, Serialize};

/// Which board a finished run goes on: PRO runs used no teleport, TP runs did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub enum RunKind {
    #[default]
    Pro,
    Tp,
}

impl RunKind {
    pub const ALL: [RunKind; 2] = [RunKind::Pro, RunKind::Tp];

    /// The kind of a run with this many teleports.
    pub fn of(teleports: u32) -> RunKind {
        if teleports == 0 { RunKind::Pro } else { RunKind::Tp }
    }

    /// "pro" / "tp" (parameters, API, events).
    pub fn key(self) -> &'static str {
        match self {
            RunKind::Pro => "pro",
            RunKind::Tp => "tp",
        }
    }

    /// "PRO" / "TP" (what players read; the same in every language).
    pub fn label(self) -> &'static str {
        match self {
            RunKind::Pro => "PRO",
            RunKind::Tp => "TP",
        }
    }

    pub fn parse(s: &str) -> Option<RunKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pro" | "p" => Some(RunKind::Pro),
            "tp" | "nub" | "overall" | "t" => Some(RunKind::Tp),
            _ => None,
        }
    }
}

/// A running (or paused) attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    /// 0 = the main course, 1.. = bonuses.
    pub course: u32,
    pub start_tick: i64,
    /// Set while paused: the tick it was paused at.
    pub paused_since: Option<i64>,
    /// Ticks spent paused before the current pause.
    pub paused_ticks: i64,
    pub checkpoints: u32,
    pub teleports: u32,
}

/// A run that reached the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finish {
    pub course: u32,
    pub ticks: i64,
    pub checkpoints: u32,
    pub teleports: u32,
    pub kind: RunKind,
}

impl Run {
    pub fn start(course: u32, now: i64) -> Run {
        Run { course, start_tick: now, ..Run::default() }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_since.is_some()
    }

    /// Ticks run so far, pauses left out.
    pub fn elapsed(&self, now: i64) -> i64 {
        let end = self.paused_since.unwrap_or(now);
        (end - self.start_tick - self.paused_ticks).max(0)
    }

    /// Stops the clock. False if it was already paused.
    pub fn pause(&mut self, now: i64) -> bool {
        if self.is_paused() {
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

    pub fn kind(&self) -> RunKind {
        RunKind::of(self.teleports)
    }

    /// Saved a checkpoint.
    pub fn checkpoint(&mut self) {
        self.checkpoints += 1;
    }

    /// Went back to a checkpoint (the run becomes a TP run).
    pub fn teleport(&mut self) {
        self.teleports += 1;
    }

    /// The result if the run ended now (a paused run ends at its pause).
    pub fn finish(&self, now: i64) -> Finish {
        Finish { course: self.course, ticks: self.elapsed(now), checkpoints: self.checkpoints, teleports: self.teleports, kind: self.kind() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_without_pauses() {
        let mut r = Run::start(0, 100);
        assert_eq!(r.elapsed(164), 64);
        assert!(r.pause(200));
        assert!(!r.pause(210));
        assert_eq!(r.elapsed(1000), 100, "paused: the clock stands still");
        assert!(r.resume(300));
        assert!(!r.resume(301));
        assert_eq!(r.elapsed(364), 164);
        r.pause(400);
        r.resume(464);
        assert_eq!(r.finish(500).ticks, 400 - 100 - 100 + 36);
        assert_eq!(Run::start(0, 50).elapsed(10), 0, "never negative");
    }

    #[test]
    fn pro_until_the_first_teleport() {
        let mut r = Run::start(2, 0);
        r.checkpoint();
        r.checkpoint();
        assert_eq!(r.kind(), RunKind::Pro, "checkpoints alone keep it PRO");
        r.teleport();
        let f = r.finish(640);
        assert_eq!(f, Finish { course: 2, ticks: 640, checkpoints: 2, teleports: 1, kind: RunKind::Tp });
        assert_eq!(RunKind::of(0), RunKind::Pro);
        assert_eq!(RunKind::parse("TP"), Some(RunKind::Tp));
        assert_eq!(RunKind::parse("pro"), Some(RunKind::Pro));
        assert_eq!(RunKind::parse("x"), None);
    }

    #[test]
    fn survives_encoding() {
        let mut r = Run::start(1, 7);
        r.pause(9);
        let bytes = rmp_serde::to_vec_named(&r).unwrap();
        assert_eq!(rmp_serde::from_slice::<Run>(&bytes).unwrap(), r);
    }
}
