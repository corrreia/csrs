//! What missions shares with other plugins, as the crate `missions_api`.
//! Every field has a default: add fields, don't rename or remove them.

use serde::{Deserialize, Serialize};

/// The signal [`MissionDone`] comes with.
pub const MISSION_DONE: &str = "mission_done";

/// Someone finished one of the day's missions (signal `mission_done`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MissionDone {
    pub steamid: u64,
    /// The mission's id.
    pub mission: String,
    pub reward: i64,
    /// It was the last one of the day.
    pub all_done: bool,
}
