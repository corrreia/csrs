//! The supervisor's own helpers: local clock times for schedules, its log,
//! files (dated logs, trees, locks), console text.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use csrs_util::time::{local, local_now, unix_secs};

/// `2026-10-02 14:03:09` (local time).
pub fn timestamp(t: u64) -> String {
    local(t as i64).date_time()
}

/// `"05:00"` → (5, 0).
pub fn parse_clock(s: &str) -> Result<(u32, u32), String> {
    let (h, m) = s.trim().split_once(':').ok_or_else(|| format!("'{s}': expected HH:MM"))?;
    let (h, m): (u32, u32) = (h.parse().map_err(|_| format!("'{s}': bad hour"))?, m.parse().map_err(|_| format!("'{s}': bad minute"))?);
    if h > 23 || m > 59 {
        return Err(format!("'{s}': not a time of day"));
    }
    Ok((h, m))
}

/// The next unix time (after `now`) whose local clock reads `hh:mm`.
pub fn next_clock(now: u64, (hh, mm): (u32, u32)) -> u64 {
    let t = local(now as i64);
    let since_midnight = (t.hour * 3600 + t.minute * 60 + t.second) as i64;
    let target = (hh * 3600 + mm * 60) as i64;
    let mut delta = target - since_midnight;
    if delta <= 0 {
        delta += 86400;
    }
    // A daylight saving change in between moves the local clock; correct by
    // what it reads then.
    let then = local(now as i64 + delta);
    let drift = (target - (then.hour * 3600 + then.minute * 60) as i64 + 43200).rem_euclid(86400) - 43200;
    delta += drift;
    if delta <= 0 {
        delta += 86400;
    }
    now + delta as u64
}

/// Is the local clock inside `"04:00-07:00"` (wrapping past midnight allowed)?
pub fn in_window(now: u64, window: &str) -> Result<bool, String> {
    let (a, b) = window.split_once('-').ok_or_else(|| format!("'{window}': expected HH:MM-HH:MM"))?;
    let (a, b) = (parse_clock(a)?, parse_clock(b)?);
    let t = local(now as i64);
    let cur = t.hour * 60 + t.minute;
    let (a, b) = (a.0 * 60 + a.1, b.0 * 60 + b.1);
    Ok(if a <= b { cur >= a && cur < b } else { cur >= a || cur < b })
}

/// Removes ANSI escape sequences and carriage returns.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' {
            if it.peek() == Some(&'[') {
                it.next();
                for c in it.by_ref() {
                    if c.is_ascii_alphabetic() || c == '~' {
                        break;
                    }
                }
            } else {
                it.next();
            }
        } else if c != '\r' && (c == '\t' || !c.is_control()) {
            out.push(c);
        }
    }
    out
}

/// Deletes `<prefix>YYYYMMDD<suffix>` files in `dir` older than `keep` days.
pub fn prune_dated(dir: &Path, prefix: &str, suffix: &str, keep_days: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let cutoff = unix_secs().saturating_sub(keep_days * 86400);
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(prefix) && name.ends_with(suffix)) {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).is_some_and(|d| d.as_secs() < cutoff);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ---------------------------------------------------------------------------
// The supervisor's log: logs/supervisor-YYYYMMDD.log and stderr
// ---------------------------------------------------------------------------

static LOG: Mutex<Option<(PathBuf, String, Option<std::fs::File>)>> = Mutex::new(None);

pub fn log_init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    *LOG.lock().unwrap_or_else(|p| p.into_inner()) = Some((dir.to_path_buf(), String::new(), None));
}

pub fn log(level: &str, msg: &str) {
    let now = local_now();
    let line = format!("{} [{level}] {msg}", now.date_time());
    eprintln!("{line}");
    let mut g = LOG.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((dir, day, file)) = g.as_mut() {
        let t = now.compact_date();
        if *day != t || file.is_none() {
            *file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("supervisor-{t}.log"))).ok();
            *day = t;
        }
        if let Some(f) = file {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Copies a tree (files and folders; symlinks as links), leaving out `target/`
/// build folders. Returns the number of files.
pub fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(dst)?;
    let mut n = 0;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let (s, d) = (e.path(), dst.join(e.file_name()));
        let ft = e.file_type()?;
        if ft.is_dir() {
            if e.file_name() == "target" {
                continue;
            }
            n += copy_dir(&s, &d)?;
        } else if ft.is_symlink() {
            let t = std::fs::read_link(&s)?;
            let _ = std::fs::remove_file(&d);
            std::os::unix::fs::symlink(t, &d)?;
        } else {
            std::fs::copy(&s, &d)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Opens (creating) a lock file and takes `flock` `op` on it (`LOCK_EX`,
/// `LOCK_SH`, with `LOCK_NB` to not wait). The lock lasts as long as the file
/// stays open. `Ok(None)`: someone else holds it (with `LOCK_NB`).
pub fn lock_file(path: &Path, op: libc::c_int) -> std::io::Result<Option<std::fs::File>> {
    use std::os::fd::AsRawFd;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path)?;
    if unsafe { libc::flock(f.as_raw_fd(), op) } != 0 {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::WouldBlock { Ok(None) } else { Err(e) };
    }
    Ok(Some(f))
}

#[macro_export]
macro_rules! info { ($($a:tt)*) => { $crate::util::log("info", &format!($($a)*)) } }
#[macro_export]
macro_rules! warn { ($($a:tt)*) => { $crate::util::log("warn", &format!($($a)*)) } }
#[macro_export]
macro_rules! error { ($($a:tt)*) => { $crate::util::log("error", &format!($($a)*)) } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks() {
        assert_eq!(parse_clock("05:00").unwrap(), (5, 0));
        assert!(parse_clock("25:00").is_err());
        let now = unix_secs();
        let five = next_clock(now, (5, 0));
        assert!(five > now && five <= now + 86400);
        let t = local(five as i64);
        assert_eq!((t.hour, t.minute), (5, 0));
        // At 05:00 local time, whatever the time zone and the hour the test runs.
        assert!(in_window(five, "04:00-06:00").unwrap());
        assert!(!in_window(five, "05:01-06:00").unwrap());
        assert!(!in_window(five, "04:00-05:00").unwrap(), "the end is outside the window");
        assert!(in_window(five, "23:00-05:30").unwrap(), "windows wrap past midnight");
        assert!(!in_window(five, "23:00-04:30").unwrap());
        assert!(in_window(five, "x").is_err());
    }

    #[test]
    fn locks() {
        let dir = std::env::temp_dir().join(format!("csrs-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.lock");
        let held = lock_file(&p, libc::LOCK_EX | libc::LOCK_NB).unwrap();
        assert!(held.is_some());
        assert!(lock_file(&p, libc::LOCK_EX | libc::LOCK_NB).unwrap().is_none(), "held by the first");
        drop(held);
        assert!(lock_file(&p, libc::LOCK_SH | libc::LOCK_NB).unwrap().is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ansi() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m text\r"), "red text");
        assert_eq!(strip_ansi("a\tb"), "a\tb");
    }
}
