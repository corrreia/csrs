//! CPU time the machine under this one took away ("steal"): on a virtual
//! machine whose host is busy, the game stands still for a while and whatever
//! was running then looks slow. The slow warnings say so ([`note`]), so that
//! nobody looks for the fault in a plugin.
//!
//! The kernel only counts it per CPU, in steps of a clock tick (10 ms): the
//! link's thread remembers the counts now and then ([`watch`]), and a slow
//! warning compares.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How far apart the counts are remembered.
const EVERY: Duration = Duration::from_millis(500);

/// `/proc/stat` at one moment: each CPU's stolen clock ticks.
struct Sample {
    at: Instant,
    ticks: Vec<(usize, u64)>,
}

/// The last two samples, older first. The older one is compared with: the
/// newer may have been taken after the pause that a warning is about.
static SEEN: Mutex<(Option<Sample>, Option<Sample>)> = Mutex::new((None, None));

/// Remembers the counts, if the last ones are old enough. Not for the game thread.
pub fn watch() {
    let due = SEEN.lock().unwrap_or_else(|p| p.into_inner()).1.as_ref().is_none_or(|s| s.at.elapsed() >= EVERY);
    if due && let Some(now) = sample() {
        let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
        seen.0 = seen.1.replace(now);
    }
}

/// What to add to the warning about work that took `ms` on this thread: empty,
/// unless the time stolen from its CPU just now explains at least half of it.
/// Reads a file: only for work that was slow already.
pub fn note(ms: f64) -> String {
    let cpu = unsafe { libc::sched_getcpu() };
    let (Ok(cpu), Some(now)) = (usize::try_from(cpu), sample()) else { return String::new() };
    let seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let Some(before) = seen.0.as_ref() else { return String::new() };
    describe(ms, stolen_ms(&before.ticks, &now.ticks, cpu, tick_ms()), now.at.duration_since(before.at))
}

fn describe(ms: f64, stolen: f64, within: Duration) -> String {
    if stolen <= 0.0 || stolen * 2.0 < ms {
        return String::new();
    }
    format!("; the machine's host held its CPU back for about {stolen:.0} ms in the last {:.1} s, so this may not be its fault", within.as_secs_f64())
}

fn stolen_ms(before: &[(usize, u64)], now: &[(usize, u64)], cpu: usize, tick_ms: f64) -> f64 {
    let of = |s: &[(usize, u64)]| s.iter().find(|(c, _)| *c == cpu).map(|(_, t)| *t);
    match (of(before), of(now)) {
        (Some(b), Some(n)) => n.saturating_sub(b) as f64 * tick_ms,
        _ => 0.0,
    }
}

fn tick_ms() -> f64 {
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if hz > 0 { 1000.0 / hz as f64 } else { 10.0 }
}

fn sample() -> Option<Sample> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    Some(Sample { at: Instant::now(), ticks: parse(&text) })
}

/// The `cpu<n> user nice system idle iowait irq softirq steal ...` lines.
fn parse(stat: &str) -> Vec<(usize, u64)> {
    stat.lines()
        .filter_map(|l| {
            // The first line, "cpu  ...", is all of them together.
            let mut words = l.strip_prefix("cpu").filter(|l| !l.starts_with(' '))?.split_ascii_whitespace();
            Some((words.next()?.parse().ok()?, words.nth(7)?.parse().ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = "cpu  884836 418022 394329 36904954 5180 0 132302 105480 0 0\ncpu0 1 2 3 4 5 6 7 100 0 0\ncpu1 1 2 3 4 5 6 7 50 0 0\nintr 5 1\nctxt 9\n";
    const AFTER: &str = "cpu  884836 418022 394329 36904954 5180 0 132302 105489 0 0\ncpu0 1 2 3 4 5 6 7 106 0 0\ncpu1 1 2 3 4 5 6 7 53 0 0\n";

    #[test]
    fn each_cpus_stolen_time() {
        let (b, n) = (parse(BEFORE), parse(AFTER));
        assert_eq!(b, [(0, 100), (1, 50)], "not the total of all CPUs");
        assert_eq!(stolen_ms(&b, &n, 0, 10.0), 60.0);
        assert_eq!(stolen_ms(&b, &n, 1, 10.0), 30.0);
        assert_eq!(stolen_ms(&b, &n, 7, 10.0), 0.0, "a CPU that isn't there");
        assert_eq!(stolen_ms(&n, &b, 0, 10.0), 0.0, "counts that went back");
    }

    #[test]
    fn only_what_explains_the_time_is_said() {
        let s = Duration::from_millis(700);
        assert!(describe(61.0, 60.0, s).contains("about 60 ms in the last 0.7 s"));
        assert_eq!(describe(61.0, 0.0, s), "");
        assert_eq!(describe(170.0, 10.0, s), "", "a slow plugin on a slightly busy host is still slow");
    }

    #[test]
    fn this_machine_is_read() {
        assert!(!sample().unwrap().ticks.is_empty());
    }
}
