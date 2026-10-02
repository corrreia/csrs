//! `config.toml`, created from `Settings::default()` on first load. Every plain
//! setting is also `crs_kz_<name>` for server.cfg and map cfgs.

use csrs::prelude::*;

/// KZ / climb mode settings.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Start KZ mode by itself when a climb map loads (see map_prefixes).
    pub auto_start: bool,
    /// Maps whose name starts with one of these are climb maps.
    pub map_prefixes: Vec<String>,
    /// Leave KZ mode when the next map isn't a climb map.
    pub stop_on_other_maps: bool,
    /// Config file run when KZ mode starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when KZ mode ends.
    pub exit_cfg: String,
    /// Seconds after a map starts before KZ mode is (re)applied, so the map's own configs run first.
    pub map_start_delay_secs: f32,

    /// PRO runs also count on the TP board (the TP board is then the "overall" board, as on GOKZ).
    pub tp_board_includes_pro: bool,
    /// Most times kept per board and course (0 = no limit).
    pub max_records_per_board: usize,
    /// Rows per page in !top.
    pub top_rows: u32,
    /// Tell everyone about personal bests (records are always announced).
    pub announce_pbs: bool,
    /// Send a `kz.record` event to the supervisor's extensions (Discord, webhooks) on a new map record.
    pub publish_records: bool,

    /// Checkpoints remembered per player (older ones are dropped).
    pub max_checkpoints: usize,
    /// Checkpoints can only be saved standing on the ground.
    pub checkpoint_on_ground_only: bool,
    /// Starting the timer forgets the previous run's checkpoints.
    pub clear_checkpoints_on_start: bool,
    /// Allow !pause in the air.
    pub pause_in_air: bool,
    /// Players may fly with !noclip (it stops their timer).
    pub allow_noclip: bool,

    /// Put everyone on one team so `mp_solid_teammates 0` (in the cfg) stops players
    /// blocking each other: "ct", "t", or "" to let players pick.
    pub single_team: String,
    /// Experimental: also give pawns a collision group on spawn so players of both teams
    /// pass through each other. Some groups (debris) also stop the map's triggers.
    pub noblock: bool,
    /// Collision group for `noblock` (CS2's own numbering: 4 default, 5 debris, 8 player).
    pub noblock_collision_group: u32,
    /// Players take no damage from falls or other players (the map's own hazards still hurt).
    pub block_damage: bool,

    /// Timer and speed display: "auto" (the UI kit's strip, else centre text), "status", "center" or "off".
    pub hud: String,
    /// Milliseconds between HUD updates.
    pub hud_interval_ms: u32,
    /// Measure jumps and tell the jumper about good ones.
    pub jumpstats: bool,
    /// Shortest jump (units) the jumper is told about.
    pub jump_min_distance: f32,
    /// Jumps at least this long (units) are announced to everyone (0 = never).
    pub jump_announce_distance: f32,
    /// Added to the measured distance (edge to edge: the player's width).
    pub jump_distance_offset: f32,
    /// Landing at most this many units above or below the take-off counts as a flat jump.
    pub jump_max_height_diff: f32,
    /// Jumps with an air time over this many seconds aren't reported (drops, boosts).
    pub jump_max_air_secs: f32,
    /// Landing and jumping again within this many ticks is a bhop.
    pub bhop_ticks: u32,

    /// Height (units) of a zone drawn with !kzzone, above the higher corner.
    pub zone_min_height: f32,
    /// Seconds between KZ tips in chat (0 = off).
    pub hint_interval_secs: u32,
    /// A running timer makes KZ mode "busy": other modes can't take over until runs end.
    pub busy_while_running: bool,
    /// Use the csrs UI kit (window, status strip, toasts) for players who have it.
    pub ui_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_start: true,
            map_prefixes: vec!["kz_".into(), "bkz_".into(), "xc_".into(), "kzpro_".into(), "skz_".into(), "vnl_".into()],
            stop_on_other_maps: true,
            enter_cfg: "cfg/kz.cfg".into(),
            exit_cfg: "cfg/kz_exit.cfg".into(),
            map_start_delay_secs: 3.0,
            tp_board_includes_pro: true,
            max_records_per_board: 5000,
            top_rows: 10,
            announce_pbs: true,
            publish_records: true,
            max_checkpoints: 50,
            checkpoint_on_ground_only: true,
            clear_checkpoints_on_start: true,
            pause_in_air: false,
            allow_noclip: true,
            single_team: "ct".into(),
            noblock: false,
            noblock_collision_group: 5,
            block_damage: true,
            hud: "auto".into(),
            hud_interval_ms: 100,
            jumpstats: true,
            jump_min_distance: 230.0,
            jump_announce_distance: 265.0,
            jump_distance_offset: 32.0,
            jump_max_height_diff: 2.0,
            jump_max_air_secs: 1.5,
            bhop_ticks: 3,
            zone_min_height: 128.0,
            hint_interval_secs: 300,
            busy_while_running: false,
            ui_enabled: true,
        }
    }
}

/// How a player's timer and speed are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudStyle {
    Auto,
    Status,
    Center,
    Off,
}

impl Settings {
    pub fn hud_style(&self) -> HudStyle {
        match self.hud.trim().to_ascii_lowercase().as_str() {
            "status" | "strip" => HudStyle::Status,
            "center" | "centre" => HudStyle::Center,
            "off" | "none" | "0" => HudStyle::Off,
            _ => HudStyle::Auto,
        }
    }

    /// The team everyone plays on (`single_team`), if one is set.
    pub fn single_team(&self) -> Option<Team> {
        match self.single_team.trim().to_ascii_lowercase().as_str() {
            "ct" | "3" => Some(Team::CounterTerrorist),
            "t" | "2" => Some(Team::Terrorist),
            _ => None,
        }
    }

    /// True if `map` is a climb map.
    pub fn is_climb_map(&self, map: &str) -> bool {
        let m = map.trim().to_ascii_lowercase();
        // Workshop maps can arrive as "workshop/<id>/kz_name".
        let base = m.rsplit('/').next().unwrap_or(&m);
        self.map_prefixes.iter().map(|p| p.trim().to_ascii_lowercase()).any(|p| !p.is_empty() && base.starts_with(&p))
    }
}

/// The settings, or the defaults if config.toml is broken (a typo never disables KZ).
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config::<Settings>().unwrap_or_else(|e| {
        warn!("kz: bad config, using defaults: {}", e.message());
        Settings::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn climb_maps() {
        let s = Settings::default();
        assert!(s.is_climb_map("kz_grotto"));
        assert!(s.is_climb_map("bkz_apricity"));
        assert!(s.is_climb_map("xc_minecraft"));
        assert!(s.is_climb_map("KZ_Checkmate"));
        assert!(s.is_climb_map("workshop/3070212801/kz_reach"));
        assert!(!s.is_climb_map("de_dust2"));
        assert!(!s.is_climb_map("surf_kitsune"));
        assert!(!Settings { map_prefixes: vec!["".into()], ..Settings::default() }.is_climb_map("de_dust2"), "an empty prefix matches nothing");
    }

    #[test]
    fn hud_styles() {
        let s = |h: &str| Settings { hud: h.into(), ..Settings::default() }.hud_style();
        assert_eq!(s("auto"), HudStyle::Auto);
        assert_eq!(s("Center"), HudStyle::Center);
        assert_eq!(s("status"), HudStyle::Status);
        assert_eq!(s("off"), HudStyle::Off);
        assert_eq!(s("whatever"), HudStyle::Auto);
        assert_eq!(Settings::default().single_team(), Some(Team::CounterTerrorist));
        assert_eq!(Settings { single_team: "".into(), ..Settings::default() }.single_team(), None);
    }
}
