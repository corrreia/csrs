//! Times and differences as text: digits only, the same in every language.
//! Fractions are truncated (a time never shows faster than it was).

/// `ms` split into hours, minutes, seconds and the fraction text (`.345`).
fn parts(ms: u64, decimals: u32) -> (u64, u64, u64, String) {
    let d = decimals.min(3);
    let secs = ms / 1000;
    let frac = match d {
        0 => String::new(),
        _ => format!(".{:0width$}", (ms % 1000) / 10u64.pow(3 - d), width = d as usize),
    };
    (secs / 3600, (secs % 3600) / 60, secs % 60, frac)
}

/// Always with minutes: `0:12.345`, `12:03.400`, `1:02:03.456` (`decimals` 0..=3).
pub fn time(ms: u64, decimals: u32) -> String {
    let (h, m, s, frac) = parts(ms, decimals);
    if h > 0 { format!("{h}:{m:02}:{s:02}{frac}") } else { format!("{m}:{s:02}{frac}") }
}

/// Minutes only when needed: `12.34`, `1:02.50`, `1:02:03.45` (`decimals` 0..=3).
pub fn short(ms: u64, decimals: u32) -> String {
    let (h, m, s, frac) = parts(ms, decimals);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}{frac}")
    } else if m > 0 {
        format!("{m}:{s:02}{frac}")
    } else {
        format!("{s}{frac}")
    }
}

/// `ms` compared to `against`: `+0.530`, `-1.200`, `+1:02.000` (a [`short`] time with a sign).
pub fn diff(ms: u64, against: u64, decimals: u32) -> String {
    let (sign, d) = if ms >= against { ('+', ms - against) } else { ('-', against - ms) };
    format!("{sign}{}", short(d, decimals))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(time(0, 3), "0:00.000");
        assert_eq!(time(12_345, 3), "0:12.345");
        assert_eq!(time(12_345, 2), "0:12.34");
        assert_eq!(time(12_345, 1), "0:12.3");
        assert_eq!(time(12_345, 0), "0:12");
        assert_eq!(time(723_400, 3), "12:03.400");
        assert_eq!(time(3_723_456, 3), "1:02:03.456");
        assert_eq!(time(5, 9), "0:00.005");
    }

    #[test]
    fn short_times() {
        assert_eq!(short(0, 2), "0.00");
        assert_eq!(short(1000, 2), "1.00");
        assert_eq!(short(500, 2), "0.50");
        assert_eq!(short(62_500, 2), "1:02.50");
        assert_eq!(short(3_723_000, 2), "1:02:03.00");
        assert_eq!(short(16, 2), "0.01", "one tick");
        assert_eq!(short(12_345, 0), "12");
    }

    #[test]
    fn diffs() {
        assert_eq!(diff(10_530, 10_000, 3), "+0.530");
        assert_eq!(diff(8_800, 10_000, 3), "-1.200");
        assert_eq!(diff(10_000, 10_000, 3), "+0.000");
        assert_eq!(diff(72_000, 10_000, 3), "+1:02.000");
        assert_eq!(diff(500, 1000, 2), "-0.50");
    }
}
