//! The current map's zones from both sources ([`MapZones`]: the admin's zone
//! file and the map's own triggers and buttons), and [`BoxTracker`], which
//! turns player positions into enter/leave events for the drawn boxes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::run::ZoneEvent;
use super::zones::{self, Aabb, EntityZone, NamePatterns, Track, ZoneFile, ZoneKind};
use crate::entity::Vector;

/// The zones of one map: the admin's file plus the map's own entities.
/// Serializable, so it can be cached in `ctx.kv()` across hot reloads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapZones {
    /// The map (as `ctx.map_name()` gave it).
    pub map: String,
    /// The zone file (edit it, then [`MapZones::refresh`] and [`MapZones::save`]).
    pub file: ZoneFile,
    /// How the map's entities are recognised.
    pub patterns: NamePatterns,
    /// The server-wide "use the map's own zones" setting.
    pub use_entities: bool,
    /// The file's boxes with a known kind (file order).
    pub boxes: Vec<(ZoneKind, Aabb)>,
    /// The map's entities that are zones (filled by [`MapZones::scan`]).
    pub entities: Vec<EntityZone>,
    /// Whether the map's entity zones count on this map (setting + file).
    pub entities_on: bool,
    /// The entities were looked for (the map's entities exist).
    pub scanned: bool,
    /// The file could not be read (tell admins; the map works without boxes).
    pub error: Option<String>,
}

impl MapZones {
    /// The zones of `map`: its file from the plugin's `files` (none: no
    /// boxes), `patterns` for its entities, `use_entities` the server-wide
    /// setting. Call [`MapZones::scan`] once the map's entities exist.
    pub fn load(files: &crate::Files, map: &str, patterns: NamePatterns, use_entities: bool) -> MapZones {
        let (file, error) = match crate::mapfile::load_as::<ZoneFile>(files, zones::ZONES_FOLDER, map) {
            Ok(f) => (f, None),
            Err(e) => (ZoneFile::default(), Some(e)),
        };
        MapZones::from_file(map, file, patterns, use_entities, error)
    }

    /// From a zone file already read.
    pub fn from_file(map: &str, file: ZoneFile, patterns: NamePatterns, use_entities: bool, error: Option<String>) -> MapZones {
        let mut z = MapZones { map: map.into(), file, patterns, use_entities, error, ..MapZones::default() };
        z.refresh();
        z
    }

    /// Re-derives the boxes after `file` changed (an admin edit), keeping the scan.
    pub fn refresh(&mut self) {
        self.boxes = self.file.boxes();
        self.entities_on = self.file.entities_enabled(self.use_entities);
    }

    /// Writes the file back now (`header` becomes its leading comment).
    /// Refused while the file on disk couldn't be read (it would be lost).
    pub fn save(&self, files: &crate::Files, header: &str) -> crate::Result<()> {
        self.writable()?;
        crate::mapfile::save(files, zones::ZONES_FOLDER, &self.map, &self.file, header).map_err(crate::Error::msg)
    }

    /// Like [`MapZones::save`], written on a background thread (see
    /// [`crate::mapfile::save_in_background`]: failures go to `#[handler] fn <report>(ctx, why: String)`).
    pub fn save_in_background(&self, ctx: &crate::Ctx, header: &str, report: &str) -> crate::Result<()> {
        self.writable()?;
        crate::mapfile::save_in_background(ctx, zones::ZONES_FOLDER, &self.map, &self.file, header, report).map_err(crate::Error::msg)
    }

    fn writable(&self) -> crate::Result<()> {
        match &self.error {
            Some(e) => Err(crate::Error::msg(format!("not saved over a file that can't be read: {e}"))),
            None => Ok(()),
        }
    }

    /// Looks for the map's zone entities (walks the entity list: once per
    /// map, not per tick; not in `on_map_start` itself, before they exist).
    pub fn scan(&mut self, ctx: &crate::Ctx) {
        self.set_entities(super::game::scan(ctx, &self.patterns));
    }

    /// Sets the map's zone entities (what [`MapZones::scan`] found).
    pub fn set_entities(&mut self, entities: Vec<EntityZone>) {
        self.entities = entities;
        self.scanned = true;
    }

    /// The zone an entity named `name` is, when the map's entity zones count
    /// here (for `OnStartTouch` / `OnEndTouch` / `OnPressed` hooks).
    pub fn entity_kind(&self, name: &str) -> Option<ZoneKind> {
        if self.entities_on { self.patterns.classify(name) } else { None }
    }

    /// Every zone kind in use (boxes, then entities that count).
    pub fn kinds(&self) -> Vec<ZoneKind> {
        let mut v: Vec<ZoneKind> = self.boxes.iter().map(|b| b.0).collect();
        if self.entities_on {
            v.extend(self.entities.iter().map(|e| e.kind));
        }
        v
    }

    /// Stages of the main course (1: linear).
    pub fn stage_count(&self) -> u32 {
        zones::stage_count(&self.kinds())
    }

    /// Bonus numbers with a start.
    pub fn bonuses(&self) -> Vec<u32> {
        zones::bonuses(&self.kinds())
    }

    /// Whether the map has a start and an end for a track.
    pub fn has_track(&self, track: Track) -> bool {
        let k = self.kinds();
        k.contains(&ZoneKind::Start(track)) && k.contains(&ZoneKind::End(track))
    }

    /// Bounds of the zone of `kind`: a drawn box first, else an entity's.
    pub fn bounds(&self, kind: ZoneKind) -> Option<Aabb> {
        self.boxes.iter().find(|b| b.0 == kind).map(|b| b.1).or_else(|| {
            if !self.entities_on {
                return None;
            }
            self.entities.iter().find(|e| e.kind == kind).and_then(|e| e.bounds)
        })
    }

    /// The drawn boxes a player at `pos` stands in.
    pub fn boxes_at(&self, pos: Vector) -> Vec<ZoneKind> {
        zones::kinds_at(&self.boxes, pos)
    }

    /// The saved start position and angles of a track.
    pub fn saved_start(&self, track: Track) -> Option<(Vector, Vector)> {
        self.file.start_pos(track).map(|s| (s.pos, s.ang))
    }

    /// Where to put a player for a zone: the saved start (start zones), else
    /// the floor in the middle of the zone (traced: game code).
    pub fn spot(&self, kind: ZoneKind) -> Option<(Vector, Option<Vector>)> {
        if let ZoneKind::Start(t) = kind
            && let Some((pos, ang)) = self.saved_start(t)
        {
            return Some((pos, Some(ang)));
        }
        self.bounds(kind).map(|b| (super::game::floor_spot(&b), None))
    }
}

/// Turns player positions into zone events for drawn boxes: remembers which
/// zones each player was in. Serializable (keep it in a static or `ctx.kv()`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxTracker {
    inside: HashMap<i32, Vec<ZoneKind>>,
}

impl BoxTracker {
    /// The events for player `slot` now at `pos` (None: dead or gone, which
    /// leaves everything). Leaving comes before entering.
    pub fn update(&mut self, slot: i32, pos: Option<Vector>, boxes: &[(ZoneKind, Aabb)]) -> Vec<ZoneEvent> {
        let now = pos.map(|p| zones::kinds_at(boxes, p)).unwrap_or_default();
        let before = self.inside.remove(&slot).unwrap_or_default();
        let events = zones::changes(&before, &now);
        if !now.is_empty() {
            self.inside.insert(slot, now);
        }
        events
    }

    /// The zones a player is in, as last seen.
    pub fn inside(&self, slot: i32) -> &[ZoneKind] {
        self.inside.get(&slot).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Forgets a player (disconnect, teleport, death).
    pub fn forget(&mut self, slot: i32) {
        self.inside.remove(&slot);
    }

    /// Forgets everyone (map change).
    pub fn clear(&mut self) {
        self.inside.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timer::zones::ZoneSource;

    fn all(n: f32) -> Vector {
        Vector::new(n, n, n)
    }

    #[test]
    fn tracker_events() {
        let start = (ZoneKind::Start(Track::Main), Aabb::new(all(0.0), all(10.0)));
        let end = (ZoneKind::End(Track::Main), Aabb::new(all(20.0), all(30.0)));
        let boxes = [start, end];
        let mut t = BoxTracker::default();
        assert_eq!(t.update(1, Some(all(5.0)), &boxes), vec![ZoneEvent::Enter(start.0)]);
        assert_eq!(t.update(1, Some(all(6.0)), &boxes), vec![]);
        assert_eq!(t.inside(1), &[start.0]);
        assert_eq!(t.update(1, Some(all(15.0)), &boxes), vec![ZoneEvent::Leave(start.0)]);
        assert_eq!(t.update(1, Some(all(25.0)), &boxes), vec![ZoneEvent::Enter(end.0)]);
        assert_eq!(t.update(2, Some(all(25.0)), &boxes), vec![ZoneEvent::Enter(end.0)], "players are separate");
        assert_eq!(t.update(1, None, &boxes), vec![ZoneEvent::Leave(end.0)]);
        t.forget(2);
        assert_eq!(t.update(2, Some(all(25.0)), &boxes), vec![ZoneEvent::Enter(end.0)]);
        // Boxes redrawn: tracked by kind, so nothing fires for a box that only moved.
        let moved = [(end.0, Aabb::new(all(24.0), all(40.0)))];
        assert_eq!(t.update(2, Some(all(25.0)), &moved), vec![]);
    }

    #[test]
    fn map_zones_from_a_file() {
        let mut f = ZoneFile::default();
        f.set_box(ZoneKind::End(Track::Main), Aabb::new(all(0.0), all(10.0)));
        f.zones.push(zones::BoxZone { kind: "nonsense".into(), ..zones::BoxZone::default() });
        let mut z = MapZones::from_file("surf_x", f, NamePatterns::default(), true, None);
        assert!(z.entities_on, "only an end drawn: the map's start trigger still counts");
        assert_eq!(z.boxes.len(), 1);
        assert_eq!(z.bounds(ZoneKind::End(Track::Main)).unwrap().max, all(10.0));
        assert_eq!(z.bounds(ZoneKind::Start(Track::Main)), None);
        assert!(!z.has_track(Track::Main));
        assert_eq!(z.entity_kind("map_start"), Some(ZoneKind::Start(Track::Main)));
        z.set_entities(vec![
            EntityZone { name: "map_start".into(), kind: ZoneKind::Start(Track::Main), source: ZoneSource::Trigger, bounds: Some(Aabb::new(all(50.0), all(60.0))) },
            EntityZone { name: "s3_start".into(), kind: ZoneKind::Stage(3), source: ZoneSource::Trigger, bounds: None },
            EntityZone { name: "climb_bonus2_startbutton".into(), kind: ZoneKind::Start(Track::Bonus(2)), source: ZoneSource::Button, bounds: None },
        ]);
        assert!(z.scanned);
        assert!(z.has_track(Track::Main));
        assert_eq!(z.stage_count(), 3);
        assert_eq!(z.bonuses(), vec![2]);
        assert_eq!(z.bounds(ZoneKind::Start(Track::Main)).unwrap().min, all(50.0));
        assert_eq!(z.boxes_at(all(5.0)), vec![ZoneKind::End(Track::Main)]);
        z.file.set_start(Track::Main, all(1.0), all(2.0));
        assert_eq!(z.spot(ZoneKind::Start(Track::Main)), Some((all(1.0), Some(all(2.0)))));
        z.file.use_map_triggers = Some(false);
        z.refresh();
        assert!(!z.entities_on);
        assert_eq!(z.stage_count(), 1);
        assert_eq!(z.entity_kind("map_start"), None);
        let bytes = rmp_serde::to_vec_named(&z).unwrap();
        assert_eq!(rmp_serde::from_slice::<MapZones>(&bytes).unwrap(), z);
    }
}
