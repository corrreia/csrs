//! Durations people type: `30s`, `5m`, `1h30m`, `1.5h`, `2d`, `1w`, `3mo`, `1y`.
//!
//! One grammar for every place a duration is read (ban lengths, permission
//! expiry, supervisor settings). What a bare number means differs by place
//! (SourceMod-style ban lengths are minutes, settings are seconds), so callers
//! say it.

use std::time::Duration;

pub const SECOND: u64 = 1;
pub const MINUTE: u64 = 60;

/// Seconds per unit name; `None` for an unknown unit. `ms` is handled apart.
fn unit_secs(unit: &str) -> Option<u64> {
    Some(match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => 86_400,
        "w" | "wk" | "week" | "weeks" => 604_800,
        "mo" | "month" | "months" => 2_592_000,
        "y" | "yr" | "year" | "years" => 31_536_000,
        _ => return None,
    })
}

/// Parses `s`: numbers (optionally with a fraction), each followed by a unit,
/// spaces allowed between parts. A number without a unit counts `bare_unit`
/// seconds (only allowed as the whole text or the last part).
pub fn parse(s: &str, bare_unit: u64) -> Result<Duration, String> {
    let text = s.trim().to_ascii_lowercase();
    let bad = || format!("'{}' is not a duration (like 30s, 5m, 1h30m, 2d)", s.trim());
    let mut ms: u128 = 0;
    let mut rest = text.as_str();
    let mut any = false;
    while !rest.trim_start().is_empty() {
        rest = rest.trim_start();
        let n_len = rest.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
        if n_len == 0 {
            return Err(bad());
        }
        let n: f64 = rest[..n_len].parse().map_err(|_| bad())?;
        rest = rest[n_len..].trim_start();
        let u_len = rest.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
        let unit = &rest[..u_len];
        rest = &rest[u_len..];
        let unit_ms: f64 = match unit {
            "" if rest.trim().is_empty() => (bare_unit * 1000) as f64,
            "" => return Err(bad()),
            "ms" => 1.0,
            u => (unit_secs(u).ok_or_else(|| format!("'{}': unknown unit '{u}' (use s, m, h, d, w, mo, y)", s.trim()))? * 1000) as f64,
        };
        let part = n * unit_ms;
        if !part.is_finite() || part > u64::MAX as f64 {
            return Err(format!("'{}' is too long", s.trim()));
        }
        ms = ms.checked_add(part.round() as u128).ok_or_else(|| format!("'{}' is too long", s.trim()))?;
        any = true;
    }
    if !any {
        return Err(bad());
    }
    let ms = u64::try_from(ms).map_err(|_| format!("'{}' is too long", s.trim()))?;
    Ok(Duration::from_millis(ms))
}

/// A length that may be permanent: `0`, `perm`, `permanent`, `forever` →
/// `Some(None)`; otherwise a positive duration, a bare number being minutes
/// (like SourceMod). `None` when it isn't a duration.
pub fn parse_span(s: &str) -> Option<Option<Duration>> {
    let t = s.trim().to_ascii_lowercase();
    if matches!(t.as_str(), "0" | "p" | "perm" | "permanent" | "forever") {
        return Some(None);
    }
    parse(&t, MINUTE).ok().filter(|d| !d.is_zero()).map(Some)
}

/// `2d 3h`, `45m`, `30s`: the largest unit and the next one if it isn't zero.
pub fn human(secs: u64) -> String {
    const UNITS: [(u64, &str); 5] = [(31_536_000, "y"), (86_400, "d"), (3600, "h"), (60, "m"), (1, "s")];
    let Some(i) = UNITS.iter().position(|(size, _)| secs >= *size) else { return "0s".into() };
    let (size, name) = UNITS[i];
    let mut out = format!("{}{name}", secs / size);
    if let Some((next, next_name)) = UNITS.get(i + 1)
        && (secs % size) / next > 0
    {
        out.push_str(&format!(" {}{next_name}", (secs % size) / next));
    }
    out
}

/// `1h2m3s`, `45s`, `500ms`, for logs: milliseconds under a second, whole
/// seconds above (1500 ms is `1s`).
pub fn compact(d: Duration) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: &str, bare: u64) -> Option<u64> {
        parse(s, bare).ok().map(|d| d.as_secs())
    }

    #[test]
    fn grammar() {
        assert_eq!(secs("30s", SECOND), Some(30));
        assert_eq!(secs("5m", SECOND), Some(300));
        assert_eq!(secs("1h30m", SECOND), Some(5400));
        assert_eq!(secs("2h 30m", SECOND), Some(9000));
        assert_eq!(secs("1.5h", SECOND), Some(5400));
        assert_eq!(secs("1d12h", SECOND), Some(129_600));
        assert_eq!(secs("2 days", SECOND), Some(172_800));
        assert_eq!(secs("1w", SECOND), Some(604_800));
        assert_eq!(secs("1mo", SECOND), Some(2_592_000));
        assert_eq!(secs("1y", SECOND), Some(31_536_000));
        assert_eq!(parse("500ms", SECOND).unwrap(), Duration::from_millis(500));
        assert_eq!(secs("90", SECOND), Some(90));
        assert_eq!(secs("90", MINUTE), Some(5400));
        assert_eq!(secs("1h30", MINUTE), Some(5400), "a trailing bare number uses the bare unit");
        for bad in ["", "m", "5x", "1h x", "abc", "5 5m"] {
            assert!(parse(bad, SECOND).is_err(), "{bad}");
        }
        assert!(parse("99999999999999999999y", SECOND).is_err());
    }

    #[test]
    fn spans() {
        assert_eq!(parse_span("perm"), Some(None));
        assert_eq!(parse_span("0"), Some(None));
        assert_eq!(parse_span("30"), Some(Some(Duration::from_secs(1800))));
        assert_eq!(parse_span("1d"), Some(Some(Duration::from_secs(86_400))));
        assert_eq!(parse_span("0s"), None);
        assert_eq!(parse_span("soon"), None);
    }

    #[test]
    fn formats() {
        assert_eq!(human(0), "0s");
        assert_eq!(human(45), "45s");
        assert_eq!(human(125), "2m 5s");
        assert_eq!(human(3600), "1h");
        assert_eq!(human(90_000), "1d 1h");
        assert_eq!(compact(Duration::from_millis(500)), "500ms");
        assert_eq!(compact(Duration::from_secs(3723)), "1h2m3s");
        assert_eq!(compact(Duration::from_secs(60)), "1m");
    }
}
