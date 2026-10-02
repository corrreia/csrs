//! Spawn points for every mode with its own spawns (deathmatch, retakes,
//! executes, arena, checkpoints...): one [`Spot`] type, a per-map file the
//! admin edits, the map's own spawn entities, and the ways modes pick one.
//!
//! - [`Spot`]: a position and view angles, with an optional team, a group (a
//!   bomb site, an arena number, a set name; any text) and free tags
//!   (`planter`, `awp`...). Nothing here knows what a group or a tag means:
//!   the plugin decides.
//! - [`SpawnFile`]: the spots of one map, kept as `<folder>/<map>.toml` in the
//!   plugin's data folder ([`load`], [`save`], [`save_in_background`];
//!   [`file_name`] makes Workshop map names safe). [`load_as`] / [`save`] also
//!   take any serde type, for plugins that keep spots inside their own data.
//! - [`map_spawns`] / [`team_spawns`] / [`dm_spawns`]: the map's own spawn
//!   entities; [`capture`] / [`teleport`]: from and onto a player.
//! - Picking (pure, unit tested): [`nearest`], [`assign`] / [`distribute`]
//!   (players over spots, no doubling up while there are enough), [`pick`]
//!   (away from enemies, optionally out of their sight: [`line_of_sight`]),
//!   [`cluster`] / [`pair_clusters`] (arenas from spawn groups).
//! - [`Markers`] / [`show_markers`]: beams on spots, for an editor.
//!
//! ```toml
//! # data/<plugin>/spawns/de_dust2.toml
//! map = "de_dust2"
//!
//! [[spawn]]
//! id = 1
//! team = "t"          # t, ct or any (left out: any)
//! group = "A"         # left out: none
//! tags = ["planter"]  # left out: none
//! x = -1520.0
//! y = 2600.5
//! z = 1.0
//! pitch = 0.0
//! yaw = 90.0
//! ```
//!
//! ```ignore
//! use csrs::spawns::{self, Spot, SpotTeam};
//!
//! let mut f = spawns::load(&ctx.files(), "spawns", &ctx.map_name())?;
//! let spot = spawns::capture(player).ok_or("you must be alive")?.level();
//! f.add(spot.with_team(SpotTeam::T).with_group("A"));
//! spawns::save_in_background(ctx, "spawns", &f.map, &f, "Spawns, made in game", "spawns_save_failed")?;
//!
//! let mut rng = csrs::rng::Rng::from_time();
//! for (p, spot) in spawns::distribute(&ts, &f.of("A", Some(Team::Terrorist)), &mut rng) {
//!     spawns::teleport(p, &spot);
//! }
//! ```

use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::entity::{Entity, Team, Vector};
use crate::files::Files;
use crate::rng::Rng;
use crate::schema::{CBaseEntity, CBeam, Color, EntityClass, SpawnPoint};
use crate::{Ctx, Player};

/// The Terrorists' spawn entity class.
pub const T_CLASS: &str = "info_player_terrorist";
/// The Counter-Terrorists' spawn entity class.
pub const CT_CLASS: &str = "info_player_counterterrorist";
/// The deathmatch spawn entity class (official maps have them for the DM mode).
pub const DM_CLASS: &str = "info_deathmatch_spawn";
/// Eye height of a standing player above their feet (units).
pub const EYE_HEIGHT: f32 = 64.0;
/// Chest height of a standing player above their feet (units), what
/// [`line_of_sight`] aims at.
pub const CHEST_HEIGHT: f32 = 48.0;

// ---------------------------------------------------------------------------
// Spots
// ---------------------------------------------------------------------------

/// Which team a spot is for. Written `t`, `ct` or `any` (any case) in files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SpotTeam {
    /// Both teams (and the default).
    #[default]
    Any,
    /// The Terrorists.
    T,
    /// The Counter-Terrorists.
    Ct,
}

impl SpotTeam {
    /// `t`, `ct`, `any` (also `terrorist`, `counterterrorist`, `both`, and ""
    /// for any), in any case.
    pub fn parse(s: &str) -> Option<SpotTeam> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "any" | "both" | "all" => Some(SpotTeam::Any),
            "t" | "tt" | "terrorist" | "terrorists" => Some(SpotTeam::T),
            "ct" | "counterterrorist" | "counter-terrorist" | "counterterrorists" | "counter-terrorists" => Some(SpotTeam::Ct),
            _ => None,
        }
    }

    /// `"t"`, `"ct"` or `"any"`.
    pub fn as_str(self) -> &'static str {
        match self {
            SpotTeam::Any => "any",
            SpotTeam::T => "t",
            SpotTeam::Ct => "ct",
        }
    }

    /// The spot team of a game team (spectators and none: any).
    pub fn of(team: Team) -> SpotTeam {
        match team {
            Team::Terrorist => SpotTeam::T,
            Team::CounterTerrorist => SpotTeam::Ct,
            _ => SpotTeam::Any,
        }
    }

    /// Whether someone of `team` may use it: its own team, or any.
    pub fn fits(self, team: Team) -> bool {
        match self {
            SpotTeam::Any => true,
            SpotTeam::T => team == Team::Terrorist,
            SpotTeam::Ct => team == Team::CounterTerrorist,
        }
    }
}

impl Serialize for SpotTeam {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for SpotTeam {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<SpotTeam, D::Error> {
        let s = String::deserialize(d)?;
        SpotTeam::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("team '{s}': t, ct or any")))
    }
}

/// A place to stand and the way to face there, with what it is for.
///
/// Serialised flat (`id`, `team`, `group`, `tags`, `x`, `y`, `z`, `pitch`,
/// `yaw`, `roll`; empty ones left out). Reading also takes `pos = [x, y, z]`
/// / `ang = [pitch, yaw, roll]` (arrays or `{x, y, z}` tables), so older
/// files of the bundled plugins still load.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawSpot", into = "RawSpot")]
pub struct Spot {
    /// Number in its [`SpawnFile`] (0 = not in one; [`SpawnFile::add`] gives one).
    pub id: u32,
    /// Who may use it.
    pub team: SpotTeam,
    /// A bomb site, an arena, a set... ("" = none).
    pub group: String,
    /// Free labels ("planter").
    pub tags: Vec<String>,
    /// Where the feet go.
    pub pos: Vector,
    /// View angles: pitch, yaw, roll (degrees).
    pub ang: Vector,
}

impl Spot {
    /// A spot for any team, in no group, without tags.
    pub fn new(pos: Vector, ang: Vector) -> Spot {
        Spot { pos, ang, ..Default::default() }
    }

    /// A spot facing `yaw` (level: no pitch, no roll).
    pub fn facing(pos: Vector, yaw: f32) -> Spot {
        Spot::new(pos, Vector::new(0.0, yaw, 0.0))
    }

    /// The same spot for `team`.
    pub fn with_team(mut self, team: SpotTeam) -> Spot {
        self.team = team;
        self
    }

    /// The same spot in `group`.
    pub fn with_group(mut self, group: impl Into<String>) -> Spot {
        self.group = group.into();
        self
    }

    /// The same spot with one more tag (kept once).
    pub fn with_tag(mut self, tag: impl Into<String>) -> Spot {
        let tag = tag.into();
        if !self.has_tag(&tag) {
            self.tags.push(tag);
        }
        self
    }

    /// The same spot looking straight ahead (pitch and roll 0, yaw kept): what
    /// a spawn usually wants from [`capture`].
    pub fn level(mut self) -> Spot {
        self.ang = Vector::new(0.0, self.ang.y, 0.0);
        self
    }

    /// The direction it faces (degrees).
    pub fn yaw(&self) -> f32 {
        self.ang.y
    }

    /// Whether it has `tag` (any case).
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
    }

    /// Whether someone of `team` may use it (its team, or any).
    pub fn fits(&self, team: Team) -> bool {
        self.team.fits(team)
    }

    /// Whether it is in `group` (any case; "" = no group).
    pub fn in_group(&self, group: &str) -> bool {
        self.group.eq_ignore_ascii_case(group)
    }

    /// Distance to a point, in units.
    pub fn distance(&self, to: Vector) -> f32 {
        dist(self.pos, to)
    }

    /// Squared distance to a point (cheaper, for comparisons).
    pub fn distance2(&self, to: Vector) -> f32 {
        let (dx, dy, dz) = (self.pos.x - to.x, self.pos.y - to.y, self.pos.z - to.z);
        dx * dx + dy * dy + dz * dz
    }
}

/// Three numbers as `[a, b, c]` or `{ x, y, z }` (older file forms).
#[derive(Deserialize)]
#[serde(untagged)]
enum Xyz {
    Arr([f64; 3]),
    Obj { x: f64, y: f64, z: f64 },
}

impl Xyz {
    fn vector(&self) -> Vector {
        let (x, y, z) = match *self {
            Xyz::Arr([x, y, z]) => (x, y, z),
            Xyz::Obj { x, y, z } => (x, y, z),
        };
        Vector::new(x as f32, y as f32, z as f32)
    }
}

/// [`Spot`] as it is written. Numbers are f64 so files show `2600.1`, not
/// `2600.10009765625`.
#[derive(Serialize, Deserialize)]
struct RawSpot {
    #[serde(default, skip_serializing_if = "is_zero")]
    id: u32,
    #[serde(default, skip_serializing_if = "is_any")]
    team: SpotTeam,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    group: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    z: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pitch: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    yaw: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    roll: Option<f64>,
    #[serde(default, skip_serializing)]
    pos: Option<Xyz>,
    #[serde(default, skip_serializing)]
    ang: Option<Xyz>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_any(t: &SpotTeam) -> bool {
    *t == SpotTeam::Any
}

/// The f64 with the f32's shortest decimal form.
fn tidy(v: f32) -> f64 {
    format!("{v}").parse().unwrap_or(v as f64)
}

impl From<Spot> for RawSpot {
    fn from(s: Spot) -> RawSpot {
        RawSpot {
            id: s.id,
            team: s.team,
            group: s.group,
            tags: s.tags,
            x: Some(tidy(s.pos.x)),
            y: Some(tidy(s.pos.y)),
            z: Some(tidy(s.pos.z)),
            pitch: Some(tidy(s.ang.x)),
            yaw: Some(tidy(s.ang.y)),
            roll: (s.ang.z != 0.0).then(|| tidy(s.ang.z)),
            pos: None,
            ang: None,
        }
    }
}

impl TryFrom<RawSpot> for Spot {
    type Error = String;
    fn try_from(r: RawSpot) -> Result<Spot, String> {
        let pos = match (r.x, r.y, r.z, &r.pos) {
            (Some(x), Some(y), Some(z), _) => Vector::new(x as f32, y as f32, z as f32),
            (None, None, None, Some(p)) => p.vector(),
            _ => return Err("a spot needs x, y and z (or pos = [x, y, z])".into()),
        };
        let mut ang = r.ang.as_ref().map(Xyz::vector).unwrap_or_default();
        if let Some(p) = r.pitch {
            ang.x = p as f32;
        }
        if let Some(y) = r.yaw {
            ang.y = y as f32;
        }
        if let Some(z) = r.roll {
            ang.z = z as f32;
        }
        Ok(Spot { id: r.id, team: r.team, group: r.group, tags: r.tags, pos, ang })
    }
}

/// Straight-line distance between two points.
pub fn dist(a: Vector, b: Vector) -> f32 {
    Vector::new(a.x - b.x, a.y - b.y, a.z - b.z).length()
}

// ---------------------------------------------------------------------------
// The per-map file
// ---------------------------------------------------------------------------

/// The spots of one map: what [`load`] reads and [`save`] writes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SpawnFile {
    /// The map (set by [`load`]; kept in the file for whoever reads it).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub map: String,
    /// Every spot, in the order they were added.
    #[serde(default, rename = "spawn")]
    pub spawns: Vec<Spot>,
}

impl SpawnFile {
    /// An empty file for `map`.
    pub fn new(map: &str) -> SpawnFile {
        SpawnFile { map: map.to_string(), spawns: Vec::new() }
    }

    /// Reads a file's text. Spots without an id (hand-written) or with one
    /// already taken get a new one.
    pub fn parse(text: &str) -> Result<SpawnFile, String> {
        let mut f: SpawnFile = toml::from_str(text).map_err(|e| e.message().to_string())?;
        f.fix_ids();
        Ok(f)
    }

    fn fix_ids(&mut self) {
        let mut seen = BTreeSet::new();
        let mut next = self.spawns.iter().map(|s| s.id).max().unwrap_or(0);
        for s in &mut self.spawns {
            if s.id == 0 || !seen.insert(s.id) {
                next += 1;
                s.id = next;
                seen.insert(next);
            }
        }
    }

    /// The file's text, `header` as `#` comment lines at the top.
    pub fn to_toml(&self, header: &str) -> String {
        to_toml(self, header).unwrap_or_default()
    }

    /// Adds a spot with the next free id (ids are not reused while a higher
    /// one exists). Returns its id.
    pub fn add(&mut self, mut s: Spot) -> u32 {
        s.id = self.spawns.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let id = s.id;
        self.spawns.push(s);
        id
    }

    /// Removes spot `id`.
    pub fn remove(&mut self, id: u32) -> Option<Spot> {
        let i = self.spawns.iter().position(|s| s.id == id)?;
        Some(self.spawns.remove(i))
    }

    /// Spot `id`.
    pub fn get(&self, id: u32) -> Option<&Spot> {
        self.spawns.iter().find(|s| s.id == id)
    }

    /// Spot `id`, to change it.
    pub fn get_mut(&mut self, id: u32) -> Option<&mut Spot> {
        self.spawns.iter_mut().find(|s| s.id == id)
    }

    /// The spot closest to `pos` within `max_dist` units (the editor's "the
    /// one I stand on").
    pub fn nearest(&self, pos: Vector, max_dist: f32) -> Option<&Spot> {
        let (i, d) = nearest(&self.spawns, pos)?;
        (d <= max_dist).then(|| &self.spawns[i])
    }

    /// The spots of `group` (any case; "" = the ones without a group), for
    /// `team` (None = every team; a team also gets the `any` spots).
    pub fn of(&self, group: &str, team: Option<Team>) -> Vec<&Spot> {
        self.spawns.iter().filter(|s| s.in_group(group) && team.is_none_or(|t| s.fits(t))).collect()
    }

    /// The spots of every group that someone of `team` may use.
    pub fn for_team(&self, team: Team) -> Vec<&Spot> {
        self.spawns.iter().filter(|s| s.fits(team)).collect()
    }

    /// Every group name as saved, sorted, case-insensitive duplicates merged
    /// ("" included if some spots have no group).
    pub fn groups(&self) -> Vec<String> {
        let mut by_upper: BTreeMap<String, String> = BTreeMap::new();
        for s in &self.spawns {
            by_upper.entry(s.group.to_ascii_uppercase()).or_insert_with(|| s.group.clone());
        }
        by_upper.into_values().collect()
    }

    /// Removes every spot of `group`. Returns how many.
    pub fn remove_group(&mut self, group: &str) -> usize {
        let before = self.spawns.len();
        self.spawns.retain(|s| !s.in_group(group));
        before - self.spawns.len()
    }

    /// How many spots.
    pub fn len(&self) -> usize {
        self.spawns.len()
    }

    /// No spots at all.
    pub fn is_empty(&self) -> bool {
        self.spawns.is_empty()
    }
}

/// A map name usable as a file name: lower case, `a-z 0-9 _ -` kept, the
/// rest `_` (`workshop/123/De_X` -> `workshop_123_de_x`); "" -> `unknown`.
pub fn safe_map(map: &str) -> String {
    let s: String = map.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect();
    if s.is_empty() { "unknown".into() } else { s }
}

/// `<folder>/<safe map>.toml`, relative to the plugin's data folder (folder
/// "" = the data folder itself).
pub fn file_name(folder: &str, map: &str) -> String {
    let folder = folder.trim_matches('/');
    if folder.is_empty() { format!("{}.toml", safe_map(map)) } else { format!("{folder}/{}.toml", safe_map(map)) }
}

/// The spots saved for `map` (an empty file if there is none). The error
/// says what is wrong with a broken file; leave that file alone (don't save
/// over it) so the admin's work isn't lost. A small read: fine on the game
/// thread on map start or from an admin action, not per spawn (cache it).
pub fn load(files: &Files, folder: &str, map: &str) -> Result<SpawnFile, String> {
    let name = file_name(folder, map);
    let mut f = match files.read_string(&name) {
        Ok(None) => SpawnFile::default(),
        Ok(Some(text)) => SpawnFile::parse(&text).map_err(|e| format!("{name}: {e}"))?,
        Err(e) => return Err(format!("{name}: {}", e.message())),
    };
    f.map = map.to_string();
    Ok(f)
}

/// Any serde type kept per map in the same place (`T::default()` when there
/// is no file yet): for plugins whose map data holds spots among other
/// things (executes' scenarios).
pub fn load_as<T: DeserializeOwned + Default>(files: &Files, folder: &str, map: &str) -> Result<T, String> {
    let name = file_name(folder, map);
    match files.read_string(&name) {
        Ok(None) => Ok(T::default()),
        Ok(Some(text)) => toml::from_str(&text).map_err(|e| format!("{name}: {}", e.message())),
        Err(e) => Err(format!("{name}: {}", e.message())),
    }
}

/// The TOML text of `value`, `header` as `#` comment lines at the top.
pub fn to_toml<T: Serialize>(value: &T, header: &str) -> Result<String, String> {
    let mut out: String = header.lines().map(|l| format!("# {l}\n")).collect();
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&toml::to_string(value).map_err(|e| e.to_string())?);
    Ok(out)
}

/// Writes `value` (a [`SpawnFile`] or any serde type) as `map`'s file now,
/// atomically. Blocks on the disk: fine for a few dozen spots; bigger data
/// goes through [`save_in_background`].
pub fn save<T: Serialize>(files: &Files, folder: &str, map: &str, value: &T, header: &str) -> Result<(), String> {
    let name = file_name(folder, map);
    let text = to_toml(value, header)?;
    files.write(&name, text).map_err(|e| format!("{name}: {}", e.message()))
}

/// Like [`save`], but only the serialising happens now: the file is written
/// on a background thread. Saves of the same file land in order (a newer save
/// wins even if an older one's thread runs later). A failed write is posted
/// to `#[handler] fn <report>(ctx, why: String)` (`"<file>: <error>"`).
pub fn save_in_background<T: Serialize>(ctx: &Ctx, folder: &str, map: &str, value: &T, header: &str, report: &str) -> Result<(), String> {
    let name = file_name(folder, map);
    let text = to_toml(value, header)?;
    let files = ctx.files();
    let key = files.path(&name).map(|p| p.display().to_string()).map_err(|e| format!("{name}: {}", e.message()))?;
    let seq = begin_write(&key);
    let poster = ctx.poster();
    let report = report.to_string();
    ctx.spawn(move || {
        if let Some(Err(e)) = write_if_latest(&key, seq, || files.write(&name, text.as_bytes())) {
            let _ = poster.post(&report, &format!("{name}: {}", e.message()));
        }
    });
    Ok(())
}

/// Deletes `map`'s file. True if there was one.
pub fn delete(files: &Files, folder: &str, map: &str) -> Result<bool, String> {
    let name = file_name(folder, map);
    files.remove(&name).map_err(|e| format!("{name}: {}", e.message()))
}

/// Number of the newest background save of each file (by full path).
static LATEST: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
/// Held while a background save writes, so two never overlap.
static WRITING: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Registers a save of `key` (on the game thread: a short lock, no disk).
fn begin_write(key: &str) -> u64 {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    LATEST.lock().unwrap_or_else(|p| p.into_inner()).insert(key.to_string(), seq);
    seq
}

/// Runs `write` unless a newer save of `key` was registered (None then).
fn write_if_latest<R>(key: &str, seq: u64, write: impl FnOnce() -> R) -> Option<R> {
    let _writing = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let latest = LATEST.lock().unwrap_or_else(|p| p.into_inner()).get(key).copied();
    (latest == Some(seq)).then(write)
}

// ---------------------------------------------------------------------------
// Picking (pure)
// ---------------------------------------------------------------------------

/// Index of the spot closest to `pos`, and its distance.
pub fn nearest<S: Borrow<Spot>>(spots: &[S], pos: Vector) -> Option<(usize, f32)> {
    spots.iter().enumerate().map(|(i, s)| (i, s.borrow().distance(pos))).min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Mean position of some spots (the origin for none).
pub fn centroid<S: Borrow<Spot>>(spots: &[S]) -> Vector {
    if spots.is_empty() {
        return Vector::default();
    }
    let n = spots.len() as f32;
    let (mut x, mut y, mut z) = (0.0, 0.0, 0.0);
    for s in spots {
        let p = s.borrow().pos;
        x += p.x;
        y += p.y;
        z += p.z;
    }
    Vector::new(x / n, y / n, z / n)
}

/// A spot index for each of `players`, from `spots` of them: all different
/// while there are enough, then reused in the same random order. Empty if
/// there are no spots.
pub fn assign(players: usize, spots: usize, rng: &mut Rng) -> Vec<usize> {
    if spots == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..spots).collect();
    rng.shuffle(&mut order);
    (0..players).map(|i| order[i % spots]).collect()
}

/// Gives each key (a player, a steam id...) its own spot from `spots`, as
/// [`assign`] does. Empty if there are no spots.
pub fn distribute<K: Clone, S: Borrow<Spot>>(keys: &[K], spots: &[S], rng: &mut Rng) -> Vec<(K, Spot)> {
    keys.iter().cloned().zip(assign(keys.len(), spots.len(), rng)).map(|(k, i)| (k, spots[i].borrow().clone())).collect()
}

/// How [`pick`] chooses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickRule {
    /// Spots closer than this to an enemy are avoided.
    pub min_enemy_distance: f32,
    /// Spots closer than this to anyone count as taken.
    pub min_player_distance: f32,
    /// Spots tried (in random order) before falling back to the farthest one.
    pub max_attempts: usize,
}

impl Default for PickRule {
    /// 600 units from enemies, 64 from anyone, 64 tries.
    fn default() -> PickRule {
        PickRule { min_enemy_distance: 600.0, min_player_distance: 64.0, max_attempts: 64 }
    }
}

/// A spot for someone spawning: random among the free ones (nobody within
/// `min_player_distance`), at least `min_enemy_distance` from every enemy and
/// not `seen` by one. `seen(enemy_feet, spot_feet)` is a sight test
/// ([`line_of_sight`], or `|_, _| false` to skip it); it runs only on spots
/// far enough away. If none qualifies within `max_attempts`, the free spot
/// farthest from the enemies (any spot if all are taken). `everyone` are the
/// other living players' positions, enemies included.
pub fn pick<S: Borrow<Spot>>(spots: &[S], enemies: &[Vector], everyone: &[Vector], rule: &PickRule, seen: impl Fn(Vector, Vector) -> bool, rng: &mut Rng) -> Option<usize> {
    if spots.is_empty() {
        return None;
    }
    let pos = |i: usize| spots[i].borrow().pos;
    let mut order: Vec<usize> = (0..spots.len()).collect();
    rng.shuffle(&mut order);
    let free: Vec<usize> = order.iter().copied().filter(|&i| everyone.iter().all(|&o| dist(pos(i), o) >= rule.min_player_distance)).collect();
    let pool = if free.is_empty() { order } else { free };
    let closest_enemy = |i: usize| enemies.iter().map(|&e| dist(pos(i), e)).fold(f32::INFINITY, f32::min);
    for &i in pool.iter().take(rule.max_attempts.max(1)) {
        if closest_enemy(i) >= rule.min_enemy_distance && !enemies.iter().any(|&e| seen(e, pos(i))) {
            return Some(i);
        }
    }
    pool.iter().copied().max_by(|&a, &b| closest_enemy(a).total_cmp(&closest_enemy(b)))
}

/// Groups spots so that two closer than `max_gap` are in the same cluster
/// (single linkage: a chain of close spots is one cluster). Each cluster keeps
/// its spots in input order; clusters are ordered by their first spot.
pub fn cluster<S: Borrow<Spot>>(spots: &[S], max_gap: f32) -> Vec<Vec<Spot>> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let n = spots.len();
    let mut parent: Vec<usize> = (0..n).collect();
    for i in 0..n {
        for j in i + 1..n {
            if dist(spots[i].borrow().pos, spots[j].borrow().pos) <= max_gap {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<Spot>> = BTreeMap::new();
    for (i, s) in spots.iter().enumerate() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(s.borrow().clone());
    }
    // A root is the smallest index of its group: map order = first appearance.
    groups.into_values().collect()
}

/// Pairs clusters of `a` with clusters of `b`, one to one, closest centroids
/// first (greedy over all pair distances). Pairs farther apart than
/// `max_pair` (if > 0) are not made; leftover clusters are dropped. Returns
/// `(a cluster, b cluster)` in the order the pairs were made.
pub fn pair_clusters(a: Vec<Vec<Spot>>, b: Vec<Vec<Spot>>, max_pair: f32) -> Vec<(Vec<Spot>, Vec<Spot>)> {
    let ca: Vec<Vector> = a.iter().map(|c| centroid(c)).collect();
    let cb: Vec<Vector> = b.iter().map(|c| centroid(c)).collect();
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
    let mut a: Vec<Option<Vec<Spot>>> = a.into_iter().map(Some).collect();
    let mut b: Vec<Option<Vec<Spot>>> = b.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for (_, i, j) in cand {
        if a[i].is_some() && b[j].is_some() {
            out.push((a[i].take().unwrap_or_default(), b[j].take().unwrap_or_default()));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Game
// ---------------------------------------------------------------------------

/// Whether an enemy standing at `enemy_feet` can see the chest of someone
/// standing at `spot` (world geometry only: one trace).
pub fn line_of_sight(enemy_feet: Vector, spot: Vector) -> bool {
    let eye = Vector::new(enemy_feet.x, enemy_feet.y, enemy_feet.z + EYE_HEIGHT);
    let target = Vector::new(spot.x, spot.y, spot.z + CHEST_HEIGHT);
    crate::trace::line(eye, target, crate::trace::MASK_SOLID_BRUSHONLY, None).is_some_and(|h| h.fraction >= 0.99)
}

/// The map's spawn entities of `class` ([`T_CLASS`], [`CT_CLASS`],
/// [`DM_CLASS`]...), by entity index, facing their yaw, with the team of the
/// class. Disabled ones only if asked (arena maps disable most of theirs).
pub fn map_spawns(ctx: &Ctx, class: &str, include_disabled: bool) -> Vec<Spot> {
    let team = match class {
        T_CLASS => SpotTeam::T,
        CT_CLASS => SpotTeam::Ct,
        _ => SpotTeam::Any,
    };
    let mut found: Vec<(i32, Spot)> = ctx
        .entities_by_class(class)
        .into_iter()
        .filter_map(|e| {
            // SAFETY: the spawn classes are SpawnPoint entities.
            let sp = unsafe { SpawnPoint::from_entity(e) };
            if !include_disabled && !sp.enabled() {
                return None;
            }
            let pos = e.origin()?;
            // SAFETY: every entity is a CBaseEntity.
            let base = unsafe { CBaseEntity::from_entity(e) };
            let yaw = base.body_component().and_then(|b| b.scene_node()).map(|n| n.abs_rotation().y).unwrap_or_default();
            Some((e.index(), Spot::facing(pos, yaw).with_team(team)))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// The map's spawns of a team (every one, not only the competitive ones;
/// none for spectators).
pub fn team_spawns(ctx: &Ctx, team: Team, include_disabled: bool) -> Vec<Spot> {
    match team {
        Team::Terrorist => map_spawns(ctx, T_CLASS, include_disabled),
        Team::CounterTerrorist => map_spawns(ctx, CT_CLASS, include_disabled),
        _ => Vec::new(),
    }
}

/// The map's deathmatch spawns.
pub fn dm_spawns(ctx: &Ctx, include_disabled: bool) -> Vec<Spot> {
    map_spawns(ctx, DM_CLASS, include_disabled)
}

/// Where a live player stands (feet) and looks (pitch, yaw), for any team.
/// `.level()` it for a spawn.
pub fn capture(p: Player) -> Option<Spot> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    let pos = pawn.origin()?;
    let ang = p.eye_angles().unwrap_or_default();
    Some(Spot::new(pos, Vector::new(ang.x, ang.y, 0.0)))
}

/// Puts a live player on a spot, facing its angles, standing still. False if
/// they are dead or the teleport failed.
pub fn teleport(p: Player, s: &Spot) -> bool {
    let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { return false };
    pawn.teleport(Some(s.pos), Some(s.ang), Some(Vector::default()))
}

/// How a marker looks.
#[derive(Debug, Clone, Copy)]
pub struct MarkerStyle {
    /// Beam colour.
    pub color: Color,
    /// Beam height above the spot (units).
    pub height: f32,
    /// Beam width.
    pub width: f32,
}

impl MarkerStyle {
    /// An opaque colour, 80 units high, 4 wide.
    pub fn rgb(r: u8, g: u8, b: u8) -> MarkerStyle {
        MarkerStyle { color: Color::rgba(r, g, b, 255), height: 80.0, width: 4.0 }
    }

    /// The same style `height` units high.
    pub fn height(mut self, height: f32) -> MarkerStyle {
        self.height = height;
        self
    }

    /// By team: T orange, CT blue, any green.
    pub fn by_team(s: &Spot) -> MarkerStyle {
        match s.team {
            SpotTeam::T => MarkerStyle::rgb(255, 165, 0),
            SpotTeam::Ct => MarkerStyle::rgb(40, 120, 255),
            SpotTeam::Any => MarkerStyle::rgb(0, 255, 120),
        }
    }
}

/// A vertical beam on each spot; returns the beams' handles (give them to
/// [`hide_markers`]). Needs the `entities` capability.
pub fn show_markers<S: Borrow<Spot>>(ctx: &Ctx, spots: &[S], style: impl Fn(&Spot) -> MarkerStyle) -> Vec<u32> {
    let mut handles = Vec::new();
    for s in spots {
        let s = s.borrow();
        let Some(e) = ctx.create_entity("beam") else { continue };
        let st = style(s);
        // SAFETY: "beam" entities are CBeam.
        let beam = unsafe { CBeam::from_entity(e) };
        beam.set_life_state(1);
        beam.set_width(st.width);
        beam.set_render(st.color);
        beam.set_end_pos(Vector::new(s.pos.x, s.pos.y, s.pos.z + st.height));
        e.teleport(Some(s.pos), Some(Vector::default()), Some(Vector::default()));
        e.spawn();
        handles.push(e.handle());
    }
    handles
}

/// Removes markers made by [`show_markers`] (handles that are gone or now
/// another entity are skipped). Returns how many were removed.
pub fn hide_markers(handles: &[u32]) -> usize {
    let mut n = 0;
    for e in handles.iter().filter_map(|h| Entity::from_handle(*h)).filter(|e| e.classname() == "beam") {
        e.remove();
        n += 1;
    }
    n
}

/// An editor's markers with their handles kept in the plugin's kv under
/// `key`, so they survive hot reloads and a later call can remove them.
///
/// ```ignore
/// const MARKERS: Markers = Markers::new("spawn_markers");
/// MARKERS.show(ctx, &file.spawns, MarkerStyle::by_team);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Markers {
    /// The kv key.
    pub key: &'static str,
}

impl Markers {
    /// Markers kept under kv `key`.
    pub const fn new(key: &'static str) -> Markers {
        Markers { key }
    }

    /// Whether some are shown.
    pub fn is_shown(&self, ctx: &Ctx) -> bool {
        ctx.kv().get::<Vec<u32>>(self.key).is_some_and(|h| !h.is_empty())
    }

    /// Replaces the markers with one on each spot. Returns how many.
    pub fn show<S: Borrow<Spot>>(&self, ctx: &Ctx, spots: &[S], style: impl Fn(&Spot) -> MarkerStyle) -> usize {
        self.hide(ctx);
        let handles = show_markers(ctx, spots, style);
        let _ = ctx.kv().set(self.key, &handles);
        handles.len()
    }

    /// Removes the markers. Returns how many there were.
    pub fn hide(&self, ctx: &Ctx) -> usize {
        let handles: Vec<u32> = ctx.kv().get(self.key).unwrap_or_default();
        ctx.kv().remove(self.key);
        hide_markers(&handles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32) -> Vector {
        Vector::new(x, y, 0.0)
    }

    fn at(x: f32, y: f32) -> Spot {
        Spot::facing(v(x, y), 0.0)
    }

    const RULE: PickRule = PickRule { min_enemy_distance: 500.0, min_player_distance: 64.0, max_attempts: 64 };

    // --- spots and the file -------------------------------------------------

    #[test]
    fn teams_parse_and_fit() {
        assert_eq!(SpotTeam::parse("CT"), Some(SpotTeam::Ct));
        assert_eq!(SpotTeam::parse(" t "), Some(SpotTeam::T));
        assert_eq!(SpotTeam::parse(""), Some(SpotTeam::Any));
        assert_eq!(SpotTeam::parse("spec"), None);
        assert!(SpotTeam::Any.fits(Team::Terrorist) && SpotTeam::Any.fits(Team::CounterTerrorist));
        assert!(SpotTeam::T.fits(Team::Terrorist) && !SpotTeam::T.fits(Team::CounterTerrorist));
        assert_eq!(SpotTeam::of(Team::Spectator), SpotTeam::Any);
    }

    #[test]
    fn add_remove_nearest_of() {
        let mut f = SpawnFile::new("de_test");
        assert_eq!(f.add(at(0.0, 0.0).with_team(SpotTeam::T).with_group("A")), 1);
        assert_eq!(f.add(at(100.0, 0.0).with_team(SpotTeam::Ct).with_group("A")), 2);
        assert_eq!(f.add(at(500.0, 0.0).with_group("B")), 3);
        assert_eq!(f.nearest(v(90.0, 0.0), 50.0).map(|s| s.id), Some(2));
        assert!(f.nearest(v(300.0, 0.0), 50.0).is_none());
        assert_eq!(f.of("a", Some(Team::Terrorist)).len(), 1);
        assert_eq!(f.of("B", Some(Team::CounterTerrorist)).len(), 1, "any fits both teams");
        assert_eq!(f.of("A", None).len(), 2);
        assert_eq!(f.for_team(Team::Terrorist).len(), 2);
        assert!(f.remove(2).is_some());
        assert_eq!(f.add(at(1.0, 0.0).with_group("a")), 4, "ids are not reused while a higher one exists");
        assert_eq!(f.groups(), vec!["A".to_string(), "B".to_string()]);
        assert_eq!(f.remove_group("a"), 2);
        assert_eq!(f.len(), 1);
        f.get_mut(3).unwrap().tags.push("x".into());
        assert!(f.get(3).unwrap().has_tag("X"));
    }

    #[test]
    fn spot_helpers() {
        let s = Spot::new(Vector::new(1.0, 2.0, 3.0), Vector::new(30.0, 90.0, 5.0)).with_tag("planter").with_tag("PLANTER");
        assert_eq!(s.tags.len(), 1);
        assert_eq!(s.clone().level().ang, Vector::new(0.0, 90.0, 0.0));
        assert_eq!(s.yaw(), 90.0);
        assert!((s.distance(Vector::new(1.0, 2.0, 4.0)) - 1.0).abs() < 1e-5);
        assert_eq!(s.distance2(Vector::new(1.0, 4.0, 3.0)), 4.0);
    }

    #[test]
    fn toml_round_trip() {
        let mut f = SpawnFile::new("de_test");
        f.add(Spot::new(Vector::new(-1520.1, 2600.5, 1.0), Vector::new(0.0, 90.0, 0.0)).with_team(SpotTeam::T).with_group("A").with_tag("planter"));
        f.add(Spot::facing(v(3.0, 0.0), 180.0));
        let text = f.to_toml("Retake spawns for de_test\nsecond line");
        assert!(text.starts_with("# Retake spawns for de_test\n# second line\n"), "{text}");
        assert!(text.contains("x = -1520.1\n"), "tidy numbers: {text}");
        assert!(!text.contains("roll"), "zero roll left out: {text}");
        assert_eq!(SpawnFile::parse(&text).unwrap(), f);
        assert_eq!(SpawnFile::parse("").unwrap(), SpawnFile::default());
        assert!(SpawnFile::parse("[[spawn]]\nid = \"x\"\nx = 1\ny = 2\nz = 3").is_err());
        assert!(SpawnFile::parse("[[spawn]]\nx = 1\ny = 2").is_err(), "z missing");
        assert!(SpawnFile::parse("[[spawn]]\nteam = \"red\"\nx = 1\ny = 2\nz = 3").is_err());
    }

    #[test]
    fn older_forms_still_read() {
        // Retakes' files: flat, team in any case, ints for floats.
        let f = SpawnFile::parse("[[spawn]]\nid = 7\nteam = \"CT\"\nx = 1\ny = 2\nz = 3\n").unwrap();
        assert_eq!(f.spawns[0], Spot { id: 7, team: SpotTeam::Ct, pos: Vector::new(1.0, 2.0, 3.0), ..Default::default() });
        // Executes' spots: arrays.
        let f = SpawnFile::parse("[[spawn]]\npos = [1.5, -2.0, 3.25]\nang = [10.0, 90.0, 0.0]\n").unwrap();
        assert_eq!((f.spawns[0].pos, f.spawns[0].ang), (Vector::new(1.5, -2.0, 3.25), Vector::new(10.0, 90.0, 0.0)));
        // Arena's: an array and a yaw.
        let f = SpawnFile::parse("[[spawn]]\npos = [1, 2, 3]\nyaw = 45\n").unwrap();
        assert_eq!(f.spawns[0].ang, Vector::new(0.0, 45.0, 0.0));
        // Deathmatch's (JSON): Vector tables.
        let s: Spot = serde_json::from_str(r#"{"pos":{"x":1,"y":2,"z":3},"ang":{"x":0,"y":90,"z":0}}"#).unwrap();
        assert_eq!(s, Spot::facing(Vector::new(1.0, 2.0, 3.0), 90.0));
    }

    #[test]
    fn ids_are_fixed_on_read() {
        let f = SpawnFile::parse("[[spawn]]\nid = 3\nx = 0\ny = 0\nz = 0\n[[spawn]]\nx = 0\ny = 0\nz = 0\n[[spawn]]\nid = 3\nx = 0\ny = 0\nz = 0\n").unwrap();
        assert_eq!(f.spawns.iter().map(|s| s.id).collect::<Vec<_>>(), vec![3, 4, 5]);
    }

    #[test]
    fn spots_inside_other_data() {
        // Executes keeps spots inside its own per-map data.
        #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
        struct Scenario {
            name: String,
            #[serde(default)]
            t_spawns: Vec<Spot>,
        }
        #[derive(Serialize, Deserialize, Default, PartialEq, Debug)]
        struct Data {
            #[serde(default)]
            scenario: Vec<Scenario>,
        }
        let d = Data { scenario: vec![Scenario { name: "A split".into(), t_spawns: vec![Spot::new(Vector::new(1.0, 2.0, 3.0), Vector::new(5.0, 90.0, 0.0))] }] };
        let text = to_toml(&d, "").unwrap();
        assert_eq!(toml::from_str::<Data>(&text).unwrap(), d);
        // And through the kv/store encoding.
        let bytes = rmp_serde::to_vec_named(&d).unwrap();
        assert_eq!(rmp_serde::from_slice::<Data>(&bytes).unwrap(), d);
    }

    #[test]
    fn map_file_names() {
        assert_eq!(file_name("spawns", "de_dust2"), "spawns/de_dust2.toml");
        assert_eq!(file_name("/spawns/", "workshop/123/De_X"), "spawns/workshop_123_de_x.toml");
        assert_eq!(file_name("", "de_dust2"), "de_dust2.toml");
        assert_eq!(file_name("s", ".."), "s/__.toml");
        assert_eq!(safe_map(""), "unknown");
    }

    fn temp_files(tag: &str) -> Files {
        let dir = std::env::temp_dir().join(format!("csrs-spawns-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Files::new(dir)
    }

    #[test]
    fn load_and_save_files() {
        let files = temp_files("io");
        assert_eq!(load(&files, "spawns", "de_x").unwrap(), SpawnFile::new("de_x"), "no file: empty");
        let mut f = SpawnFile::new("workshop/1/de_x");
        f.add(at(1.0, 2.0).with_team(SpotTeam::T));
        save(&files, "spawns", &f.map, &f, "header").unwrap();
        assert_eq!(load(&files, "spawns", "workshop/1/de_x").unwrap(), f);
        files.write("spawns/de_bad.toml", "[[spawn]]\nx = 1").unwrap();
        assert!(load(&files, "spawns", "de_bad").unwrap_err().starts_with("spawns/de_bad.toml: "));
        assert_eq!(load_as::<SpawnFile>(&files, "spawns", "nothing").unwrap(), SpawnFile::default());
        assert!(delete(&files, "spawns", "workshop/1/de_x").unwrap());
        assert!(!delete(&files, "spawns", "workshop/1/de_x").unwrap());
        let _ = std::fs::remove_dir_all(files.root());
    }

    #[test]
    fn background_saves_land_in_order() {
        let first = begin_write("k");
        let second = begin_write("k");
        // The older save's thread runs last: skipped, the newer one stays.
        assert_eq!(write_if_latest("k", second, || 2), Some(2));
        assert_eq!(write_if_latest("k", first, || 1), None);
        assert_eq!(write_if_latest("other", first, || 1), None, "unknown file");
    }

    // --- picking --------------------------------------------------------------

    #[test]
    fn nearest_and_centroid() {
        let spots = [at(0.0, 0.0), at(10.0, 0.0)];
        assert_eq!(nearest(&spots, v(9.0, 0.0)).map(|n| n.0), Some(1));
        let refs: Vec<&Spot> = spots.iter().collect();
        assert_eq!(nearest(&refs, v(1.0, 0.0)), Some((0, 1.0)));
        assert_eq!(nearest::<Spot>(&[], v(9.0, 0.0)), None);
        assert_eq!(centroid(&[at(0.0, 0.0), at(10.0, 20.0)]), Vector::new(5.0, 10.0, 0.0));
        assert_eq!(centroid::<Spot>(&[]), Vector::default());
    }

    #[test]
    fn spots_spread_then_repeat() {
        let a = assign(3, 5, &mut Rng::new(1));
        let mut d = a.clone();
        d.sort();
        d.dedup();
        assert_eq!(d.len(), 3, "no doubling up while there are spots");
        let b = assign(7, 3, &mut Rng::new(2));
        assert_eq!(b.len(), 7);
        assert!(b.iter().all(|&i| i < 3));
        assert_eq!(&b[..3], &b[3..6]);
        assert!(assign(4, 0, &mut Rng::new(1)).is_empty());
    }

    #[test]
    fn distribute_gives_each_their_own_spot() {
        let mut f = SpawnFile::default();
        for i in 1..=3 {
            f.add(at(i as f32, 0.0));
        }
        let c = f.of("", None);
        let got = distribute(&[10u64, 11, 12], &c, &mut Rng::new(9));
        let mut ids: Vec<u32> = got.iter().map(|g| g.1.id).collect();
        ids.sort();
        assert_eq!(ids, vec![1, 2, 3]);
        assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), vec![10, 11, 12]);
        assert_eq!(distribute(&[1, 2, 3, 4, 5], &f.spawns, &mut Rng::new(1)).len(), 5, "reused when short");
        assert!(distribute::<u64, Spot>(&[1], &[], &mut Rng::new(1)).is_empty());
    }

    #[test]
    fn pick_avoids_enemies() {
        let spots = [at(0.0, 0.0), at(100.0, 0.0), at(2000.0, 0.0)];
        for seed in 0..20 {
            assert_eq!(pick(&spots, &[v(50.0, 0.0)], &[v(50.0, 0.0)], &RULE, |_, _| false, &mut Rng::new(seed)), Some(2));
        }
    }

    #[test]
    fn pick_falls_back_to_farthest() {
        let spots = [at(0.0, 0.0), at(300.0, 0.0), at(100.0, 0.0)];
        // Nothing is 500 away: the farthest from the enemy.
        assert_eq!(pick(&spots, &[v(0.0, 10.0)], &[], &RULE, |_, _| false, &mut Rng::new(7)), Some(1));
        assert_eq!(pick::<Spot>(&[], &[], &[], &RULE, |_, _| false, &mut Rng::new(7)), None);
    }

    #[test]
    fn pick_avoids_occupied_and_seen() {
        let spots = [at(0.0, 0.0), at(1000.0, 0.0), at(-1000.0, 0.0)];
        // A teammate stands on spot 1; the enemy (far away) sees spot 2.
        let enemy = v(0.0, 5000.0);
        let seen = |_e: Vector, s: Vector| s.x < -500.0;
        for seed in 0..20 {
            assert_eq!(pick(&spots, &[enemy], &[v(1000.0, 10.0), enemy], &RULE, seen, &mut Rng::new(seed)), Some(0));
        }
        // Everything taken: still a spot.
        assert!(pick(&spots[..1], &[], &[v(0.0, 0.0)], &RULE, |_, _| false, &mut Rng::new(1)).is_some());
    }

    #[test]
    fn pick_is_random_without_enemies() {
        let spots: Vec<Spot> = (0..10).map(|i| at(i as f32 * 1000.0, 0.0)).collect();
        let mut rng = Rng::new(13);
        let picks: BTreeSet<usize> = (0..50).filter_map(|_| pick(&spots, &[], &[], &RULE, |_, _| false, &mut rng)).collect();
        assert!(picks.len() > 3, "{picks:?}");
    }

    #[test]
    fn clusters_by_gap() {
        let pts = [at(0.0, 0.0), at(1000.0, 0.0), at(50.0, 0.0), at(1060.0, 10.0), at(100.0, 0.0), at(5000.0, 0.0)];
        let c = cluster(&pts, 80.0);
        assert_eq!(c.len(), 3);
        // The chain 0 - 50 - 100 is one cluster though 0 and 100 are 100 apart.
        assert_eq!(c[0], vec![at(0.0, 0.0), at(50.0, 0.0), at(100.0, 0.0)]);
        assert_eq!(c[1], vec![at(1000.0, 0.0), at(1060.0, 10.0)]);
        assert_eq!(c[2], vec![at(5000.0, 0.0)]);
        assert!(cluster::<Spot>(&[], 10.0).is_empty());
        assert_eq!(cluster(&pts, 0.0).len(), 6);
    }

    #[test]
    fn pairs_closest_first() {
        let a = vec![vec![at(0.0, 0.0)], vec![at(0.0, 2000.0)], vec![at(0.0, 9000.0)]];
        let b = vec![vec![at(0.0, 2600.0)], vec![at(0.0, 700.0)]];
        let pairs = pair_clusters(a, b, 0.0);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0], (vec![at(0.0, 2000.0)], vec![at(0.0, 2600.0)]));
        assert_eq!(pairs[1], (vec![at(0.0, 0.0)], vec![at(0.0, 700.0)]));
        // A limit on the pairing distance.
        assert!(pair_clusters(vec![vec![at(0.0, 0.0)]], vec![vec![at(0.0, 3000.0)]], 1000.0).is_empty());
    }
}
