//! `config.toml` (made from these defaults on first load). Every plain
//! setting is also `crs_retakes_<name>` for server.cfg; lists stay in the file.

use csrs::prelude::*;

use csrs::bombmode::Seating;
use csrs::teams::{Ratio, Rotation, Side};
use csrs::weapons::Armor;
use csrs::weapons::alloc::{self, RoundType, SideTier, Table, Tier};

use crate::stats::Rules;

/// Retakes settings.
#[derive(Debug, Clone, Serialize, Deserialize, csrs::Config)]
#[serde(default)]
pub struct Settings {
    /// Chat prefix, with colour tags.
    pub chat_prefix: String,
    /// Config file run when retakes starts (relative to the plugin folder).
    pub enter_cfg: String,
    /// Config file run when retakes ends.
    pub exit_cfg: String,
    /// Players in the game at once; the others wait in the queue.
    pub max_players: u32,
    /// Terrorists in the T:CT ratio (with ct_ratio; 4:5 = 4 T and 5 CT with 9 players).
    pub t_ratio: u32,
    /// Counter-terrorists in the T:CT ratio.
    pub ct_ratio: u32,
    /// Players needed (on both teams together) before rounds are set up.
    pub min_players: u32,
    /// Scramble the teams after this many T wins in a row (0 = never).
    pub scramble_after_t_wins: u32,
    /// Put players who connect (or are on a team when retakes starts) in the queue.
    pub auto_queue: bool,
    /// Which site is retaken: "random", "a" or "b" (admins can force one with !retakesite).
    pub sites: String,
    /// "auto": the bomb is already planted when the round starts; "manual":
    /// the planter gets the C4 and plants it (the game's own plant, events and HUD).
    pub plant_mode: String,
    /// Auto plant when the freeze time ends (false: right when players are placed).
    pub plant_on_freeze_end: bool,
    /// Milliseconds after round_start before players are placed and equipped.
    pub setup_delay_ms: u64,
    /// Seconds everyone stands still at the start of a round, once placed
    /// (sets mp_freezetime every round, the setup delay on top; 0 = leave it to the cfg).
    pub freeze_secs: u32,
    /// Show the site in the middle of the screen at the start of a round.
    pub site_center: bool,
    /// How: "overlay" (the UI kit, at the top of the screen: the site's
    /// letter big in the side's look, "Retake B", the round type and the
    /// players alive; the vanilla text for players without the kit),
    /// "vanilla" (the game's own "Retake Site A!" / "Defend Site A!", in each
    /// player's language) or "html" (the bombsite picture, our text in the
    /// side's colour, the round type and the player counts).
    pub site_style: String,
    /// Seconds the site stays in the middle of the screen.
    pub site_center_secs: u32,
    /// site_style = "html": the picture above "Retake A"; {site} is a or b. A
    /// panorama image (file://{images}/...) or an http(s) URL; empty: none.
    pub site_image: String,
    /// Seconds the round's banner stays up (players without the site badge).
    pub round_banner_secs: f32,
    /// Instant defuse: with every T dead, a defuse with enough time on the
    /// bomb (5 s with a kit, 10 s without) is done at once.
    pub instant_defuse: bool,
    /// Fire closer than this to the bomb (units) blocks the instant defuse (0 = fire never blocks).
    pub instant_defuse_fire_radius: f32,
    /// An HE or molotov in the air blocks the instant defuse.
    pub instant_defuse_block_grenades: bool,
    /// Not enough time left to defuse: the bomb goes off at once.
    pub instant_defuse_explode_if_late: bool,
    /// Not enough time without a kit but a teammate has one: let the round play on.
    pub instant_defuse_wait_for_kit: bool,
    /// Instant plant (plant_mode = "manual"): the plant completes as soon as it starts.
    pub instant_plant: bool,
    /// While a round is being played, refuse to be replaced by another game mode.
    pub busy_while_playing: bool,
    /// Keep retakes on across map changes (if the new map has spawns).
    pub keep_on_map_change: bool,
    /// The first rounds of a session are pistol rounds.
    pub pistol_rounds: u32,
    /// After them: "mixed" (random with the weights below), "pistol", "force" (half buys) or "full".
    pub round_types: String,
    /// Weight of pistol rounds in "mixed".
    pub weight_pistol: u32,
    /// Weight of half-buy (force) rounds in "mixed".
    pub weight_force: u32,
    /// Weight of full-buy rounds in "mixed".
    pub weight_full: u32,
    /// Pistol round: T pistols.
    pub pistol_t_secondary: Vec<String>,
    /// Pistol round: CT pistols.
    pub pistol_ct_secondary: Vec<String>,
    /// Pistol round armour: "none", "kevlar" or "helmet".
    pub pistol_armor: String,
    /// Pistol round: grenades per player.
    pub pistol_grenades: u32,
    /// Pistol round: percent of CTs with a defuse kit.
    pub pistol_kits_percent: u32,
    /// Pistol round: money each player has for the utility they choose in !guns
    /// (armour, kit, Zeus, grenades), after the weapons. The armour, grenades
    /// and kit above are what a player who chose nothing gets. 0: no money,
    /// everyone gets those.
    pub pistol_money: u32,
    /// Pistol round: most grenades the Terrorists get in all (what is left of a
    /// team's utility); 0: no cap.
    pub pistol_t_team_grenades: u32,
    /// Pistol round: most grenades the Counter-Terrorists get in all; 0: no cap.
    pub pistol_ct_team_grenades: u32,
    /// Half buy (force): T primaries.
    pub force_t_primary: Vec<String>,
    /// Half buy: CT primaries.
    pub force_ct_primary: Vec<String>,
    /// Half buy: T pistols.
    pub force_t_secondary: Vec<String>,
    /// Half buy: CT pistols.
    pub force_ct_secondary: Vec<String>,
    /// Half buy armour: "none", "kevlar" or "helmet".
    pub force_armor: String,
    /// Half buy: grenades per player.
    pub force_grenades: u32,
    /// Half buy: percent of CTs with a defuse kit.
    pub force_kits_percent: u32,
    /// Half buy: money each player has for the utility they choose in !guns
    /// (armour, kit, Zeus, grenades), after the weapons. The armour, grenades
    /// and kit above are what a player who chose nothing gets. 0: no money,
    /// everyone gets those.
    pub force_money: u32,
    /// Half buy: most grenades the Terrorists get in all (what is left of a
    /// team's utility); 0: no cap.
    pub force_t_team_grenades: u32,
    /// Half buy: most grenades the Counter-Terrorists get in all; 0: no cap.
    pub force_ct_team_grenades: u32,
    /// Full buy: T primaries.
    pub full_t_primary: Vec<String>,
    /// Full buy: CT primaries.
    pub full_ct_primary: Vec<String>,
    /// Full buy: T pistols.
    pub full_t_secondary: Vec<String>,
    /// Full buy: CT pistols.
    pub full_ct_secondary: Vec<String>,
    /// Full buy armour: "none", "kevlar" or "helmet".
    pub full_armor: String,
    /// Full buy: grenades per player.
    pub full_grenades: u32,
    /// Full buy: percent of CTs with a defuse kit.
    pub full_kits_percent: u32,
    /// Full buy: money each player has for the utility they choose in !guns
    /// (armour, kit, Zeus, grenades), after the weapons. The armour, grenades
    /// and kit above are what a player who chose nothing gets. 0: no money,
    /// everyone gets those.
    pub full_money: u32,
    /// Full buy: most grenades the Terrorists get in all (what is left of a
    /// team's utility); 0: no cap.
    pub full_t_team_grenades: u32,
    /// Full buy: most grenades the Counter-Terrorists get in all; 0: no cap.
    pub full_ct_team_grenades: u32,
    /// Full buy: sniper rifles per team, for players who want one (!guns, !awp).
    pub full_awps: u32,
    /// Half buy: sniper rifles per team.
    pub force_awps: u32,
    /// The sniper rifle handed out as "the AWP".
    pub awp_weapon: String,
    /// The scout, for players who choose it in !guns (empty: no scout choice).
    pub scout_weapon: String,
    /// Chance (percent) that each sniper rifle of a round is handed out.
    pub sniper_percent: u32,
    /// Grenades Ts can get.
    pub t_grenades: Vec<String>,
    /// Grenades CTs can get.
    pub ct_grenades: Vec<String>,
    /// Points for a kill.
    pub points_kill: i64,
    /// Extra points for a headshot kill.
    pub points_headshot: i64,
    /// Points for an assist.
    pub points_assist: i64,
    /// Points for killing a teammate (negative).
    pub points_teamkill: i64,
    /// Points for defusing the bomb.
    pub points_defuse: i64,
    /// Points for each player of the team that won the round.
    pub points_round_win: i64,
}

fn list(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            chat_prefix: "{gold}[Retakes]{default}".into(),
            enter_cfg: "cfg/retakes.cfg".into(),
            exit_cfg: "cfg/retakes_exit.cfg".into(),
            max_players: 9,
            t_ratio: 4,
            ct_ratio: 5,
            min_players: 2,
            scramble_after_t_wins: 5,
            auto_queue: true,
            sites: "random".into(),
            plant_mode: "auto".into(),
            plant_on_freeze_end: true,
            setup_delay_ms: 100,
            freeze_secs: 4,
            site_center: true,
            site_style: "overlay".into(),
            site_center_secs: 4,
            site_image: "file://{images}/icons/ui/map_bombzone_{site}.svg".into(),
            round_banner_secs: 4.0,
            instant_defuse: true,
            instant_defuse_fire_radius: 250.0,
            instant_defuse_block_grenades: true,
            instant_defuse_explode_if_late: true,
            instant_defuse_wait_for_kit: true,
            instant_plant: true,
            busy_while_playing: false,
            keep_on_map_change: true,
            pistol_rounds: 3,
            round_types: "mixed".into(),
            weight_pistol: 10,
            weight_force: 25,
            weight_full: 65,
            pistol_t_secondary: list(&["weapon_glock"]),
            pistol_ct_secondary: list(&["weapon_usp_silencer", "weapon_hkp2000"]),
            pistol_armor: "kevlar".into(),
            pistol_grenades: 1,
            pistol_kits_percent: 50,
            pistol_money: 800,
            pistol_t_team_grenades: 1,
            pistol_ct_team_grenades: 1,
            force_t_primary: list(&["weapon_galilar", "weapon_mac10", "weapon_ump45", "weapon_mp7"]),
            force_ct_primary: list(&["weapon_famas", "weapon_mp9", "weapon_ump45", "weapon_mp7"]),
            force_t_secondary: list(&["weapon_glock", "weapon_p250", "weapon_tec9", "weapon_deagle"]),
            force_ct_secondary: list(&["weapon_usp_silencer", "weapon_hkp2000", "weapon_p250", "weapon_fiveseven", "weapon_deagle"]),
            force_armor: "kevlar".into(),
            force_grenades: 1,
            force_kits_percent: 100,
            force_money: 2800,
            force_t_team_grenades: 1,
            force_ct_team_grenades: 2,
            full_t_primary: list(&["weapon_ak47", "weapon_sg556"]),
            full_ct_primary: list(&["weapon_m4a1", "weapon_m4a1_silencer", "weapon_aug"]),
            full_t_secondary: list(&["weapon_glock", "weapon_tec9", "weapon_deagle", "weapon_p250"]),
            full_ct_secondary: list(&["weapon_usp_silencer", "weapon_hkp2000", "weapon_fiveseven", "weapon_deagle", "weapon_p250"]),
            full_armor: "helmet".into(),
            full_grenades: 3,
            full_kits_percent: 100,
            full_money: 5800,
            full_t_team_grenades: 3,
            full_ct_team_grenades: 5,
            full_awps: 1,
            force_awps: 0,
            awp_weapon: "weapon_awp".into(),
            scout_weapon: "weapon_ssg08".into(),
            sniper_percent: 100,
            t_grenades: list(&["weapon_flashbang", "weapon_smokegrenade", "weapon_hegrenade", "weapon_molotov"]),
            ct_grenades: list(&["weapon_flashbang", "weapon_smokegrenade", "weapon_hegrenade", "weapon_incgrenade"]),
            points_kill: 50,
            points_headshot: 10,
            points_assist: 25,
            points_teamkill: -50,
            points_defuse: 100,
            points_round_win: 20,
        }
    }
}

impl Settings {
    pub fn ratio(&self) -> Ratio {
        Ratio::new(self.t_ratio, self.ct_ratio)
    }

    /// T defends the planted site; CT winners take their places.
    pub fn rotation(&self) -> Rotation {
        Rotation::new(self.ratio(), Side::T).scramble_after(self.scramble_after_t_wins)
    }

    pub fn seating(&self) -> Seating {
        Seating { auto_queue: self.auto_queue, ..Seating::new(self.rotation(), self.max_players.max(1) as usize) }
    }

    pub fn auto_plant(&self) -> bool {
        !self.plant_mode.trim().eq_ignore_ascii_case("manual")
    }

    pub fn rules(&self) -> Rules {
        Rules {
            kill: self.points_kill,
            headshot: self.points_headshot,
            assist: self.points_assist,
            teamkill: self.points_teamkill,
            objective: self.points_defuse,
            round_win: self.points_round_win,
        }
    }

    pub fn table(&self) -> Table {
        Table {
            pistol: Tier {
                t: SideTier { primary: Vec::new(), secondary: self.pistol_t_secondary.clone(), extras: Vec::new(), team_grenades: self.pistol_t_team_grenades },
                ct: SideTier { primary: Vec::new(), secondary: self.pistol_ct_secondary.clone(), extras: Vec::new(), team_grenades: self.pistol_ct_team_grenades },
                money: self.pistol_money,
                armor: armor(&self.pistol_armor),
                grenades: self.pistol_grenades,
                kit_percent: self.pistol_kits_percent,
                awps: 0,
            },
            force: Tier {
                t: SideTier { primary: self.force_t_primary.clone(), secondary: self.force_t_secondary.clone(), extras: Vec::new(), team_grenades: self.force_t_team_grenades },
                ct: SideTier { primary: self.force_ct_primary.clone(), secondary: self.force_ct_secondary.clone(), extras: Vec::new(), team_grenades: self.force_ct_team_grenades },
                money: self.force_money,
                armor: armor(&self.force_armor),
                grenades: self.force_grenades,
                kit_percent: self.force_kits_percent,
                awps: self.force_awps,
            },
            full: Tier {
                t: SideTier { primary: self.full_t_primary.clone(), secondary: self.full_t_secondary.clone(), extras: Vec::new(), team_grenades: self.full_t_team_grenades },
                ct: SideTier { primary: self.full_ct_primary.clone(), secondary: self.full_ct_secondary.clone(), extras: Vec::new(), team_grenades: self.full_ct_team_grenades },
                money: self.full_money,
                armor: armor(&self.full_armor),
                grenades: self.full_grenades,
                kit_percent: self.full_kits_percent,
                awps: self.full_awps,
            },
            t_grenades: self.t_grenades.clone(),
            ct_grenades: self.ct_grenades.clone(),
            awp: self.awp_weapon.clone(),
            scout: self.scout_weapon.clone(),
            sniper_percent: self.sniper_percent.min(100),
        }
    }

    /// The round types a session can have (the guns menu offers these).
    pub fn played(&self) -> Vec<RoundType> {
        alloc::played(self.pistol_rounds, &self.round_types, [self.weight_pistol, self.weight_force, self.weight_full])
    }

    /// The site badge's look (unknown names: vanilla).
    pub fn badge_style(&self) -> csrs::bomb::BadgeStyle {
        csrs::bomb::BadgeStyle::parse(&self.site_style).unwrap_or_default()
    }

    pub fn bomb_rules(&self) -> csrs::bomb::Rules {
        csrs::bomb::Rules {
            fire_radius: self.instant_defuse_fire_radius.max(0.0),
            block_on_grenades: self.instant_defuse_block_grenades,
            explode_if_too_late: self.instant_defuse_explode_if_late,
            wait_for_kit: self.instant_defuse_wait_for_kit,
        }
    }
}

/// Unknown armour names give none, as before.
fn armor(raw: &str) -> Armor {
    Armor::parse(raw).unwrap_or(Armor::None)
}

/// The current settings (defaults if the file is broken, so a typo never stops the mode).
pub fn get(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}
