//! Crashes: what the report says, the history, and what to do about a crash
//! loop (`[crashes]` in csrs.toml).

use std::path::{Path, PathBuf};
use std::time::Duration;

use csrs_ipc::layout::crash;

use crate::config::{Crashes as Rules, duration};

pub use csrs_ipc::status::{Crash, CrashKind};

/// What a crash report says.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub path: PathBuf,
    pub signal: String,
    pub plugin: String,
}

/// Hang dumps (gdb's backtraces of every thread): `logs/hang-<unix time>.txt`,
/// named like crash reports.
const HANG_PREFIX: &str = "hang-";

pub fn hang_file_name(unix: u64) -> String {
    format!("{HANG_PREFIX}{unix}{}", crash::SUFFIX)
}

/// The Unix time in a hang dump's file name.
fn hang_time_of(name: &str) -> Option<u64> {
    name.strip_prefix(HANG_PREFIX)?.strip_suffix(crash::SUFFIX)?.parse().ok()
}

/// The newest crash report written at or after `since` (the process's start, unix time).
pub fn newest_report(logs: &Path, since: u64) -> Option<Report> {
    // The report's name has whole seconds; the start time too, taken a moment before the process ran.
    const CLOCK_SLACK: u64 = 2;
    let mut best: Option<(u64, PathBuf)> = None;
    for e in std::fs::read_dir(logs).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(t) = crash::time_of(&name) else { continue };
        if t + CLOCK_SLACK >= since && best.as_ref().is_none_or(|(b, _)| t > *b) {
            best = Some((t, e.path()));
        }
    }
    let (_, path) = best?;
    let text = std::fs::read_to_string(&path).ok()?;
    let s = crash::parse(&text);
    Some(Report { path, signal: s.signal, plugin: s.plugin })
}

/// `addr2line` over a report's frames from our own libraries; appended to the
/// report. The libraries are still on disk right after the crash.
pub fn symbolize(report: &Path) {
    let Ok(text) = std::fs::read_to_string(report) else { return };
    if text.contains(crash::SYMBOLIZED) {
        return;
    }
    let mut out = String::new();
    for (i, (path, offset)) in crash::frames(&text).into_iter().enumerate() {
        let file = Path::new(path);
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !crash::ours(path) || !file.exists() {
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
        let full = format!("{text}\n{}\n{out}", crash::SYMBOLIZED);
        let _ = csrs_util::fs::write_atomic(report, full.as_bytes());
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

/// Crashes counted for the rules: those of the last `within` that no quarantine settled.
fn recent(history: &[Crash], now: u64, within: Duration) -> impl Iterator<Item = &Crash> {
    history.iter().filter(move |c| !c.settled && c.time.saturating_add(within.as_secs()) >= now)
}

/// Applies the rules to the history (the newest crash is last).
/// `plugin_changed`: when the code of the plugin it names last changed.
pub fn decide(rules: &Rules, history: &[Crash], now: u64, upgraded_at: Option<u64>, plugin_changed: Option<u64>) -> Decision {
    let mut d = Decision::default();
    let Some(last) = history.last() else { return d };
    let q = &rules.quarantine;
    if q.enabled && !last.plugin.is_empty() {
        let within = duration(&q.within).unwrap_or(Duration::MAX);
        let window: Vec<&Crash> = recent(history, now, within).collect();
        let last_n = &window[window.len().saturating_sub(q.of_last.max(1) as usize)..];
        let new = duration(&q.new_for).zip(plugin_changed).is_some_and(|(new_for, at)| at.saturating_add(new_for.as_secs()) >= last.time);
        let same = last_n.iter().filter(|c| c.plugin == last.plugin).count() as u32;
        if new || same >= q.crashes.max(1) {
            d.quarantine = Some(last.plugin.clone());
            return d;
        }
    }
    // Only a process started after the install loaded the new version: a crash
    // of the one still running the old version follows the other rules.
    if let (Some(at), Some(w)) = (upgraded_at, duration(&rules.rollback_after_upgrade))
        && last.time <= at + w.as_secs() && last.time >= at && !last.vanilla
        && last.time.saturating_sub(last.uptime) >= at {
            d.rollback = true;
            return d;
        }
    let s = &rules.safe_mode;
    if s.enabled {
        let within = duration(&s.within).unwrap_or(Duration::MAX);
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
    let reset = duration(&rules.reset_after).map(|d| d.as_secs()).unwrap_or(u64::MAX);
    if history.last().is_some_and(|c| c.time.saturating_add(reset) < now) {
        history.clear();
    }
    let keep = rules.keep_reports.max(1);
    if history.len() > keep {
        let n = history.len() - keep;
        history.drain(..n);
    }
}

/// Deletes crash reports and hang dumps beyond the newest `keep` of each,
/// and the core's "seen" markers of reports that are gone.
pub fn prune_reports(logs: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(logs) else { return };
    let names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    for time_of in [crash::time_of, hang_time_of] {
        let mut files: Vec<(u64, &String)> = names.iter().filter_map(|n| Some((time_of(n)?, n))).collect();
        files.sort();
        for (_, f) in files.iter().take(files.len().saturating_sub(keep)) {
            let _ = std::fs::remove_file(logs.join(f));
        }
    }
    for (t, seen) in names.iter().filter_map(|n| Some((crash::seen_time_of(n)?, n))) {
        if !logs.join(crash::file_name(t)).exists() {
            let _ = std::fs::remove_file(logs.join(seen));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(time: u64, plugin: &str) -> Crash {
        Crash { time, kind: CrashKind::Crash, plugin: plugin.into(), ..Default::default() }
    }

    #[test]
    fn the_newest_report_is_read_and_old_ones_pruned() {
        let dir = crate::home::temp_dir("crashes");
        std::fs::write(dir.join(crash::file_name(100)), format!("{} old\n", crash::PLUGIN)).unwrap();
        std::fs::write(dir.join(crash::file_name(200)), format!("{} new\n", crash::PLUGIN)).unwrap();
        std::fs::write(dir.join(crash::seen_name(100)), "").unwrap();
        std::fs::write(dir.join(crash::seen_name(200)), "").unwrap();
        assert_eq!(newest_report(&dir, 150).unwrap().plugin, "new");
        assert!(newest_report(&dir, 300).is_none(), "older than this process");
        std::fs::write(dir.join(hang_file_name(100)), "").unwrap();
        std::fs::write(dir.join(hang_file_name(200)), "").unwrap();
        prune_reports(&dir, 1);
        assert!(!dir.join("crash-100.txt").exists() && dir.join("crash-200.txt").exists());
        assert!(!dir.join(crash::seen_name(100)).exists() && dir.join(crash::seen_name(200)).exists(), "a marker goes with its report");
        assert!(!dir.join("hang-100.txt").exists() && dir.join("hang-200.txt").exists(), "hang dumps are pruned too");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn quarantine_after_two_of_three() {
        let r = Rules::default();
        let now = 10_000;
        assert_eq!(decide(&r, &[c(now - 60, "match")], now, None, None), Decision::default());
        let d = decide(&r, &[c(now - 600, "match"), c(now - 60, "match")], now, None, None);
        assert_eq!(d.quarantine.as_deref(), Some("match"));
        // An hour apart: not the same incident.
        assert_eq!(decide(&r, &[c(now - 7200, "match"), c(now - 60, "match")], now, None, None).quarantine, None);
        // Disabled.
        let mut off = Rules::default();
        off.quarantine.enabled = false;
        assert_eq!(decide(&off, &[c(now - 600, "match"), c(now - 60, "match")], now, None, None).quarantine, None);
    }

    /// They stay in the list `csrs server crashes` shows.
    #[test]
    fn crashes_a_quarantine_settled_no_longer_count() {
        let r = Rules::default();
        let now = 10_000;
        let settled = |t| Crash { settled: true, ..c(t, "shop") };
        assert_eq!(decide(&r, &[settled(now - 90), settled(now - 60), c(now - 10, "")], now, None, None), Decision::default(), "not towards safe mode");
        assert_eq!(decide(&r, &[settled(now - 60), c(now - 10, "shop")], now, None, None), Decision::default(), "released: it starts afresh");
    }

    #[test]
    fn a_new_plugin_goes_at_its_first_crash() {
        let r = Rules::default();
        let now = 1_000_000;
        let one = [c(now - 60, "shop")];
        assert_eq!(decide(&r, &one, now, None, Some(now - 3600)).quarantine.as_deref(), Some("shop"));
        assert_eq!(decide(&r, &one, now, None, Some(now - 3 * 86_400)), Decision::default(), "it ran for days: a second chance");
        assert_eq!(decide(&r, &[c(now - 60, "")], now, None, None), Decision::default());
        let mut same = Rules::default();
        same.quarantine.new_for = String::new();
        assert_eq!(decide(&same, &one, now, None, Some(now - 3600)), Decision::default());
        // A csrs.toml from before the setting has it too.
        let old: crate::config::QuarantineRule = toml::from_str("enabled = true\ncrashes = 2\nof_last = 3\nwithin = \"1h\"").unwrap();
        assert_eq!(old.new_for, "1d");
    }

    #[test]
    fn rollback_then_safe_mode_then_vanilla() {
        let r = Rules::default();
        let now = 10_000;
        assert!(decide(&r, &[c(now - 10, "")], now, Some(now - 300), None).rollback);
        assert!(!decide(&r, &[c(now - 10, "")], now, Some(now - 7200), None).rollback, "the upgrade was long ago");
        let three = [c(now - 300, ""), c(now - 200, ""), c(now - 100, "")];
        assert!(decide(&r, &three, now, None, None).safe_mode);
        let mut safe = three.to_vec();
        safe.push(Crash { safe_mode: true, ..c(now - 50, "") });
        safe.push(Crash { safe_mode: true, ..c(now - 10, "") });
        let d = decide(&r, &safe, now, None, None);
        assert!(d.vanilla && !d.safe_mode, "{d:?}");
        let no_vanilla = Rules { vanilla_fallback: false, ..Rules::default() };
        assert!(decide(&no_vanilla, &safe, now, None, None).safe_mode);
    }

    /// The process that was running when csrs was installed still runs the old
    /// version: its crash isn't the new version's.
    #[test]
    fn a_crash_of_the_process_from_before_the_upgrade_does_not_roll_back() {
        let r = Rules::default();
        let now = 10_000;
        let started_before = Crash { uptime: 7200, ..c(now - 10, "") };
        assert_eq!(decide(&r, &[started_before], now, Some(now - 300), None), Decision::default());
        let started_after = Crash { uptime: 200, ..c(now - 10, "") };
        assert!(decide(&r, &[started_after], now, Some(now - 300), None).rollback);
        let started_at_the_install = Crash { uptime: 290, ..c(now - 10, "") };
        assert!(decide(&r, &[started_at_the_install], now, Some(now - 300), None).rollback);
    }

    #[test]
    fn the_history_keeps_as_many_as_the_reports() {
        let r = Rules { keep_reports: 3, ..Rules::default() };
        let mut h: Vec<Crash> = (0..10).map(|t| c(1000 + t, "")).collect();
        prune(&mut h, &r, 1010);
        assert_eq!(h.iter().map(|c| c.time).collect::<Vec<_>>(), [1007, 1008, 1009]);
    }

    #[test]
    fn quiet_resets() {
        let r = Rules::default();
        let mut h = vec![c(100, "a"), c(200, "a")];
        prune(&mut h, &r, 200 + 3601);
        assert!(h.is_empty());
    }
}
