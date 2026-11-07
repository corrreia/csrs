//! `config.toml`, created from `Settings::default()` on first load. Every
//! plain setting is also `crs_deathmatch_<name>` for server.cfg.

use csrs::prelude::*;

/// Deathmatch settings.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Config file run when deathmatch starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when deathmatch ends.
    pub exit_cfg: String,
    /// Config file for free-for-all (everyone is an enemy).
    pub ffa_cfg: String,
    /// Config file for team deathmatch.
    pub team_cfg: String,
    /// Folder with one config file per preset (`<folder>/<preset>.cfg`), run when the preset starts.
    pub preset_cfg_dir: String,
    /// Mode when deathmatch starts: "ffa" (free for all) or "team".
    pub default_mode: String,
    /// Preset when deathmatch starts: normal, headshot, pistols, rifles or random.
    pub default_preset: String,
    /// Presets the rotation goes through, in order.
    pub rotation: Vec<String>,
    /// Minutes between preset changes (0 = no rotation).
    pub rotation_minutes: u32,
    /// Seconds before a preset change to warn everyone (0 = no warning).
    pub rotation_warning_secs: u32,
    /// Give everyone the new preset's weapons right away when it changes.
    pub rearm_on_preset_change: bool,
    /// Keep deathmatch on across map changes (the configs run again on the new map).
    pub keep_on_map_change: bool,
    /// Reset the session scoreboard when deathmatch starts.
    pub reset_stats_on_start: bool,

    /// Seconds from death to respawn.
    pub respawn_delay_secs: f32,
    /// Milliseconds after the game spawns a player before they are moved and equipped.
    pub spawn_setup_delay_ms: u64,
    /// Move players to a random spawn point when they spawn.
    pub random_spawns: bool,
    /// Spawn points: "auto" (custom ones if the map has any, else the map's deathmatch spawns, else both teams' spawns), "custom", "deathmatch" or "team".
    pub spawn_source: String,
    /// In team mode, spawn only on your own team's spawn points (the map's team spawns, and custom spawn points that have a team).
    pub team_mode_own_spawns: bool,
    /// Avoid spawn points closer than this (units) to an enemy.
    pub spawn_min_enemy_distance: f32,
    /// Spawn points closer than this (units) to any player count as taken.
    pub spawn_min_player_distance: f32,
    /// Avoid spawn points an enemy can see.
    pub spawn_line_of_sight: bool,
    /// Spawn points tried before taking the one farthest from the enemies.
    pub spawn_max_attempts: usize,
    /// Folder (in the plugin's data folder) with the custom spawns, one file per map.
    pub spawn_dir: String,

    /// Seconds of spawn protection (0 = none).
    pub protection_secs: f32,
    /// Spawn protection ends when the player shoots or hurts someone.
    pub protection_cancel_on_attack: bool,
    /// Tint protected players (red, green, blue; empty = no tint).
    pub protection_color: Vec<u8>,

    /// Health on spawn.
    pub start_hp: i32,
    /// Health a kill can heal up to.
    pub max_hp: i32,
    /// Health for a kill.
    pub hp_per_kill: i32,
    /// Extra health for a headshot kill.
    pub hp_headshot_bonus: i32,
    /// Armour for a kill (up to 100).
    pub armor_per_kill: i32,
    /// Refill the clip after a kill.
    pub refill_clip_on_kill: bool,
    /// Refill the reserve ammo after a kill.
    pub refill_reserve_on_kill: bool,
    /// Refill every gun the killer carries, not only the one in hand.
    pub refill_all_weapons: bool,
    /// Rewards (health, armour, ammo) only for headshot kills.
    pub rewards_only_headshot: bool,

    /// Armour on spawn: "none", "kevlar" or "helmet".
    pub armor: String,
    /// Grenades on spawn (hegrenade, flashbang, smokegrenade, molotov, incgrenade, decoy).
    pub grenades: Vec<String>,
    /// Give CTs a defuse kit.
    pub defuse_kit: bool,
    /// Give everyone a Zeus x27.
    pub zeus: bool,
    /// Primary weapons players can choose (any spelling: "ak47", "weapon_ak47", "ak").
    pub primaries: Vec<String>,
    /// Secondary weapons players can choose.
    pub secondaries: Vec<String>,
    /// Primaries of the "rifles" preset.
    pub rifles: Vec<String>,
    /// Open the weapon window on a player's first spawn if they haven't chosen yet.
    pub weapon_window_on_first_spawn: bool,
    /// Bots get random weapons (otherwise the first of each list).
    pub bots_random_weapons: bool,

    /// Kill streaks announced to everyone.
    pub streak_announce: Vec<u32>,
    /// After the last of those, announce every this many kills (0 = no more).
    pub streak_repeat_every: u32,
    /// Announce when a streak of at least this many kills ends (0 = never).
    pub streak_end_announce_min: u32,

    /// Use the csrs UI kit (weapon window, info panel) for players who have it.
    pub ui_enabled: bool,
    /// Show the session scoreboard and your streak in the info panel.
    pub info_panel: bool,
    /// Players on the info panel's leaderboard.
    pub info_top: usize,
    /// Seconds between info panel redraws.
    pub info_refresh_secs: u32,
    /// Other game modes can't replace a running deathmatch (the tile of another mode refuses).
    pub busy_while_running: bool,
}

fn list(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enter_cfg: "cfg/dm.cfg".into(),
            exit_cfg: "cfg/dm_exit.cfg".into(),
            ffa_cfg: "cfg/ffa.cfg".into(),
            team_cfg: "cfg/team.cfg".into(),
            preset_cfg_dir: "cfg/presets".into(),
            default_mode: "ffa".into(),
            default_preset: "normal".into(),
            rotation: list(&["normal", "headshot", "pistols", "rifles", "random"]),
            rotation_minutes: 0,
            rotation_warning_secs: 30,
            rearm_on_preset_change: true,
            keep_on_map_change: true,
            reset_stats_on_start: true,

            respawn_delay_secs: 1.0,
            spawn_setup_delay_ms: csrs::respawn::SETTLE.as_millis() as u64,
            random_spawns: true,
            spawn_source: "auto".into(),
            team_mode_own_spawns: false,
            spawn_min_enemy_distance: 600.0,
            spawn_min_player_distance: 64.0,
            spawn_line_of_sight: true,
            spawn_max_attempts: 64,
            spawn_dir: "spawns".into(),

            protection_secs: 2.0,
            protection_cancel_on_attack: true,
            protection_color: vec![120, 200, 255],

            start_hp: 100,
            max_hp: 100,
            hp_per_kill: 10,
            hp_headshot_bonus: 10,
            armor_per_kill: 100,
            refill_clip_on_kill: true,
            refill_reserve_on_kill: true,
            refill_all_weapons: false,
            rewards_only_headshot: false,

            armor: "helmet".into(),
            grenades: Vec::new(),
            defuse_kit: false,
            zeus: false,
            primaries: list(&[
                "ak47", "m4a1", "m4a1_silencer", "famas", "galilar", "aug", "sg556", "awp", "ssg08", "scar20", "g3sg1", "mac10", "mp9", "mp7", "mp5sd", "ump45", "p90", "bizon", "nova",
                "xm1014", "mag7", "sawedoff", "m249", "negev",
            ]),
            secondaries: list(&["glock", "hkp2000", "usp_silencer", "p250", "elite", "fiveseven", "tec9", "cz75a", "deagle", "revolver"]),
            rifles: list(&["ak47", "m4a1", "m4a1_silencer", "famas", "galilar", "aug", "sg556"]),
            weapon_window_on_first_spawn: true,
            bots_random_weapons: true,

            streak_announce: vec![3, 5, 7, 10, 15, 20],
            streak_repeat_every: 5,
            streak_end_announce_min: 5,

            ui_enabled: true,
            info_panel: true,
            info_top: 3,
            info_refresh_secs: 2,
            busy_while_running: false,
        }
    }
}

impl Settings {
    pub fn tint(&self) -> Option<(u8, u8, u8)> {
        match self.protection_color.as_slice() {
            [r, g, b, ..] => Some((*r, *g, *b)),
            _ => None,
        }
    }
}
