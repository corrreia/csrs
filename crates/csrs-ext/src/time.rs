//! Time for messages: Unix milliseconds, RFC 3339 timestamps and short durations.

pub use csrs_util::duration::human as human_duration;
pub use csrs_util::time::{rfc3339, unix_ms as now_ms};
