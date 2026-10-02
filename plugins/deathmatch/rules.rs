//! Deathmatch rules as pure functions: presets and their rotation, which
//! weapons a preset allows, a player's loadout, kill rewards.

use csrs::prelude::*;

use crate::config::Settings;
use crate::loadout::{self, Armor, Loadout, Prefs};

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

    /// Primaries allowed (empty = none).
    pub fn primaries(self, s: &Settings) -> Vec<String> {
        match self {
            Preset::Pistols => Vec::new(),
            Preset::Rifles => loadout::clean_pool(&s.rifles).into_iter().filter(|n| loadout::is_primary(n)).collect(),
            _ => loadout::clean_pool(&s.primaries).into_iter().filter(|n| loadout::is_primary(n)).collect(),
        }
    }

    pub fn secondaries(self, s: &Settings) -> Vec<String> {
        loadout::clean_pool(&s.secondaries).into_iter().filter(|n| !loadout::is_primary(n)).collect()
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

/// What a player gets this spawn. `rolls` are two random numbers.
pub fn loadout_for(s: &Settings, preset: Preset, prefs: &Prefs, random: bool, team: Team, rolls: (u64, u64)) -> Loadout {
    let (prim, sec) = if random || !preset.choice() { (loadout::RANDOM, loadout::RANDOM) } else { (prefs.primary.as_str(), prefs.secondary.as_str()) };
    Loadout {
        primary: loadout::choose(&preset.primaries(s), prim, rolls.0),
        secondary: loadout::choose(&preset.secondaries(s), sec, rolls.1),
        grenades: s.grenades.clone(),
        armor: Armor::parse(&s.armor),
        knife: true,
        defuser: s.defuse_kit && team == Team::CounterTerrorist,
        zeus: s.zeus,
    }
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
        let prefs = Prefs { primary: "awp".into(), secondary: "deagle".into(), auto: true };
        let normal = loadout_for(&s, Preset::Normal, &prefs, false, Team::Terrorist, (0, 0));
        assert_eq!((normal.primary.as_deref(), normal.secondary.as_deref()), (Some("awp"), Some("deagle")));
        let hs = loadout_for(&s, Preset::Headshot, &prefs, false, Team::Terrorist, (0, 0));
        assert_eq!(hs.primary.as_deref(), Some("awp"));
        let pistols = loadout_for(&s, Preset::Pistols, &prefs, false, Team::Terrorist, (0, 0));
        assert_eq!((pistols.primary, pistols.secondary.as_deref()), (None, Some("deagle")));
        // The AWP is no rifle: a random rifle instead.
        let rifles = loadout_for(&s, Preset::Rifles, &prefs, false, Team::Terrorist, (3, 0));
        assert!(s.rifles.contains(rifles.primary.as_ref().unwrap()));
        // Random ignores the choice; different rolls give different guns.
        let a = loadout_for(&s, Preset::Random, &prefs, false, Team::Terrorist, (0, 0));
        let b = loadout_for(&s, Preset::Random, &prefs, false, Team::Terrorist, (1, 1));
        assert_ne!(a.primary, b.primary);
        assert!(Preset::Random.primaries(&s).contains(a.primary.as_ref().unwrap()));
        // Nothing chosen yet: still armed.
        let none = loadout_for(&s, Preset::Normal, &Prefs::default(), false, Team::Terrorist, (5, 5));
        assert!(none.primary.is_some() && none.secondary.is_some());
        // Defuse kits only for CTs.
        let s2 = Settings { defuse_kit: true, ..Settings::default() };
        assert!(loadout_for(&s2, Preset::Normal, &prefs, false, Team::CounterTerrorist, (0, 0)).defuser);
        assert!(!loadout_for(&s2, Preset::Normal, &prefs, false, Team::Terrorist, (0, 0)).defuser);
        // A preset's pools only hold guns of the right kind.
        let s3 = Settings { primaries: vec!["deagle".into(), "ak47".into()], secondaries: vec!["ak47".into(), "glock".into()], ..Settings::default() };
        assert_eq!(Preset::Normal.primaries(&s3), vec!["ak47"]);
        assert_eq!(Preset::Normal.secondaries(&s3), vec!["glock"]);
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
