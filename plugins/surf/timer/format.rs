//! Times, differences and speeds as text (no translations needed).

/// `0:12.345`, `12:03.400`, `1:02:03.456`; `decimals` 0..=3.
pub fn time(ms: u64, decimals: u32) -> String {
    let d = decimals.min(3);
    let total_secs = ms / 1000;
    let (h, m, s) = (total_secs / 3600, (total_secs % 3600) / 60, total_secs % 60);
    let frac = match d {
        0 => String::new(),
        _ => format!(".{:0width$}", (ms % 1000) / 10u64.pow(3 - d), width = d as usize),
    };
    if h > 0 { format!("{h}:{m:02}:{s:02}{frac}") } else { format!("{m}:{s:02}{frac}") }
}

/// `+0.530` / `-1.200` / `+1:02.000`: `ms` compared to `against`.
pub fn diff(ms: u64, against: u64) -> String {
    let (sign, d) = if ms >= against { ('+', ms - against) } else { ('-', against - ms) };
    if d >= 60_000 { format!("{sign}{}", time(d, 3)) } else { format!("{sign}{}.{:03}", d / 1000, d % 1000) }
}

/// Horizontal speed of a velocity, in units per second.
pub fn speed2d(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1]).sqrt()
}

/// A velocity scaled down so its horizontal speed is at most `max` (vertical kept).
pub fn capped(v: [f32; 3], max: f32) -> Option<[f32; 3]> {
    let s = speed2d(v);
    (max > 0.0 && s > max).then(|| {
        let k = max / s;
        [v[0] * k, v[1] * k, v[2]]
    })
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
    fn diffs() {
        assert_eq!(diff(10_530, 10_000), "+0.530");
        assert_eq!(diff(8_800, 10_000), "-1.200");
        assert_eq!(diff(10_000, 10_000), "+0.000");
        assert_eq!(diff(72_000, 10_000), "+1:02.000");
    }

    #[test]
    fn speeds() {
        assert_eq!(speed2d([3.0, 4.0, 100.0]), 5.0);
        assert_eq!(capped([300.0, 400.0, 10.0], 250.0), Some([150.0, 200.0, 10.0]));
        assert_eq!(capped([30.0, 40.0, 10.0], 250.0), None);
        assert_eq!(capped([300.0, 400.0, 10.0], 0.0), None);
    }
}
