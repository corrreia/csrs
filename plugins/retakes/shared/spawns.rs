//! Spawn sets per map: positions people stand on at the start of a round,
//! saved by admins in game and kept in the plugin's data folder as one TOML
//! file per map (`<folder>/<map>.toml`), plus beam markers for an editor.
//!
//! A spawn has a team (`t`, `ct` or `any`), a group (a bomb site, an arena, a
//! route; any text) and free tags (`planter`, `awp`...). Nothing here knows
//! what a group or a tag means: the plugin decides.
//!
//! ```toml
//! [[spawn]]
//! id = 1
//! team = "t"
//! group = "A"
//! tags = ["planter"]
//! x = -1520.0
//! y = 2600.5
//! z = 1.0
//! yaw = 90.0
//! ```

use std::collections::BTreeSet;

use csrs::prelude::*;
use csrs::schema::*;

use super::rng::Rng;

/// One saved position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spawn {
    pub id: u32,
    /// "t", "ct" or "any".
    pub team: String,
    /// A bomb site, an arena, a route... ("" = none).
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    #[serde(default)]
    pub pitch: f32,
    #[serde(default)]
    pub yaw: f32,
}

impl Spawn {
    pub fn new(team: &str, group: &str, pos: Vector, angles: Vector) -> Spawn {
        Spawn { id: 0, team: team.to_ascii_lowercase(), group: group.to_string(), tags: Vec::new(), x: pos.x, y: pos.y, z: pos.z, pitch: angles.x, yaw: angles.y }
    }
    pub fn pos(&self) -> Vector {
        Vector::new(self.x, self.y, self.z)
    }
    /// View angles (pitch, yaw, 0).
    pub fn angles(&self) -> Vector {
        Vector::new(self.pitch, self.yaw, 0.0)
    }
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
    }
    /// For `team` ("t" / "ct"): its own team, or "any".
    pub fn fits_team(&self, team: &str) -> bool {
        self.team.eq_ignore_ascii_case(team) || self.team.eq_ignore_ascii_case("any")
    }
    pub fn in_group(&self, group: &str) -> bool {
        self.group.eq_ignore_ascii_case(group)
    }
    pub fn distance2(&self, to: Vector) -> f32 {
        let (dx, dy, dz) = (self.x - to.x, self.y - to.y, self.z - to.z);
        dx * dx + dy * dy + dz * dz
    }
}

/// The spawns of one map.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SpawnSet {
    #[serde(default, rename = "spawn")]
    pub spawns: Vec<Spawn>,
}

impl SpawnSet {
    pub fn parse(text: &str) -> std::result::Result<SpawnSet, String> {
        toml::from_str(text).map_err(|e| e.message().to_string())
    }

    /// The file's text, `header` as `#` comment lines at the top.
    pub fn to_toml(&self, header: &str) -> String {
        let mut out: String = header.lines().map(|l| format!("# {l}\n")).collect();
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&toml::to_string(self).unwrap_or_default());
        out
    }

    /// Adds a spawn with the next free id. Its id.
    pub fn add(&mut self, mut s: Spawn) -> u32 {
        s.id = self.spawns.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let id = s.id;
        self.spawns.push(s);
        id
    }

    pub fn remove(&mut self, id: u32) -> Option<Spawn> {
        let i = self.spawns.iter().position(|s| s.id == id)?;
        Some(self.spawns.remove(i))
    }

    pub fn get(&self, id: u32) -> Option<&Spawn> {
        self.spawns.iter().find(|s| s.id == id)
    }

    /// The closest spawn to `pos` within `max_dist` units.
    pub fn nearest(&self, pos: Vector, max_dist: f32) -> Option<&Spawn> {
        self.spawns.iter().filter(|s| s.distance2(pos) <= max_dist * max_dist).min_by(|a, b| a.distance2(pos).total_cmp(&b.distance2(pos)))
    }

    /// Spawns of `group` for `team` (team "" = every team).
    pub fn of(&self, group: &str, team: &str) -> Vec<&Spawn> {
        self.spawns.iter().filter(|s| s.in_group(group) && (team.is_empty() || s.fits_team(team))).collect()
    }

    /// Every group name, as saved (sorted, case-insensitive duplicates merged).
    pub fn groups(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for s in &self.spawns {
            if seen.insert(s.group.to_ascii_uppercase()) {
                out.push(s.group.clone());
            }
        }
        out.sort_by_key(|g| g.to_ascii_uppercase());
        out
    }

    pub fn len(&self) -> usize {
        self.spawns.len()
    }
    pub fn is_empty(&self) -> bool {
        self.spawns.is_empty()
    }
}

/// A map name safe as a file name (workshop maps: `workshop/123/de_x` -> `workshop_123_de_x`).
pub fn safe_map(map: &str) -> String {
    let s: String = map.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

/// `<folder>/<map>.toml`, relative to the plugin's data folder.
pub fn file_name(folder: &str, map: &str) -> String {
    format!("{}/{}.toml", folder.trim_matches('/'), safe_map(map))
}

/// Reads a map's spawns (none if the file doesn't exist).
pub fn load(ctx: &Ctx, folder: &str, map: &str) -> std::result::Result<SpawnSet, String> {
    let name = file_name(folder, map);
    match ctx.files().read_string(&name).map_err(|e| e.message().to_string())? {
        None => Ok(SpawnSet::default()),
        Some(text) => SpawnSet::parse(&text).map_err(|e| format!("{name}: {e}")),
    }
}

/// Writes a map's spawns (atomically).
pub fn save(ctx: &Ctx, folder: &str, map: &str, set: &SpawnSet, header: &str) -> std::result::Result<(), String> {
    ctx.files().write(&file_name(folder, map), set.to_toml(header)).map_err(|e| e.message().to_string())
}

/// Gives each id its own spawn from `candidates` (shuffled); when there are
/// more ids than spawns, spawns are used again. Empty if there are no candidates.
pub fn distribute(ids: &[u64], candidates: &[&Spawn], rng: &mut Rng) -> Vec<(u64, Spawn)> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    rng.shuffle(&mut order);
    ids.iter().enumerate().map(|(i, id)| (*id, candidates[order[i % order.len()]].clone())).collect()
}

/// Marker colours.
#[derive(Debug, Clone, Copy)]
pub struct MarkerStyle {
    pub color: Color,
    /// Beam height in units.
    pub height: f32,
}

/// A vertical beam on each spawn; returns the beams' handles (keep them to
/// remove the markers with [`hide_markers`]). Needs the `entities` capability.
pub fn show_markers(ctx: &Ctx, spawns: &[&Spawn], style: &dyn Fn(&Spawn) -> MarkerStyle) -> Vec<u32> {
    let mut handles = Vec::new();
    for s in spawns {
        let Some(e) = ctx.create_entity("beam") else { continue };
        let st = style(s);
        // SAFETY: "beam" entities are CBeam.
        let beam = unsafe { CBeam::from_entity(e) };
        beam.set_life_state(1);
        beam.set_width(4.0);
        beam.set_render(st.color);
        beam.set_end_pos(Vector::new(s.x, s.y, s.z + st.height));
        e.teleport(Some(s.pos()), Some(Vector::default()), Some(Vector::default()));
        e.spawn();
        handles.push(e.handle());
    }
    handles
}

/// Removes markers made by [`show_markers`] (handles that are gone or reused are skipped).
pub fn hide_markers(handles: &[u32]) -> usize {
    let mut n = 0;
    for e in handles.iter().filter_map(|h| Entity::from_handle(*h)).filter(|e| e.classname() == "beam") {
        e.remove();
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sp(team: &str, group: &str, x: f32) -> Spawn {
        Spawn::new(team, group, Vector::new(x, 0.0, 0.0), Vector::new(0.0, 90.0, 0.0))
    }

    #[test]
    fn add_remove_nearest() {
        let mut set = SpawnSet::default();
        assert_eq!(set.add(sp("t", "A", 0.0)), 1);
        assert_eq!(set.add(sp("ct", "A", 100.0)), 2);
        assert_eq!(set.add(sp("any", "B", 500.0)), 3);
        assert_eq!(set.nearest(Vector::new(90.0, 0.0, 0.0), 50.0).map(|s| s.id), Some(2));
        assert!(set.nearest(Vector::new(300.0, 0.0, 0.0), 50.0).is_none());
        assert_eq!(set.of("a", "t").len(), 1);
        assert_eq!(set.of("B", "ct").len(), 1, "any fits both teams");
        assert_eq!(set.of("A", "").len(), 2);
        assert!(set.remove(2).is_some());
        assert_eq!(set.add(sp("ct", "A", 1.0)), 4, "ids are never reused while a higher one exists");
        assert_eq!(set.groups(), vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn toml_round_trip() {
        let mut set = SpawnSet::default();
        let mut s = sp("t", "A", -1520.5);
        s.tags.push("planter".into());
        set.add(s);
        set.add(sp("ct", "B", 3.0));
        let text = set.to_toml("Retake spawns for de_test\nsecond line");
        assert!(text.starts_with("# Retake spawns for de_test\n# second line\n"));
        let back = SpawnSet::parse(&text).unwrap();
        assert_eq!(back, set);
        assert!(back.get(1).unwrap().has_tag("PLANTER"));
        // Hand-written files may leave out the optional fields.
        let min = SpawnSet::parse("[[spawn]]\nid = 7\nteam = \"ct\"\nx = 1\ny = 2\nz = 3\n").unwrap();
        assert_eq!(min.spawns[0].group, "");
        assert!(SpawnSet::parse("[[spawn]]\nid = \"x\"").is_err());
        assert_eq!(SpawnSet::parse("").unwrap(), SpawnSet::default());
    }

    #[test]
    fn distribute_gives_each_their_own_spawn() {
        let set = SpawnSet { spawns: (1..=3).map(|i| Spawn { id: i, ..sp("t", "A", i as f32) }).collect() };
        let c: Vec<&Spawn> = set.spawns.iter().collect();
        let got = distribute(&[10, 11, 12], &c, &mut Rng::new(9));
        let mut ids: Vec<u32> = got.iter().map(|g| g.1.id).collect();
        ids.sort();
        assert_eq!(ids, vec![1, 2, 3]);
        assert_eq!(distribute(&[1, 2, 3, 4, 5], &c, &mut Rng::new(1)).len(), 5, "reused when short");
        assert!(distribute(&[1], &[], &mut Rng::new(1)).is_empty());
    }

    #[test]
    fn map_file_names() {
        assert_eq!(file_name("spawns", "de_dust2"), "spawns/de_dust2.toml");
        assert_eq!(file_name("/spawns/", "workshop/123/De_X"), "spawns/workshop_123_de_x.toml");
        assert_eq!(safe_map(""), "unknown");
    }
}
