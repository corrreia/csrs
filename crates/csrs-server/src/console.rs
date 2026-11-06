//! The game's console: every line it prints goes to
//! `logs/console-YYYYMMDD.log` (ANSI codes removed) and a ring buffer that
//! `csrs server logs -f`, `console` and the API read from.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const KEEP: usize = 5000;

struct Inner {
    lines: VecDeque<(u64, String)>,
    next: u64,
    day: String,
    file: Option<std::fs::File>,
}

pub struct Console {
    dir: PathBuf,
    inner: Mutex<Inner>,
    cond: Condvar,
}

impl Console {
    pub fn new(dir: PathBuf) -> Console {
        let _ = std::fs::create_dir_all(&dir);
        Console { dir, inner: Mutex::new(Inner { lines: VecDeque::new(), next: 1, day: String::new(), file: None }), cond: Condvar::new() }
    }

    /// Adds a line; returns its number.
    pub fn push(&self, raw: &str) -> u64 {
        let line = crate::util::strip_ansi(raw);
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let today = csrs_util::time::local_now().compact_date();
        if g.day != today || g.file.is_none() {
            g.file = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join(format!("console-{today}.log"))).ok();
            g.day = today;
        }
        if let Some(f) = g.file.as_mut() {
            let _ = writeln!(f, "{line}");
        }
        let n = g.next;
        g.next += 1;
        g.lines.push_back((n, line));
        if g.lines.len() > KEEP {
            g.lines.pop_front();
        }
        drop(g);
        self.cond.notify_all();
        n
    }

    /// The number the next line will get.
    pub fn next(&self) -> u64 {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).next
    }

    /// Lines numbered >= `from` (waits up to `wait` for the first one).
    pub fn since(&self, from: u64, wait: Duration) -> Vec<(u64, String)> {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if g.next <= from && !wait.is_zero() {
            g = self.cond.wait_timeout_while(g, wait, |i| i.next <= from).map(|(g, _)| g).unwrap_or_else(|p| p.into_inner().0);
        }
        g.lines.iter().filter(|(n, _)| *n >= from).cloned().collect()
    }

    /// The last `n` lines.
    pub fn tail(&self, n: usize) -> Vec<String> {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        g.lines.iter().rev().take(n).rev().map(|(_, l)| l.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_and_file() {
        let dir = std::env::temp_dir().join(format!("csrs-console-{}", std::process::id()));
        let c = Console::new(dir.clone());
        let a = c.push("\x1b[32mhello\x1b[0m");
        c.push("world");
        assert_eq!(c.since(a, Duration::ZERO).iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(), vec!["hello", "world"]);
        assert_eq!(c.tail(1), vec!["world"]);
        assert!(c.since(c.next(), Duration::from_millis(20)).is_empty());
        let text = std::fs::read_to_string(dir.join(format!("console-{}.log", csrs_util::time::local_now().compact_date()))).unwrap();
        assert_eq!(text, "hello\nworld\n");
        std::fs::remove_dir_all(&dir).ok();
    }
}
