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

/// A length for people: `2d 3h`, `45m`, `30s` (the largest unit and the next
/// one if it isn't zero; the same text in every language).
pub fn human(secs: u64) -> String {
    csrs_util::duration::human(secs)
}
