//! Helpers every csrs crate shares, with no csrs dependencies: the SDK, the
//! core, the supervisor and the extension client all use these, so each
//! concept has one implementation.
//!
//! - [`fs`]: atomic writes, change stamps, and the rule that a file that can't
//!   be read is set aside, never overwritten.
//! - [`time`]: Unix time, UTC and local calendar time.
//! - [`duration`]: one grammar for durations people type (`30m`, `1d12h`).

pub mod duration;
pub mod fs;
pub mod time;
