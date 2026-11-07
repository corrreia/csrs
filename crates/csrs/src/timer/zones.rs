//! Zones: what a place on the map means to the timer.
//!
//! Two sources, both reduced to a [`ZoneKind`]:
//! - **the map's entities**, recognised by name ([`NamePatterns::classify`]):
//!   surf and bhop triggers (`map_start`, `s3_start`, `b1_end`), kz buttons
//!   and zones (`climb_startbutton`, `climb_bonus2_endzone`, `timer_startzone`).
//!   Triggers report `OnStartTouch` / `OnEndTouch`, buttons `OnPressed`;
//! - **boxes** an admin drew (two corners), saved per map in a [`ZoneFile`]
//!   and checked against player positions ([`kinds_at`] + [`changes`] give
//!   the enter/leave events; [`super::BoxTracker`] keeps the "before").

use serde::{Deserialize, Serialize};

use super::run::ZoneEvent;
use crate::entity::Vector;

// ---------------------------------------------------------------------------
// Tracks and kinds
// ---------------------------------------------------------------------------

/// Which course a run is on: the map itself, or one of its bonuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize)]
pub enum Track {
    /// The main course.
    #[default]
    Main,
    /// Bonus `n` (1..).
    Bonus(u32),
}

impl Track {
    /// Stable key for storage, events and the API: `main`, `b1`, `b2`...
    pub fn key(self) -> String {
        match self {
            Track::Main => "main".into(),
            Track::Bonus(n) => format!("b{n}"),
        }
    }

    /// From what a player or admin types: `main`, `m`, `map`, `0`, `b2`,
    /// `bonus2`, `2` (a bare number is a bonus).
    pub fn parse(s: &str) -> Option<Track> {
        let s = s.trim().to_ascii_lowercase();
        if matches!(s.as_str(), "" | "main" | "m" | "map" | "0") {
            return Some(Track::Main);
        }
        let digits = s.strip_prefix("bonus").or_else(|| s.strip_prefix('b')).unwrap_or(&s);
        digits.trim_start_matches('_').parse::<u32>().ok().filter(|n| *n > 0).map(Track::Bonus)
    }

    /// The course number kz uses: 0 for the main course, n for bonus n.
    pub fn course(self) -> u32 {
        match self {
            Track::Main => 0,
            Track::Bonus(n) => n,
        }
    }

    /// From a course number (0 = main).
    pub fn from_course(n: u32) -> Track {
        if n == 0 { Track::Main } else { Track::Bonus(n) }
    }

    /// The start zone of this track.
    pub fn start(self) -> ZoneKind {
        ZoneKind::Start(self)
    }

    /// The end zone of this track.
    pub fn end(self) -> ZoneKind {
        ZoneKind::End(self)
    }
}

/// What a zone does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ZoneKind {
    /// Standing in it resets the run; leaving it (or pressing a start button)
    /// starts the timer.
    Start(Track),
    /// Entering it (or pressing an end button) finishes a run on that track.
    End(Track),
    /// The start of stage n of the main course (n >= 2; stage 1 starts at the
    /// main start).
    Stage(u32),
    /// Split n on a linear course (counted once per run).
    Checkpoint(u32),
}

/// The zone kinds of the zone file (`kind` values), as admins type them.
pub const KINDS: [&str; 6] = ["start", "end", "stage", "checkpoint", "bonus_start", "bonus_end"];

impl ZoneKind {
    /// From a zone file's (or a command's) `kind` + `number`: `start` / `end`
    /// (number 0: main, n: bonus n; also `s`, `e`, `finish`, `stop`),
    /// `bonus_start` / `bonus_end` (n >= 1), `stage` (1 is the main start),
    /// `checkpoint` / `cp` (n >= 1).
    pub fn from_parts(kind: &str, number: u32) -> Option<ZoneKind> {
        Some(match kind.trim().to_ascii_lowercase().as_str() {
            "start" | "s" => ZoneKind::Start(Track::from_course(number)),
            "end" | "e" | "finish" | "stop" => ZoneKind::End(Track::from_course(number)),
            "stage" if number == 1 => ZoneKind::Start(Track::Main),
            "stage" if number > 1 => ZoneKind::Stage(number),
            "checkpoint" | "cp" if number > 0 => ZoneKind::Checkpoint(number),
            "bonus_start" | "bonusstart" if number > 0 => ZoneKind::Start(Track::Bonus(number)),
            "bonus_end" | "bonusend" if number > 0 => ZoneKind::End(Track::Bonus(number)),
            _ => return None,
        })
    }

    /// The zone file's `kind` + `number` (inverse of [`ZoneKind::from_parts`]).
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

    /// The track the zone belongs to (stages and checkpoints: none).
    pub fn track(self) -> Option<Track> {
        match self {
            ZoneKind::Start(t) | ZoneKind::End(t) => Some(t),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Entity names
// ---------------------------------------------------------------------------

/// Map entity name patterns per zone kind. Matching ignores case; in a
/// pattern, `#` stands for a number (one or more digits) and `*` for any text
/// (also none). A bonus pattern without `#` means bonus 1.
///
/// The defaults cover the names surf, bhop and kz maps use (the conventions
/// SurfTimer, SharpTimer, KZTimer and GOKZ read): `map_start`, `s2_start`,
/// `b1_end`, `map_cp3`, `timer_startzone`, `climb_startbutton`,
/// `climb_bonus2_endbutton`...
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamePatterns {
    /// Main start.
    pub start: Vec<String>,
    /// Main end.
    pub end: Vec<String>,
    /// Stage starts (`#` = the stage; 1 is the main start).
    pub stage: Vec<String>,
    /// Checkpoint splits (`#` = the checkpoint).
    pub checkpoint: Vec<String>,
    /// Bonus starts (`#` = the bonus).
    pub bonus_start: Vec<String>,
    /// Bonus ends (`#` = the bonus).
    pub bonus_end: Vec<String>,
}

/// Default main start names (comma-separated, as in a setting).
pub const DEFAULT_START: &str = "map_start,timer_startzone,zone_start,start_zone,map_startzone,climb_start*,*timer_start*";
/// Default main end names.
pub const DEFAULT_END: &str = "map_end,timer_endzone,zone_end,end_zone,map_endzone,climb_end*,*timer_end*,*stop_timer*";
/// Default stage start names.
pub const DEFAULT_STAGE: &str = "s#_start,stage#_start,stage_#_start,timer_stage#_startzone";
/// Default checkpoint names.
pub const DEFAULT_CHECKPOINT: &str = "map_cp#,map_checkpoint#,checkpoint#,cp#";
/// Default bonus start names.
pub const DEFAULT_BONUS_START: &str =
    "b#_start,bonus#_start,bonus_#_start,timer_bonus#_start*,timer_bonus_#_start*,climb_bonus#_start*,climb_bonus_#_start*,climb_b#_start*,climb_bonus_start*";
/// Default bonus end names.
pub const DEFAULT_BONUS_END: &str =
    "b#_end,bonus#_end,bonus_#_end,timer_bonus#_end*,timer_bonus_#_end*,climb_bonus#_end*,climb_bonus_#_end*,climb_b#_end*,climb_bonus_end*";

impl Default for NamePatterns {
    fn default() -> Self {
        NamePatterns::from_lists(DEFAULT_START, DEFAULT_END, DEFAULT_STAGE, DEFAULT_CHECKPOINT, DEFAULT_BONUS_START, DEFAULT_BONUS_END)
    }
}

fn list(s: &str) -> Vec<String> {
    s.split(',').map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect()
}

impl NamePatterns {
    /// From comma-separated lists (what fits in a setting or console variable).
    pub fn from_lists(start: &str, end: &str, stage: &str, checkpoint: &str, bonus_start: &str, bonus_end: &str) -> NamePatterns {
        NamePatterns { start: list(start), end: list(end), stage: list(stage), checkpoint: list(checkpoint), bonus_start: list(bonus_start), bonus_end: list(bonus_end) }
    }

    /// The zone an entity named `name` stands for, if any. Numbered kinds are
    /// tried first (bonus starts and ends, stages, checkpoints), then the main
    /// start and end, so a broad main pattern never takes a bonus name. The
    /// first list that matches decides (a bonus 0 is no zone).
    pub fn classify(&self, name: &str) -> Option<ZoneKind> {
        if name.is_empty() {
            return None;
        }
        let name = name.to_ascii_lowercase();
        let first = |pats: &[String]| pats.iter().find_map(|p| match_pattern(p, &name));
        if let Some(n) = first(&self.bonus_start) {
            return Some(n.unwrap_or(1)).filter(|n| *n > 0).map(|n| ZoneKind::Start(Track::Bonus(n)));
        }
        if let Some(n) = first(&self.bonus_end) {
            return Some(n.unwrap_or(1)).filter(|n| *n > 0).map(|n| ZoneKind::End(Track::Bonus(n)));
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
        if first(&self.start).is_some() {
            return Some(ZoneKind::Start(Track::Main));
        }
        if first(&self.end).is_some() {
            return Some(ZoneKind::End(Track::Main));
        }
        None
    }
}

/// Matches `name` (lowercase) against `pattern` (`#`: one or more digits,
/// `*`: any text). `Some(None)`: matched without a number; `Some(Some(n))`:
/// matched, the first `#` read n; `None`: no match.
pub fn match_pattern(pattern: &str, name: &str) -> Option<Option<u32>> {
    glob(pattern.as_bytes(), name.as_bytes())
}

fn glob(p: &[u8], s: &[u8]) -> Option<Option<u32>> {
    match p.first() {
        None => s.is_empty().then_some(None),
        Some(b'*') => (0..=s.len()).find_map(|i| glob(&p[1..], &s[i..])),
        Some(b'#') => {
            let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
            // Longest number first: `b#_start` never reads `b12` as 1.
            (1..=digits).rev().find_map(|k| {
                // The first `#` gives the number; later ones only have to match.
                glob(&p[1..], &s[k..])?;
                let n = std::str::from_utf8(&s[..k]).ok()?.parse::<u32>().ok()?;
                Some(Some(n))
            })
        }
        Some(c) => (s.first() == Some(c)).then(|| glob(&p[1..], &s[1..])).flatten(),
    }
}

// ---------------------------------------------------------------------------
// Boxes
// ---------------------------------------------------------------------------

/// `Vector` as a `[x, y, z]` array in files (`min = [0.0, 0.0, 8.0]`).
pub(crate) mod as_array {
    use crate::entity::Vector;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &Vector, s: S) -> Result<S::Ok, S::Error> {
        [v.x, v.y, v.z].serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vector, D::Error> {
        let a = <[f32; 3]>::deserialize(d)?;
        Ok(Vector::new(a[0], a[1], a[2]))
    }
}

/// An axis-aligned box in world units.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Aabb {
    /// Lowest corner.
    #[serde(with = "as_array")]
    pub min: Vector,
    /// Highest corner.
    #[serde(with = "as_array")]
    pub max: Vector,
}

impl Aabb {
    /// The box between two opposite corners (any order).
    pub fn new(a: Vector, b: Vector) -> Aabb {
        Aabb { min: Vector::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z)), max: Vector::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z)) }
    }

    /// The box an admin means by two corners picked standing on the floor:
    /// from just below the lower corner's feet up to `height` above the
    /// higher one.
    pub fn from_corners(a: Vector, b: Vector, height: f32) -> Aabb {
        let mut bx = Aabb::new(a, b);
        bx.min.z -= 2.0;
        bx.max.z += height.max(1.0);
        bx
    }

    /// Whether `p` (a player's feet) is inside, edges included.
    pub fn contains(&self, p: Vector) -> bool {
        (self.min.x..=self.max.x).contains(&p.x) && (self.min.y..=self.max.y).contains(&p.y) && (self.min.z..=self.max.z).contains(&p.z)
    }

    /// The middle of the box.
    pub fn center(&self) -> Vector {
        Vector::new((self.min.x + self.max.x) / 2.0, (self.min.y + self.max.y) / 2.0, (self.min.z + self.max.z) / 2.0)
    }

    /// Where to put a player without tracing: the middle of the box's floor.
    pub fn floor_center(&self) -> Vector {
        let c = self.center();
        Vector::new(c.x, c.y, self.min.z + 2.0)
    }

    /// Width x depth x height, rounded to whole units.
    pub fn size(&self) -> [i32; 3] {
        [(self.max.x - self.min.x).round() as i32, (self.max.y - self.min.y).round() as i32, (self.max.z - self.min.z).round() as i32]
    }
}

/// The kinds of the boxes that contain `p` (each kind once, in box order).
pub fn kinds_at(boxes: &[(ZoneKind, Aabb)], p: Vector) -> Vec<ZoneKind> {
    let mut out: Vec<ZoneKind> = Vec::new();
    for (k, b) in boxes {
        if b.contains(p) && !out.contains(k) {
            out.push(*k);
        }
    }
    out
}

/// The events between the zones a player was in and is in now: leaving
/// first, so going from a start box into a touching stage box starts the run
/// and then splits.
pub fn changes(before: &[ZoneKind], now: &[ZoneKind]) -> Vec<ZoneEvent> {
    let left = before.iter().filter(|k| !now.contains(k)).map(|k| ZoneEvent::Leave(*k));
    let entered = now.iter().filter(|k| !before.contains(k)).map(|k| ZoneEvent::Enter(*k));
    left.chain(entered).collect()
}

/// Number of stages a set of zones gives (1 when there are none).
pub fn stage_count<'a>(kinds: impl IntoIterator<Item = &'a ZoneKind>) -> u32 {
    kinds.into_iter().filter_map(|k| if let ZoneKind::Stage(n) = k { Some(*n) } else { None }).max().unwrap_or(1)
}

/// Bonus numbers that have a start (sorted, unique).
pub fn bonuses<'a>(kinds: impl IntoIterator<Item = &'a ZoneKind>) -> Vec<u32> {
    let mut v: Vec<u32> = kinds.into_iter().filter_map(|k| if let ZoneKind::Start(Track::Bonus(n)) = k { Some(*n) } else { None }).collect();
    v.sort_unstable();
    v.dedup();
    v
}

// ---------------------------------------------------------------------------
// Zones the map's entities give
// ---------------------------------------------------------------------------

/// How an entity zone reports players.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ZoneSource {
    /// A trigger (`trigger_multiple`): `OnStartTouch` = enter, `OnEndTouch` = leave.
    #[default]
    Trigger,
    /// A button (`func_button`, kz `climb_startbutton`): `OnPressed` = press.
    Button,
}

/// A zone the map itself provides (found by [`super::game::scan`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityZone {
    /// The entity's name (`targetname`).
    pub name: String,
    /// What the name says it is.
    pub kind: ZoneKind,
    /// Trigger or button.
    #[serde(default)]
    pub source: ZoneSource,
    /// World bounds, when the entity has a collision box.
    #[serde(default)]
    pub bounds: Option<Aabb>,
}

// ---------------------------------------------------------------------------
// The per-map zone file
// ---------------------------------------------------------------------------

/// A box an admin drew (`[[zone]]` in the zone file).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BoxZone {
    /// One of [`KINDS`].
    pub kind: String,
    /// Stage, checkpoint or bonus number (0 for the main start and end).
    pub number: u32,
    /// Lowest corner.
    #[serde(with = "as_array")]
    pub min: Vector,
    /// Highest corner.
    #[serde(with = "as_array")]
    pub max: Vector,
}

impl BoxZone {
    /// A box of `kind`.
    pub fn new(kind: ZoneKind, bx: Aabb) -> BoxZone {
        let (k, n) = kind.parts();
        BoxZone { kind: k.into(), number: n, min: bx.min, max: bx.max }
    }

    /// Its kind (None: a kind this version doesn't know; such boxes are kept but ignored).
    pub fn kind(&self) -> Option<ZoneKind> {
        ZoneKind::from_parts(&self.kind, self.number)
    }

    /// Its box.
    pub fn aabb(&self) -> Aabb {
        Aabb::new(self.min, self.max)
    }
}

/// A saved place to put players for a track (`!r`, `!b 2`), `[[start]]` in the file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StartPos {
    /// [`Track::key`].
    pub track: String,
    /// Feet position.
    #[serde(with = "as_array")]
    pub pos: Vector,
    /// View angles.
    #[serde(with = "as_array")]
    pub ang: Vector,
}

/// `zones/<map>.toml` in the plugin's files: an admin's boxes and start
/// positions for one map.
///
/// ```toml
/// # Zones of surf_beginner
/// use_map_triggers = true          # optional
///
/// [[start]]
/// track = "main"
/// pos = [0.0, 0.0, 64.0]
/// ang = [0.0, 90.0, 0.0]
///
/// [[zone]]
/// kind = "end"                     # start, end, stage, checkpoint, bonus_start, bonus_end
/// number = 0
/// min = [100.0, 0.0, 0.0]
/// max = [200.0, 50.0, 128.0]
/// ```
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneFile {
    /// Use the map's own zone entities (triggers and buttons) too. Unset:
    /// yes (if the server-wide setting says so), unless this file draws its
    /// own main start.
    pub use_map_triggers: Option<bool>,
    /// Saved start positions.
    #[serde(rename = "start")]
    pub starts: Vec<StartPos>,
    /// Drawn boxes.
    #[serde(rename = "zone")]
    pub zones: Vec<BoxZone>,
}

/// The zone files' folder in the plugin's files.
pub const ZONES_FOLDER: &str = "zones";

impl crate::mapfile::MapFile for ZoneFile {
    fn from_toml(text: &str, _map: &str) -> Result<ZoneFile, String> {
        ZoneFile::parse(text)
    }
}

impl ZoneFile {
    /// Reads the TOML text of a zone file.
    pub fn parse(text: &str) -> Result<ZoneFile, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// The TOML text, `header` as leading `#` comments.
    pub fn to_toml(&self, header: &str) -> Result<String, String> {
        crate::mapfile::to_toml(self, header)
    }

    /// The file's name in the plugin's files: `zones/<safe map>.toml`.
    pub fn path(map: &str) -> String {
        crate::mapfile::file_name(ZONES_FOLDER, map)
    }

    /// Whether the map's entity zones count, given the server-wide setting.
    pub fn entities_enabled(&self, setting: bool) -> bool {
        self.use_map_triggers.unwrap_or(setting && !self.zones.iter().any(|z| z.kind() == Some(ZoneKind::Start(Track::Main))))
    }

    /// The boxes with a known kind, in file order.
    pub fn boxes(&self) -> Vec<(ZoneKind, Aabb)> {
        self.zones.iter().filter_map(|z| Some((z.kind()?, z.aabb()))).collect()
    }

    /// Draws (or redraws) the box of `kind`: one box per kind. True if it
    /// replaced one.
    pub fn set_box(&mut self, kind: ZoneKind, bx: Aabb) -> bool {
        let replaced = self.remove_box(kind);
        self.zones.push(BoxZone::new(kind, bx));
        replaced
    }

    /// Removes the box(es) of `kind`. True if there was one.
    pub fn remove_box(&mut self, kind: ZoneKind) -> bool {
        let n = self.zones.len();
        self.zones.retain(|z| z.kind() != Some(kind));
        n != self.zones.len()
    }

    /// The saved start of a track.
    pub fn start_pos(&self, track: Track) -> Option<&StartPos> {
        let key = track.key();
        self.starts.iter().find(|s| s.track == key)
    }

    /// Saves (or replaces) the start of a track.
    pub fn set_start(&mut self, track: Track, pos: Vector, ang: Vector) {
        let key = track.key();
        self.starts.retain(|s| s.track != key);
        self.starts.push(StartPos { track: key, pos, ang });
    }

    /// Forgets the start of a track. True if there was one.
    pub fn remove_start(&mut self, track: Track) -> bool {
        let key = track.key();
        let n = self.starts.len();
        self.starts.retain(|s| s.track != key);
        n != self.starts.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, z: f32) -> Vector {
        Vector::new(x, y, z)
    }

    fn all(n: f32) -> Vector {
        v(n, n, n)
    }

    #[test]
    fn patterns() {
        assert_eq!(match_pattern("map_start", "map_start"), Some(None));
        assert_eq!(match_pattern("s#_start", "s12_start"), Some(Some(12)));
        assert_eq!(match_pattern("s#_start", "s_start"), None);
        assert_eq!(match_pattern("s#_start", "sx1_start"), None);
        assert_eq!(match_pattern("cp#", "cp3"), Some(Some(3)));
        assert_eq!(match_pattern("cp#", "cp3a"), None);
        assert_eq!(match_pattern("climb_start*", "climb_startbutton"), Some(None));
        assert_eq!(match_pattern("climb_start*", "climb_start"), Some(None));
        assert_eq!(match_pattern("*timer_start*", "bob2_timer_start"), Some(None));
        assert_eq!(match_pattern("climb_bonus#_start*", "climb_bonus12_startzone"), Some(Some(12)));
        assert_eq!(match_pattern("*_#_*", "a_7_b"), Some(Some(7)));
        assert_eq!(match_pattern("*", ""), Some(None));
    }

    #[test]
    fn surf_names() {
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
    fn kz_names() {
        let p = NamePatterns::default();
        let start = |n| Some(ZoneKind::Start(Track::from_course(n)));
        let end = |n| Some(ZoneKind::End(Track::from_course(n)));
        assert_eq!(p.classify("climb_startbutton"), start(0));
        assert_eq!(p.classify("climb_endbutton"), end(0));
        assert_eq!(p.classify("climb_bonus1_startbutton"), start(1));
        assert_eq!(p.classify("climb_bonus12_endbutton"), end(12));
        assert_eq!(p.classify("timer_startzone"), start(0));
        assert_eq!(p.classify("timer_endzone"), end(0));
        assert_eq!(p.classify("timer_bonus_2_startzone"), start(2));
        assert_eq!(p.classify("climb_b3_endbutton"), end(3));
        assert_eq!(p.classify("Climb_StartZone"), start(0));
        assert_eq!(p.classify("stop_timer_button"), end(0));
        assert_eq!(p.classify("climb_bonus_startbutton"), start(1), "a lone bonus is bonus 1");
        assert_eq!(p.classify("bob2_timer_start"), start(0), "b inside a word is not a bonus");
        assert_eq!(p.classify("door_start"), None);
        assert_eq!(p.classify("trigger_hurt"), None);
        assert_eq!(p.classify("climb_teleport"), None);
    }

    #[test]
    fn tracks_and_kinds() {
        assert_eq!(Track::parse("main"), Some(Track::Main));
        assert_eq!(Track::parse(""), Some(Track::Main));
        assert_eq!(Track::parse("b2"), Some(Track::Bonus(2)));
        assert_eq!(Track::parse("Bonus3"), Some(Track::Bonus(3)));
        assert_eq!(Track::parse("bonus_3"), Some(Track::Bonus(3)));
        assert_eq!(Track::parse("4"), Some(Track::Bonus(4)));
        assert_eq!(Track::parse("x"), None);
        assert_eq!(Track::Bonus(2).key(), "b2");
        assert_eq!(Track::from_course(0), Track::Main);
        assert_eq!(Track::Bonus(5).course(), 5);
        for k in KINDS {
            let kind = ZoneKind::from_parts(k, 2).unwrap();
            assert_eq!(ZoneKind::from_parts(kind.parts().0, kind.parts().1), Some(kind));
        }
        assert_eq!(ZoneKind::from_parts("stage", 1), Some(ZoneKind::Start(Track::Main)));
        assert_eq!(ZoneKind::from_parts("start", 0), Some(ZoneKind::Start(Track::Main)));
        assert_eq!(ZoneKind::from_parts("finish", 2), Some(ZoneKind::End(Track::Bonus(2))), "kz: end of course 2");
        assert_eq!(ZoneKind::from_parts("bonus_start", 0), None);
        assert_eq!(ZoneKind::Stage(3).track(), None);
        assert_eq!(Track::Bonus(1).end().track(), Some(Track::Bonus(1)));
    }

    #[test]
    fn boxes_and_changes() {
        let b = Aabb::from_corners(v(100.0, 0.0, 10.0), v(0.0, 50.0, 12.0), 100.0);
        assert_eq!(b.min, v(0.0, 0.0, 8.0));
        assert_eq!(b.max, v(100.0, 50.0, 112.0));
        assert!(b.contains(v(50.0, 25.0, 10.0)));
        assert!(!b.contains(v(50.0, 25.0, 200.0)));
        assert_eq!(b.floor_center(), v(50.0, 25.0, 10.0));
        assert_eq!(b.size(), [100, 50, 104]);
        let start = ZoneKind::Start(Track::Main);
        let stage = ZoneKind::Stage(2);
        let boxes = [(start, b), (stage, Aabb::new(v(90.0, 0.0, 0.0), v(300.0, 50.0, 100.0))), (start, b)];
        assert_eq!(kinds_at(&boxes, v(50.0, 25.0, 10.0)), vec![start], "each kind once");
        assert_eq!(kinds_at(&boxes, v(95.0, 25.0, 10.0)), vec![start, stage]);
        assert_eq!(changes(&[start], &[stage]), vec![ZoneEvent::Leave(start), ZoneEvent::Enter(stage)], "leaving first");
        assert_eq!(changes(&[start, stage], &[start, stage]), vec![]);
        assert_eq!(changes(&[], &[start]), vec![ZoneEvent::Enter(start)]);
    }

    #[test]
    fn zone_file_round_trips() {
        let mut f = ZoneFile::default();
        assert!(f.entities_enabled(true));
        assert!(!f.entities_enabled(false));
        f.set_box(ZoneKind::Start(Track::Main), Aabb::new(all(0.0), all(10.0)));
        f.set_box(ZoneKind::Stage(2), Aabb::new(all(20.0), all(30.0)));
        assert!(!f.set_box(ZoneKind::Start(Track::Bonus(1)), Aabb::new(all(40.0), all(50.0))));
        assert!(f.set_box(ZoneKind::Stage(2), Aabb::new(all(21.0), all(30.0))), "one box per kind");
        assert_eq!(f.zones.len(), 3);
        f.set_start(Track::Main, v(1.0, 2.0, 3.0), v(0.0, 90.0, 0.0));
        f.set_start(Track::Main, v(4.0, 5.0, 6.0), v(0.0, 90.0, 0.0));
        assert_eq!(f.starts.len(), 1);
        assert!(!f.entities_enabled(true), "a drawn start replaces the map's entities");
        let text = f.to_toml("Zones for surf_test").unwrap();
        assert!(text.starts_with("# Zones for surf_test\n"));
        assert!(text.contains("min = [21.0, 21.0, 21.0]"), "corners are arrays: {text}");
        let back = ZoneFile::parse(&text).unwrap();
        assert_eq!(back, f);
        assert_eq!(back.start_pos(Track::Main).unwrap().pos, v(4.0, 5.0, 6.0));
        let kinds: Vec<ZoneKind> = back.boxes().into_iter().map(|b| b.0).collect();
        assert_eq!(stage_count(&kinds), 2);
        assert_eq!(bonuses(&kinds), vec![1]);
        assert_eq!(ZoneFile::parse("").unwrap(), ZoneFile::default());
        assert!(ZoneFile::parse("zone = 3").is_err());
        let mut f = back;
        assert!(f.remove_box(ZoneKind::Stage(2)));
        assert!(!f.remove_box(ZoneKind::Stage(2)));
        assert!(f.remove_start(Track::Main));
        assert_eq!(ZoneFile::path("workshop/1/Surf_X"), "zones/surf_x.toml");
    }

    #[test]
    fn reads_files_written_before() {
        // The surf plugin's zone files, as they were written.
        let text = "use_map_triggers = false\n[[start]]\ntrack = \"b1\"\npos = [1.0, 2.0, 3.0]\nang = [0.0, 0.0, 0.0]\n\n[[zone]]\nkind = \"bonus_end\"\nnumber = 1\nmin = [0.0, 0.0, 0.0]\nmax = [1.0, 1.0, 1.0]\n";
        let f = ZoneFile::parse(text).unwrap();
        assert_eq!(f.use_map_triggers, Some(false));
        assert_eq!(f.start_pos(Track::Bonus(1)).unwrap().pos, v(1.0, 2.0, 3.0));
        assert_eq!(f.boxes(), vec![(ZoneKind::End(Track::Bonus(1)), Aabb::new(all(0.0), all(1.0)))]);
    }
}
