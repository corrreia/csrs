//! Crashes: what the report says, the history, and what to do about a crash
//! loop (`[crashes]` in csrs.toml).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::{Crashes as Rules, dur};

/// One unexpected end of the game process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Crash {
    /// Unix time.
    pub time: u64,
    /// "crash" or "hang".
    pub kind: String,
    /// "SIGSEGV (invalid memory access)", "exit code 1", ...
    pub signal: String,
    /// The plugin whose code was running ("" = none named).
    pub plugin: String,
    /// The report file (in the instance's logs/).
    pub report: String,
    pub uptime: u64,
    /// The process ran in safe mode / vanilla.
    pub safe_mode: bool,
    pub vanilla: bool,
}

/// What a crash report says.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub path: PathBuf,
    pub signal: String,
    pub plugin: String,
}

/// The newest `crash-<time>.txt` written at or after `since` (unix time).
pub fn newest_report(logs: &Path, since: u64) -> Option<Report> {
    let mut best: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(logs).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(t) = name.strip_prefix("crash-").and_then(|n| n.strip_suffix(".txt")).and_then(|n| n.parse::<u64>().ok()) else { continue };
        if t + 2 >= since && best.as_ref().is_none_or(|(b, _)| t > *b) {
            best = Some((t, e.path()));
        }
    }
    let (_, path) = best?;
    let text = std::fs::read_to_string(&path).ok()?;
    Some(parse_report(&path, &text))
}

pub fn parse_report(path: &Path, text: &str) -> Report {
    let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).unwrap_or("").to_string();
    let mut plugin = field("plugin running on this thread:");
    if plugin.starts_with("none") {
        plugin.clear();
    }
    Report { path: path.to_path_buf(), signal: field("signal:"), plugin }
}

/// `addr2line` over a report's frames from our own libraries; appended to the
/// report. The libraries are still on disk right after the crash.
pub fn symbolize(report: &Path) {
    let Ok(text) = std::fs::read_to_string(report) else { return };
    if text.contains("\nsymbolized backtrace") {
        return;
    }
    let mut out = String::new();
    for (i, line) in text.lines().skip_while(|l| !l.starts_with("backtrace")).skip(1).take_while(|l| !l.trim().is_empty()).enumerate() {
        let Some((path, rest)) = line.split_once("(+") else { continue };
        let Some(offset) = rest.split(')').next() else { continue };
        let file = Path::new(path);
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !(name == "csrs.so" || path.contains("/cache/loaded/")) || !file.exists() {
            continue;
        }
        let Ok(o) = std::process::Command::new("addr2line").args(["-f", "-C", "-i", "-e", path, offset]).output() else { return };
        let text = String::from_utf8_lossy(&o.stdout);
        let pairs: Vec<&str> = text.lines().collect();
        for (j, chunk) in pairs.chunks(2).enumerate() {
            let func = chunk.first().copied().unwrap_or("??");
            let at = chunk.get(1).copied().unwrap_or("??");
            let at = at.rsplit_once("/src/").map(|(_, f)| format!("src/{f}")).unwrap_or_else(|| at.to_string());
            let indent = if j == 0 { format!("  #{i:<2} ") } else { "       ".to_string() };
            out.push_str(&format!("{indent}{func}  ({name})\n       {at}\n"));
        }
    }
    if !out.is_empty() {
        let full = format!("{text}\nsymbolized backtrace (function, then file:line; inlined calls indented):\n{out}");
        let _ = std::fs::write(report, full);
    }
}

/// Text for a wait status: "SIGSEGV", "exit code 1".
pub fn describe(status: &std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    if let Some(sig) = status.signal() {
        let name = match sig {
            libc::SIGSEGV => "SIGSEGV",
            libc::SIGABRT => "SIGABRT",
            libc::SIGKILL => "SIGKILL",
            libc::SIGBUS => "SIGBUS",
            libc::SIGILL => "SIGILL",
            libc::SIGFPE => "SIGFPE",
            libc::SIGTERM => "SIGTERM",
            libc::SIGINT => "SIGINT",
            _ => "",
        };
        if name.is_empty() { format!("signal {sig}") } else { name.to_string() }
    } else {
        format!("exit code {}", status.code().unwrap_or(-1))
    }
}

/// What to do before the next start.
#[derive(Debug, PartialEq, Default)]
pub struct Decision {
    pub quarantine: Option<String>,
    pub rollback: bool,
    pub safe_mode: bool,
    pub vanilla: bool,
}

/// Crashes counted for the rules: those after the last `reset_after` quiet period.
fn recent(history: &[Crash], now: u64, within: Duration) -> impl Iterator<Item = &Crash> {
    history.iter().filter(move |c| c.time + within.as_secs() >= now)
}

/// Applies the rules to the history (the newest crash is last).
pub fn decide(rules: &Rules, history: &[Crash], now: u64, upgraded_at: Option<u64>) -> Decision {
    let mut d = Decision::default();
    let Some(last) = history.last() else { return d };
    let q = &rules.quarantine;
    if q.enabled && !last.plugin.is_empty() {
        let within = dur(&q.within, Duration::from_secs(3600)).unwrap_or(Duration::MAX / 4);
        let window: Vec<&Crash> = recent(history, now, within).collect();
        let last_n = &window[window.len().saturating_sub(q.of_last.max(1) as usize)..];
        let same = last_n.iter().filter(|c| c.plugin == last.plugin).count() as u32;
        if same >= q.crashes.max(1) {
            d.quarantine = Some(last.plugin.clone());
            return d;
        }
    }
    if let (Some(at), Some(w)) = (upgraded_at, dur(&rules.rollback_after_upgrade, Duration::from_secs(3600)))
        && last.time <= at + w.as_secs() && last.time >= at && !last.vanilla {
            d.rollback = true;
            return d;
        }
    let s = &rules.safe_mode;
    if s.enabled {
        let within = dur(&s.within, Duration::from_secs(600)).unwrap_or(Duration::MAX / 4);
        let n = recent(history, now, within).filter(|c| !c.vanilla).count() as u32;
        if n >= s.crashes.max(1) {
            // Already crashing in safe mode: the game itself (or Metamod) is the problem.
            let in_safe = recent(history, now, within).filter(|c| c.safe_mode).count();
            if in_safe >= 2 && rules.vanilla_fallback {
                d.vanilla = true;
            } else {
                d.safe_mode = true;
            }
        }
    }
    d
}

/// Forgets crashes older than `reset_after` of quiet (keeps the list short).
pub fn prune(history: &mut Vec<Crash>, rules: &Rules, now: u64) {
    let reset = dur(&rules.reset_after, Duration::from_secs(3600)).map(|d| d.as_secs()).unwrap_or(u64::MAX / 4);
    if history.last().is_some_and(|c| c.time + reset < now) {
        history.clear();
    }
    let keep = 50;
    if history.len() > keep {
        let n = history.len() - keep;
        history.drain(..n);
    }
}

/// Deletes crash reports beyond the newest `keep`.
pub fn prune_reports(logs: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(logs) else { return };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-"))).collect();
    files.sort();
    if files.len() > keep {
        for f in &files[..files.len() - keep] {
            let _ = std::fs::remove_file(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(time: u64, plugin: &str) -> Crash {
        Crash { time, kind: "crash".into(), plugin: plugin.into(), ..Default::default() }
    }

    #[test]
    fn report_parsing() {
        let text = "csrs crash report\n\nsignal:  SIGSEGV (invalid memory access)\naddress: 0x0\nplugin running on this thread: match\n\nbacktrace (...):\n";
        let r = parse_report(Path::new("/x/crash-1.txt"), text);
        assert_eq!((r.signal.as_str(), r.plugin.as_str()), ("SIGSEGV (invalid memory access)", "match"));
        let r = parse_report(Path::new("x"), "plugin running on this thread: none (the core, the game, or a plugin's own thread)\n");
        assert_eq!(r.plugin, "");
        let dir = std::env::temp_dir().join(format!("csrs-crashes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("crash-100.txt"), "plugin running on this thread: old\n").unwrap();
        std::fs::write(dir.join("crash-200.txt"), "plugin running on this thread: new\n").unwrap();
        assert_eq!(newest_report(&dir, 150).unwrap().plugin, "new");
        assert!(newest_report(&dir, 300).is_none(), "older than this process");
        prune_reports(&dir, 1);
        assert!(!dir.join("crash-100.txt").exists() && dir.join("crash-200.txt").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn quarantine_after_two_of_three() {
        let r = Rules::default();
        let now = 10_000;
        assert_eq!(decide(&r, &[c(now - 60, "match")], now, None), Decision::default());
        let d = decide(&r, &[c(now - 600, "match"), c(now - 60, "match")], now, None);
        assert_eq!(d.quarantine.as_deref(), Some("match"));
        // An hour apart: not the same incident.
        assert_eq!(decide(&r, &[c(now - 7200, "match"), c(now - 60, "match")], now, None).quarantine, None);
        // Disabled.
        let mut off = Rules::default();
        off.quarantine.enabled = false;
        assert_eq!(decide(&off, &[c(now - 600, "match"), c(now - 60, "match")], now, None).quarantine, None);
    }

    #[test]
    fn rollback_then_safe_mode_then_vanilla() {
        let r = Rules::default();
        let now = 10_000;
        assert!(decide(&r, &[c(now - 10, "")], now, Some(now - 300)).rollback);
        assert!(!decide(&r, &[c(now - 10, "")], now, Some(now - 7200)).rollback, "the upgrade was long ago");
        let three = [c(now - 300, ""), c(now - 200, ""), c(now - 100, "")];
        assert!(decide(&r, &three, now, None).safe_mode);
        let mut safe = three.to_vec();
        safe.push(Crash { safe_mode: true, ..c(now - 50, "") });
        safe.push(Crash { safe_mode: true, ..c(now - 10, "") });
        let d = decide(&r, &safe, now, None);
        assert!(d.vanilla && !d.safe_mode, "{d:?}");
        let no_vanilla = Rules { vanilla_fallback: false, ..Rules::default() };
        assert!(decide(&no_vanilla, &safe, now, None).safe_mode);
    }

    #[test]
    fn quiet_resets() {
        let r = Rules::default();
        let mut h = vec![c(100, "a"), c(200, "a")];
        prune(&mut h, &r, 200 + 3601);
        assert!(h.is_empty());
    }
}
