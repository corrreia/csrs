//! The GunGame rules as pure functions: the weapon ladder, what a kill does to
//! a player's level, handicap levels for late joiners, and the leader.
//! Nothing here touches the game, so all of it is unit tested.

use serde::{Deserialize, Serialize};

use csrs::Team;
use csrs::weapons::{self, Category, is_grenade, is_knife};

/// One rung of the ladder: the weapon and the kills it takes to move on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    /// Short weapon name (`"ak47"`, `"hegrenade"`, `"knife"`).
    pub weapon: String,
    pub kills: u32,
}

impl Level {
    pub fn is_knife(&self) -> bool {
        is_knife(&self.weapon)
    }
    pub fn is_grenade(&self) -> bool {
        is_grenade(&self.weapon)
    }
}

/// Built-in ladders (`ladder_preset`); "custom" is the `ladder` setting.
pub const PRESETS: [&str; 5] = ["classic", "armsrace", "pistols", "short", "custom"];

/// The classic GunGame order (SourceMod GunGame's ladder with CS2 weapons).
pub const CLASSIC: &[&str] = &[
    "glock", "hkp2000", "p250", "deagle", "fiveseven", "elite", "nova", "xm1014", "mp9", "mac10", "mp7", "ump45", "p90", "galilar", "famas",
    "ak47", "ssg08", "m4a1", "sg556", "aug", "negev", "hegrenade", "knife",
];
/// Arms Race style: rifles first, pistols last, the golden knife to win.
pub const ARMSRACE: &[&str] = &[
    "m4a1_silencer", "ak47", "aug", "sg556", "famas", "galilar", "p90", "mp7", "ump45", "mac10", "mp9", "bizon", "nova", "mag7", "sawedoff",
    "ssg08", "awp", "deagle", "p250", "fiveseven", "tec9", "glock", "usp_silencer", "knifegg",
];
pub const PISTOLS: &[&str] = &["glock", "usp_silencer", "p250", "cz75a", "fiveseven", "tec9", "elite", "revolver", "deagle", "hegrenade", "knife"];
/// A quick game (and a way to try the mode out).
pub const SHORT: &[&str] = &["ak47", "m4a1", "awp", "deagle", "hegrenade", "knife"];

/// The preset a name means (any case; "arms_race" is "armsrace"), None for an unknown name.
pub fn preset_named(name: &str) -> Option<&'static str> {
    let name = name.trim().to_ascii_lowercase();
    let name = if name == "arms_race" { "armsrace" } else { name.as_str() };
    PRESETS.iter().copied().find(|p| *p == name)
}

/// A preset's weapons; `None` for "custom" and unknown names.
pub fn preset(name: &str) -> Option<&'static [&'static str]> {
    match name.trim().to_ascii_lowercase().as_str() {
        "classic" => Some(CLASSIC),
        "armsrace" | "arms_race" => Some(ARMSRACE),
        "pistols" => Some(PISTOLS),
        "short" => Some(SHORT),
        _ => None,
    }
}

/// Parses ladder entries: `"ak47"`, `"weapon_awp"`, `"ak"`, `"awp:2"` (2 kills on
/// that level). Gun levels take `gun_kills` kills, grenade and knife levels
/// `special_kills`, unless the entry says. Unknown weapons are left out and
/// returned as the second value.
pub fn parse<S: AsRef<str>>(entries: &[S], gun_kills: u32, special_kills: u32) -> (Vec<Level>, Vec<String>) {
    let mut levels = Vec::new();
    let mut bad = Vec::new();
    for raw in entries.iter().map(|e| e.as_ref().trim()).filter(|e| !e.is_empty()) {
        let (name, kills) = match raw.split_once(':') {
            Some((n, k)) => (n, k.trim().parse::<u32>().ok()),
            None => (raw, None),
        };
        // Any spelling the SDK knows ("ak", "m4a1-s"); worn equipment isn't a level.
        let Some(weapon) = weapons::find(name).filter(|w| w.category != Category::Equipment).map(|w| w.short().to_string()) else {
            bad.push(raw.to_string());
            continue;
        };
        let default = if is_knife(&weapon) || is_grenade(&weapon) { special_kills } else { gun_kills };
        levels.push(Level { weapon, kills: kills.unwrap_or(default).max(1) });
    }
    (levels, bad)
}

/// The ladder for a preset (or `custom`); falls back to the classic one when
/// the custom list has no usable weapon.
pub fn build<S: AsRef<str>>(preset_name: &str, custom: &[S], gun_kills: u32, special_kills: u32) -> Vec<Level> {
    let (levels, _) = match preset(preset_name) {
        Some(list) => parse(list, gun_kills, special_kills),
        None => parse(custom, gun_kills, special_kills),
    };
    if levels.is_empty() { parse(CLASSIC, gun_kills, special_kills).0 } else { levels }
}

/// A player's place on the ladder (level 0 = the first weapon).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    pub level: usize,
    /// Kills made on the current level.
    pub kills: u32,
}

/// The kill rules (from the settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// A knife kill moves the killer up a level at once.
    pub knife_pro: bool,
    /// A knife kill takes a level from the victim.
    pub knife_steals: bool,
    /// A knife kill can skip the grenade level (knife_pro).
    pub knife_skips_nade: bool,
    pub suicide_loses_level: bool,
    pub teamkill_loses_level: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { knife_pro: true, knife_steals: true, knife_skips_nade: false, suicide_loses_level: true, teamkill_loses_level: true }
    }
}

/// What a death was, from the killer's side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kill {
    Enemy { knife: bool },
    /// Killed themselves, or the world did (falling, the map).
    Suicide,
    Teamkill,
}

/// Classifies a death: no attacker or the victim themselves is a suicide; a
/// teammate (T or CT, outside free-for-all) a teamkill.
pub fn classify(attacker: Option<i32>, victim: i32, attacker_team: Team, victim_team: Team, ffa: bool, weapon: &str) -> Kill {
    match attacker {
        None => Kill::Suicide,
        Some(a) if a == victim => Kill::Suicide,
        Some(_) if !ffa && attacker_team == victim_team && attacker_team.is_playing() => Kill::Teamkill,
        Some(_) => Kill::Enemy { knife: is_knife(weapon) },
    }
}

/// What happened to a player's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Nothing (e.g. a knife kill that can't skip the grenade level).
    None,
    /// One kill closer to the next level.
    Progress,
    Up { from: usize, to: usize },
    Down { from: usize, to: usize },
    /// The kill on the last level: the game is won.
    Won,
}

fn up(p: &mut Progress) -> Change {
    let from = p.level;
    p.level += 1;
    p.kills = 0;
    Change::Up { from, to: p.level }
}

/// Loses a level (never below the first); the kills on the level are lost too.
pub fn down(p: &mut Progress) -> Change {
    let from = p.level;
    p.level = p.level.saturating_sub(1);
    p.kills = 0;
    if p.level == from { Change::None } else { Change::Down { from, to: p.level } }
}

/// Applies the killer's side of a death to their progress.
pub fn on_kill(ladder: &[Level], rules: &Rules, p: &mut Progress, kill: Kill) -> Change {
    let Some(last) = ladder.len().checked_sub(1) else { return Change::None };
    p.level = p.level.min(last);
    match kill {
        Kill::Suicide if rules.suicide_loses_level => down(p),
        Kill::Teamkill if rules.teamkill_loses_level => down(p),
        Kill::Suicide | Kill::Teamkill => Change::None,
        Kill::Enemy { knife } => {
            let cur = &ladder[p.level];
            if knife && rules.knife_pro && !cur.is_knife() {
                // A knife can't win on a last level that isn't a knife, nor
                // skip the grenade level unless allowed.
                if p.level == last || (cur.is_grenade() && !rules.knife_skips_nade) {
                    return Change::None;
                }
                return up(p);
            }
            p.kills += 1;
            if p.kills < cur.kills {
                return Change::Progress;
            }
            if p.level == last {
                p.kills = cur.kills;
                return Change::Won;
            }
            up(p)
        }
    }
}

/// The victim's side of a knife kill: a level stolen (if the rule is on).
pub fn on_knifed(rules: &Rules, victim: &mut Progress) -> Change {
    if rules.knife_steals { down(victim) } else { Change::None }
}

/// Kills still needed on the current level.
pub fn kills_to_next(ladder: &[Level], p: &Progress) -> u32 {
    ladder.get(p.level).map(|l| l.kills.saturating_sub(p.kills)).unwrap_or(0)
}

/// Where late joiners start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handicap {
    Off,
    Lowest,
    Average,
}

impl Handicap {
    pub fn parse(s: &str) -> Handicap {
        match s.trim().to_ascii_lowercase().as_str() {
            "lowest" | "min" => Handicap::Lowest,
            "average" | "avg" | "mean" => Handicap::Average,
            _ => Handicap::Off,
        }
    }
}

/// The highest level a handicap may give: the last gun level before the end
/// (never a grenade, knife or the last level).
pub fn handicap_cap(ladder: &[Level]) -> usize {
    let last = ladder.len().saturating_sub(1);
    (0..last).rev().find(|&i| !ladder[i].is_grenade() && !ladder[i].is_knife()).unwrap_or(0)
}

/// The level a player joining now starts on, from the levels of the others.
pub fn handicap(ladder: &[Level], mode: Handicap, others: &[usize]) -> usize {
    if others.is_empty() {
        return 0;
    }
    let level = match mode {
        Handicap::Off => 0,
        Handicap::Lowest => *others.iter().min().unwrap_or(&0),
        Handicap::Average => others.iter().sum::<usize>() / others.len(),
    };
    level.min(handicap_cap(ladder))
}

/// The one player ahead of everyone (highest level, then most kills on it);
/// `None` when nobody has moved yet or the top is shared.
pub fn leader(players: &[(i32, Progress)]) -> Option<i32> {
    let best = players.iter().map(|(_, p)| (p.level, p.kills)).max()?;
    if best == (0, 0) {
        return None;
    }
    let mut top = players.iter().filter(|(_, p)| (p.level, p.kills) == best);
    let first = top.next()?.0;
    if top.next().is_some() { None } else { Some(first) }
}

/// A level worth announcing when someone reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Milestone {
    Grenade,
    Knife,
    Last,
}

pub fn milestone(ladder: &[Level], level: usize) -> Option<Milestone> {
    let l = ladder.get(level)?;
    if level + 1 == ladder.len() {
        Some(Milestone::Last)
    } else if l.is_knife() {
        Some(Milestone::Knife)
    } else if l.is_grenade() {
        Some(Milestone::Grenade)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lad(names: &[&str]) -> Vec<Level> {
        parse(names, 1, 1).0
    }

    #[test]
    fn presets_parse_completely() {
        for name in PRESETS.iter().filter(|n| **n != "custom") {
            let list = preset(name).unwrap();
            let (levels, bad) = parse(list, 2, 1);
            assert!(bad.is_empty(), "{name}: {bad:?}");
            assert_eq!(levels.len(), list.len());
            assert!(levels.last().unwrap().is_knife(), "{name} ends with a knife");
        }
        assert!(preset("custom").is_none());
    }

    #[test]
    fn parsing() {
        let (l, bad) = parse(&["weapon_AK47", "awp:3", "hegrenade", "ak74", "", "knife", "kevlar"], 2, 1);
        assert_eq!(bad, vec!["ak74", "kevlar"]);
        assert_eq!(parse(&["ak", "m4a1-s"], 1, 1).0.iter().map(|x| x.weapon.as_str()).collect::<Vec<_>>(), ["ak47", "m4a1_silencer"], "aliases");
        assert_eq!(l.iter().map(|x| (x.weapon.as_str(), x.kills)).collect::<Vec<_>>(), vec![("ak47", 2), ("awp", 3), ("hegrenade", 1), ("knife", 1)]);
        assert_eq!(parse(&["awp:0"], 2, 1).0[0].kills, 1, "at least one kill");
        assert_eq!(build("custom", &["nothing"], 1, 1).len(), CLASSIC.len(), "falls back to classic");
        assert_eq!(build("short", &["awp"], 1, 1).len(), SHORT.len());
        assert_eq!(build("custom", &["awp", "knife"], 1, 1).len(), 2);
    }

    #[test]
    fn classification() {
        assert_eq!(classify(None, 1, Team::None, Team::Terrorist, true, "world"), Kill::Suicide);
        assert_eq!(classify(Some(1), 1, Team::Terrorist, Team::Terrorist, false, "hegrenade"), Kill::Suicide);
        assert_eq!(classify(Some(2), 1, Team::Terrorist, Team::Terrorist, false, "ak47"), Kill::Teamkill);
        assert_eq!(classify(Some(2), 1, Team::Terrorist, Team::Terrorist, true, "ak47"), Kill::Enemy { knife: false });
        assert_eq!(classify(Some(2), 1, Team::CounterTerrorist, Team::Terrorist, false, "knife_t"), Kill::Enemy { knife: true });
        // Unassigned (tests, spectators): not a teamkill.
        assert_eq!(classify(Some(2), 1, Team::None, Team::None, false, "ak47"), Kill::Enemy { knife: false });
    }

    #[test]
    fn kills_level_up_and_win() {
        let l = parse(&["ak47:2", "hegrenade", "knife"], 1, 1).0;
        let r = Rules::default();
        let mut p = Progress::default();
        let gun = Kill::Enemy { knife: false };
        assert_eq!(on_kill(&l, &r, &mut p, gun), Change::Progress);
        assert_eq!(kills_to_next(&l, &p), 1);
        assert_eq!(on_kill(&l, &r, &mut p, gun), Change::Up { from: 0, to: 1 });
        assert_eq!(p, Progress { level: 1, kills: 0 });
        assert_eq!(on_kill(&l, &r, &mut p, gun), Change::Up { from: 1, to: 2 });
        assert_eq!(on_kill(&l, &r, &mut p, Kill::Enemy { knife: true }), Change::Won);
        assert_eq!(p.level, 2);
    }

    #[test]
    fn knife_rules() {
        let l = lad(&["ak47", "awp", "hegrenade", "knife"]);
        let knife = Kill::Enemy { knife: true };
        let r = Rules { knife_pro: true, ..Rules::default() };
        // Knife pro: a level at once, even on a level that needs more kills.
        let l2 = parse(&["ak47:3", "awp", "hegrenade", "knife"], 1, 1).0;
        let mut p = Progress { level: 0, kills: 1 };
        assert_eq!(on_kill(&l2, &r, &mut p, knife), Change::Up { from: 0, to: 1 });
        // Not past the grenade level...
        let mut p = Progress { level: 2, kills: 0 };
        assert_eq!(on_kill(&l, &r, &mut p, knife), Change::None);
        assert_eq!(p.level, 2);
        // ...unless allowed.
        let skip = Rules { knife_skips_nade: true, ..r };
        assert_eq!(on_kill(&l, &skip, &mut p, knife), Change::Up { from: 2, to: 3 });
        // Without knife pro a knife kill is a normal kill.
        let plain = Rules { knife_pro: false, ..r };
        let mut p = Progress { level: 2, kills: 0 };
        assert_eq!(on_kill(&l, &plain, &mut p, knife), Change::Up { from: 2, to: 3 });
        // A knife can't win on a last level that isn't a knife.
        let gun_end = lad(&["ak47", "awp"]);
        let mut p = Progress { level: 1, kills: 0 };
        assert_eq!(on_kill(&gun_end, &r, &mut p, knife), Change::None);
        assert_eq!(on_kill(&gun_end, &r, &mut p, Kill::Enemy { knife: false }), Change::Won);
        // Stealing.
        let mut v = Progress { level: 2, kills: 0 };
        assert_eq!(on_knifed(&r, &mut v), Change::Down { from: 2, to: 1 });
        let mut v = Progress { level: 0, kills: 0 };
        assert_eq!(on_knifed(&r, &mut v), Change::None);
        let mut v = Progress { level: 2, kills: 0 };
        assert_eq!(on_knifed(&Rules { knife_steals: false, ..r }, &mut v), Change::None);
    }

    #[test]
    fn penalties() {
        let l = parse(&["ak47:2", "awp", "knife"], 1, 1).0;
        let r = Rules::default();
        let mut p = Progress { level: 1, kills: 0 };
        assert_eq!(on_kill(&l, &r, &mut p, Kill::Suicide), Change::Down { from: 1, to: 0 });
        let mut p = Progress { level: 0, kills: 1 };
        assert_eq!(on_kill(&l, &r, &mut p, Kill::Teamkill), Change::None);
        assert_eq!(p.kills, 0, "the kills on the level are lost");
        let lenient = Rules { suicide_loses_level: false, teamkill_loses_level: false, ..r };
        let mut p = Progress { level: 1, kills: 0 };
        assert_eq!(on_kill(&l, &lenient, &mut p, Kill::Suicide), Change::None);
        assert_eq!(on_kill(&l, &lenient, &mut p, Kill::Teamkill), Change::None);
        assert_eq!(p.level, 1);
        // A level past the end (the ladder got shorter) is clamped.
        let mut p = Progress { level: 9, kills: 0 };
        assert_eq!(on_kill(&l, &r, &mut p, Kill::Enemy { knife: true }), Change::Won);
        assert_eq!(on_kill(&[], &r, &mut p, Kill::Suicide), Change::None);
    }

    #[test]
    fn handicaps() {
        let l = lad(&["glock", "p250", "deagle", "ak47", "hegrenade", "knife"]);
        assert_eq!(handicap_cap(&l), 3);
        assert_eq!(handicap(&l, Handicap::Lowest, &[]), 0);
        assert_eq!(handicap(&l, Handicap::Off, &[3, 4]), 0);
        assert_eq!(handicap(&l, Handicap::Lowest, &[2, 4, 1]), 1);
        assert_eq!(handicap(&l, Handicap::Average, &[1, 2, 4]), 2);
        assert_eq!(handicap(&l, Handicap::Lowest, &[5, 5]), 3, "never the grenade, knife or last level");
        assert_eq!(handicap_cap(&lad(&["knife"])), 0);
        assert_eq!(Handicap::parse("average"), Handicap::Average);
        assert_eq!(Handicap::parse("nope"), Handicap::Off);
    }

    #[test]
    fn leaders() {
        let p = |level, kills| Progress { level, kills };
        assert_eq!(leader(&[]), None);
        assert_eq!(leader(&[(1, p(0, 0)), (2, p(0, 0))]), None, "nobody moved yet");
        assert_eq!(leader(&[(1, p(2, 0)), (2, p(1, 1))]), Some(1));
        assert_eq!(leader(&[(1, p(2, 0)), (2, p(2, 1))]), Some(2), "kills break a tie on level");
        assert_eq!(leader(&[(1, p(2, 1)), (2, p(2, 1))]), None, "shared top");
    }

    #[test]
    fn milestones() {
        let l = lad(&["ak47", "hegrenade", "knife", "knifegg"]);
        assert_eq!(milestone(&l, 0), None);
        assert_eq!(milestone(&l, 1), Some(Milestone::Grenade));
        assert_eq!(milestone(&l, 2), Some(Milestone::Knife));
        assert_eq!(milestone(&l, 3), Some(Milestone::Last));
        assert_eq!(milestone(&l, 4), None);
    }
}
