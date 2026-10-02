//! Settings (`config.toml`; every plain one is also `crs_surf_<name>` for server.cfg).

use csrs::prelude::*;

use crate::timer::zones::{self, NamePatterns};

/// Surf mode: physics cfgs, the run timer, records and the speedometer.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Config file run when surf mode starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when surf mode ends (puts the normal settings back).
    pub exit_cfg: String,
    /// Start surf mode by itself on maps whose name starts with one of
    /// `auto_map_prefixes`, and end it on other maps.
    pub auto_start: bool,
    /// Map name prefixes for `auto_start`, comma-separated.
    pub auto_map_prefixes: String,
    /// Keep surf mode on when the map changes to a map without a surf prefix
    /// (only when `auto_start` is off; with it on, other maps end the mode).
    pub keep_on_map_change: bool,
    /// Use the map's own zone triggers (`map_start`, `s2_start`, `b1_end`...).
    /// A map whose zone file draws its own start ignores them unless the file says otherwise.
    pub use_map_triggers: bool,
    /// Trigger names of the main start, comma-separated (`#` = a number).
    pub start_triggers: String,
    /// Trigger names of the main end.
    pub end_triggers: String,
    /// Trigger names of stage starts (`#` = the stage number; stage 1 is the main start).
    pub stage_triggers: String,
    /// Trigger names of checkpoints on linear maps.
    pub checkpoint_triggers: String,
    /// Trigger names of bonus starts (`#` = the bonus number).
    pub bonus_start_triggers: String,
    /// Trigger names of bonus ends.
    pub bonus_end_triggers: String,
    /// Milliseconds between position checks for drawn zones (only on maps that have some).
    pub zone_check_ms: u64,
    /// Height of a drawn zone above the higher corner (units).
    pub zone_height: f32,
    /// Show the status strip (speed, timer, stage, best times) to players who have the UI kit.
    pub hud: bool,
    /// Milliseconds between speedometer updates. Each update is sent to every
    /// player who sees it: lower is smoother and costs more network and client time.
    pub hud_interval_ms: u64,
    /// Players without the UI kit get the speed and timer as centre text.
    pub center_fallback: bool,
    /// Decimals of the running timer on the HUD (0-3; finish times always show 3).
    pub hud_decimals: u32,
    /// Most horizontal speed allowed when leaving a start zone (units/s, 0 = no limit).
    pub start_speed_cap: f32,
    /// Runs faster than this (ms) are ignored as broken zones.
    pub min_run_ms: u64,
    /// Tell everyone about every finish (off: only the player, records still go to everyone).
    pub announce_finishes: bool,
    /// Tell everyone about new map and stage records.
    pub announce_records: bool,
    /// Publish `surf.record` to the supervisor's extensions when a map record falls.
    pub publish_records: bool,
    /// Times shown by !top.
    pub top_size: u32,
    /// Times kept per map and track (the slowest drop off; 0 = keep all).
    pub keep_times: u32,
    /// Allow !cp / !tele (save and load your position). Surf usually has none.
    pub checkpoints: bool,
    /// Loading a checkpoint stops your timer.
    pub checkpoints_stop_timer: bool,
    /// While surf mode is on, `!r`, `!b`, `!top`, `!pb`, `!wr`, `!cp`, `!tele`, `!s`
    /// in chat are surf's, even if another plugin has a command of that name.
    pub chat_shortcuts: bool,
    /// Seconds after a map starts before surf mode is (re)applied (its own cfgs run first).
    pub map_start_delay_secs: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enter_cfg: "cfg/surf.cfg".into(),
            exit_cfg: "cfg/surf_exit.cfg".into(),
            auto_start: true,
            auto_map_prefixes: "surf_".into(),
            keep_on_map_change: true,
            use_map_triggers: true,
            start_triggers: zones::DEFAULT_START.into(),
            end_triggers: zones::DEFAULT_END.into(),
            stage_triggers: zones::DEFAULT_STAGE.into(),
            checkpoint_triggers: zones::DEFAULT_CHECKPOINT.into(),
            bonus_start_triggers: zones::DEFAULT_BONUS_START.into(),
            bonus_end_triggers: zones::DEFAULT_BONUS_END.into(),
            zone_check_ms: 50,
            zone_height: 128.0,
            hud: true,
            hud_interval_ms: 200,
            center_fallback: true,
            hud_decimals: 2,
            start_speed_cap: 0.0,
            min_run_ms: 1000,
            announce_finishes: true,
            announce_records: true,
            publish_records: true,
            top_size: 10,
            keep_times: 1000,
            checkpoints: false,
            checkpoints_stop_timer: true,
            chat_shortcuts: true,
            map_start_delay_secs: 3.0,
        }
    }
}

impl Settings {
    pub fn patterns(&self) -> NamePatterns {
        NamePatterns::from_lists(&self.start_triggers, &self.end_triggers, &self.stage_triggers, &self.checkpoint_triggers, &self.bonus_start_triggers, &self.bonus_end_triggers)
    }

    /// Whether `map` is a surf map (`auto_map_prefixes`).
    pub fn is_surf_map(&self, map: &str) -> bool {
        is_surf_map(&self.auto_map_prefixes, map)
    }
}

/// Whether `map` (maybe a workshop path) starts with one of the comma-separated prefixes.
pub fn is_surf_map(prefixes: &str, map: &str) -> bool {
    let base = map.rsplit(['/', '\\']).next().unwrap_or(map).to_ascii_lowercase();
    prefixes.split(',').map(|p| p.trim().to_ascii_lowercase()).any(|p| !p.is_empty() && base.starts_with(&p))
}

/// The current settings (defaults if the file is broken: a typo never turns the timer off).
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config::<Settings>().unwrap_or_else(|e| {
        warn!("surf: bad config, using defaults: {}", e.message());
        Settings::default()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn surf_maps() {
        assert!(super::is_surf_map("surf_", "surf_beginner"));
        assert!(super::is_surf_map("surf_", "workshop/123/SURF_kitsune"));
        assert!(super::is_surf_map("bhop_, surf_", "surf_x"));
        assert!(!super::is_surf_map("surf_", "de_dust2"));
        assert!(!super::is_surf_map("", "surf_x"));
        assert!(!super::is_surf_map("surf_", "kz_surf_x"));
    }
}
