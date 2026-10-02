//! Event type filters (`server.*`, `*.ended`): the same matching the supervisor
//! uses to filter the stream (csrs-ipc).

pub use csrs_ipc::glob::{glob_match, matches_any};
