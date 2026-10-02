//! Scenarios: what one executes round is. A site, where the Terrorists start
//! (outside the site), where the Counter-Terrorists hold, and the utility
//! thrown for the Terrorists when the round goes live. Stored per map in
//! `data/scenarios/<map>.toml` (see the README for the format).

use csrs::prelude::*;

use crate::grenades::GrenadeKind;
use crate::spots::Spot;

/// Bomb site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Site {
    A,
    B,
}

impl Site {
    pub fn parse(s: &str) -> Option<Site> {
        match s.trim().to_ascii_uppercase().as_str() {
            "A" => Some(Site::A),
            "B" => Some(Site::B),
            _ => None,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Site::A => "A",
            Site::B => "B",
        }
    }
}

/// One scripted grenade.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grenade {
    pub kind: GrenadeKind,
    /// Where the projectile starts.
    pub pos: [f32; 3],
    /// Its angles.
    #[serde(default)]
    pub ang: [f32; 3],
    /// Its velocity.
    pub velocity: [f32; 3],
    /// Its spin.
    #[serde(default)]
    pub spin: [f32; 3],
    /// Seconds after the round goes live.
    #[serde(default)]
    pub delay: f32,
    /// Item definition index (0 = the default for its kind).
    #[serde(default)]
    pub item_def: u16,
    /// Only thrown with at least this many Terrorists (0 = always).
    #[serde(default)]
    pub min_terrorists: u32,
    /// A note for editors ("window smoke").
    #[serde(default)]
    pub name: String,
}

fn yes() -> bool {
    true
}

fn one() -> u32 {
    1
}

/// One execute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub site: Site,
    /// How often it comes up compared with the others (0 = never).
    #[serde(default = "one")]
    pub weight: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Players needed (0 = any).
    #[serde(default)]
    pub min_players: u32,
    /// Players allowed (0 = any).
    #[serde(default)]
    pub max_players: u32,
    /// Round time in seconds (0 = the server's).
    #[serde(default)]
    pub round_time: u32,
    /// Turn the other bomb site off (empty = the plugin setting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disable_other_site: Option<bool>,
    #[serde(default)]
    pub t_spawns: Vec<Spot>,
    #[serde(default)]
    pub ct_spawns: Vec<Spot>,
    #[serde(default)]
    pub grenades: Vec<Grenade>,
}

impl Scenario {
    pub fn new(name: &str, site: Site) -> Scenario {
        Scenario {
            name: name.to_string(),
            site,
            weight: 1,
            enabled: true,
            min_players: 0,
            max_players: 0,
            round_time: 0,
            disable_other_site: None,
            t_spawns: Vec::new(),
            ct_spawns: Vec::new(),
            grenades: Vec::new(),
        }
    }

    /// Can be played with `players` people: on, weighted, spawns for both sides.
    pub fn playable(&self, players: usize) -> bool {
        self.enabled
            && self.weight > 0
            && !self.t_spawns.is_empty()
            && !self.ct_spawns.is_empty()
            && players >= self.min_players as usize
            && (self.max_players == 0 || players <= self.max_players as usize)
    }

    /// Indices of the grenades to throw with `terrorists` attackers, in order:
    /// `per_terrorist` > 0 caps them at that many per Terrorist (rounded up).
    pub fn utility(&self, terrorists: usize, per_terrorist: f32) -> Vec<usize> {
        let cap = if per_terrorist > 0.0 && per_terrorist.is_finite() { ((terrorists as f32) * per_terrorist).ceil() as usize } else { usize::MAX };
        (0..self.grenades.len()).filter(|&i| terrorists >= self.grenades[i].min_terrorists as usize).take(cap).collect()
    }
}

/// A map's scenarios file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapScenarios {
    #[serde(default, rename = "scenario")]
    pub scenarios: Vec<Scenario>,
}

impl MapScenarios {
    pub fn find(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.scenarios.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }
}

/// Picks the next scenario for `players` people: only playable ones (and
/// only `site`'s if given), by weight, never `last` again when there is
/// another choice. `roll` is any random number.
pub fn pick(list: &[Scenario], players: usize, site: Option<Site>, last: Option<&str>, roll: u64) -> Option<usize> {
    let mut candidates: Vec<usize> = (0..list.len()).filter(|&i| list[i].playable(players) && site.is_none_or(|s| list[i].site == s)).collect();
    if candidates.len() > 1
        && let Some(last) = last
    {
        candidates.retain(|&i| !list[i].name.eq_ignore_ascii_case(last));
    }
    let total: u64 = candidates.iter().map(|&i| list[i].weight as u64).sum();
    if total == 0 {
        return None;
    }
    let mut r = roll % total;
    for &i in &candidates {
        let w = list[i].weight as u64;
        if r < w {
            return Some(i);
        }
        r -= w;
    }
    candidates.last().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot() -> Spot {
        Spot { pos: [1.0, 2.0, 3.0], ang: [0.0, 90.0, 0.0] }
    }

    fn scen(name: &str, site: Site, weight: u32) -> Scenario {
        let mut s = Scenario::new(name, site);
        s.weight = weight;
        s.t_spawns.push(spot());
        s.ct_spawns.push(spot());
        s
    }

    #[test]
    fn only_playable_scenarios() {
        let mut list = vec![scen("a split", Site::A, 1), scen("b rush", Site::B, 1), scen("off", Site::A, 1), scen("big", Site::B, 1), Scenario::new("empty", Site::A)];
        list[2].enabled = false;
        list[3].min_players = 6;
        for roll in 0..100 {
            let i = pick(&list, 4, None, None, roll).unwrap();
            assert!(i == 0 || i == 1, "picked {}", list[i].name);
        }
        assert!((0..100).any(|r| pick(&list, 6, None, None, r) == Some(3)), "enough players for 'big'");
        list[0].max_players = 3;
        assert!((0..100).all(|r| pick(&list, 4, None, None, r) == Some(1)));
        assert_eq!(pick(&[], 4, None, None, 1), None);
        assert_eq!(pick(&[Scenario::new("empty", Site::A)], 4, None, None, 1), None, "no spawns");
    }

    #[test]
    fn no_immediate_repeat() {
        let list = vec![scen("one", Site::A, 1), scen("two", Site::B, 5)];
        for roll in 0..50 {
            assert_eq!(pick(&list, 2, None, Some("TWO"), roll), Some(0));
            assert_eq!(pick(&list, 2, None, Some("one"), roll), Some(1));
        }
        // A single scenario repeats rather than nothing.
        assert_eq!(pick(&list[..1], 2, None, Some("one"), 3), Some(0));
    }

    #[test]
    fn weights_and_sites() {
        let list = vec![scen("rare", Site::A, 1), scen("common", Site::A, 3), scen("never", Site::A, 0), scen("b", Site::B, 1)];
        let counts = (0..500u64).fold([0; 4], |mut c, r| {
            c[pick(&list, 5, None, None, r).unwrap()] += 1;
            c
        });
        assert_eq!(counts, [100, 300, 0, 100]);
        for r in 0..20 {
            assert_eq!(pick(&list, 5, Some(Site::B), None, r), Some(3));
        }
        assert_eq!(pick(&list[..3], 5, Some(Site::B), None, 1), None);
    }

    #[test]
    fn utility_caps() {
        let g = |min: u32| Grenade { kind: GrenadeKind::Smoke, pos: [0.0; 3], ang: [0.0; 3], velocity: [0.0; 3], spin: [0.0; 3], delay: 0.0, item_def: 0, min_terrorists: min, name: String::new() };
        let mut s = scen("x", Site::A, 1);
        s.grenades = vec![g(0), g(0), g(3), g(0), g(0)];
        assert_eq!(s.utility(2, 0.0), vec![0, 1, 3, 4], "the 3+ smoke is skipped");
        assert_eq!(s.utility(3, 0.0).len(), 5);
        assert_eq!(s.utility(2, 1.0).len(), 2, "one per terrorist");
        assert_eq!(s.utility(3, 0.5).len(), 2, "rounded up");
    }

    #[test]
    fn file_format() {
        let text = r#"
[[scenario]]
name = "A split"
site = "A"
weight = 2

[[scenario.t_spawns]]
pos = [-300.0, 1200.5, -160.0]
ang = [0.0, 90.0, 0.0]

[[scenario.ct_spawns]]
pos = [10.0, 20.0, 30.0]

[[scenario.grenades]]
kind = "smoke"
pos = [1.0, 2.0, 3.0]
velocity = [400.0, 0.0, 200.0]
delay = 1.5
name = "jungle"
"#;
        let m: MapScenarios = toml::from_str(text).unwrap();
        let s = &m.scenarios[0];
        assert_eq!((s.name.as_str(), s.site, s.weight, s.enabled), ("A split", Site::A, 2, true));
        assert_eq!(s.ct_spawns[0].ang, [0.0; 3]);
        assert_eq!(s.grenades[0].kind, GrenadeKind::Smoke);
        assert_eq!(m.find("a SPLIT"), Some(0));
        let again: MapScenarios = toml::from_str(&toml::to_string_pretty(&m).unwrap()).unwrap();
        assert_eq!(again, m);
        assert_eq!(Site::parse("b"), Some(Site::B));
        assert_eq!(Site::parse("c"), None);
    }
}
