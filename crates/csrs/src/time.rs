//! Wall-clock time: Unix seconds and the server's local time (its timezone).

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
