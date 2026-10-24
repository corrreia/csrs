//! Small helpers: durations, local time, the supervisor's own log, files.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// `"5m"`, `"15s"`, `"2h30m"`, `"1d"`, `"500ms"`; `""`, `"off"` and `"never"` = `None`.
pub fn parse_duration(s: &str) -> Result<Option<Duration>, String> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("never") {
        return Ok(None);
    }
    let mut total = Duration::ZERO;
    let mut num = String::new();
    let mut chars = s.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        let mut unit = c.to_string();
        if c == 'm' && chars.peek() == Some(&'s') {
            unit.push(chars.next().unwrap());
        }
        let n: f64 = num.parse().map_err(|_| format!("'{s}': expected a number before '{unit}'"))?;
        num.clear();
        let secs = match unit.as_str() {
            "ms" => n / 1000.0,
            "s" => n,
            "m" => n * 60.0,
            "h" => n * 3600.0,
            "d" => n * 86400.0,
            _ => return Err(format!("'{s}': unknown unit '{unit}' (use ms, s, m, h, d)")),
        };
        total += Duration::from_secs_f64(secs);
        any = true;
    }
    if !num.is_empty() {
        // A bare number means seconds.
        total += Duration::from_secs_f64(num.parse().map_err(|_| format!("'{s}' is not a duration"))?);
        any = true;
    }
    if !any {
        return Err(format!("'{s}' is not a duration"));
    }
    Ok(Some(total))
}

pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s == 0 {
        return format!("{}ms", d.as_millis());
    }
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    let mut out = String::new();
    if h > 0 {
        out += &format!("{h}h");
    }
    if m > 0 {
        out += &format!("{m}m");
    }
    if sec > 0 || out.is_empty() {
        out += &format!("{sec}s");
    }
    out
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Local time of `t`: (year, month, day, hour, minute, second, weekday 0=Sunday).
pub fn local(t: u64) -> (i32, u32, u32, u32, u32, u32, u32) {
    let tt = t as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&tt, &mut tm) };
    (tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32, tm.tm_hour as u32, tm.tm_min as u32, tm.tm_sec as u32, tm.tm_wday as u32)
}

/// `20261002`
pub fn today() -> String {
    let (y, mo, d, ..) = local(unix_now());
    format!("{y:04}{mo:02}{d:02}")
}

/// `2026-10-02 14:03:09`
pub fn timestamp(t: u64) -> String {
    let (y, mo, d, h, mi, s, _) = local(t);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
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
    let (_, _, _, h, m, s, _) = local(now);
    let since_midnight = (h * 3600 + m * 60 + s) as i64;
    let target = (hh * 3600 + mm * 60) as i64;
    let mut delta = target - since_midnight;
    if delta <= 0 {
        delta += 86400;
    }
    // A daylight saving change in between moves the local clock; correct by
    // what it reads then.
    let (_, _, _, h, m, ..) = local(now + delta as u64);
    let drift = (target - (h * 3600 + m * 60) as i64 + 43200).rem_euclid(86400) - 43200;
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
    let (_, _, _, h, m, ..) = local(now);
    let cur = h * 60 + m;
    let (a, b) = (a.0 * 60 + a.1, b.0 * 60 + b.1);
    Ok(if a <= b { cur >= a && cur < b } else { cur >= a || cur < b })
}

/// Writes a file atomically (temporary file, sync, rename).
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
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
    let cutoff = unix_now().saturating_sub(keep_days * 86400);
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
    let line = format!("{} [{level}] {msg}", timestamp(unix_now()));
    eprintln!("{line}");
    let mut g = LOG.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((dir, day, file)) = g.as_mut() {
        let t = today();
        if *day != t || file.is_none() {
            *file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("supervisor-{t}.log"))).ok();
            *day = t;
        }
        if let Some(f) = file {
            let _ = writeln!(f, "{line}");
        }
    }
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
    fn durations() {
        assert_eq!(parse_duration("5m").unwrap(), Some(Duration::from_secs(300)));
        assert_eq!(parse_duration("2h30m").unwrap(), Some(Duration::from_secs(9000)));
        assert_eq!(parse_duration("500ms").unwrap(), Some(Duration::from_millis(500)));
        assert_eq!(parse_duration("90").unwrap(), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("1d").unwrap(), Some(Duration::from_secs(86400)));
        assert_eq!(parse_duration("").unwrap(), None);
        assert_eq!(parse_duration("off").unwrap(), None);
        assert!(parse_duration("5x").is_err());
        assert!(parse_duration("m").is_err());
        assert_eq!(format_duration(Duration::from_secs(3725)), "1h2m5s");
        assert_eq!(format_duration(Duration::from_secs(60)), "1m");
    }

    #[test]
    fn clocks() {
        assert_eq!(parse_clock("05:00").unwrap(), (5, 0));
        assert!(parse_clock("25:00").is_err());
        let now = unix_now();
        let five = next_clock(now, (5, 0));
        assert!(five > now && five <= now + 86400);
        let (_, _, _, h, m, ..) = local(five);
        assert_eq!((h, m), (5, 0));
        // At 05:00 local time, whatever the time zone and the hour the test runs.
        assert!(in_window(five, "04:00-06:00").unwrap());
        assert!(!in_window(five, "05:01-06:00").unwrap());
        assert!(!in_window(five, "04:00-05:00").unwrap(), "the end is outside the window");
        assert!(in_window(five, "23:00-05:30").unwrap(), "windows wrap past midnight");
        assert!(!in_window(five, "23:00-04:30").unwrap());
        assert!(in_window(five, "x").is_err());
    }

    #[test]
    fn ansi() {
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m text\r"), "red text");
        assert_eq!(strip_ansi("a\tb"), "a\tb");
    }
}
