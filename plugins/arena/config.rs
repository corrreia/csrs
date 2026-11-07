//! Settings (`config.toml`, and `crs_arena_<setting>` for server.cfg).

use csrs::prelude::*;

use crate::ladder::RoundType;
use csrs::weapons::Armor;

/// Multi-1v1 arenas: settings.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Config file run when the arena mode starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when the arena mode ends.
    pub exit_cfg: String,
    /// Start the arena mode by itself on maps whose name starts with one of `autostart_prefixes`.
    pub autostart: bool,
    /// Map name prefixes that are arena maps (for `autostart`).
    pub autostart_prefixes: Vec<String>,
    /// Seconds after a map loads before the arena mode starts or re-applies its cfg.
    pub map_start_delay_secs: f32,
    /// Spawn points closer than this (game units) belong to the same side of one arena.
    pub cluster_distance: f32,
    /// The farthest a T spawn cluster may be from its CT cluster to make an arena (0 = no limit).
    pub max_pair_distance: f32,
    /// Also use spawn points the map has disabled.
    pub include_disabled_spawns: bool,
    /// Fewest arenas a map needs for the mode to start.
    pub min_arenas: u32,
    /// What the odd player out does: "wait" (sits out the round) or "bot" (a bot joins to play them).
    pub odd_player: String,
    /// Round types the server allows: "rifle", "pistol", "awp", "knife".
    pub round_types: Vec<String>,
    /// Round types a new player accepts until they change their preferences.
    pub default_round_types: Vec<String>,
    /// Round type when the two players of an arena accept none in common.
    pub fallback_round_type: String,
    /// Rifle for players who haven't picked one.
    pub default_rifle: String,
    /// Pistol for players who haven't picked one.
    pub default_pistol: String,
    /// Give a pistol in rifle and AWP rounds too.
    pub pistol_with_primary: bool,
    /// Armour in rifle and AWP rounds: "none", "kevlar" or "helmet".
    pub armor_primary: String,
    /// Armour in pistol rounds: "none", "kevlar" or "helmet".
    pub armor_pistol: String,
    /// Armour in knife rounds: "none", "kevlar" or "helmet".
    pub armor_knife: String,
    /// Seconds an arena may fight before it is decided by health left (0 = no limit).
    pub round_time_secs: u32,
    /// Seconds between the last arena being decided and the round ending.
    pub round_end_delay_secs: f32,
    /// If the round hasn't ended this many seconds after it was ended by the plugin, slay who is left.
    pub force_end_fallback_secs: f32,
    /// Seconds after the round ends before players are moved to their next arena's team.
    pub team_switch_delay_secs: f32,
    /// Elo K factor: how many rating points one arena can move (ratings live in ranks, scope "arena").
    pub rating_k: f32,
    /// Rounds against a bot change the player's rating and record.
    pub rate_bot_rounds: bool,
    /// Players on one page of !top.
    pub top_page_size: u32,
    /// Show the info panel (arena, opponent, round type, rating) to players with the UI kit.
    pub ui_info: bool,
    /// Tell the server's extensions (Discord, webhooks) when a new player takes arena 1.
    pub publish_champion: bool,
    /// Refuse to be replaced by another game mode while players are in the arenas.
    pub busy_while_playing: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enter_cfg: "cfg/arena.cfg".into(),
            exit_cfg: "cfg/arena_exit.cfg".into(),
            autostart: true,
            autostart_prefixes: vec!["am_".into()],
            map_start_delay_secs: 3.0,
            cluster_distance: 300.0,
            max_pair_distance: 0.0,
            include_disabled_spawns: false,
            min_arenas: 1,
            odd_player: "wait".into(),
            round_types: vec!["rifle".into(), "pistol".into(), "awp".into(), "knife".into()],
            default_round_types: vec!["rifle".into(), "pistol".into(), "awp".into()],
            fallback_round_type: "rifle".into(),
            default_rifle: "weapon_ak47".into(),
            default_pistol: "weapon_usp_silencer".into(),
            pistol_with_primary: true,
            armor_primary: "helmet".into(),
            armor_pistol: "kevlar".into(),
            armor_knife: "none".into(),
            round_time_secs: 90,
            round_end_delay_secs: 1.5,
            force_end_fallback_secs: 3.0,
            team_switch_delay_secs: 0.5,
            rating_k: 24.0,
            rate_bot_rounds: false,
            top_page_size: 10,
            ui_info: true,
            publish_champion: true,
            busy_while_playing: false,
        }
    }
}

impl Settings {
    pub fn allowed_types(&self) -> Vec<RoundType> {
        RoundType::parse_list(&self.round_types)
    }
    pub fn default_types(&self) -> Vec<RoundType> {
        RoundType::parse_list(&self.default_round_types)
    }
    pub fn fallback_type(&self) -> RoundType {
        RoundType::parse(&self.fallback_round_type).unwrap_or(RoundType::Rifle)
    }
    pub fn bots_for_odd(&self) -> bool {
        self.odd_player.trim().eq_ignore_ascii_case("bot")
    }
    pub fn armor_for(&self, t: RoundType) -> Armor {
        Armor::parse(match t {
            RoundType::Rifle | RoundType::Awp => &self.armor_primary,
            RoundType::Pistol => &self.armor_pistol,
            RoundType::Knife => &self.armor_knife,
        })
        .unwrap_or(Armor::None)
    }
    /// Whether a map is an arena map (for autostart), by its file name
    /// (a Workshop map's `workshop/<id>/am_x` too).
    pub fn is_arena_map(&self, map: &str) -> bool {
        let map = map.rsplit(['/', '\\']).next().unwrap_or(map).to_ascii_lowercase();
        self.autostart_prefixes.iter().map(|p| p.trim().to_ascii_lowercase()).any(|p| !p.is_empty() && map.starts_with(&p))
    }
}

/// The settings, or the defaults if config.toml is broken.
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_make_sense() {
        let s = Settings::default();
        assert_eq!(s.allowed_types(), RoundType::ALL.to_vec());
        assert!(!s.default_types().contains(&RoundType::Knife));
        assert_eq!(s.fallback_type(), RoundType::Rifle);
        assert!(s.is_arena_map("am_grass2") && s.is_arena_map("AM_Dust") && !s.is_arena_map("de_dust2"));
        assert!(s.is_arena_map("workshop/3070253400/am_redline") && !s.is_arena_map("am/de_dust2"));
        assert!(!s.bots_for_odd());
        assert_eq!(s.armor_for(RoundType::Awp), Armor::Helmet);
        use csrs::weapons::{category, Category};
        assert_eq!(category(&s.default_rifle), Some(Category::Rifle));
        assert_eq!(category(&s.default_pistol), Some(Category::Pistol));
    }
}
