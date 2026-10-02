//! Zones: what a place on the map means to the timer.
//!
//! Two sources, both reduced to [`ZoneKind`]:
//! - **map triggers**, recognised by entity name ([`NamePatterns::classify`]:
//!   `map_start`, `s3_start`, `b1_end`...), reported by `OnStartTouch` /
//!   `OnEndTouch` outputs;
//! - **boxes** an admin drew (two corners), saved per map in a [`ZoneFile`]
//!   and checked against player positions every few ticks ([`inside`] +
//!   [`diff`] give the enter/leave events).

use serde::{Deserialize, Serialize};

/// Which course a run is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub enum Track {
    #[default]
    Main,
    Bonus(u32),
}

impl Track {
    /// Stable key for storage and the API: `main`, `b1`, `b2`...
    pub fn key(self) -> String {
        match self {
            Track::Main => "main".into(),
            Track::Bonus(n) => format!("b{n}"),
        }
    }

    /// `main`, `m`, `0`, `b2`, `bonus2`, `2` (a bare number is a bonus).
    pub fn parse(s: &str) -> Option<Track> {
        let s = s.trim().to_ascii_lowercase();
        match s.as_str() {
            "" | "main" | "m" | "map" | "0" => return Some(Track::Main),
            _ => {}
        }
        let digits = s.strip_prefix("bonus").or_else(|| s.strip_prefix('b')).unwrap_or(&s);
        digits.parse::<u32>().ok().filter(|n| *n > 0).map(Track::Bonus)
    }
}

/// What a zone does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ZoneKind {
    /// Standing in it resets the run; leaving it starts the timer.
    Start(Track),
    /// Entering it finishes a run on that track.
    End(Track),
    /// The start of stage n (n >= 2; stage 1 starts at the main start).
    Stage(u32),
    /// A split on a linear course.
    Checkpoint(u32),
}

impl ZoneKind {
    /// From the zone file's `kind` + `number`.
    pub fn from_parts(kind: &str, number: u32) -> Option<ZoneKind> {
        Some(match kind.trim().to_ascii_lowercase().as_str() {
            "start" => Track::Main.start(),
            "end" => ZoneKind::End(Track::Main),
            "stage" if number == 1 => ZoneKind::Start(Track::Main),
            "stage" if number > 1 => ZoneKind::Stage(number),
            "checkpoint" | "cp" if number > 0 => ZoneKind::Checkpoint(number),
            "bonus_start" | "bonusstart" if number > 0 => ZoneKind::Start(Track::Bonus(number)),
            "bonus_end" | "bonusend" if number > 0 => ZoneKind::End(Track::Bonus(number)),
            _ => return None,
        })
    }

    /// The zone file's `kind` + `number`.
    pub fn parts(self) -> (&'static str, u32) {
        match self {
            ZoneKind::Start(Track::Main) => ("start", 0),
            ZoneKind::End(Track::Main) => ("end", 0),
            ZoneKind::Start(Track::Bonus(n)) => ("bonus_start", n),
            ZoneKind::End(Track::Bonus(n)) => ("bonus_end", n),
            ZoneKind::Stage(n) => ("stage", n),
            ZoneKind::Checkpoint(n) => ("checkpoint", n),
        }
    }
}

impl Track {
    pub fn start(self) -> ZoneKind {
        ZoneKind::Start(self)
    }
}

/// The zone kinds an admin can draw (`kind` values of the zone file).
pub const KINDS: [&str; 6] = ["start", "end", "stage", "checkpoint", "bonus_start", "bonus_end"];

// ---------------------------------------------------------------------------
// Trigger names
// ---------------------------------------------------------------------------

/// Trigger name patterns per zone kind. `#` stands for a number; matching
/// ignores case. Defaults follow the names surf, bhop and kz maps use (the
/// conventions SurfTimer and SharpTimer read).
#[derive(Debug, Clone, PartialEq)]
pub struct NamePatterns {
    pub start: Vec<String>,
    pub end: Vec<String>,
    pub stage: Vec<String>,
    pub checkpoint: Vec<String>,
    pub bonus_start: Vec<String>,
    pub bonus_end: Vec<String>,
}

pub const DEFAULT_START: &str = "map_start,timer_startzone,zone_start,start_zone,map_startzone";
pub const DEFAULT_END: &str = "map_end,timer_endzone,zone_end,end_zone,map_endzone";
pub const DEFAULT_STAGE: &str = "s#_start,stage#_start,stage_#_start,timer_stage#_startzone";
pub const DEFAULT_CHECKPOINT: &str = "map_cp#,map_checkpoint#,checkpoint#,cp#";
pub const DEFAULT_BONUS_START: &str = "b#_start,bonus#_start,bonus_#_start,timer_bonus#_startzone";
pub const DEFAULT_BONUS_END: &str = "b#_end,bonus#_end,bonus_#_end,timer_bonus#_endzone";

impl Default for NamePatterns {
    fn default() -> Self {
        NamePatterns::from_lists(DEFAULT_START, DEFAULT_END, DEFAULT_STAGE, DEFAULT_CHECKPOINT, DEFAULT_BONUS_START, DEFAULT_BONUS_END)
    }
}

fn list(s: &str) -> Vec<String> {
    s.split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect()
}

impl NamePatterns {
    /// From comma-separated lists (what fits in a console variable).
    pub fn from_lists(start: &str, end: &str, stage: &str, checkpoint: &str, bonus_start: &str, bonus_end: &str) -> NamePatterns {
        NamePatterns { start: list(start), end: list(end), stage: list(stage), checkpoint: list(checkpoint), bonus_start: list(bonus_start), bonus_end: list(bonus_end) }
    }

    /// The zone a trigger named `name` stands for, if any. Stage 1's start is
    /// the main start.
    pub fn classify(&self, name: &str) -> Option<ZoneKind> {
        if name.is_empty() {
            return None;
        }
        let name = name.to_ascii_lowercase();
        let first = |pats: &[String]| pats.iter().find_map(|p| match_pattern(p, &name));
        if first(&self.start).is_some() {
            return Some(ZoneKind::Start(Track::Main));
        }
        if first(&self.end).is_some() {
            return Some(ZoneKind::End(Track::Main));
        }
        if let Some(n) = first(&self.bonus_start) {
            return n.filter(|n| *n > 0).map(|n| ZoneKind::Start(Track::Bonus(n)));
        }
        if let Some(n) = first(&self.bonus_end) {
            return n.filter(|n| *n > 0).map(|n| ZoneKind::End(Track::Bonus(n)));
        }
        if let Some(n) = first(&self.stage) {
            return match n {
                Some(1) => Some(ZoneKind::Start(Track::Main)),
                Some(n) if n > 1 => Some(ZoneKind::Stage(n)),
                _ => None,
            };
        }
        if let Some(n) = first(&self.checkpoint) {
            return n.filter(|n| *n > 0).map(ZoneKind::Checkpoint);
        }
        None
    }
}

/// Matches `name` (lowercase) against `pattern`, where one `#` stands for one
/// or more digits. `Some(None)`: matched, no number; `Some(Some(n))`: matched
/// with number n; `None`: no match.
pub fn match_pattern(pattern: &str, name: &str) -> Option<Option<u32>> {
    match pattern.split_once('#') {
        None => (pattern == name).then_some(None),
        Some((pre, post)) => {
            let mid = name.strip_prefix(pre)?.strip_suffix(post)?;
            if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            mid.parse::<u32>().ok().map(Some)
        }
    }
}

// ---------------------------------------------------------------------------
// Boxes
// ---------------------------------------------------------------------------

/// An axis-aligned box in world units.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Aabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Aabb {
    pub fn new(a: [f32; 3], b: [f32; 3]) -> Aabb {
        Aabb { min: [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])], max: [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])] }
    }

    /// The box an admin means by two corners picked standing on the floor:
    /// from the lower corner's feet up to `height` above the higher one.
    pub fn from_corners(a: [f32; 3], b: [f32; 3], height: f32) -> Aabb {
        let mut bx = Aabb::new(a, b);
        bx.min[2] -= 2.0;
        bx.max[2] += height.max(1.0);
        bx
    }

    pub fn contains(&self, p: [f32; 3]) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }

    pub fn center(&self) -> [f32; 3] {
        [(self.min[0] + self.max[0]) / 2.0, (self.min[1] + self.max[1]) / 2.0, (self.min[2] + self.max[2]) / 2.0]
    }

    /// Where to put a player: the middle of the floor of the box.
    pub fn floor_center(&self) -> [f32; 3] {
        let c = self.center();
        [c[0], c[1], self.min[2] + 2.0]
    }

    /// Width x depth x height, rounded.
    pub fn size(&self) -> [i32; 3] {
        [(self.max[0] - self.min[0]).round() as i32, (self.max[1] - self.min[1]).round() as i32, (self.max[2] - self.min[2]).round() as i32]
    }
}

/// Indices of the boxes that contain `p`.
pub fn inside(boxes: &[Aabb], p: [f32; 3]) -> Vec<usize> {
    boxes.iter().enumerate().filter(|(_, b)| b.contains(p)).map(|(i, _)| i).collect()
}

/// (entered, left) between two `inside` results.
pub fn diff(before: &[usize], now: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let entered = now.iter().filter(|i| !before.contains(i)).copied().collect();
    let left = before.iter().filter(|i| !now.contains(i)).copied().collect();
    (entered, left)
}

// ---------------------------------------------------------------------------
// The per-map zone file
// ---------------------------------------------------------------------------

/// A box an admin drew.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxZone {
    /// One of [`KINDS`].
    pub kind: String,
    /// Stage, checkpoint or bonus number (0 for start/end).
    pub number: u32,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl BoxZone {
    pub fn new(kind: ZoneKind, bx: Aabb) -> BoxZone {
        let (k, n) = kind.parts();
        BoxZone { kind: k.into(), number: n, min: bx.min, max: bx.max }
    }
    pub fn kind(&self) -> Option<ZoneKind> {
        ZoneKind::from_parts(&self.kind, self.number)
    }
    pub fn aabb(&self) -> Aabb {
        Aabb::new(self.min, self.max)
    }
}

/// A saved place to put players for a track (`!r`, `!b`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StartPos {
    /// [`Track::key`].
    pub track: String,
    pub pos: [f32; 3],
    pub ang: [f32; 3],
}

/// `zones/<map>.toml`: an admin's zones and start positions for one map.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneFile {
    /// Use the map's own trigger zones too. Unset: yes, unless this file
    /// draws its own main start.
    pub use_map_triggers: Option<bool>,
    #[serde(rename = "start")]
    pub starts: Vec<StartPos>,
    #[serde(rename = "zone")]
    pub zones: Vec<BoxZone>,
}

impl ZoneFile {
    pub fn parse(text: &str) -> Result<ZoneFile, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_toml(&self, header: &str) -> String {
        let body = toml::to_string(self).unwrap_or_default();
        let head: String = header.lines().map(|l| format!("# {l}\n")).collect();
        format!("{head}{body}")
    }

    /// The file's name in the plugin's data folder.
    pub fn path(map: &str) -> String {
        format!("zones/{}.toml", safe_map(map))
    }

    /// Whether map triggers count, given the server-wide setting.
    pub fn triggers_enabled(&self, setting: bool) -> bool {
        self.use_map_triggers.unwrap_or(setting && !self.zones.iter().any(|z| z.kind() == Some(ZoneKind::Start(Track::Main))))
    }

    /// The boxes with a known kind, in file order.
    pub fn boxes(&self) -> Vec<(ZoneKind, Aabb)> {
        self.zones.iter().filter_map(|z| Some((z.kind()?, z.aabb()))).collect()
    }

    pub fn start_pos(&self, track: Track) -> Option<&StartPos> {
        let key = track.key();
        self.starts.iter().find(|s| s.track == key)
    }

    pub fn set_start(&mut self, track: Track, pos: [f32; 3], ang: [f32; 3]) {
        let key = track.key();
        self.starts.retain(|s| s.track != key);
        self.starts.push(StartPos { track: key, pos, ang });
    }
}

/// A map name usable as a file name (workshop maps can carry a path).
pub fn safe_map(map: &str) -> String {
    let base = map.rsplit(['/', '\\']).next().unwrap_or(map);
    let s: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

/// Number of stages a set of zones gives (1 when there are none).
pub fn stage_count<'a>(kinds: impl IntoIterator<Item = &'a ZoneKind>) -> u32 {
    kinds.into_iter().filter_map(|k| if let ZoneKind::Stage(n) = k { Some(*n) } else { None }).max().unwrap_or(1)
}

/// Bonus numbers present (sorted, unique).
pub fn bonuses<'a>(kinds: impl IntoIterator<Item = &'a ZoneKind>) -> Vec<u32> {
    let mut v: Vec<u32> = kinds.into_iter().filter_map(|k| if let ZoneKind::Start(Track::Bonus(n)) = k { Some(*n) } else { None }).collect();
    v.sort_unstable();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert_eq!(match_pattern("map_start", "map_start"), Some(None));
        assert_eq!(match_pattern("s#_start", "s12_start"), Some(Some(12)));
        assert_eq!(match_pattern("s#_start", "s_start"), None);
        assert_eq!(match_pattern("s#_start", "sx1_start"), None);
        assert_eq!(match_pattern("cp#", "cp3"), Some(Some(3)));
        assert_eq!(match_pattern("cp#", "cp3a"), None);
    }

    #[test]
    fn classifies_trigger_names() {
        let p = NamePatterns::default();
        assert_eq!(p.classify("map_start"), Some(ZoneKind::Start(Track::Main)));
        assert_eq!(p.classify("MAP_END"), Some(ZoneKind::End(Track::Main)));
        assert_eq!(p.classify("s1_start"), Some(ZoneKind::Start(Track::Main)));
        assert_eq!(p.classify("stage4_start"), Some(ZoneKind::Stage(4)));
        assert_eq!(p.classify("b2_start"), Some(ZoneKind::Start(Track::Bonus(2))));
        assert_eq!(p.classify("bonus1_end"), Some(ZoneKind::End(Track::Bonus(1))));
        assert_eq!(p.classify("map_cp7"), Some(ZoneKind::Checkpoint(7)));
        assert_eq!(p.classify("b0_start"), None);
        assert_eq!(p.classify("trigger_push_1"), None);
        assert_eq!(p.classify(""), None);
        let custom = NamePatterns::from_lists("go", "done", "", "", "", "");
        assert_eq!(custom.classify("go"), Some(ZoneKind::Start(Track::Main)));
        assert_eq!(custom.classify("map_start"), None);
    }

    #[test]
    fn tracks() {
        assert_eq!(Track::parse("main"), Some(Track::Main));
        assert_eq!(Track::parse(""), Some(Track::Main));
        assert_eq!(Track::parse("b2"), Some(Track::Bonus(2)));
        assert_eq!(Track::parse("Bonus3"), Some(Track::Bonus(3)));
        assert_eq!(Track::parse("4"), Some(Track::Bonus(4)));
        assert_eq!(Track::parse("x"), None);
        assert_eq!(Track::Bonus(2).key(), "b2");
        for k in KINDS {
            let kind = ZoneKind::from_parts(k, 2).unwrap();
            assert_eq!(ZoneKind::from_parts(kind.parts().0, kind.parts().1), Some(kind));
        }
        assert_eq!(ZoneKind::from_parts("stage", 1), Some(ZoneKind::Start(Track::Main)));
        assert_eq!(ZoneKind::from_parts("bonus_start", 0), None);
    }

    #[test]
    fn boxes_and_diffs() {
        let b = Aabb::from_corners([100.0, 0.0, 10.0], [0.0, 50.0, 12.0], 100.0);
        assert_eq!(b.min, [0.0, 0.0, 8.0]);
        assert_eq!(b.max, [100.0, 50.0, 112.0]);
        assert!(b.contains([50.0, 25.0, 10.0]));
        assert!(!b.contains([50.0, 25.0, 200.0]));
        assert_eq!(b.floor_center(), [50.0, 25.0, 10.0]);
        let other = Aabb::new([200.0, 0.0, 0.0], [300.0, 50.0, 100.0]);
        assert_eq!(inside(&[b, other], [50.0, 25.0, 10.0]), vec![0]);
        assert_eq!(diff(&[0], &[1]), (vec![1], vec![0]));
        assert_eq!(diff(&[0, 1], &[0, 1]), (vec![], vec![]));
    }

    #[test]
    fn zone_file_round_trips() {
        let mut f = ZoneFile::default();
        assert!(f.triggers_enabled(true));
        assert!(!f.triggers_enabled(false));
        f.zones.push(BoxZone::new(ZoneKind::Start(Track::Main), Aabb::new([0.0; 3], [10.0; 3])));
        f.zones.push(BoxZone::new(ZoneKind::Stage(2), Aabb::new([20.0; 3], [30.0; 3])));
        f.zones.push(BoxZone::new(ZoneKind::Start(Track::Bonus(1)), Aabb::new([40.0; 3], [50.0; 3])));
        f.set_start(Track::Main, [1.0, 2.0, 3.0], [0.0, 90.0, 0.0]);
        f.set_start(Track::Main, [4.0, 5.0, 6.0], [0.0, 90.0, 0.0]);
        assert_eq!(f.starts.len(), 1);
        assert!(!f.triggers_enabled(true), "a drawn start replaces the map's triggers");
        let text = f.to_toml("Zones for surf_test");
        assert!(text.starts_with("# Zones for surf_test\n"));
        let back = ZoneFile::parse(&text).unwrap();
        assert_eq!(back, f);
        assert_eq!(back.start_pos(Track::Main).unwrap().pos, [4.0, 5.0, 6.0]);
        let kinds: Vec<ZoneKind> = back.boxes().into_iter().map(|b| b.0).collect();
        assert_eq!(stage_count(&kinds), 2);
        assert_eq!(bonuses(&kinds), vec![1]);
        assert_eq!(ZoneFile::parse("").unwrap(), ZoneFile::default());
        assert!(ZoneFile::parse("zone = 3").is_err());
    }

    #[test]
    fn map_file_names() {
        assert_eq!(safe_map("surf_beginner"), "surf_beginner");
        assert_eq!(safe_map("workshop/3070/Surf_Kitsune"), "surf_kitsune");
        assert_eq!(safe_map("a b.c"), "a_b_c");
        assert_eq!(ZoneFile::path("surf_x"), "zones/surf_x.toml");
    }
}
