//! Time for messages: Unix milliseconds, RFC 3339 timestamps and short durations.

pub use csrs_util::time::rfc3339;

/// Now, Unix time in milliseconds.
pub fn now_ms() -> u64 {
    csrs_util::time::unix_ms()
}

/// `1h 2m`, `45s`: a short duration for people.
pub fn human_duration(secs: u64) -> String {
    csrs_util::duration::human(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(rfc3339(1_790_953_445_123), "2026-10-02T15:04:05.123Z");
    }

    #[test]
    fn durations() {
        assert_eq!(human_duration(45), "45s");
        assert_eq!(human_duration(120), "2m");
        assert_eq!(human_duration(125), "2m 5s");
        assert_eq!(human_duration(3720), "1h 2m");
        assert_eq!(human_duration(90_000), "1d 1h");
    }
}
