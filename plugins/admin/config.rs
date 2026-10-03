//! `config.toml`, created from `Config::default()` on first load (next to plugin.rs).

use csrs::maps::{self, PoolEntry};
use csrs::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Config {
    /// Show "<admin> banned <player>"-style messages to everyone.
    pub announce_actions: bool,
    /// Preset reasons offered by the UI (ids with a `reason_<id>` translation are
    /// translated; any other text is shown as written).
    pub reasons: Vec<String>,
    /// Ban lengths offered by the UI: 30m, 2h, 7d, 1w, perm, ...
    pub ban_durations: Vec<String>,
    /// Mute/gag lengths offered by the UI.
    pub comm_durations: Vec<String>,
    /// Length of !mute / !gag / !silence when no duration is given.
    pub default_comm_duration: String,
    /// Preset announcements for the Server tab (ids with an `announce_<id>`
    /// translation are translated; any other text is shown as written).
    pub announcements: Vec<String>,
    /// Chat triggers a gagged player may still use for commands.
    pub chat_triggers: Vec<String>,
    /// Seconds between the "changing map" announcement and the change.
    pub map_change_delay_secs: u32,
    /// Seconds to show a map-vote result before starting its map-change countdown.
    pub vote_result_hold_secs: u32,
    /// Seconds of warning before disruptive server controls (restart, reload map, end warmup).
    pub disruptive_action_delay_secs: u32,
    /// Seconds an administrator announcement banner stays on screen.
    pub announcement_secs: u32,
    /// Map vote length in seconds.
    pub vote_secs: u32,
    /// Add a "keep the current map" option to map votes between several maps.
    pub vote_keep_option: bool,
    /// Actions kept in the audit log shown in the admin window.
    pub log_size: usize,
    /// Also append every action to data/audit.log.
    pub log_file: bool,
    /// Map pool for the Maps tab, !map name completion and !mapvote.
    pub maps: Vec<PoolEntry>,
    /// Installed maps left out of the menu's map list (`*` at the start or end
    /// matches anything): the game's own helper maps.
    pub map_list_hide: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            announce_actions: true,
            reasons: ["cheating", "toxic", "griefing", "spam", "afk", "other"].map(String::from).to_vec(),
            ban_durations: ["30m", "2h", "1d", "7d", "30d", "perm"].map(String::from).to_vec(),
            comm_durations: ["10m", "30m", "1h", "1d", "7d", "perm"].map(String::from).to_vec(),
            default_comm_duration: "1h".into(),
            announcements: ["restart_soon", "last_round", "behave", "no_cheats"].map(String::from).to_vec(),
            chat_triggers: vec!["!".into(), "/".into()],
            map_change_delay_secs: 7,
            vote_result_hold_secs: 4,
            disruptive_action_delay_secs: 5,
            announcement_secs: 6,
            vote_secs: 25,
            vote_keep_option: true,
            log_size: 200,
            log_file: true,
            maps: [
                "de_ancient",
                "de_anubis",
                "de_dust2",
                "de_inferno",
                "de_mirage",
                "de_nuke",
                "de_train",
                "de_overpass",
                "de_vertigo",
                "cs_office",
                "cs_italy",
            ]
            .map(PoolEntry::new)
            .to_vec(),
            map_list_hide: maps::DEFAULT_HIDE.map(String::from).to_vec(),
        }
    }
}

/// The config, or the defaults (with a warning) if the file is broken, so a typo
/// never disables admin commands.
pub fn get(ctx: &Ctx) -> Config {
    ctx.config::<Config>().unwrap_or_else(|e| {
        warn!("admin: bad config, using defaults: {}", e.message());
        Config::default()
    })
}
