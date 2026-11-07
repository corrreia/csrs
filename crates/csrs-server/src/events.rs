//! The event log: everything that happened, in order, each with a sequence
//! number. Extensions read it from `GET /api/events?since=<seq>` and continue
//! where they stopped, so an event isn't lost because a notifier was
//! restarting at the same moment.
//!
//! Stored as `events/events-YYYYMMDD.jsonl` (one JSON object per line), kept
//! `logs.events_keep_days` days (the newest file stays however old, so the
//! numbering continues after a long stop), and in memory for streaming.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

pub use csrs_ipc::event::{Event, TypeFilter};
use serde_json::Value;

use crate::util::EVENT_LOG;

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

impl Events {
    pub fn open(dir: PathBuf, instance: &str, keep_days: u64) -> Events {
        let _ = std::fs::create_dir_all(&dir);
        EVENT_LOG.prune_keeping_newest(&dir, keep_days);
        let mut events = VecDeque::new();
        for f in EVENT_LOG.all(&dir) {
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
        let e = Event { seq: g.next, time: csrs_util::time::unix_ms(), kind: kind.to_string(), instance: self.instance.clone(), body };
        g.next += 1;
        let today = csrs_util::time::local_now().compact_date();
        let mut prune = false;
        if g.day != today || g.file.is_none() {
            g.file = std::fs::OpenOptions::new().create(true).append(true).open(EVENT_LOG.of(&self.dir, &today)).ok();
            if !g.day.is_empty() {
                let cutoff = csrs_util::time::unix_ms().saturating_sub(self.keep_days * 86_400_000);
                while g.events.front().is_some_and(|e| e.time < cutoff) {
                    g.events.pop_front();
                }
                prune = true;
            }
            g.day = today;
        }
        if let Some(f) = g.file.as_mut()
            && let Ok(line) = serde_json::to_string(&e)
        {
            let _ = writeln!(f, "{line}");
        }
        if prune {
            // After the write, so the newest file (kept) holds this number.
            EVENT_LOG.prune_keeping_newest(&self.dir, self.keep_days);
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

    /// Events with seq > `after` of the `types` (waits up to `wait` if there
    /// are none yet), and the sequence number scanned up to: continue from it.
    pub fn after(&self, after: u64, types: &TypeFilter, wait: Duration, max: usize) -> (Vec<Event>, u64) {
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
            if types.matches(&e.kind) {
                out.push(e.clone());
            }
        }
        (out, upto)
    }

    /// The newest `n` events of the `types`, oldest first.
    pub fn recent(&self, types: &TypeFilter, n: usize) -> Vec<Event> {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut v: Vec<Event> = g.events.iter().rev().filter(|e| types.matches(&e.kind)).take(n).cloned().collect();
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
        let dir = crate::home::temp_dir("events");
        let ev = Events::open(dir.clone(), "main", 7);
        assert_eq!(ev.last(), 0);
        ev.publish("server.started", json!({"map": "de_dust2"}));
        ev.publish("player.connected", json!({"name": "a"}));
        ev.publish("server.crashed", json!({"plugin": "x"}));
        let all = TypeFilter::default();
        let (matched, upto) = ev.after(0, &TypeFilter::parse("server.*"), Duration::ZERO, 100);
        assert_eq!((matched.len(), upto), (2, 3), "two match; scanned up to the newest, so a filtered stream doesn't rescan");
        assert_eq!(ev.after(0, &all, Duration::ZERO, 1).1, 1, "stopped early: continue after the first");
        assert_eq!(ev.after(1, &all, Duration::ZERO, 100).0.len(), 2);
        drop(ev);
        let ev = Events::open(dir.clone(), "main", 7);
        assert_eq!(ev.last(), 3, "numbering continues after a restart");
        let e = ev.publish("x", json!(null));
        assert_eq!(e.seq, 4);
        assert_eq!(ev.recent(&all, 2).iter().map(|e| e.seq).collect::<Vec<_>>(), vec![3, 4]);
        // Waiting for a new one.
        assert!(ev.after(4, &all, Duration::from_millis(20), 10).0.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn numbering_continues_after_a_stop_longer_than_the_kept_days() {
        for keep_days in [7, 0] {
            let dir = crate::home::temp_dir("events-stop");
            let ev = Events::open(dir.clone(), "main", keep_days);
            for _ in 0..3 {
                ev.publish("x", json!(null));
            }
            drop(ev);
            let old = std::time::SystemTime::now() - Duration::from_secs(30 * 86400);
            for f in EVENT_LOG.all(&dir) {
                std::fs::OpenOptions::new().append(true).open(f).unwrap().set_modified(old).unwrap();
            }
            let ev = Events::open(dir.clone(), "main", keep_days);
            assert_eq!(ev.publish("x", json!(null)).seq, 4, "extensions resume after their stored number (keep_days {keep_days})");
            std::fs::remove_dir_all(&dir).ok();
        }
    }
}
