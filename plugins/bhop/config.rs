//! `config.toml`, created from `Settings::default()` on first load. Every
//! plain setting is also `crs_bhop_<name>` for server.cfg and the console.

use csrs::prelude::*;

/// Bunny hop mode and the speedometer.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Config file run when bhop mode starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when bhop mode ends (!exitbhop, or another mode starting).
    pub exit_cfg: String,
    /// Auto bunny hopping while bhop mode is on: hold jump to keep hopping
    /// (sv_autobunnyhopping). Server-wide: CS2 has no per-player auto bhop.
    pub auto_bhop: bool,
    /// Players respawn right after dying while bhop mode is on.
    pub respawn_on_death: bool,
    /// No fall damage while bhop mode is on (sv_falldamage_scale 0).
    pub no_fall_damage: bool,
    /// Highest horizontal speed allowed, in units per second (0 = no cap).
    /// Faster players are slowed down to it.
    pub speed_cap: f32,
    /// Start bhop mode by itself on bhop maps (see map_prefixes), and end it on
    /// the next map that isn't one.
    pub auto_start: bool,
    /// Maps whose name starts with one of these are bhop maps.
    pub map_prefixes: Vec<String>,
    /// Seconds after a map starts before bhop mode starts by itself (the map's own cfgs run first).
    pub map_start_delay_secs: f32,
    /// Keep bhop mode on across map changes when someone started it (runs the enter cfg again).
    pub keep_on_map_change: bool,
    /// Other game modes can't replace bhop mode while it is on (by default
    /// they can: bhop is free roam, nothing is lost by ending it).
    pub protect_mode: bool,
    /// The speedometer is on for players who haven't turned it off (!speed).
    pub speedometer_default: bool,
    /// The speedometer also works when bhop mode is off.
    pub speedometer_outside_mode: bool,
    /// Milliseconds between speedometer updates and speed cap checks (50 at least).
    pub update_interval_ms: u64,
    /// Seconds after which centre text (players without the UI kit) is sent
    /// again even if it didn't change, so it doesn't fade.
    pub center_resend_secs: f32,
    /// A jump within this many seconds of the previous one continues the hop streak.
    pub hop_chain_secs: f32,
    /// Use the csrs UI kit (status strip, bhop window) for players who have it.
    pub ui_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enter_cfg: "cfg/bhop.cfg".into(),
            exit_cfg: "cfg/bhop_exit.cfg".into(),
            auto_bhop: true,
            respawn_on_death: true,
            no_fall_damage: true,
            speed_cap: 0.0,
            auto_start: true,
            map_prefixes: vec!["bhop_".into(), "bh_".into()],
            map_start_delay_secs: 3.0,
            keep_on_map_change: true,
            protect_mode: false,
            speedometer_default: true,
            speedometer_outside_mode: false,
            update_interval_ms: 100,
            center_resend_secs: 1.0,
            hop_chain_secs: 1.0,
            ui_enabled: true,
        }
    }
}

impl Settings {
    /// Whether `map` is a bhop map (`map_prefixes`; a Workshop path's last part counts).
    pub fn is_bhop_map(&self, map: &str) -> bool {
        csrs::maps::has_prefix(map, &self.map_prefixes)
    }
}

/// The settings, or the defaults if config.toml is broken (a typo never
/// disables the plugin).
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}
