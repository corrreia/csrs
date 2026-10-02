//! Spawn points: reading a map's team spawns, grouping them into clusters,
//! pairing clusters, named per-map spawn sets kept in the plugin store, and
//! teleporting a player onto a spawn.
//!
//! Self-contained (depends only on the csrs SDK), so it can move into a
//! shared library plugin: deathmatch, retakes, executes and arena all need
//! "the spawns of this map, plus the ones an admin added".
//!
//! API:
//! - [`SpawnPoint`] (position + yaw, serde) and [`dist`].
//! - [`map_spawns`]`(ctx, team, include_disabled)`: the map's spawn entities.
//! - [`here`]`(player)`: where a player stands, as a spawn.
//! - [`teleport`]`(player, &spawn)`: puts a live player there, standing still.
//! - [`cluster`]`(points, max_gap)` / [`centroid`] / [`pair_clusters`]`(a, b, max_pair)`:
//!   pure geometry (unit tested).
//! - [`Sets`]: named point lists per map in `ctx.store()` under
//!   `<prefix><map>`: `load`, `add`, `remove_set`, `clear`.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::schema::{CBaseEntity, SpawnPoint as SpawnEnt};

/// A place to spawn: where, and which way to face (yaw in degrees).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SpawnPoint {
    pub pos: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
}

impl SpawnPoint {
    pub fn new(x: f32, y: f32, z: f32, yaw: f32) -> SpawnPoint {
        SpawnPoint { pos: [x, y, z], yaw }
    }
}

/// Straight-line distance between two positions.
pub fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Mean position of some points (origin for none).
pub fn centroid(points: &[SpawnPoint]) -> [f32; 3] {
    if points.is_empty() {
        return [0.0; 3];
    }
    let n = points.len() as f32;
    let mut c = [0.0f32; 3];
    for p in points {
        for (i, v) in c.iter_mut().enumerate() {
            *v += p.pos[i];
        }
    }
    c.map(|v| v / n)
}

/// Groups points so that two points closer than `max_gap` are in the same
/// cluster (single linkage: chains of close points form one cluster). Each
/// cluster keeps its points in input order; clusters are ordered by their
/// first point's position in the input.
pub fn cluster(points: &[SpawnPoint], max_gap: f32) -> Vec<Vec<SpawnPoint>> {
    let n = points.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..n {
        for j in i + 1..n {
            if dist(points[i].pos, points[j].pos) <= max_gap {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<SpawnPoint>> = BTreeMap::new();
    for i in 0..n {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(points[i]);
    }
    // Roots are the smallest index of each group, so BTreeMap order = first appearance.
    groups.into_values().collect()
}

/// Pairs clusters of `a` with clusters of `b`, one to one, closest centroids
/// first (greedy on all pair distances). Pairs farther apart than `max_pair`
/// (if > 0) are not made. Leftover clusters are dropped. Returns
/// `(a cluster, b cluster)` in the order the pairs were made.
pub fn pair_clusters(a: Vec<Vec<SpawnPoint>>, b: Vec<Vec<SpawnPoint>>, max_pair: f32) -> Vec<(Vec<SpawnPoint>, Vec<SpawnPoint>)> {
    let ca: Vec<[f32; 3]> = a.iter().map(|c| centroid(c)).collect();
    let cb: Vec<[f32; 3]> = b.iter().map(|c| centroid(c)).collect();
    let mut cand: Vec<(f32, usize, usize)> = Vec::new();
    for (i, x) in ca.iter().enumerate() {
        for (j, y) in cb.iter().enumerate() {
            let d = dist(*x, *y);
            if max_pair <= 0.0 || d <= max_pair {
                cand.push((d, i, j));
            }
        }
    }
    cand.sort_by(|p, q| p.0.total_cmp(&q.0).then(p.1.cmp(&q.1)).then(p.2.cmp(&q.2)));
    let (mut used_a, mut used_b) = (vec![false; a.len()], vec![false; b.len()]);
    let mut out = Vec::new();
    for (_, i, j) in cand {
        if !used_a[i] && !used_b[j] {
            used_a[i] = true;
            used_b[j] = true;
            out.push((a[i].clone(), b[j].clone()));
        }
    }
    out
}

/// The map's spawn entities of a team (`info_player_terrorist` /
/// `info_player_counterterrorist`), by entity index. Disabled ones only if asked.
pub fn map_spawns(ctx: &Ctx, team: Team, include_disabled: bool) -> Vec<SpawnPoint> {
    let class = match team {
        Team::CounterTerrorist => "info_player_counterterrorist",
        Team::Terrorist => "info_player_terrorist",
        _ => return Vec::new(),
    };
    let mut found: Vec<(i32, SpawnPoint)> = ctx
        .entities_by_class(class)
        .into_iter()
        .filter_map(|e| {
            // SAFETY: these classes are SpawnPoint entities.
            let sp = unsafe { SpawnEnt::from_entity(e) };
            if !include_disabled && !sp.enabled() {
                return None;
            }
            let pos = e.origin()?;
            // SAFETY: every entity is a CBaseEntity.
            let base = unsafe { CBaseEntity::from_entity(e) };
            let yaw = base.body_component().and_then(|b| b.scene_node()).map(|n| n.abs_rotation().y).unwrap_or_default();
            Some((e.index(), SpawnPoint::new(pos.x, pos.y, pos.z, yaw)))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// Where a live player stands and which way they look.
pub fn here(p: Player) -> Option<SpawnPoint> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    let pos = pawn.0.origin()?;
    let yaw = p.eye_angles().map(|a| a.y).unwrap_or_default();
    Some(SpawnPoint::new(pos.x, pos.y, pos.z, yaw))
}

/// Teleports a live player onto a spawn, facing its way, standing still.
pub fn teleport(p: Player, at: &SpawnPoint) -> bool {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return false };
    let [x, y, z] = at.pos;
    pawn.0.teleport(Some(Vector::new(x, y, z)), Some(Vector::new(0.0, at.yaw, 0.0)), Some(Vector::default()))
}

/// Named spawn lists per map, in the plugin's store (`<prefix><map>`).
pub struct Sets {
    pub prefix: &'static str,
}

impl Sets {
    fn key(&self, map: &str) -> String {
        format!("{}{}", self.prefix, map.to_ascii_lowercase())
    }
    /// Every set saved for the map, by name.
    pub fn load(&self, ctx: &Ctx, map: &str) -> BTreeMap<String, Vec<SpawnPoint>> {
        ctx.store().get(&self.key(map)).unwrap_or_default()
    }
    fn save(&self, ctx: &Ctx, map: &str, sets: &BTreeMap<String, Vec<SpawnPoint>>) -> Result<()> {
        if sets.is_empty() {
            ctx.store().remove(&self.key(map));
            Ok(())
        } else {
            ctx.store().set(&self.key(map), sets)
        }
    }
    /// Adds a point to a set; returns how many points the set has now.
    pub fn add(&self, ctx: &Ctx, map: &str, set: &str, point: SpawnPoint) -> Result<usize> {
        let mut sets = self.load(ctx, map);
        let list = sets.entry(set.to_string()).or_default();
        list.push(point);
        let n = list.len();
        self.save(ctx, map, &sets)?;
        Ok(n)
    }
    /// Removes one set; true if it existed.
    #[allow(dead_code)] // part of the shared API
    pub fn remove_set(&self, ctx: &Ctx, map: &str, set: &str) -> Result<bool> {
        let mut sets = self.load(ctx, map);
        let had = sets.remove(set).is_some();
        self.save(ctx, map, &sets)?;
        Ok(had)
    }
    /// Removes every set of the map; returns how many there were.
    pub fn clear(&self, ctx: &Ctx, map: &str) -> usize {
        let n = self.load(ctx, map).len();
        ctx.store().remove(&self.key(map));
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f32, y: f32) -> SpawnPoint {
        SpawnPoint::new(x, y, 0.0, 0.0)
    }

    #[test]
    fn clusters_by_gap() {
        let pts = [p(0.0, 0.0), p(1000.0, 0.0), p(50.0, 0.0), p(1060.0, 10.0), p(100.0, 0.0), p(5000.0, 0.0)];
        let c = cluster(&pts, 80.0);
        assert_eq!(c.len(), 3);
        // Chain 0 - 50 - 100 is one cluster even though 0 and 100 are 100 apart.
        assert_eq!(c[0], vec![p(0.0, 0.0), p(50.0, 0.0), p(100.0, 0.0)]);
        assert_eq!(c[1], vec![p(1000.0, 0.0), p(1060.0, 10.0)]);
        assert_eq!(c[2], vec![p(5000.0, 0.0)]);
        assert!(cluster(&[], 10.0).is_empty());
        assert_eq!(cluster(&pts, 0.0).len(), 6);
    }

    #[test]
    fn centroids() {
        assert_eq!(centroid(&[p(0.0, 0.0), p(10.0, 20.0)]), [5.0, 10.0, 0.0]);
        assert_eq!(centroid(&[]), [0.0; 3]);
    }

    #[test]
    fn pairs_closest_first() {
        let a = vec![vec![p(0.0, 0.0)], vec![p(0.0, 2000.0)], vec![p(0.0, 9000.0)]];
        let b = vec![vec![p(0.0, 2600.0)], vec![p(0.0, 700.0)]];
        let pairs = pair_clusters(a, b, 0.0);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0], (vec![p(0.0, 2000.0)], vec![p(0.0, 2600.0)]));
        assert_eq!(pairs[1], (vec![p(0.0, 0.0)], vec![p(0.0, 700.0)]));
        // A limit on the pairing distance.
        let a = vec![vec![p(0.0, 0.0)]];
        let b = vec![vec![p(0.0, 3000.0)]];
        assert!(pair_clusters(a, b, 1000.0).is_empty());
    }

    #[test]
    fn named_sets_in_the_store() {
        let t = csrs::testing::TestServer::start();
        let sets = Sets { prefix: "test_sets." };
        t.run(|ctx| {
            assert_eq!(sets.add(ctx, "am_test", "1.t", p(1.0, 2.0)).unwrap(), 1);
            assert_eq!(sets.add(ctx, "AM_TEST", "1.t", p(3.0, 4.0)).unwrap(), 2);
            sets.add(ctx, "am_test", "1.ct", p(5.0, 6.0)).unwrap();
            let all = sets.load(ctx, "am_test");
            assert_eq!(all.len(), 2);
            assert_eq!(all["1.t"], vec![p(1.0, 2.0), p(3.0, 4.0)]);
            assert!(sets.remove_set(ctx, "am_test", "1.ct").unwrap());
            assert!(!sets.remove_set(ctx, "am_test", "1.ct").unwrap());
            assert_eq!(sets.clear(ctx, "am_test"), 1);
            assert!(sets.load(ctx, "am_test").is_empty());
        });
    }
}
