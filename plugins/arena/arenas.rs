//! The arenas of the current map: found from its spawn points (T and CT spawn
//! clusters, each T cluster paired with its nearest CT cluster), or defined by
//! an admin per map (`!arenaspawn`), which then wins over detection.

use std::collections::BTreeMap;

use csrs::prelude::*;

use crate::config::Settings;
use crate::spawnsets::{self, Sets, SpawnPoint};

/// Admin-defined arenas per map: sets named `<n>.t` and `<n>.ct`.
pub const SETS: Sets = Sets { prefix: "arenas." };

/// kv: the arenas of the running map (found when the mode starts or the map loads).
const K_ARENAS: &str = "arenas";

/// One arena: the spawns of its two sides.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Arena {
    pub t: Vec<SpawnPoint>,
    pub ct: Vec<SpawnPoint>,
}

impl Arena {
    pub fn center(&self) -> [f32; 3] {
        let all: Vec<SpawnPoint> = self.t.iter().chain(&self.ct).copied().collect();
        spawnsets::centroid(&all)
    }
}

/// Where the current list came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Source {
    #[default]
    None,
    Detected,
    Custom,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MapArenas {
    pub map: String,
    pub source: Source,
    pub arenas: Vec<Arena>,
}

/// Arenas from spawn positions: T and CT spawns are clustered separately
/// (points within `gap` of each other are one cluster), then each T cluster is
/// paired with the nearest free CT cluster (not farther than `max_pair`, if >
/// 0). Ordered by position (x, then y) so the numbering is stable.
pub fn from_spawns(t: &[SpawnPoint], ct: &[SpawnPoint], gap: f32, max_pair: f32) -> Vec<Arena> {
    let pairs = spawnsets::pair_clusters(spawnsets::cluster(t, gap), spawnsets::cluster(ct, gap), max_pair);
    let mut arenas: Vec<Arena> = pairs.into_iter().map(|(t, ct)| Arena { t, ct }).collect();
    let cell = |v: f32| (v / 64.0).round() as i64;
    arenas.sort_by_key(|a| {
        let c = a.center();
        (cell(c[0]), cell(c[1]), cell(c[2]))
    });
    arenas
}

/// Arenas from admin sets (`<n>.t` + `<n>.ct`), by number; sets missing a side are skipped.
pub fn from_sets(sets: &BTreeMap<String, Vec<SpawnPoint>>) -> Vec<Arena> {
    let mut by_n: BTreeMap<u32, Arena> = BTreeMap::new();
    for (name, pts) in sets {
        let Some((n, side)) = name.split_once('.') else { continue };
        let Ok(n) = n.parse::<u32>() else { continue };
        let a = by_n.entry(n).or_default();
        match side {
            "t" => a.t.extend_from_slice(pts),
            "ct" => a.ct.extend_from_slice(pts),
            _ => {}
        }
    }
    by_n.into_values().filter(|a| !a.t.is_empty() && !a.ct.is_empty()).collect()
}

/// The set name for an arena side.
pub fn set_name(arena: u32, ct: bool) -> String {
    format!("{arena}.{}", if ct { "ct" } else { "t" })
}

/// Finds the arenas of the running map and remembers them.
pub fn refresh(ctx: &Ctx, cfg: &Settings) -> MapArenas {
    let map = ctx.map_name();
    let custom = from_sets(&SETS.load(ctx, &map));
    let found = if !custom.is_empty() {
        MapArenas { map: map.clone(), source: Source::Custom, arenas: custom }
    } else {
        let t = spawnsets::map_spawns(ctx, Team::Terrorist, cfg.include_disabled_spawns);
        let ct = spawnsets::map_spawns(ctx, Team::CounterTerrorist, cfg.include_disabled_spawns);
        let arenas = from_spawns(&t, &ct, cfg.cluster_distance, cfg.max_pair_distance);
        let source = if arenas.is_empty() { Source::None } else { Source::Detected };
        MapArenas { map: map.clone(), source, arenas }
    };
    info!("arena: {} arenas on {map} ({:?})", found.arenas.len(), found.source);
    let _ = ctx.kv().set(K_ARENAS, &found);
    found
}

/// The remembered arenas, if they are for the running map.
pub fn current(ctx: &Ctx) -> MapArenas {
    let map = ctx.map_name();
    ctx.kv().get::<MapArenas>(K_ARENAS).filter(|m| m.map == map).unwrap_or_else(|| MapArenas { map, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(x: f32, y: f32) -> SpawnPoint {
        SpawnPoint::new(x, y, 0.0, 0.0)
    }

    /// A typical arena map: 4 arenas in a row 1500 units apart, each with two T
    /// spawns at y=0 and two CT spawns at y=1200.
    fn arena_map() -> (Vec<SpawnPoint>, Vec<SpawnPoint>) {
        let mut t = Vec::new();
        let mut ct = Vec::new();
        // Shuffled order on purpose: detection must not depend on entity order.
        for i in [2, 0, 3, 1] {
            let x = i as f32 * 1500.0;
            t.extend([sp(x, 0.0), sp(x + 60.0, 0.0)]);
            ct.extend([sp(x + 30.0, 1200.0), sp(x - 30.0, 1210.0)]);
        }
        (t, ct)
    }

    #[test]
    fn detects_arenas_from_spawns() {
        let (t, ct) = arena_map();
        let arenas = from_spawns(&t, &ct, 300.0, 0.0);
        assert_eq!(arenas.len(), 4);
        for (i, a) in arenas.iter().enumerate() {
            let x = i as f32 * 1500.0;
            assert_eq!(a.t.len(), 2);
            assert_eq!(a.ct.len(), 2);
            assert!(a.t.iter().all(|p| (p.pos[0] - x).abs() < 100.0 && p.pos[1] == 0.0), "{a:?}");
            assert!(a.ct.iter().all(|p| (p.pos[0] - x).abs() < 100.0 && p.pos[1] > 1000.0), "{a:?}");
        }
    }

    #[test]
    fn a_normal_map_is_one_arena_or_none() {
        // A defuse map: one T spawn area and one CT spawn area.
        let t: Vec<SpawnPoint> = (0..10).map(|i| sp(i as f32 * 50.0, 0.0)).collect();
        let ct: Vec<SpawnPoint> = (0..10).map(|i| sp(i as f32 * 50.0, 4000.0)).collect();
        assert_eq!(from_spawns(&t, &ct, 300.0, 0.0).len(), 1);
        // A pairing limit makes it none.
        assert!(from_spawns(&t, &ct, 300.0, 2000.0).is_empty());
        assert!(from_spawns(&[], &ct, 300.0, 0.0).is_empty());
    }

    #[test]
    fn unpaired_clusters_are_dropped() {
        let (mut t, ct) = arena_map();
        t.push(sp(20000.0, 0.0));
        assert_eq!(from_spawns(&t, &ct, 300.0, 0.0).len(), 4);
    }

    #[test]
    fn custom_sets() {
        let mut sets = BTreeMap::new();
        sets.insert(set_name(2, false), vec![sp(1.0, 0.0)]);
        sets.insert(set_name(2, true), vec![sp(2.0, 0.0)]);
        sets.insert(set_name(1, false), vec![sp(3.0, 0.0)]);
        sets.insert(set_name(1, true), vec![sp(4.0, 0.0), sp(5.0, 0.0)]);
        sets.insert(set_name(3, false), vec![sp(6.0, 0.0)]); // no CT side
        sets.insert("junk".into(), vec![sp(7.0, 0.0)]);
        let arenas = from_sets(&sets);
        assert_eq!(arenas.len(), 2);
        assert_eq!(arenas[0].ct.len(), 2);
        assert_eq!(arenas[1].t, vec![sp(1.0, 0.0)]);
        assert_eq!(set_name(4, true), "4.ct");
    }
}
