//! The event log: everything that happened, in order, each with a sequence
//! number. Extensions read it from `GET /api/events?since=<seq>` and continue
//! where they stopped, so an event isn't lost because a notifier was
//! restarting at the same moment.
//!
//! Stored as `events/events-YYYYMMDD.jsonl` (one JSON object per line), kept
//! `logs.events_keep_days` days, and in memory for streaming.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub seq: u64,
    /// Unix milliseconds.
    pub time: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub instance: String,
    pub body: Value,
}

struct Inner {
    events: VecDeque<Event>,
    next: u64,
    day: String,
    file: Option<std::fs::File>,
}

pub struct Events {
    dir: PathBuf,
    instance: String,
    keep_days: u64,
    inner: Mutex<Inner>,
    cond: Condvar,
}

/// Does `kind` match one of the globs (`server.*`, `*.ended`, `*`, `match.ended`)? No globs = everything.
pub fn matches(globs: &[String], kind: &str) -> bool {
    globs.is_empty() || csrs_ipc::glob::matches_any(globs, kind)
}

impl Events {
    pub fn open(dir: PathBuf, instance: &str, keep_days: u64) -> Events {
        let _ = std::fs::create_dir_all(&dir);
        crate::util::prune_dated(&dir, "events-", ".jsonl", keep_days);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect())
            .unwrap_or_default();
        files.sort();
        let mut events = VecDeque::new();
        for f in files {
            for line in std::fs::read_to_string(&f).unwrap_or_default().lines() {
                if let Ok(e) = serde_json::from_str::<Event>(line) {
                    events.push_back(e);
                }
            }
        }
        let next = events.back().map(|e| e.seq + 1).unwrap_or(1);
        Events { dir, instance: instance.to_string(), keep_days, inner: Mutex::new(Inner { events, next, day: String::new(), file: None }), cond: Condvar::new() }
    }

    pub fn publish(&self, kind: &str, body: Value) -> Event {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let e = Event { seq: g.next, time: crate::util::unix_ms(), kind: kind.to_string(), instance: self.instance.clone(), body };
        g.next += 1;
        let today = crate::util::today();
        if g.day != today || g.file.is_none() {
            g.file = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join(format!("events-{today}.jsonl"))).ok();
            if !g.day.is_empty() {
                crate::util::prune_dated(&self.dir, "events-", ".jsonl", self.keep_days);
                let cutoff = crate::util::unix_ms().saturating_sub(self.keep_days * 86_400_000);
                while g.events.front().is_some_and(|e| e.time < cutoff) {
                    g.events.pop_front();
                }
            }
            g.day = today;
        }
        if let Some(f) = g.file.as_mut()
            && let Ok(line) = serde_json::to_string(&e)
        {
            let _ = writeln!(f, "{line}");
        }
        g.events.push_back(e.clone());
        drop(g);
        self.cond.notify_all();
        e
    }

    /// The last sequence number given out (0 = none yet).
    pub fn last(&self) -> u64 {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).next - 1
    }

    /// Events with seq > `after` matching `globs` (waits up to `wait` if there
    /// are none yet), and the sequence number scanned up to: continue from it.
    pub fn after(&self, after: u64, globs: &[String], wait: Duration, max: usize) -> (Vec<Event>, u64) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if g.next <= after + 1 && !wait.is_zero() {
            g = self.cond.wait_timeout_while(g, wait, |i| i.next <= after + 1).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
        }
        let mut out = Vec::new();
        let mut upto = after.max(g.next - 1);
        for e in g.events.iter().filter(|e| e.seq > after) {
            if out.len() == max {
                upto = e.seq - 1;
                break;
            }
            if matches(globs, &e.kind) {
                out.push(e.clone());
            }
        }
        (out, upto)
    }

    /// The newest `n` events matching `globs`, oldest first.
    pub fn recent(&self, globs: &[String], n: usize) -> Vec<Event> {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<Event> = g.events.iter().rev().filter(|e| matches(globs, &e.kind)).take(n).cloned().collect();
        v.reverse();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn log_survives_restart() {
        let dir = std::env::temp_dir().join(format!("csrs-events-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ev = Events::open(dir.clone(), "main", 7);
        assert_eq!(ev.last(), 0);
        ev.publish("server.started", json!({"map": "de_dust2"}));
        ev.publish("player.connected", json!({"name": "a"}));
        ev.publish("server.crashed", json!({"plugin": "x"}));
        let (matched, upto) = ev.after(0, &["server.*".into()], Duration::ZERO, 100);
        assert_eq!((matched.len(), upto), (2, 3), "two match; scanned up to the newest, so a filtered stream doesn't rescan");
        assert_eq!(ev.after(0, &[], Duration::ZERO, 1).1, 1, "stopped early: continue after the first");
        assert_eq!(ev.after(1, &[], Duration::ZERO, 100).0.len(), 2);
        drop(ev);
        let ev = Events::open(dir.clone(), "main", 7);
        assert_eq!(ev.last(), 3, "numbering continues after a restart");
        let e = ev.publish("x", json!(null));
        assert_eq!(e.seq, 4);
        assert_eq!(ev.recent(&[], 2).iter().map(|e| e.seq).collect::<Vec<_>>(), vec![3, 4]);
        // Waiting for a new one.
        assert!(ev.after(4, &[], Duration::from_millis(20), 10).0.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn globs() {
        assert!(matches(&[], "a.b"));
        assert!(matches(&["server.*".into()], "server.crashed"));
        assert!(!matches(&["server.*".into()], "update.available"));
        assert!(matches(&["match.ended".into(), "*".into()], "anything"));
        // The same globs extensions use (csrs-ext): a leading or inner * too.
        assert!(matches(&["*.ended".into()], "match.ended"));
        assert!(matches(&["s?rver.*".into()], "server.hung"));
        assert!(!matches(&["*.ended".into()], "match.started"));
    }
}
