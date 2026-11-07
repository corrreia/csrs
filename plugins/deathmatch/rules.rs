//! Deathmatch rules as pure functions: presets and their rotation, which
//! weapons a preset allows, a player's loadout, kill rewards.

use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::weapons::{self, Armor, Loadout, Prefs, RANDOM};

use crate::config::Settings;

/// Weapon rules that can rotate on a timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Preset {
    /// Every weapon, your choice.
    #[default]
    Normal,
    /// Your weapons, only headshots hurt (`mp_damage_headshot_only` in its cfg).
    Headshot,
    /// Pistols only.
    Pistols,
    /// Rifles and a pistol.
    Rifles,
    /// A random primary and pistol every spawn.
    Random,
}

impl Preset {
    pub const ALL: [Preset; 5] = [Preset::Normal, Preset::Headshot, Preset::Pistols, Preset::Rifles, Preset::Random];

    pub fn name(self) -> &'static str {
        match self {
            Preset::Normal => "normal",
            Preset::Headshot => "headshot",
            Preset::Pistols => "pistols",
            Preset::Rifles => "rifles",
            Preset::Random => "random",
        }
    }

    pub fn parse(s: &str) -> Option<Preset> {
        let s = s.trim().to_ascii_lowercase();
        Some(match s.as_str() {
            "normal" | "all" => Preset::Normal,
            "headshot" | "hs" | "headshots" | "hsonly" => Preset::Headshot,
            "pistols" | "pistol" => Preset::Pistols,
            "rifles" | "rifle" => Preset::Rifles,
            "random" => Preset::Random,
            _ => return None,
        })
    }

    /// Lang key of its name.
    pub fn key(self) -> String {
        format!("preset_{}", self.name())
    }

    /// Players pick their own weapons (not random).
    pub fn choice(self) -> bool {
        self != Preset::Random
    }

    /// Primaries allowed, as class names (empty = none).
    pub fn primaries(self, s: &Settings) -> Vec<String> {
        let list = match self {
            Preset::Pistols => return Vec::new(),
            Preset::Rifles => &s.rifles,
            _ => &s.primaries,
        };
        weapons::clean_pool(list).into_iter().filter(|n| weapons::is_primary(n)).collect()
    }

    /// Pistols allowed, as class names.
    pub fn secondaries(self, s: &Settings) -> Vec<String> {
        weapons::clean_pool(&s.secondaries).into_iter().filter(|n| weapons::is_secondary(n)).collect()
    }
}

/// The rotation's presets (unknown names skipped; all of them if none is valid).
pub fn parse_rotation(names: &[String]) -> Vec<Preset> {
    let v: Vec<Preset> = names.iter().filter_map(|n| Preset::parse(n)).collect();
    if v.is_empty() { Preset::ALL.to_vec() } else { v }
}

/// The preset after `current` in the rotation (the first if it isn't in it).
pub fn next_preset(rotation: &[Preset], current: Preset) -> Preset {
    if rotation.is_empty() {
        return current;
    }
    match rotation.iter().position(|p| *p == current) {
        Some(i) => rotation[(i + 1) % rotation.len()],
        None => rotation[0],
    }
}

/// "ffa" or "team".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Ffa,
    Team,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ffa" | "free" | "freeforall" | "all" => Some(Mode::Ffa),
            "team" | "teams" | "tdm" => Some(Mode::Team),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Ffa => "ffa",
            Mode::Team => "team",
        }
    }
    pub fn key(self) -> String {
        format!("mode_{}", self.name())
    }
}

/// What a player gets this spawn: the choice in `prefs` where the preset
/// allows it, otherwise (and with `random`) a random weapon.
pub fn loadout_for(s: &Settings, preset: Preset, prefs: &Prefs, random: bool, team: Team, rng: &mut Rng) -> Loadout {
    let (prim, sec) = if random || !preset.choice() { (RANDOM, RANDOM) } else { (prefs.primary(None), prefs.secondary(None)) };
    let mut extras = s.grenades.clone();
    if s.zeus {
        extras.push("weapon_taser".into());
    }
    Loadout {
        primary: weapons::choose(&preset.primaries(s), prim, rng),
        secondary: weapons::choose(&preset.secondaries(s), sec, rng),
        extras,
        armor: Armor::parse(&s.armor).unwrap_or(Armor::Helmet),
        kit: s.defuse_kit && team == Team::CounterTerrorist,
        ..Loadout::default()
    }
}

/// A bot without random weapons: the first weapon of each of the preset's lists.
pub fn first_choice(s: &Settings, preset: Preset) -> Prefs {
    let first = |v: Vec<String>| v.into_iter().next().unwrap_or_default();
    Prefs { primary: first(preset.primaries(s)), secondary: first(preset.secondaries(s)), ..Prefs::default() }
}

/// Health and armour after a kill.
pub fn kill_reward(s: &Settings, hp: i32, armor: i32, headshot: bool) -> (i32, i32) {
    if s.rewards_only_headshot && !headshot {
        return (hp, armor);
    }
    let bonus = if headshot { s.hp_headshot_bonus } else { 0 };
    let max = s.max_hp.max(1);
    let new_hp = if hp >= max { hp } else { (hp + s.hp_per_kill.max(0) + bonus.max(0)).min(max) };
    let new_armor = if armor >= 100 { armor } else { (armor + s.armor_per_kill.max(0)).min(100) };
    (new_hp, new_armor)
}

/// Whether a kill refills ammo.
pub fn refills(s: &Settings, headshot: bool) -> bool {
    (s.refill_clip_on_kill || s.refill_reserve_on_kill) && (headshot || !s.rewards_only_headshot)
}

/// "3:05".
pub fn clock(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation() {
        let r = parse_rotation(&["normal".into(), "bogus".into(), "pistols".into(), "hs".into()]);
        assert_eq!(r, vec![Preset::Normal, Preset::Pistols, Preset::Headshot]);
        assert_eq!(next_preset(&r, Preset::Normal), Preset::Pistols);
        assert_eq!(next_preset(&r, Preset::Headshot), Preset::Normal);
        assert_eq!(next_preset(&r, Preset::Random), Preset::Normal);
        assert_eq!(next_preset(&[], Preset::Rifles), Preset::Rifles);
        assert_eq!(parse_rotation(&[]), Preset::ALL.to_vec());
        for p in Preset::ALL {
            assert_eq!(Preset::parse(p.name()), Some(p));
        }
        assert_eq!(Mode::parse("TDM"), Some(Mode::Team));
        assert_eq!(Mode::parse("x"), None);
    }

    #[test]
    fn weapons_per_preset() {
        let s = Settings::default();
        let rng = &mut Rng::new(1);
        let prefs = Prefs { primary: "awp".into(), secondary: "deagle".into(), ..Prefs::default() };
        let normal = loadout_for(&s, Preset::Normal, &prefs, false, Team::Terrorist, rng);
        assert_eq!((normal.primary.as_deref(), normal.secondary.as_deref()), (Some("weapon_awp"), Some("weapon_deagle")));
        let hs = loadout_for(&s, Preset::Headshot, &prefs, false, Team::Terrorist, rng);
        assert_eq!(hs.primary.as_deref(), Some("weapon_awp"));
        let pistols = loadout_for(&s, Preset::Pistols, &prefs, false, Team::Terrorist, rng);
        assert_eq!((pistols.primary, pistols.secondary.as_deref()), (None, Some("weapon_deagle")));
        // The AWP is no rifle: a random rifle instead.
        let rifles = loadout_for(&s, Preset::Rifles, &prefs, false, Team::Terrorist, rng);
        assert!(Preset::Rifles.primaries(&s).contains(rifles.primary.as_ref().unwrap()));
        // Random ignores the choice, and not always the same gun.
        let picks: std::collections::BTreeSet<String> = (0..20).filter_map(|_| loadout_for(&s, Preset::Random, &prefs, false, Team::Terrorist, rng).primary).collect();
        assert!(picks.len() > 1, "{picks:?}");
        assert!(picks.iter().all(|p| Preset::Random.primaries(&s).contains(p)));
        // Nothing chosen yet: still armed.
        let none = loadout_for(&s, Preset::Normal, &Prefs::default(), false, Team::Terrorist, rng);
        assert!(none.primary.is_some() && none.secondary.is_some());
        // Bots without random weapons: the first of each list.
        let bot = loadout_for(&s, Preset::Rifles, &first_choice(&s, Preset::Rifles), false, Team::Terrorist, rng);
        assert_eq!((bot.primary, bot.secondary), (Preset::Rifles.primaries(&s).first().cloned(), Preset::Rifles.secondaries(&s).first().cloned()));
        // Defuse kits only for CTs; the Zeus and grenades as extras.
        let s2 = Settings { defuse_kit: true, zeus: true, grenades: vec!["hegrenade".into()], ..Settings::default() };
        let ct = loadout_for(&s2, Preset::Normal, &prefs, false, Team::CounterTerrorist, rng);
        assert!(ct.kit && ct.strip && ct.knife && ct.armor == Armor::Helmet);
        assert_eq!(ct.extras, vec!["hegrenade", "weapon_taser"]);
        assert!(!loadout_for(&s2, Preset::Normal, &prefs, false, Team::Terrorist, rng).kit);
        // A preset's pools only hold guns of the right kind.
        let s3 = Settings { primaries: vec!["deagle".into(), "ak47".into()], secondaries: vec!["ak47".into(), "glock".into(), "hegrenade".into()], ..Settings::default() };
        assert_eq!(Preset::Normal.primaries(&s3), vec!["weapon_ak47"]);
        assert_eq!(Preset::Normal.secondaries(&s3), vec!["weapon_glock"]);
        // The default lists only name weapons the catalog knows.
        for list in [&s.primaries, &s.secondaries, &s.rifles] {
            assert!(weapons::unknown(list).is_empty(), "{list:?}");
        }
    }

    #[test]
    fn rewards() {
        let s = Settings { hp_per_kill: 10, hp_headshot_bonus: 15, max_hp: 100, armor_per_kill: 50, ..Settings::default() };
        assert_eq!(kill_reward(&s, 50, 0, false), (60, 50));
        assert_eq!(kill_reward(&s, 50, 80, true), (75, 100));
        assert_eq!(kill_reward(&s, 95, 100, true), (100, 100));
        // Above the cap (a high start_hp) stays as it is.
        assert_eq!(kill_reward(&s, 150, 100, false), (150, 100));
        let hs_only = Settings { rewards_only_headshot: true, ..s.clone() };
        assert_eq!(kill_reward(&hs_only, 50, 0, false), (50, 0));
        assert_eq!(kill_reward(&hs_only, 50, 0, true), (75, 50));
        assert!(refills(&s, false));
        assert!(!refills(&hs_only, false) && refills(&hs_only, true));
        let none = Settings { refill_clip_on_kill: false, refill_reserve_on_kill: false, ..s };
        assert!(!refills(&none, true));
        assert_eq!(clock(185), "3:05");
    }
}
