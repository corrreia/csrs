//! The arenas of the current map: found from its spawn points (T and CT spawn
//! clusters, each T cluster paired with its nearest CT cluster), or defined by
//! an admin per map (`!arenaspawn`), which then wins over detection.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::spawns::{self, SpawnFile, Spot, SpotTeam};

use crate::config::Settings;

/// Admin-defined arenas: `data/arena/arenas/<map>.toml`, each spot's group is
/// its arena number and its team the side.
const FOLDER: &str = "arenas";

/// kv: the arenas of the running map (found when the mode starts or the map loads).
const K_ARENAS: &str = "arenas";

/// One arena: the spawns of its two sides.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Arena {
    pub t: Vec<Spot>,
    pub ct: Vec<Spot>,
}

impl Arena {
    pub fn center(&self) -> Vector {
        spawns::centroid(&self.t.iter().chain(&self.ct).collect::<Vec<_>>())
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
pub fn from_spawns(t: &[Spot], ct: &[Spot], gap: f32, max_pair: f32) -> Vec<Arena> {
    let pairs = spawns::pair_clusters(spawns::cluster(t, gap), spawns::cluster(ct, gap), max_pair);
    let mut arenas: Vec<Arena> = pairs.into_iter().map(|(t, ct)| Arena { t, ct }).collect();
    let cell = |v: f32| (v / 64.0).round() as i64;
    arenas.sort_by_key(|a| {
        let c = a.center();
        (cell(c.x), cell(c.y), cell(c.z))
    });
    arenas
}

/// Arenas from an admin file, by number (a spot's group); arenas missing a
/// side are skipped, spots for any team are on both sides.
pub fn from_file(f: &SpawnFile) -> Vec<Arena> {
    let mut by_n: BTreeMap<u32, Arena> = BTreeMap::new();
    for s in &f.spawns {
        let Ok(n) = s.group.trim().parse::<u32>() else { continue };
        let a = by_n.entry(n).or_default();
        if s.team != SpotTeam::Ct {
            a.t.push(s.clone());
        }
        if s.team != SpotTeam::T {
            a.ct.push(s.clone());
        }
    }
    by_n.into_values().filter(|a| !a.t.is_empty() && !a.ct.is_empty()).collect()
}

/// The admin file of a map (empty if there is none).
pub fn custom(ctx: &Ctx, map: &str) -> std::result::Result<SpawnFile, String> {
    spawns::load(&ctx.files(), FOLDER, map)
}

/// Whether an admin made arenas for `map`.
pub fn has_custom(ctx: &Ctx, map: &str) -> bool {
    ctx.files().exists(&csrs::mapfile::file_name(FOLDER, map))
}

/// Adds a spawn to an arena side of the map's file; returns how many spawns that side has now.
pub fn add_spawn(ctx: &Ctx, map: &str, arena: u32, team: Team, spot: Spot) -> std::result::Result<usize, String> {
    let mut f = custom(ctx, map)?;
    f.add(spot.with_team(SpotTeam::of(team)).with_group(arena.to_string()));
    spawns::save(&ctx.files(), FOLDER, map, &f, "Arena spawns: group = the arena number, team = its side (t / ct).")?;
    Ok(f.of(&arena.to_string(), Some(team)).len())
}

/// Deletes the map's file; returns how many arenas it had.
pub fn clear(ctx: &Ctx, map: &str) -> std::result::Result<usize, String> {
    let n = custom(ctx, map).map(|f| from_file(&f).len()).unwrap_or(0);
    spawns::delete(&ctx.files(), FOLDER, map)?;
    Ok(n)
}

/// Finds the arenas of the running map and remembers them.
pub fn refresh(ctx: &Ctx, cfg: &Settings) -> MapArenas {
    let map = ctx.map_name();
    let custom = custom(ctx, &map).map(|f| from_file(&f)).unwrap_or_else(|e| {
        warn!("arena: custom arenas ignored: {e}");
        Vec::new()
    });
    let found = if !custom.is_empty() {
        MapArenas { map: map.clone(), source: Source::Custom, arenas: custom }
    } else {
        let t = spawns::team_spawns(ctx, Team::Terrorist, cfg.include_disabled_spawns);
        let ct = spawns::team_spawns(ctx, Team::CounterTerrorist, cfg.include_disabled_spawns);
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

    fn sp(x: f32, y: f32) -> Spot {
        Spot::facing(Vector::new(x, y, 0.0), 0.0)
    }

    /// A typical arena map: 4 arenas in a row 1500 units apart, each with two T
    /// spawns at y=0 and two CT spawns at y=1200.
    fn arena_map() -> (Vec<Spot>, Vec<Spot>) {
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
            assert!(a.t.iter().all(|p| (p.pos.x - x).abs() < 100.0 && p.pos.y == 0.0), "{a:?}");
            assert!(a.ct.iter().all(|p| (p.pos.x - x).abs() < 100.0 && p.pos.y > 1000.0), "{a:?}");
        }
    }

    #[test]
    fn a_normal_map_is_one_arena_or_none() {
        // A defuse map: one T spawn area and one CT spawn area.
        let t: Vec<Spot> = (0..10).map(|i| sp(i as f32 * 50.0, 0.0)).collect();
        let ct: Vec<Spot> = (0..10).map(|i| sp(i as f32 * 50.0, 4000.0)).collect();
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
    fn custom_arenas() {
        let mut f = SpawnFile::new("am_test");
        let at = |x: f32, team: SpotTeam, n: u32| sp(x, 0.0).with_team(team).with_group(n.to_string());
        f.add(at(1.0, SpotTeam::T, 2));
        f.add(at(2.0, SpotTeam::Ct, 2));
        f.add(at(3.0, SpotTeam::T, 1));
        f.add(at(4.0, SpotTeam::Ct, 1));
        f.add(at(5.0, SpotTeam::Any, 1)); // both sides
        f.add(at(6.0, SpotTeam::T, 3)); // no CT side
        f.add(sp(7.0, 0.0).with_group("junk"));
        let arenas = from_file(&f);
        assert_eq!(arenas.len(), 2);
        assert_eq!((arenas[0].t.len(), arenas[0].ct.len()), (2, 2));
        assert_eq!(arenas[1].t.len(), 1);
        assert_eq!(arenas[1].t[0].pos.x, 1.0);
    }

    #[test]
    fn custom_file_per_map() {
        let t = csrs::testing::TestServer::start();
        t.run(|ctx| {
            assert_eq!(add_spawn(ctx, "am_test", 1, Team::Terrorist, sp(1.0, 2.0)), Ok(1));
            assert_eq!(add_spawn(ctx, "am_test", 1, Team::Terrorist, sp(3.0, 4.0)), Ok(2));
            assert_eq!(add_spawn(ctx, "am_test", 1, Team::CounterTerrorist, sp(5.0, 6.0)), Ok(1));
            assert_eq!(from_file(&custom(ctx, "am_test").unwrap()).len(), 1);
            assert!(custom(ctx, "am_other").unwrap().is_empty());
            assert_eq!(clear(ctx, "am_test"), Ok(1));
            assert!(custom(ctx, "am_test").unwrap().is_empty());
        });
    }
}
