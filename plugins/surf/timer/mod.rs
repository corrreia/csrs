//! The timer layer: everything a movement mode with timed runs needs (surf,
//! kz, bhop), with no dependence on the rest of this plugin, so it can move
//! into a shared library plugin as it is.
//!
//! - [`zones`]: tracks, zone kinds, trigger-name patterns, boxes and the
//!   per-map zone file (`zones/<map>.toml`).
//! - [`run`]: a player's run as a state machine (zone events in, effects out).
//! - [`records`]: personal bests, map records and stage records per map and
//!   track, persisted in a store.
//! - [`format`]: times, differences and speeds as text.
//! - [`game`]: the game glue (trigger activators, bounds, positions, teleports).
//! - [`MapZones`] (here): the zones of the current map from both sources, and
//!   [`BoxTracker`]: enter/leave events from player positions.
//!
//! What it does not do: text in a language, chat, HUD, settings. The plugin
//! using it decides those.

pub mod format;
pub mod game;
pub mod records;
pub mod run;
pub mod zones;

use std::collections::HashMap;

use run::ZoneEvent;
use zones::{Aabb, NamePatterns, Track, ZoneFile, ZoneKind};

/// The zones of one map: the admin's file plus the map's own triggers.
#[derive(Debug, Clone, Default)]
pub struct MapZones {
    pub map: String,
    pub file: ZoneFile,
    /// The file's boxes with a known kind (same order as `file.zones` minus unknown kinds).
    pub boxes: Vec<(ZoneKind, Aabb)>,
    /// The map's triggers that are zones (filled by [`MapZones::scan`]).
    pub triggers: Vec<game::TriggerZone>,
    /// Whether trigger outputs count on this map.
    pub triggers_on: bool,
    /// The triggers were looked for (the map's entities exist).
    pub scanned: bool,
    /// The file could not be read (shown to admins; the map works without boxes).
    pub error: Option<String>,
}

impl MapZones {
    /// The zone file of `map` from `files` (none: no boxes). `use_triggers` is
    /// the server-wide setting.
    pub fn load(files: &csrs::Files, map: &str, use_triggers: bool) -> MapZones {
        let (file, error) = match files.read_string(&ZoneFile::path(map)) {
            Ok(Some(text)) => match ZoneFile::parse(&text) {
                Ok(f) => (f, None),
                Err(e) => (ZoneFile::default(), Some(e)),
            },
            Ok(None) => (ZoneFile::default(), None),
            Err(e) => (ZoneFile::default(), Some(e.message().to_string())),
        };
        MapZones::from_file(map, file, use_triggers, error)
    }

    pub fn from_file(map: &str, file: ZoneFile, use_triggers: bool, error: Option<String>) -> MapZones {
        let boxes = file.boxes();
        let triggers_on = file.triggers_enabled(use_triggers);
        MapZones { map: map.into(), file, boxes, triggers: Vec::new(), triggers_on, scanned: false, error }
    }

    /// Re-derives the boxes after `file` changed (an admin edit), keeping the scan.
    pub fn refresh(&mut self, use_triggers: bool) {
        self.boxes = self.file.boxes();
        self.triggers_on = self.file.triggers_enabled(use_triggers);
    }

    /// Writes the file back (`header` becomes its leading comment).
    pub fn save(&self, files: &csrs::Files, header: &str) -> csrs::Result<()> {
        files.write(&ZoneFile::path(&self.map), self.file.to_toml(header))
    }

    /// Looks for the map's trigger zones (needs the map's entities: not at map start itself).
    pub fn scan(&mut self, ctx: &csrs::Ctx, patterns: &NamePatterns) {
        self.triggers = game::scan_triggers(ctx, patterns);
        self.scanned = true;
    }

    /// Every zone kind in use.
    pub fn kinds(&self) -> Vec<ZoneKind> {
        let mut v: Vec<ZoneKind> = self.boxes.iter().map(|b| b.0).collect();
        if self.triggers_on {
            v.extend(self.triggers.iter().map(|t| t.kind));
        }
        v
    }

    pub fn stage_count(&self) -> u32 {
        zones::stage_count(&self.kinds())
    }

    pub fn bonuses(&self) -> Vec<u32> {
        zones::bonuses(&self.kinds())
    }

    /// Whether the map has a start and an end for a track.
    pub fn has_track(&self, track: Track) -> bool {
        let k = self.kinds();
        k.contains(&ZoneKind::Start(track)) && k.contains(&ZoneKind::End(track))
    }

    /// Bounds of the zone of `kind`: a drawn box first, else a trigger.
    pub fn bounds(&self, kind: ZoneKind) -> Option<Aabb> {
        self.boxes.iter().find(|b| b.0 == kind).map(|b| b.1).or_else(|| {
            if !self.triggers_on {
                return None;
            }
            self.triggers.iter().find(|t| t.kind == kind).and_then(|t| t.bounds)
        })
    }

    /// A saved start position for a track, else none (see [`MapZones::spot`]).
    pub fn saved_start(&self, track: Track) -> Option<([f32; 3], [f32; 3])> {
        self.file.start_pos(track).map(|s| (s.pos, s.ang))
    }

    /// Where to put a player for a zone: the saved start (start zones), else
    /// the floor in the middle of the zone.
    pub fn spot(&self, kind: ZoneKind) -> Option<([f32; 3], Option<[f32; 3]>)> {
        if let ZoneKind::Start(t) = kind
            && let Some((pos, ang)) = self.saved_start(t)
        {
            return Some((pos, Some(ang)));
        }
        self.bounds(kind).map(|b| (game::floor_spot(&b), None))
    }
}

/// Turns player positions into zone events for drawn boxes.
#[derive(Debug, Default)]
pub struct BoxTracker {
    inside: HashMap<i32, Vec<usize>>,
}

impl BoxTracker {
    /// The events for `slot` now at `pos` (None: dead or gone, leaves everything).
    pub fn update(&mut self, slot: i32, pos: Option<[f32; 3]>, boxes: &[(ZoneKind, Aabb)]) -> Vec<ZoneEvent> {
        let aabbs: Vec<Aabb> = boxes.iter().map(|b| b.1).collect();
        let now = pos.map(|p| zones::inside(&aabbs, p)).unwrap_or_default();
        let before = self.inside.remove(&slot).unwrap_or_default();
        let (entered, left) = zones::diff(&before, &now);
        if !now.is_empty() {
            self.inside.insert(slot, now);
        }
        // Leaving first: going from a start box into a touching stage box starts, then splits.
        let kind = |i: usize| boxes.get(i).map(|b| b.0);
        left.into_iter().filter_map(kind).map(ZoneEvent::Leave).chain(entered.into_iter().filter_map(kind).map(ZoneEvent::Enter)).collect()
    }

    /// Forgets a player (disconnect, or the boxes changed).
    pub fn forget(&mut self, slot: i32) {
        self.inside.remove(&slot);
    }

    pub fn clear(&mut self) {
        self.inside.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zones::BoxZone;

    #[test]
    fn tracker_events() {
        let start = (ZoneKind::Start(Track::Main), Aabb::new([0.0; 3], [10.0; 3]));
        let end = (ZoneKind::End(Track::Main), Aabb::new([20.0; 3], [30.0; 3]));
        let boxes = [start, end];
        let mut t = BoxTracker::default();
        assert_eq!(t.update(1, Some([5.0; 3]), &boxes), vec![ZoneEvent::Enter(start.0)]);
        assert_eq!(t.update(1, Some([6.0; 3]), &boxes), vec![]);
        assert_eq!(t.update(1, Some([15.0; 3]), &boxes), vec![ZoneEvent::Leave(start.0)]);
        assert_eq!(t.update(1, Some([25.0; 3]), &boxes), vec![ZoneEvent::Enter(end.0)]);
        assert_eq!(t.update(2, Some([25.0; 3]), &boxes), vec![ZoneEvent::Enter(end.0)], "players are separate");
        assert_eq!(t.update(1, None, &boxes), vec![ZoneEvent::Leave(end.0)]);
        t.forget(2);
        assert_eq!(t.update(2, Some([25.0; 3]), &boxes), vec![ZoneEvent::Enter(end.0)]);
    }

    #[test]
    fn map_zones_from_a_file() {
        let mut f = ZoneFile::default();
        f.zones.push(BoxZone::new(ZoneKind::End(Track::Main), Aabb::new([0.0; 3], [10.0; 3])));
        f.zones.push(BoxZone { kind: "nonsense".into(), ..BoxZone::default() });
        let mut z = MapZones::from_file("surf_x", f, true, None);
        assert!(z.triggers_on, "only an end drawn: the map's start trigger still counts");
        assert_eq!(z.boxes.len(), 1);
        assert_eq!(z.bounds(ZoneKind::End(Track::Main)).unwrap().max, [10.0; 3]);
        assert_eq!(z.bounds(ZoneKind::Start(Track::Main)), None);
        assert!(!z.has_track(Track::Main));
        z.triggers.push(game::TriggerZone { name: "map_start".into(), kind: ZoneKind::Start(Track::Main), bounds: Some(Aabb::new([50.0; 3], [60.0; 3])) });
        z.triggers.push(game::TriggerZone { name: "s3_start".into(), kind: ZoneKind::Stage(3), bounds: None });
        assert!(z.has_track(Track::Main));
        assert_eq!(z.stage_count(), 3);
        assert_eq!(z.bounds(ZoneKind::Start(Track::Main)).unwrap().min, [50.0; 3]);
        z.file.set_start(Track::Main, [1.0; 3], [2.0; 3]);
        assert_eq!(z.spot(ZoneKind::Start(Track::Main)), Some(([1.0; 3], Some([2.0; 3]))));
        z.file.use_map_triggers = Some(false);
        z.refresh(true);
        assert!(!z.triggers_on);
        assert_eq!(z.stage_count(), 1);
    }
}
