//! Spawn points, self-contained (no dependence on the rest of the plugin) so
//! it can move into a shared library plugin: deathmatch, retakes, arena and
//! executes all need spawn sets and a per-map editor.
//!
//! - [`Spot`]: a position and view angles.
//! - [`map_spawns`] / [`team_spawns`] / [`dm_spawns`]: the map's own spawn
//!   entities.
//! - [`SpawnFile`]: custom spawn sets per map in the plugin's data folder
//!   (`<dir>/<map>.json`), named sets ("default", "ct", "a_site"...):
//!   [`load`], [`save`], [`file_name`].
//! - [`nearest`]: the editor's "remove the one I stand on".
//! - [`pick`]: a random spot away from enemies (distance, line of sight)
//!   and not on top of anyone.
//! - [`show_markers`] / [`hide_markers`]: beams on spots, for editing.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::schema::{CBaseEntity, CBeam, Color, SpawnPoint};

pub const CT_CLASS: &str = "info_player_counterterrorist";
pub const T_CLASS: &str = "info_player_terrorist";
pub const DM_CLASS: &str = "info_deathmatch_spawn";

/// Where to stand and where to look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub pos: Vector,
    pub ang: Vector,
}

/// Enabled spawn entities of a class, by entity index.
pub fn map_spawns(ctx: &Ctx, class: &str) -> Vec<Spot> {
    let mut v: Vec<(i32, Spot)> = ctx
        .entities_by_class(class)
        .into_iter()
        .filter_map(|e| {
            let sp = unsafe { SpawnPoint::from_entity(e) };
            if !sp.enabled() {
                return None;
            }
            let pos = e.origin()?;
            let base = unsafe { CBaseEntity::from_entity(e) };
            let rot = base.body_component().and_then(|b| b.scene_node()).map(|n| n.abs_rotation()).unwrap_or_default();
            Some((e.index(), Spot { pos, ang: Vector::new(0.0, rot.y, 0.0) }))
        })
        .collect();
    v.sort_by_key(|s| s.0);
    v.into_iter().map(|s| s.1).collect()
}

/// Every enabled spawn of a team (not only the competitive ones).
pub fn team_spawns(ctx: &Ctx, team: Team) -> Vec<Spot> {
    match team {
        Team::CounterTerrorist => map_spawns(ctx, CT_CLASS),
        Team::Terrorist => map_spawns(ctx, T_CLASS),
        _ => Vec::new(),
    }
}

/// The map's deathmatch spawns (official maps have them for the DM mode).
pub fn dm_spawns(ctx: &Ctx) -> Vec<Spot> {
    map_spawns(ctx, DM_CLASS)
}

/// Custom spawns of one map: named sets of spots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpawnFile {
    pub map: String,
    pub sets: BTreeMap<String, Vec<Spot>>,
}

impl SpawnFile {
    pub fn set(&self, name: &str) -> &[Spot] {
        self.sets.get(name).map(Vec::as_slice).unwrap_or(&[])
    }
    pub fn set_mut(&mut self, name: &str) -> &mut Vec<Spot> {
        self.sets.entry(name.to_string()).or_default()
    }
}

/// `<dir>/<map>.json`, the map name made safe for a file name (workshop maps
/// have slashes).
pub fn file_name(dir: &str, map: &str) -> String {
    let safe: String = map.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    let safe = if safe.is_empty() { "_".to_string() } else { safe };
    if dir.is_empty() { format!("{safe}.json") } else { format!("{}/{safe}.json", dir.trim_end_matches('/')) }
}

/// The custom spawns saved for `map` (empty if none or unreadable). Disk
/// read: call it on map start or from an admin action, not per spawn.
pub fn load(ctx: &Ctx, dir: &str, map: &str) -> SpawnFile {
    let name = file_name(dir, map);
    let empty = || SpawnFile { map: map.to_string(), ..Default::default() };
    let text = match ctx.files().read_string(&name) {
        Ok(Some(t)) => t,
        Ok(None) => return empty(),
        Err(e) => {
            warn!("spawns: can't read {name}: {}", e.message());
            return empty();
        }
    };
    match serde_json::from_str::<SpawnFile>(&text) {
        Ok(mut f) => {
            f.map = map.to_string();
            f
        }
        Err(e) => {
            warn!("spawns: {name} is not a spawn file: {e}");
            empty()
        }
    }
}

/// Saves (atomically) the custom spawns of `f.map`; an empty file is removed.
pub fn save(ctx: &Ctx, dir: &str, f: &SpawnFile) -> Result<()> {
    let name = file_name(dir, &f.map);
    if f.sets.values().all(Vec::is_empty) {
        ctx.files().remove(&name)?;
        return Ok(());
    }
    let text = serde_json::to_string_pretty(f)?;
    ctx.files().write(&name, text)?;
    Ok(())
}

fn dist(a: Vector, b: Vector) -> f32 {
    Vector::new(a.x - b.x, a.y - b.y, a.z - b.z).length()
}

/// Index of the spot closest to `pos`, and its distance.
pub fn nearest(spots: &[Spot], pos: Vector) -> Option<(usize, f32)> {
    spots.iter().enumerate().map(|(i, s)| (i, dist(s.pos, pos))).min_by(|a, b| a.1.total_cmp(&b.1))
}

/// How [`pick`] chooses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickRule {
    /// Spots closer than this to an enemy are avoided.
    pub min_enemy_distance: f32,
    /// Spots closer than this to anyone are taken (occupied).
    pub min_player_distance: f32,
    /// Spots tried (in random order) before falling back to the farthest one.
    pub max_attempts: usize,
}

/// A permutation of `0..n` from `seed` (Fisher-Yates, xorshift).
pub fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x = seed | 1;
    for i in (1..n).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
    v
}

/// A spot for someone spawning: random among those not occupied, at least
/// `min_enemy_distance` from every enemy and not `seen` by one (`seen(enemy,
/// spot)` is a line-of-sight test, `|_, _| false` to skip it). If no spot
/// qualifies within `max_attempts`, the free spot farthest from the enemies.
/// `everyone` are the positions of other living players (enemies included).
pub fn pick(spots: &[Vector], enemies: &[Vector], everyone: &[Vector], rule: &PickRule, seen: impl Fn(Vector, Vector) -> bool, roll: u64) -> Option<usize> {
    if spots.is_empty() {
        return None;
    }
    let order = shuffled(spots.len(), roll);
    let free: Vec<usize> = order.iter().copied().filter(|&i| everyone.iter().all(|&o| dist(spots[i], o) >= rule.min_player_distance)).collect();
    let pool = if free.is_empty() { order } else { free };
    let closest_enemy = |i: usize| enemies.iter().map(|&e| dist(spots[i], e)).fold(f32::INFINITY, f32::min);
    for &i in pool.iter().take(rule.max_attempts.max(1)) {
        if closest_enemy(i) >= rule.min_enemy_distance && !enemies.iter().any(|&e| seen(e, spots[i])) {
            return Some(i);
        }
    }
    pool.iter().copied().max_by(|&a, &b| closest_enemy(a).total_cmp(&closest_enemy(b)))
}

/// Line of sight from an eye position to a standing player's chest at `spot`
/// (world geometry only).
pub fn visible(eye: Vector, spot: Vector) -> bool {
    let target = Vector::new(spot.x, spot.y, spot.z + 48.0);
    csrs::trace::line(eye, target, csrs::trace::MASK_SOLID_BRUSHONLY, None).is_some_and(|h| h.fraction >= 0.99)
}

/// Removes the markers whose handles are kept in kv `key`. Returns how many.
pub fn hide_markers(ctx: &Ctx, key: &str) -> usize {
    let beams: Vec<u32> = ctx.kv().get(key).unwrap_or_default();
    ctx.kv().remove(key);
    let mut removed = 0;
    for e in beams.into_iter().filter_map(Entity::from_handle).filter(|e| e.classname() == "beam") {
        e.remove();
        removed += 1;
    }
    removed
}

/// A vertical beam on each spot (handles kept in kv `key`). Returns how many.
pub fn show_markers(ctx: &Ctx, key: &str, spots: &[Spot], rgb: (u8, u8, u8)) -> usize {
    hide_markers(ctx, key);
    let mut handles = Vec::new();
    for s in spots {
        let Some(e) = ctx.create_entity("beam") else { continue };
        let beam = unsafe { CBeam::from_entity(e) };
        beam.set_life_state(1);
        beam.set_width(4.0);
        beam.set_render(Color::rgba(rgb.0, rgb.1, rgb.2, 255));
        beam.set_end_pos(Vector::new(s.pos.x, s.pos.y, s.pos.z + 80.0));
        e.teleport(Some(s.pos), Some(Vector::default()), Some(Vector::default()));
        e.spawn();
        handles.push(e.handle());
    }
    let n = handles.len();
    let _ = ctx.kv().set(key, &handles);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32) -> Vector {
        Vector::new(x, y, 0.0)
    }

    const RULE: PickRule = PickRule { min_enemy_distance: 500.0, min_player_distance: 64.0, max_attempts: 64 };

    #[test]
    fn avoids_enemies() {
        let spots = [v(0.0, 0.0), v(100.0, 0.0), v(2000.0, 0.0)];
        for roll in 0..20 {
            assert_eq!(pick(&spots, &[v(50.0, 0.0)], &[v(50.0, 0.0)], &RULE, |_, _| false, roll), Some(2));
        }
    }

    #[test]
    fn falls_back_to_farthest() {
        let spots = [v(0.0, 0.0), v(300.0, 0.0), v(100.0, 0.0)];
        // Nothing is 500 away: the farthest from the enemy.
        assert_eq!(pick(&spots, &[v(0.0, 10.0)], &[], &RULE, |_, _| false, 7), Some(1));
        assert_eq!(pick(&[], &[], &[], &RULE, |_, _| false, 7), None);
    }

    #[test]
    fn avoids_occupied_and_seen() {
        let spots = [v(0.0, 0.0), v(1000.0, 0.0), v(-1000.0, 0.0)];
        // A teammate stands on spot 1; the enemy (far away) sees spot 2.
        let enemy = v(0.0, 5000.0);
        let seen = |_e: Vector, s: Vector| s.x < -500.0;
        for roll in 0..20 {
            assert_eq!(pick(&spots, &[enemy], &[v(1000.0, 10.0), enemy], &RULE, seen, roll), Some(0));
        }
        // Everything occupied: still a spot.
        assert!(pick(&spots[..1], &[], &[v(0.0, 0.0)], &RULE, |_, _| false, 1).is_some());
    }

    #[test]
    fn random_without_enemies() {
        let spots: Vec<Vector> = (0..10).map(|i| v(i as f32 * 1000.0, 0.0)).collect();
        let picks: std::collections::BTreeSet<usize> = (0..50).filter_map(|r| pick(&spots, &[], &[], &RULE, |_, _| false, r * 7919 + 13)).collect();
        assert!(picks.len() > 3, "{picks:?}");
    }

    #[test]
    fn shuffles() {
        for seed in [0, 1, 42, u64::MAX] {
            let mut s = shuffled(10, seed);
            s.sort();
            assert_eq!(s, (0..10).collect::<Vec<_>>());
        }
    }

    #[test]
    fn nearest_and_names() {
        let spots = [Spot { pos: v(0.0, 0.0), ang: Vector::default() }, Spot { pos: v(10.0, 0.0), ang: Vector::default() }];
        assert_eq!(nearest(&spots, v(9.0, 0.0)).map(|n| n.0), Some(1));
        assert_eq!(nearest(&[], v(9.0, 0.0)), None);
        assert_eq!(file_name("spawns", "workshop/123/My Map"), "spawns/workshop_123_my_map.json");
        assert_eq!(file_name("", "de_dust2"), "de_dust2.json");
    }

    #[test]
    fn file_round_trip() {
        let mut f = SpawnFile { map: "de_dust2".into(), ..Default::default() };
        f.set_mut("default").push(Spot { pos: Vector::new(1.0, 2.0, 3.0), ang: Vector::new(0.0, 90.0, 0.0) });
        let text = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<SpawnFile>(&text).unwrap(), f);
        assert_eq!(f.set("default").len(), 1);
        assert!(f.set("other").is_empty());
    }
}
