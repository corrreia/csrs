//! Wall-clock time: Unix seconds, UTC calendar dates and the server's local time.

use std::time::{SystemTime, UNIX_EPOCH};

/// Now, in seconds since the Unix epoch.
pub fn unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Now, in milliseconds since the Unix epoch.
pub fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Days since 1970-01-01 → (year, month, day), proleptic Gregorian
/// (Howard Hinnant's `civil_from_days`).
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// A calendar time: UTC ([`utc`]) or the server's local time ([`local`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0 = Sunday.
    pub weekday: u32,
    /// Offset from UTC in seconds (0 for [`utc`]).
    pub utc_offset: i64,
    pub unix: i64,
}

impl CalendarTime {
    /// `2026-09-29`
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `14:05:09`
    pub fn time(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    /// `20260929`, for file names.
    pub fn compact_date(&self) -> String {
        format!("{:04}{:02}{:02}", self.year, self.month, self.day)
    }

    /// `2026-09-29 14:05:09`
    pub fn date_time(&self) -> String {
        format!("{} {}", self.date(), self.time())
    }
}

/// UTC calendar time of a Unix time.
pub fn utc(unix: i64) -> CalendarTime {
    let (days, rem) = (unix.div_euclid(86_400), unix.rem_euclid(86_400));
    let (y, m, d) = civil_from_days(days);
    CalendarTime {
        year: y as i32,
        month: m,
        day: d,
        hour: (rem / 3600) as u32,
        minute: (rem % 3600 / 60) as u32,
        second: (rem % 60) as u32,
        weekday: (days + 4).rem_euclid(7) as u32,
        utc_offset: 0,
        unix,
    }
}

/// The server's local calendar time of a Unix time (its timezone settings).
pub fn local(unix: i64) -> CalendarTime {
    let t: libc::time_t = unix as libc::time_t;
    // SAFETY: localtime_r only writes the tm we pass.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    CalendarTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        weekday: tm.tm_wday as u32,
        utc_offset: tm.tm_gmtoff,
        unix,
    }
}

/// The server's local time now.
pub fn local_now() -> CalendarTime {
    local(unix_secs() as i64)
}

/// `2026-10-02T15:04:05.123Z` for a Unix time in milliseconds.
pub fn rfc3339(ms: u64) -> String {
    let t = utc((ms / 1000) as i64);
    format!("{}T{}.{:03}Z", t.date(), t.time(), ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(rfc3339(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(rfc3339(1_790_953_445_123), "2026-10-02T15:04:05.123Z");
        assert_eq!(utc(0).weekday, 4, "1970-01-01 was a Thursday");
        assert_eq!(utc(-1).date_time(), "1969-12-31 23:59:59");
    }

    #[test]
    fn local_time_agrees_with_its_offset() {
        let now = unix_secs() as i64;
        let l = local(now);
        let shifted = utc(now + l.utc_offset);
        assert_eq!((l.year, l.month, l.day, l.hour, l.minute), (shifted.year, shifted.month, shifted.day, shifted.hour, shifted.minute));
    }
}
