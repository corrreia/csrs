//! Start and end zones.
//!
//! Two sources: the map's own entities, recognised by name ([`classify`]: climb
//! maps name their buttons `climb_startbutton` / `climb_endbutton`, bonus `N`
//! `climb_bonusN_startbutton`, and timer triggers `timer_startzone` /
//! `timer_endzone`), and boxes an admin draws for maps without them
//! ([`MapZones`], stored per map). [`changes`] turns "zones I'm in now" into
//! entered/left events, the same way for both.

use csrs::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ZoneKind {
    Start,
    End,
}

impl ZoneKind {
    pub fn key(self) -> &'static str {
        match self {
            ZoneKind::Start => "start",
            ZoneKind::End => "end",
        }
    }

    pub fn parse(s: &str) -> Option<ZoneKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "start" | "s" => Some(ZoneKind::Start),
            "end" | "e" | "finish" | "stop" => Some(ZoneKind::End),
            _ => None,
        }
    }
}

/// A zone of a course: (kind, course). Course 0 is the main course.
pub type ZoneId = (ZoneKind, u32);

/// What a map entity's name says it is: `Some((kind, course))` for timer
/// buttons and zones, `None` for anything else.
///
/// The name must say it is a timer part (`climb`, `timer`, `button` or `zone`
/// in it) and which end (`start`, or `end` / `stop` / `finish`); `bonusN` (or
/// `bN_`) picks the course.
pub fn classify(name: &str) -> Option<ZoneId> {
    let n = name.trim().to_ascii_lowercase();
    if n.is_empty() || !["climb", "timer", "button", "zone"].iter().any(|w| n.contains(w)) {
        return None;
    }
    let kind = if n.contains("start") {
        ZoneKind::Start
    } else if n.contains("end") || n.contains("stop") || n.contains("finish") {
        ZoneKind::End
    } else {
        return None;
    };
    Some((kind, course_number(&n)))
}

/// `bonus2` / `bonus_2` / `b2_` -> 2; otherwise 0.
fn course_number(n: &str) -> u32 {
    let digits_after = |at: usize| -> Option<u32> {
        let rest = n[at..].trim_start_matches('_');
        let d: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        d.parse().ok()
    };
    if let Some(i) = n.find("bonus") {
        return digits_after(i + 5).unwrap_or(1);
    }
    // `b1_start...`, `climb_b2_startbutton`
    for (i, _) in n.match_indices('b') {
        let before_ok = i == 0 || n.as_bytes()[i - 1] == b'_';
        if before_ok
            && let Some(num) = digits_after(i + 1)
            && n[i + 1..].trim_start_matches(|c: char| c.is_ascii_digit()).starts_with('_')
        {
            return num;
        }
    }
    0
}

/// An axis-aligned box drawn by an admin.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ZoneBox {
    pub kind: ZoneKind,
    pub course: u32,
    pub min: Vector,
    pub max: Vector,
}

impl ZoneBox {
    /// The box between two corners, at least `min_height` tall (corners are
    /// usually marked standing on the floor, so it reaches up from there).
    pub fn from_corners(kind: ZoneKind, course: u32, a: Vector, b: Vector, min_height: f32) -> ZoneBox {
        let min = Vector::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z));
        let mut max = Vector::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z));
        max.z = max.z.max(min.z + min_height);
        ZoneBox { kind, course, min, max }
    }

    pub fn id(&self) -> ZoneId {
        (self.kind, self.course)
    }

    /// True if a player standing at `feet` is in it.
    pub fn contains(&self, feet: Vector) -> bool {
        (self.min.x..=self.max.x).contains(&feet.x) && (self.min.y..=self.max.y).contains(&feet.y) && (self.min.z..=self.max.z).contains(&feet.z)
    }

    /// Where to put a player: the middle of the floor.
    pub fn floor_center(&self) -> Vector {
        Vector::new((self.min.x + self.max.x) / 2.0, (self.min.y + self.max.y) / 2.0, self.min.z + 1.0)
    }

    /// Width x depth x height, in units.
    pub fn size(&self) -> Vector {
        Vector::new(self.max.x - self.min.x, self.max.y - self.min.y, self.max.z - self.min.z)
    }
}

/// The admin-drawn zones of one map (one box per kind and course).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapZones {
    pub zones: Vec<ZoneBox>,
}

impl MapZones {
    /// Adds or replaces the zone with the same kind and course.
    pub fn set(&mut self, z: ZoneBox) {
        self.zones.retain(|o| o.id() != z.id());
        self.zones.push(z);
        self.zones.sort_by_key(|z| (z.course, z.kind));
    }

    /// Removes a zone. True if there was one.
    pub fn remove(&mut self, id: ZoneId) -> bool {
        let before = self.zones.len();
        self.zones.retain(|z| z.id() != id);
        self.zones.len() != before
    }

    pub fn get(&self, id: ZoneId) -> Option<&ZoneBox> {
        self.zones.iter().find(|z| z.id() == id)
    }

    /// Every zone a player standing at `feet` is in.
    pub fn at(&self, feet: Vector) -> Vec<ZoneId> {
        self.zones.iter().filter(|z| z.contains(feet)).map(ZoneBox::id).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.zones.is_empty()
    }
}

/// Zones entered and left between two samples.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub entered: Vec<ZoneId>,
    pub left: Vec<ZoneId>,
}

pub fn changes(before: &[ZoneId], now: &[ZoneId]) -> Changes {
    Changes {
        entered: now.iter().filter(|z| !before.contains(z)).copied().collect(),
        left: before.iter().filter(|z| !now.contains(z)).copied().collect(),
    }
}

/// Store key of a map's zones (`<prefix><map>`).
fn key(prefix: &str, map: &str) -> String {
    format!("{prefix}{}", map.to_ascii_lowercase())
}

/// A map's zones from the plugin's persistent store.
pub fn load(ctx: &Ctx, prefix: &str, map: &str) -> MapZones {
    ctx.store().get(&key(prefix, map)).unwrap_or_default()
}

pub fn save(ctx: &Ctx, prefix: &str, map: &str, zones: &MapZones) -> Result<()> {
    if zones.is_empty() {
        ctx.store().remove(&key(prefix, map));
        return Ok(());
    }
    ctx.store().set(&key(prefix, map), zones)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_climb_maps() {
        use ZoneKind::*;
        assert_eq!(classify("climb_startbutton"), Some((Start, 0)));
        assert_eq!(classify("climb_endbutton"), Some((End, 0)));
        assert_eq!(classify("climb_bonus1_startbutton"), Some((Start, 1)));
        assert_eq!(classify("climb_bonus12_endbutton"), Some((End, 12)));
        assert_eq!(classify("timer_startzone"), Some((Start, 0)));
        assert_eq!(classify("timer_endzone"), Some((End, 0)));
        assert_eq!(classify("timer_bonus_2_startzone"), Some((Start, 2)));
        assert_eq!(classify("climb_b3_endbutton"), Some((End, 3)));
        assert_eq!(classify("Climb_StartZone"), Some((Start, 0)));
        assert_eq!(classify("stop_timer_button"), Some((End, 0)));
        assert_eq!(classify("climb_bonus_startbutton"), Some((Start, 1)), "a lone bonus is bonus 1");
        // Not timer parts.
        assert_eq!(classify("door_start"), None);
        assert_eq!(classify("trigger_hurt"), None);
        assert_eq!(classify("climb_teleport"), None);
        assert_eq!(classify(""), None);
        // "b" inside a word is not a bonus number.
        assert_eq!(classify("bob2_timer_start"), Some((Start, 0)));
    }

    #[test]
    fn boxes() {
        let z = ZoneBox::from_corners(ZoneKind::Start, 0, Vector::new(100.0, 0.0, 10.0), Vector::new(0.0, 50.0, 10.0), 72.0);
        assert_eq!(z.min, Vector::new(0.0, 0.0, 10.0));
        assert_eq!(z.max, Vector::new(100.0, 50.0, 82.0));
        assert!(z.contains(Vector::new(50.0, 25.0, 10.0)));
        assert!(z.contains(Vector::new(50.0, 25.0, 60.0)), "jumping inside");
        assert!(!z.contains(Vector::new(50.0, 25.0, 100.0)));
        assert!(!z.contains(Vector::new(-1.0, 25.0, 10.0)));
        assert_eq!(z.floor_center(), Vector::new(50.0, 25.0, 11.0));
        assert_eq!(z.size(), Vector::new(100.0, 50.0, 72.0));
    }

    #[test]
    fn zone_sets() {
        let mut m = MapZones::default();
        let a = ZoneBox::from_corners(ZoneKind::End, 0, Vector::new(0.0, 0.0, 0.0), Vector::new(10.0, 10.0, 0.0), 72.0);
        let b = ZoneBox::from_corners(ZoneKind::Start, 0, Vector::new(100.0, 100.0, 0.0), Vector::new(110.0, 110.0, 0.0), 72.0);
        m.set(a);
        m.set(b);
        assert_eq!(m.zones[0].kind, ZoneKind::Start, "sorted: start first");
        let a2 = ZoneBox { max: Vector::new(20.0, 20.0, 72.0), ..a };
        m.set(a2);
        assert_eq!(m.zones.len(), 2, "replaced, not added");
        assert_eq!(m.get((ZoneKind::End, 0)), Some(&a2));
        assert_eq!(m.at(Vector::new(15.0, 15.0, 0.0)), vec![(ZoneKind::End, 0)]);
        assert!(m.at(Vector::new(50.0, 50.0, 0.0)).is_empty());
        assert!(m.remove((ZoneKind::End, 0)));
        assert!(!m.remove((ZoneKind::End, 0)));
    }

    #[test]
    fn entering_and_leaving() {
        let s = (ZoneKind::Start, 0);
        let e = (ZoneKind::End, 0);
        assert_eq!(changes(&[], &[s]), Changes { entered: vec![s], left: vec![] });
        assert_eq!(changes(&[s], &[s]), Changes::default());
        assert_eq!(changes(&[s], &[e]), Changes { entered: vec![e], left: vec![s] });
    }
}
