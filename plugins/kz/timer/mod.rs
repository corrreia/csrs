//! The shared climb-timer layer: everything a timed-movement mode (KZ, surf,
//! bhop) needs and that isn't specific to one of them.
//!
//! - [`run`]: one timed attempt (start, pause, resume, finish, checkpoint and
//!   teleport counts, PRO/TP classification), in server ticks.
//! - [`zones`]: start/end zones: names of the map's own buttons and triggers
//!   ([`zones::classify`]), admin-drawn boxes stored per map ([`zones::MapZones`]),
//!   and which zones a player entered or left ([`zones::changes`]).
//! - [`records`]: personal bests and map records per map, course and board
//!   ([`records::MapRecords`]), stored in the plugin's persistent store.
//! - [`jumps`]: speedometer and jump stats ([`jumps::Tracker`], fed one sample
//!   per tick).
//! - [`spot`]: positions with view angles and velocity, pawn reads and teleports.
//!
//! **Self-contained**: it depends only on `csrs` and `serde`, never on the rest
//! of the plugin (no translations, no settings struct: callers pass values in),
//! so it can move into a shared library plugin as it is. Everything but
//! [`spot`] and the `load`/`save` helpers is pure and unit-tested.

// A library: not every part is used by every mode.
#![allow(dead_code)]

pub mod jumps;
pub mod records;
pub mod run;
pub mod spot;
pub mod zones;

/// CS2 servers run at 64 ticks per second (sub-tick input, fixed simulation rate).
pub const TICK_RATE: f64 = 64.0;

/// Seconds in `ticks`.
pub fn ticks_to_secs(ticks: i64) -> f64 {
    ticks as f64 / TICK_RATE
}

/// Ticks in `secs` (rounded).
pub fn secs_to_ticks(secs: f64) -> i64 {
    (secs * TICK_RATE).round() as i64
}

/// A run time as players read it: "12.34", "1:02.50", "1:02:03.45" (hundredths, truncated).
pub fn format_time(ticks: i64) -> String {
    let ticks = ticks.max(0);
    let centis = (ticks as u128 * 100 / TICK_RATE as u128) as u64;
    let (h, m, s, c) = (centis / 360_000, (centis / 6000) % 60, (centis / 100) % 60, centis % 100);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{c:02}")
    } else if m > 0 {
        format!("{m}:{s:02}.{c:02}")
    } else {
        format!("{s}.{c:02}")
    }
}

/// "+1.23" / "-0.50": the difference between two times.
pub fn format_diff(ticks: i64) -> String {
    let sign = if ticks < 0 { "-" } else { "+" };
    format!("{sign}{}", format_time(ticks.abs()))
}

/// Unix seconds now (record dates).
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(format_time(0), "0.00");
        assert_eq!(format_time(64), "1.00");
        assert_eq!(format_time(32), "0.50");
        assert_eq!(format_time(64 * 62 + 32), "1:02.50");
        assert_eq!(format_time(64 * 3723), "1:02:03.00");
        assert_eq!(format_time(-5), "0.00");
        // 1 tick = 0.015625 s: truncated, never rounded up.
        assert_eq!(format_time(1), "0.01");
        assert_eq!(format_diff(-32), "-0.50");
        assert_eq!(format_diff(64), "+1.00");
        assert_eq!(secs_to_ticks(1.5), 96);
        assert_eq!(ticks_to_secs(96), 1.5);
    }
}
