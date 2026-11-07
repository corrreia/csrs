//! Wall-clock time: Unix seconds, the server's local time (its timezone) and
//! UTC, and lengths of time for people.

/// A broken-down local time (`date()` "2026-09-29", `time()` "14:05:09").
pub use csrs_util::time::CalendarTime as LocalTime;
/// Now, in seconds since the Unix epoch.
pub use csrs_util::time::unix_secs as unix_now;
/// Now, in milliseconds since the Unix epoch.
pub use csrs_util::time::unix_ms;

/// Current local time of the server.
pub fn now() -> LocalTime {
    csrs_util::time::local_now()
}

/// Local time for a unix timestamp.
pub fn at(unix: i64) -> LocalTime {
    csrs_util::time::local(unix)
}

/// UTC time for a unix timestamp.
pub fn utc(unix: i64) -> LocalTime {
    csrs_util::time::utc(unix)
}

/// The longest delay [`delay`] gives: a day.
pub const MAX_DELAY_SECS: f32 = 86_400.0;

/// A timer's delay from seconds (a setting, or worked out from one): at
/// least `min_secs`, at most [`MAX_DELAY_SECS`], `min_secs` for a value that
/// isn't a number (`Duration::from_secs_f32` panics on negative, huge and NaN
/// values).
pub fn delay(secs: f32, min_secs: f32) -> std::time::Duration {
    std::time::Duration::from_secs_f32(secs.max(min_secs).clamp(0.0, MAX_DELAY_SECS))
}

/// A length for people: `2d 3h`, `45m`, `30s` (the largest unit and the next
/// one if it isn't zero; the same text in every language).
pub fn human(secs: u64) -> String {
    csrs_util::duration::human(secs)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    /// Any setting gives a delay a timer can take, never a panic.
    #[test]
    fn delays_from_any_seconds() {
        assert_eq!(super::delay(2.5, 0.5), Duration::from_millis(2500));
        assert_eq!(super::delay(0.1, 0.5), Duration::from_millis(500), "the floor");
        assert_eq!(super::delay(-3.0, 0.0), Duration::ZERO);
        assert_eq!(super::delay(f32::NAN, 1.0), Duration::from_secs(1));
        assert_eq!(super::delay(1e30, 0.0), Duration::from_secs(86_400));
        assert_eq!(super::delay(f32::INFINITY, 0.0), Duration::from_secs(86_400));
    }
}
