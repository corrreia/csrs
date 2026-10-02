//! Timed movement modes (surf, kz, bhop, deathrun, course maps): zones, runs,
//! records, time formatting, speeds and jump stats, so each mode only decides
//! what players read and when.
//!
//! - [`zones`]: tracks (main, bonus n), zone kinds (start, end, stage,
//!   checkpoint), map entity names ([`NamePatterns`]: surf triggers and kz
//!   `func_button`s), boxes ([`Aabb`]) and the per-map zone file
//!   ([`ZoneFile`], `zones/<map>.toml` in the plugin's files).
//! - [`map`]: [`MapZones`], the current map's zones from the file and the
//!   map's own entities, and [`BoxTracker`], enter/leave events from player
//!   positions for drawn boxes.
//! - [`run`]: one player's [`Run`], counted in server ticks: zone events in,
//!   [`Effect`]s out (started, stage splits, checkpoint splits, finished), with
//!   pauses, saved-checkpoint and teleport counts and a plugin-defined style.
//! - [`records`]: personal bests, the record, top N, ranks and stage records
//!   per map, track and style ([`Board`]), kept in the plugin's store, with a
//!   per-map cache ([`Records`]).
//! - [`format`](mod@format): times and differences as text (`0:12.345`, `12.34`, `+0.530`).
//! - [`speed`]: horizontal speed, a speed cap, and the speedometer numbers
//!   (last jump, best speed, hop streak) per player.
//! - [`jumps`]: jump stats (LJ / BH / MBH distance, pre and max speed) from one
//!   movement sample per tick.
//! - [`game`]: the thin game side: the player behind a trigger's activator,
//!   positions, velocities, angles, teleports, ground and noclip checks, move
//!   types, the player a spectator watches, trigger bounds and the map scan.
//!
//! Everything except [`game`] (and the `load`/`save` helpers that take a
//! store or the plugin's files) is plain data and logic, unit-tested and
//! serializable, so it can live in `player.data()` or `ctx.kv()` and survive
//! hot reloads. All durations are **milliseconds** (`u64`); the only ticks are
//! the `now` a [`Run`] is given (`ctx.tick()`).
//!
//! It never prints, translates or reads settings: the plugin passes its
//! settings in (patterns, caps, limits) and turns effects into text.
//!
//! ```ignore
//! use csrs::timer::{self, MapZones, NamePatterns, Run, ZoneEvent, Effect};
//!
//! // Map start: the zones of this map (file + the map's triggers and buttons).
//! let mut zones = MapZones::load(&ctx.files(), &ctx.map_name(), NamePatterns::default(), true);
//! zones.scan(ctx); // once the map's entities exist
//!
//! // A trigger output: OnStartTouch -> Enter, OnEndTouch -> Leave, OnPressed -> Press.
//! #[entity_output("trigger_multiple", "OnStartTouch")]
//! fn touched(ctx: &mut Ctx, out: Output) -> HookResult {
//!     if let Some((p, kind)) = timer::game::output_zone(&out, |name| zones(ctx).entity_kind(name)) {
//!         let mut run: Run = p.data().get("run").unwrap_or_default();
//!         if let Some(Effect::Finished(f)) = run.handle(ZoneEvent::Enter(kind), ctx.tick() as i64) {
//!             // f.ms, f.stages, f.splits -> records::Records::submit(...)
//!         }
//!         let _ = p.data().set("run", &run);
//!     }
//!     HookResult::Continue
//! }
//! ```

pub mod format;
pub mod game;
pub mod jumps;
pub mod map;
pub mod records;
pub mod run;
pub mod speed;
pub mod zones;

pub use map::{BoxTracker, MapZones};
pub use records::{Board, BoardId, Records, StageBest, Submitted, Time};
pub use run::{Effect, Finish, Phase, Run, ZoneEvent};
pub use zones::{Aabb, EntityZone, NamePatterns, Track, ZoneFile, ZoneKind, ZoneSource};

/// CS2 servers simulate at 64 ticks per second (sub-tick input, fixed rate).
pub const TICK_RATE: i64 = 64;

/// Milliseconds in `ticks` (rounded to the nearest; never negative).
pub fn ticks_to_ms(ticks: i64) -> u64 {
    let t = ticks.max(0) as u64;
    (t * 1000 + TICK_RATE as u64 / 2) / TICK_RATE as u64
}

/// Ticks in `ms` (rounded to the nearest).
pub fn ms_to_ticks(ms: u64) -> i64 {
    ((ms * TICK_RATE as u64 + 500) / 1000) as i64
}

/// Seconds in `ticks` (for settings written in seconds).
pub fn ticks_to_secs(ticks: i64) -> f64 {
    ticks as f64 / TICK_RATE as f64
}

/// Ticks in `secs` (rounded).
pub fn secs_to_ticks(secs: f64) -> i64 {
    (secs * TICK_RATE as f64).round() as i64
}

/// Unix seconds now (when a record was set).
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A map name usable in file names and store keys: the last path part
/// (Workshop maps can carry `workshop/<id>/`), lowercase, anything but
/// letters, digits, `_` and `-` replaced by `_`.
pub fn safe_map(map: &str) -> String {
    let base = map.rsplit(['/', '\\']).next().unwrap_or(map);
    safe_key(base)
}

/// `s` lowercase with anything but letters, digits, `_` and `-` replaced by
/// `_` (`"unknown"` when empty).
pub(crate) fn safe_key(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_and_ms() {
        assert_eq!(ticks_to_ms(64), 1000);
        assert_eq!(ticks_to_ms(1), 16, "15.625 rounds up");
        assert_eq!(ticks_to_ms(32), 500);
        assert_eq!(ticks_to_ms(-5), 0);
        assert_eq!(ms_to_ticks(1000), 64);
        assert_eq!(ms_to_ticks(16), 1);
        assert_eq!(secs_to_ticks(1.5), 96);
        assert_eq!(ticks_to_secs(96), 1.5);
        // Different tick counts never give the same milliseconds.
        assert!((0..2000).all(|t| ticks_to_ms(t) < ticks_to_ms(t + 1)));
    }

    #[test]
    fn map_names() {
        assert_eq!(safe_map("surf_beginner"), "surf_beginner");
        assert_eq!(safe_map("workshop/3070/Surf_Kitsune"), "surf_kitsune");
        assert_eq!(safe_map("a b.c"), "a_b_c");
        assert_eq!(safe_map(""), "unknown");
    }
}
