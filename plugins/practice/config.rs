//! `config.toml`, created from `Config::default()` on first load.

use csrs::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Config {
    /// Config file run by !prac (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when practice mode ends (!exitprac or the `stop` export).
    pub exit_cfg: String,
    /// Seconds between chat hints while practice mode is on (0 = off).
    pub hint_interval_secs: u64,
    /// How many grenade throws per player are remembered for !last/!back/!forward.
    pub history_size: usize,
    /// Seconds to wait for a bot requested with !bot before giving up.
    pub bot_timeout_secs: f32,
    /// Style of the !nades menu: "chat", "center" or "console".
    pub nades_menu: String,
    /// Tell the thrower how long each grenade took to pop.
    pub show_detonation_times: bool,
    /// Keep practice mode on across map changes (re-applies the enter cfg).
    pub keep_on_map_change: bool,
    /// Config file run by !dryrun (after the exit cfg).
    pub dryrun_cfg: String,
    /// Game seconds skipped by !ff.
    pub ff_seconds: f32,
    /// host_timescale used by !ff.
    pub ff_timescale: f32,
    /// Use the csrs UI kit (window, status strip, toasts) for players who have it.
    pub ui_enabled: bool,
    /// Show a strip at the top of the screen while a toggle (noclip, god mode,
    /// no flash) is on or the stopwatch runs.
    pub ui_status: bool,
    /// Most lineups saved on one map: !savenade and !importnade are refused
    /// beyond it (every save rewrites the map's whole list on the game thread).
    pub max_lineups_per_map: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enter_cfg: "cfg/prac.cfg".into(),
            exit_cfg: "cfg/prac_exit.cfg".into(),
            hint_interval_secs: 180,
            history_size: 32,
            bot_timeout_secs: 4.0,
            nades_menu: "chat".into(),
            show_detonation_times: true,
            keep_on_map_change: true,
            dryrun_cfg: "cfg/dryrun.cfg".into(),
            ff_seconds: 20.0,
            ff_timescale: 10.0,
            ui_enabled: true,
            ui_status: true,
            max_lineups_per_map: 500,
        }
    }
}

impl Config {
    /// [`Config::bot_timeout_secs`], kept between 1 and 30.
    pub fn bot_timeout(&self) -> f32 {
        self.bot_timeout_secs.clamp(1.0, 30.0)
    }

    pub fn menu_style(&self) -> MenuStyle {
        match self.nades_menu.to_ascii_lowercase().as_str() {
            "center" => MenuStyle::Center,
            "console" => MenuStyle::Console,
            _ => MenuStyle::Chat,
        }
    }
}
