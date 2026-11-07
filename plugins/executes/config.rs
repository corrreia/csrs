//! `config.toml`, created from `Settings::default()` on first load. Every
//! plain setting is also `crs_executes_<name>` for server.cfg.

use csrs::bombmode::Seating;
use csrs::prelude::*;
use csrs::teams::{Ratio, Rotation, Side};
use csrs::weapons::alloc::{self, RoundType, Table};

/// Executes settings.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Chat prefix, with colour tags.
    pub chat_prefix: String,
    /// Config file run when executes starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when executes ends.
    pub exit_cfg: String,
    /// Keep executes on across map changes (re-runs the enter cfg).
    pub keep_on_map_change: bool,
    /// Players in the game at once (the others wait in the queue; 0 = no limit).
    pub max_players: u32,
    /// Players needed before scenarios are played.
    pub min_players: u32,
    /// Countdown when enough players arrive and scenario rounds begin.
    pub start_countdown_secs: u32,
    /// Milliseconds after round_start before players are placed and equipped.
    pub setup_delay_ms: u64,
    /// Share of the players who attack (Terrorists), e.g. 0.55: 5 of 9.
    pub t_ratio: f32,
    /// Count bots as players (handy for testing scenarios).
    pub count_bots: bool,
    /// Scramble the teams after the Counter-Terrorists win this many rounds in a row (0 = never).
    pub scramble_after_ct_wins: u32,
    /// After a Terrorist win, the best Terrorists (by kills) move to CT.
    pub rotate_on_t_win: bool,
    /// Players with this permission get the front of the queue.
    pub queue_priority_permission: String,
    /// Executes can't be replaced by another game mode while at least two people play it.
    pub busy_while_playing: bool,
    /// Turn off the other bomb site, so the Terrorists must hit the scenario's site.
    pub disable_other_site: bool,
    /// Tell the Counter-Terrorists which site is being executed.
    pub tell_ct_site: bool,
    /// How the site is shown at the start of a round: "overlay" (the UI kit,
    /// at the top of the screen: the site's letter big in the side's look,
    /// the scenario and the round type; the vanilla text for players without
    /// the kit), "vanilla" (the game's own "Bombsite A!" / "Defend Site A!",
    /// in each player's language) or "html" (the bombsite picture and our
    /// text with the scenario's name, in the side's colour).
    pub center_style: String,
    /// center_style = "html": the picture above the text; {site} is a or b
    /// (file://{images}/... or an http(s) URL; empty: none).
    pub site_image: String,
    /// Round time in seconds for scenarios without their own (0 = the cfg's mp_roundtime_defuse).
    pub round_time_secs: u32,
    /// When the scripted utility is thrown: "freeze_end" (when the round goes live) or "round_start" (during freeze time).
    pub utility_at: String,
    /// Extra seconds before the scripted utility (added to each grenade's own delay).
    pub utility_delay_secs: f32,
    /// At most this many scripted grenades per Terrorist (0 = all of the scenario's).
    pub utility_per_terrorist: f32,
    /// Chance of a pistol round (weight against the other two).
    pub pistol_round_weight: u32,
    /// Chance of a half-buy (force) round (weight).
    pub force_round_weight: u32,
    /// Chance of a full-buy round (weight).
    pub full_round_weight: u32,
    /// Take every weapon away before giving the loadout.
    pub strip_weapons: bool,
    /// Give the bomb to a random Terrorist.
    pub give_bomb: bool,
    /// Sniper rifles per team on full-buy rounds, for players who want one
    /// (!guns, !awp: the AWP or the scout).
    pub awps_per_team: u32,
    /// Chance (0..1) of each of those sniper rifles being handed out.
    pub awp_chance: f32,
    /// Pistol round, Terrorists. Items; "a|b" = one of them, and a list of
    /// primaries or of pistols is what players choose from in !guns.
    pub loadout_pistol_t: Vec<String>,
    /// Pistol round, Counter-Terrorists.
    pub loadout_pistol_ct: Vec<String>,
    /// Half-buy (force) round, Terrorists.
    pub loadout_force_t: Vec<String>,
    /// Half-buy (force) round, Counter-Terrorists.
    pub loadout_force_ct: Vec<String>,
    /// Full-buy round, Terrorists.
    pub loadout_full_t: Vec<String>,
    /// Full-buy round, Counter-Terrorists.
    pub loadout_full_ct: Vec<String>,
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            chat_prefix: "{gold}[Executes]{default}".into(),
            enter_cfg: "cfg/executes.cfg".into(),
            exit_cfg: "cfg/executes_exit.cfg".into(),
            keep_on_map_change: true,
            max_players: 9,
            min_players: 2,
            start_countdown_secs: 5,
            setup_delay_ms: 100,
            t_ratio: 0.55,
            count_bots: true,
            scramble_after_ct_wins: 5,
            rotate_on_t_win: true,
            queue_priority_permission: "executes.priority".into(),
            busy_while_playing: true,
            disable_other_site: true,
            tell_ct_site: false,
            center_style: "overlay".into(),
            site_image: "file://{images}/icons/ui/map_bombzone_{site}.svg".into(),
            round_time_secs: 0,
            utility_at: "freeze_end".into(),
            utility_delay_secs: 0.0,
            utility_per_terrorist: 0.0,
            pistol_round_weight: 15,
            force_round_weight: 25,
            full_round_weight: 60,
            strip_weapons: true,
            give_bomb: true,
            awps_per_team: 1,
            awp_chance: 0.5,
            loadout_pistol_t: list(&["weapon_glock|weapon_p250|weapon_tec9", "item_kevlar"]),
            loadout_pistol_ct: list(&["weapon_usp_silencer|weapon_hkp2000|weapon_p250|weapon_fiveseven", "item_kevlar", "item_defuser"]),
            loadout_force_t: list(&["weapon_galilar|weapon_mac10|weapon_ssg08", "weapon_glock|weapon_deagle", "item_kevlar", "weapon_flashbang"]),
            loadout_force_ct: list(&["weapon_famas|weapon_mp9|weapon_ssg08", "weapon_usp_silencer|weapon_deagle", "item_kevlar", "item_defuser", "weapon_flashbang"]),
            loadout_full_t: list(&["weapon_ak47", "weapon_glock", "item_assaultsuit", "weapon_flashbang"]),
            loadout_full_ct: list(&[
                "weapon_m4a1|weapon_m4a1_silencer",
                "weapon_usp_silencer",
                "item_assaultsuit",
                "item_defuser",
                "weapon_flashbang",
                "weapon_smokegrenade|weapon_hegrenade|weapon_incgrenade",
            ]),
        }
    }
}

impl Settings {
    pub fn round_weights(&self) -> [u32; 3] {
        [self.pistol_round_weight, self.force_round_weight, self.full_round_weight]
    }

    /// The team rules: CT defends at `t_ratio`, the best Ts promoted after a
    /// T win (if `rotate_on_t_win`), a scramble after a CT streak.
    pub fn rotation(&self) -> Rotation {
        Rotation::new(Ratio::from_t_share(self.t_ratio), Side::Ct).promote(self.rotate_on_t_win).scramble_after(self.scramble_after_ct_wins)
    }

    /// Who plays: up to `max_players`, players picking a side are seated at
    /// once while fewer than `min_players` play.
    pub fn seating(&self) -> Seating {
        Seating {
            bots: self.count_bots,
            priority: self.queue_priority_permission.clone(),
            seat_below: self.min_players.max(1) as usize,
            ..Seating::new(self.rotation(), self.max_players as usize)
        }
    }

    /// `awp_chance` as a percentage.
    pub fn awp_percent(&self) -> u32 {
        (self.awp_chance.clamp(0.0, 1.0) * 100.0).round() as u32
    }

    /// What each round type hands out, from the loadout lists: the `"a|b"`
    /// entries of primaries and of pistols are what players choose from.
    pub fn table(&self) -> Table {
        let lists = [[&self.loadout_pistol_t[..], &self.loadout_pistol_ct[..]], [&self.loadout_force_t[..], &self.loadout_force_ct[..]], [&self.loadout_full_t[..], &self.loadout_full_ct[..]]];
        Table::from_lists(lists, self.awps_per_team, self.awp_percent())
    }

    /// The round types played (the guns menu offers these).
    pub fn played(&self) -> Vec<RoundType> {
        alloc::played(0, "mixed", self.round_weights())
    }

    /// The centre text's look (unknown names: vanilla).
    pub fn badge_style(&self) -> csrs::bomb::BadgeStyle {
        csrs::bomb::BadgeStyle::parse(&self.center_style).unwrap_or_default()
    }

    pub fn utility_at_round_start(&self) -> bool {
        self.utility_at.trim().eq_ignore_ascii_case("round_start")
    }
}

/// The current settings (defaults if config.toml is broken, so a typo never
/// stops the mode).
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}
