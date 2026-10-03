//! `config.toml`, created from `Settings::default()` on first load. Every plain
//! setting is also `crs_gungame_<name>` for server.cfg and the console.

use csrs::prelude::*;

use crate::ladder::{self, Handicap, Level, Rules};

/// GunGame settings.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Config file run when GunGame starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when GunGame ends.
    pub exit_cfg: String,
    /// The weapon ladder: "classic", "armsrace", "pistols", "short", or "custom" (the `ladder` list).
    pub ladder_preset: String,
    /// The custom ladder (ladder_preset = "custom"), first weapon first. "awp:2" = 2 kills on that level.
    pub ladder: Vec<String>,
    /// Kills needed on each gun level (entries with ":n" say their own).
    pub kills_per_level: u32,
    /// Kills needed on grenade and knife levels.
    pub special_level_kills: u32,
    /// A knife kill moves the killer up one level at once.
    pub knife_pro: bool,
    /// A knife kill takes one level from the victim.
    pub knife_steals: bool,
    /// A knife kill may skip the grenade level (with knife_pro).
    pub knife_skips_nade: bool,
    /// Killing yourself (or dying to the world) loses a level.
    pub suicide_loses_level: bool,
    /// Killing a teammate loses a level (team mode only).
    pub teamkill_loses_level: bool,
    /// Turbo: the next weapon at once on level up (off: on the next spawn).
    pub turbo: bool,
    /// Where late joiners start: "off" (level 1), "lowest" or "average" of the others.
    pub handicap: String,
    /// Free-for-all (everyone is an enemy); off: two teams, levels still per player.
    pub ffa: bool,
    /// Seconds before a dead player respawns (the cfg also turns on the game's own respawn).
    pub respawn_delay_secs: f32,
    /// Seconds of spawn protection (no damage taken); 0 = off.
    pub spawn_protect_secs: f32,
    /// Spawn protection ends as soon as the player fires.
    pub protect_ends_on_fire: bool,
    /// Armour on every spawn: "none", "kevlar" or "helmet".
    pub armor: String,
    /// A knife on every level, not only the knife level.
    pub always_knife: bool,
    /// Seconds after throwing before a grenade level gets its grenade back.
    pub nade_refill_secs: f32,
    /// Take back weapons players pick up that aren't theirs.
    pub block_pickups: bool,
    /// Players can't drop their weapon.
    pub block_drop: bool,
    /// Tell everyone who leads.
    pub announce_leader: bool,
    /// Tell everyone when someone reaches the grenade or knife level.
    pub announce_levels: bool,
    /// After a win: "mapvote" (rtv's map vote, if rtv is loaded) or "restart".
    pub end_action: String,
    /// Seconds between the win and the map vote or restart.
    pub end_delay_secs: f32,
    /// Countdown before a new GunGame begins on the current map.
    pub restart_countdown_secs: u32,
    /// Seconds to wait for the map vote before a new game starts on the same map (when the map didn't change).
    pub map_vote_wait_secs: f32,
    /// Keep GunGame on across map changes (re-applies the enter cfg).
    pub keep_on_map_change: bool,
    /// Use the csrs UI kit (info panel, banners) for players who have it.
    pub ui_enabled: bool,
    /// Seconds milestone and winner banners stay visible.
    pub banner_secs: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enter_cfg: "cfg/gungame.cfg".into(),
            exit_cfg: "cfg/gungame_exit.cfg".into(),
            ladder_preset: "classic".into(),
            ladder: ladder::CLASSIC.iter().map(|s| s.to_string()).collect(),
            kills_per_level: 1,
            special_level_kills: 1,
            knife_pro: true,
            knife_steals: true,
            knife_skips_nade: false,
            suicide_loses_level: true,
            teamkill_loses_level: true,
            turbo: true,
            handicap: "lowest".into(),
            ffa: true,
            respawn_delay_secs: 1.0,
            spawn_protect_secs: 2.0,
            protect_ends_on_fire: true,
            armor: "helmet".into(),
            always_knife: true,
            nade_refill_secs: 1.0,
            block_pickups: true,
            block_drop: true,
            announce_leader: true,
            announce_levels: true,
            end_action: "mapvote".into(),
            end_delay_secs: 8.0,
            restart_countdown_secs: 5,
            map_vote_wait_secs: 40.0,
            keep_on_map_change: true,
            ui_enabled: true,
            banner_secs: 5.0,
        }
    }
}

impl Settings {
    pub fn rules(&self) -> Rules {
        Rules {
            knife_pro: self.knife_pro,
            knife_steals: self.knife_steals,
            knife_skips_nade: self.knife_skips_nade,
            suicide_loses_level: self.suicide_loses_level,
            teamkill_loses_level: self.teamkill_loses_level,
        }
    }

    pub fn ladder(&self) -> Vec<Level> {
        ladder::build(&self.ladder_preset, &self.ladder, self.kills_per_level.max(1), self.special_level_kills.max(1))
    }

    pub fn handicap(&self) -> Handicap {
        Handicap::parse(&self.handicap)
    }
}

/// The current settings; defaults if the file is broken, so a typo never stops the mode.
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config::<Settings>().unwrap_or_else(|e| {
        warn!("gungame: bad config, using defaults: {}", e.message());
        Settings::default()
    })
}
