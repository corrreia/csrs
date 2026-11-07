//! Grenades thrown from code, through the game's own projectile factories
//! (`CSmokeGrenadeProjectile::Create` and friends): a scripted smoke flies,
//! bounces and blooms like a real throw. Plus the names of each grenade
//! (weapon, projectile, item definition), a throw worked out from where
//! someone looks ([`estimate_throw`]) and reading a real throw back from its
//! projectile ([`record`]).
//!
//! ```ignore
//! use csrs::grenades::{self, GrenadeKind, Throw};
//!
//! let t = Throw::new(GrenadeKind::Smoke, Team::Terrorist, origin, angles, velocity);
//! let smoke = grenades::spawn(ctx, &t)?; // the error says which signature is missing
//! ```
//!
//! **Signatures.** The five factories are in the core's
//! `gamedata/gamedata.json` (`CSmokeGrenadeProjectile::Create`,
//! `CFlashbangProjectile::Create`, `CHEGrenadeProjectile::Create`,
//! `CMolotovProjectile::Create`, `CDecoyProjectile::Create`): the supervisor
//! checks them against the game files before every start like the core's
//! other signatures, and `cr_gamedata` lists them. They are resolved with
//! [`Ctx::gamedata_address`], and nothing is called unless the function found
//! also loads its projectile's classname (e.g. "smokegrenade_projectile") in
//! its first bytes: a wrong or outdated signature that lands in another
//! function is rejected instead of being called with the wrong arguments.
//!
//! **Calling convention**, read from the game's point_script
//! `Instance.SpawnGrenadeProjectile()` call sites: `(const Vector* origin,
//! const QAngle* angles, const Vector* velocity, const Vector* angVelocity,
//! CCSPlayerPawn* thrower_or_null, int itemDefIndex)`, plus a 7th `int team`
//! for the smoke (2 = terrorist smoke colour). Game thread only, like every
//! other entity call.
//!
//! **Recording a real throw.** A projectile's velocity and thrower are set
//! after it spawns, so read it one frame later:
//!
//! ```ignore
//! #[on_entity_spawned]
//! fn spawned(ctx: &mut Ctx, e: Entity) -> Result<()> {
//!     if !grenades::is_projectile(&e.classname()) { return Ok(()) }
//!     ctx.post("read_throw", &e.handle())
//! }
//!
//! #[handler]
//! fn read_throw(ctx: &mut Ctx, handle: u32) {
//!     let Some(r) = Entity::from_handle(handle).and_then(grenades::record) else { return };
//!     // r.kind, r.flight (store it: it is Serialize), r.thrower (a Player)
//!     // later: grenades::spawn(ctx, &r.flight.to_throw(r.kind, team))
//! }
//! ```

use std::ffi::c_void;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::entity::{Entity, Team, Vector};
use crate::side::Side;
use crate::weapons::{self, Weapon};
use crate::schema::{CBaseCSGrenadeProjectile, CBaseEntity, CCSPlayerPawn, EntityClass};
use crate::{Ctx, Player};

// ---------------------------------------------------------------------------
// Kinds and their names
// ---------------------------------------------------------------------------

/// A grenade type. Molotov covers the incendiary too (same projectile; the
/// item definition tells them apart). Serialized lowercase ("smoke",
/// "molotov"); the capitalized names ("Smoke") are read too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrenadeKind {
    #[serde(alias = "Smoke")]
    Smoke,
    #[serde(alias = "Flash")]
    Flash,
    #[serde(alias = "He")]
    He,
    #[serde(alias = "Molotov")]
    Molotov,
    #[serde(alias = "Decoy")]
    Decoy,
}

/// Projectile classes created by thrown grenades.
pub const PROJECTILES: [&str; 5] = [
    GrenadeKind::ALL[0].projectile_class(),
    GrenadeKind::ALL[1].projectile_class(),
    GrenadeKind::ALL[2].projectile_class(),
    GrenadeKind::ALL[3].projectile_class(),
    GrenadeKind::ALL[4].projectile_class(),
];

/// The burning area a molotov or incendiary leaves.
pub use crate::weapons::FIRE;

/// Everything a "clear the grenades" removes: the projectiles and the fires.
pub const CLEARABLE: [&str; 6] = [PROJECTILES[0], PROJECTILES[1], PROJECTILES[2], PROJECTILES[3], PROJECTILES[4], FIRE];

pub fn is_projectile(classname: &str) -> bool {
    PROJECTILES.contains(&classname)
}

impl GrenadeKind {
    pub const ALL: [GrenadeKind; 5] = [GrenadeKind::Smoke, GrenadeKind::Flash, GrenadeKind::He, GrenadeKind::Molotov, GrenadeKind::Decoy];

    /// The name used in files and commands: "smoke", "flash", "he", "molotov", "decoy".
    pub fn name(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "smoke",
            GrenadeKind::Flash => "flash",
            GrenadeKind::He => "he",
            GrenadeKind::Molotov => "molotov",
            GrenadeKind::Decoy => "decoy",
        }
    }

    /// What people type ("smoke", "molly", "he", "inc", ...), any case.
    pub fn parse(s: &str) -> Option<GrenadeKind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "smoke" | "smokes" | "smokegrenade" => GrenadeKind::Smoke,
            "flash" | "flashes" | "flashbang" | "flashbangs" => GrenadeKind::Flash,
            "he" | "hes" | "nade" | "grenade" | "hegrenade" => GrenadeKind::He,
            "molly" | "mollies" | "molotov" | "molotovs" | "inc" | "incendiary" | "incgrenade" | "fire" => GrenadeKind::Molotov,
            "decoy" | "decoys" => GrenadeKind::Decoy,
            _ => return None,
        })
    }

    /// The catalog's weapons of this kind ([`weapons::WEAPONS`]): one each,
    /// the molotov (T) and the incendiary (CT) for [`GrenadeKind::Molotov`].
    pub fn weapons(self) -> &'static [&'static str] {
        match self {
            GrenadeKind::Smoke => &["weapon_smokegrenade"],
            GrenadeKind::Flash => &["weapon_flashbang"],
            GrenadeKind::He => &["weapon_hegrenade"],
            GrenadeKind::Molotov => &["weapon_molotov", "weapon_incgrenade"],
            GrenadeKind::Decoy => &["weapon_decoy"],
        }
    }

    /// The kind of a catalog weapon.
    pub fn of(weapon: &Weapon) -> Option<GrenadeKind> {
        GrenadeKind::ALL.into_iter().find(|k| k.weapons().contains(&weapon.class))
    }

    /// From a weapon name, with or without the `weapon_` prefix.
    pub fn from_weapon(name: &str) -> Option<GrenadeKind> {
        let short = weapons::short(name);
        GrenadeKind::ALL.into_iter().find(|k| k.weapons().iter().any(|w| weapons::short(w) == short))
    }

    /// From a projectile classname ("smokegrenade_projectile", ...).
    pub fn from_projectile(class: &str) -> Option<GrenadeKind> {
        GrenadeKind::ALL.into_iter().find(|k| k.projectile_class() == class)
    }

    /// From an item definition index (the catalog's: 43 flashbang ... 48 incendiary).
    pub fn from_item_def(def: u16) -> Option<GrenadeKind> {
        weapons::by_def(def).and_then(GrenadeKind::of)
    }

    /// Designer name of the projectile (the incendiary's is the molotov's).
    pub const fn projectile_class(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "smokegrenade_projectile",
            GrenadeKind::Flash => "flashbang_projectile",
            GrenadeKind::He => "hegrenade_projectile",
            GrenadeKind::Molotov => "molotov_projectile",
            GrenadeKind::Decoy => "decoy_projectile",
        }
    }

    /// The catalog entry a player of `team` gets: the one their side buys
    /// (the incendiary for a CT molotov), else the first.
    fn entry(self, team: Team) -> &'static Weapon {
        let entries = || self.weapons().iter().filter_map(|c| weapons::find(c));
        let side = Side::of(team);
        entries().find(|w| side.is_some() && w.side == side).or_else(|| entries().next()).expect("grenade weapons are in the catalog")
    }

    /// The weapon entity a player of `team` gets (`Pawn::give_item`):
    /// "weapon_smokegrenade", and "weapon_incgrenade" for a CT molotov.
    pub fn weapon(self, team: Team) -> &'static str {
        self.entry(team).class
    }

    /// The item name without `weapon_` (UI weapon pictures): "smokegrenade",
    /// "incgrenade" for a CT molotov.
    pub fn item_name(self, team: Team) -> &'static str {
        self.entry(team).short()
    }

    /// The item name of a recorded throw: its item definition decides
    /// molotov or incendiary; 0 (not recorded) goes by `team`.
    pub fn item_name_of(self, item_def: u16, team: Team) -> &'static str {
        match weapons::by_def(item_def).filter(|w| GrenadeKind::of(w) == Some(self)) {
            Some(w) => w.short(),
            None => self.item_name(team),
        }
    }

    /// Item definition index the factory gets when none was recorded.
    pub fn default_item_def(self, team: Team) -> u16 {
        self.entry(team).def
    }

    /// Client command that selects this grenade.
    pub fn slot_command(self) -> &'static str {
        match self {
            GrenadeKind::He => "slot6",
            GrenadeKind::Flash => "slot7",
            GrenadeKind::Smoke => "slot8",
            GrenadeKind::Decoy => "slot9",
            GrenadeKind::Molotov => "slot10",
        }
    }

    /// Name of the factory's signature in the core's `gamedata/gamedata.json`.
    pub fn signature_name(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "CSmokeGrenadeProjectile::Create",
            GrenadeKind::Flash => "CFlashbangProjectile::Create",
            GrenadeKind::He => "CHEGrenadeProjectile::Create",
            GrenadeKind::Molotov => "CMolotovProjectile::Create",
            GrenadeKind::Decoy => "CDecoyProjectile::Create",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

// ---------------------------------------------------------------------------
// Throws
// ---------------------------------------------------------------------------

/// How a projectile left the hand: what [`record`] reads and a re-throw
/// needs. Plain data, safe to store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Flight {
    pub origin: Vector,
    pub angles: Vector,
    pub velocity: Vector,
    /// Spin, degrees per second.
    #[serde(default)]
    pub ang_velocity: Vector,
    /// Item definition index (molotov 46 or incendiary 48, ...); 0 = not recorded.
    #[serde(default, alias = "item_index")]
    pub item_def: u16,
}

impl Flight {
    /// A [`Throw`] of `kind` for `team` with these values (no thrower).
    pub fn to_throw(&self, kind: GrenadeKind, team: Team) -> Throw {
        Throw { kind, origin: self.origin, angles: self.angles, velocity: self.velocity, ang_velocity: self.ang_velocity, item_def: self.item_def, team, thrower: None }
    }
}

/// A grenade to create.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Throw {
    pub kind: GrenadeKind,
    pub origin: Vector,
    pub angles: Vector,
    pub velocity: Vector,
    /// Spin, degrees per second.
    pub ang_velocity: Vector,
    /// Item definition index; 0 = [`GrenadeKind::default_item_def`] for `team`.
    pub item_def: u16,
    /// The smoke's colour (and, without an item definition, molotov or
    /// incendiary). Usually the thrower's team.
    pub team: Team,
    /// Who threw it (kill credit, flash and damage rules); `None` = nobody.
    pub thrower: Option<CCSPlayerPawn>,
}

impl Throw {
    pub fn new(kind: GrenadeKind, team: Team, origin: Vector, angles: Vector, velocity: Vector) -> Throw {
        Throw { kind, origin, angles, velocity, ang_velocity: Vector::default(), item_def: 0, team, thrower: None }
    }

    pub fn with_spin(mut self, ang_velocity: Vector) -> Throw {
        self.ang_velocity = ang_velocity;
        self
    }

    pub fn with_item_def(mut self, item_def: u16) -> Throw {
        self.item_def = item_def;
        self
    }

    pub fn with_thrower(mut self, pawn: CCSPlayerPawn) -> Throw {
        self.thrower = Some(pawn);
        self
    }

    /// The item definition the factory gets.
    pub fn item_def_or_default(&self) -> u16 {
        if self.item_def != 0 { self.item_def } else { self.kind.default_item_def(self.team) }
    }

    /// False for values no real throw has (NaN, off the map, absurd speeds).
    pub fn is_sane(&self) -> bool {
        sane(self.origin, self.angles, self.velocity, self.ang_velocity)
    }
}

fn sane(origin: Vector, angles: Vector, velocity: Vector, ang_velocity: Vector) -> bool {
    let ok = |v: Vector, limit: f32| [v.x, v.y, v.z].iter().all(|c| c.is_finite() && c.abs() < limit);
    ok(origin, 32768.0) && ok(angles, 360.0 * 16.0) && ok(velocity, 10000.0) && ok(ang_velocity, 1.0e5)
}

/// A throw worked out from where someone stands and looks (no recorded
/// projectile): like the game's own throw, the pitch is raised a little
/// (`pitch - (90 - |pitch|) * 10 / 90`), the speed is 675 u/s at full
/// strength (`strength` 1.0 = left click, 0.5 = both buttons, 0.0 = right
/// click) and the grenade leaves 16 units in front of the eyes. Returns
/// (origin, angles, velocity). Movement, jump throws and walls in front are
/// not taken into account: a recorded throw is always more exact.
pub fn estimate_throw(eye: Vector, angles: Vector, strength: f32) -> (Vector, Vector, Vector) {
    let strength = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 1.0 };
    let mut pitch = angles.x;
    if pitch > 90.0 {
        pitch -= 360.0;
    } else if pitch < -90.0 {
        pitch += 360.0;
    }
    pitch -= (90.0 - pitch.abs()) * 10.0 / 90.0;
    let (p, y) = (pitch.to_radians(), angles.y.to_radians());
    let forward = Vector::new(p.cos() * y.cos(), p.cos() * y.sin(), -p.sin());
    let speed = (750.0f32 * 0.9).clamp(15.0, 750.0) * (strength * 0.7 + 0.3);
    let src = Vector::new(eye.x, eye.y, eye.z + strength * 12.0 - 12.0);
    let origin = Vector::new(src.x + forward.x * 16.0, src.y + forward.y * 16.0, src.z + forward.z * 16.0);
    let velocity = Vector::new(forward.x * speed, forward.y * speed, forward.z * speed);
    (origin, Vector::new(pitch, angles.y, 0.0), velocity)
}

// ---------------------------------------------------------------------------
// Spawning
// ---------------------------------------------------------------------------

/// Why a grenade couldn't be created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnError {
    /// The game's factory can't be used: `signature` is its entry in the
    /// core's `gamedata/gamedata.json`, `reason` says why.
    Unavailable { signature: &'static str, reason: String },
    /// The values are not a real throw (NaN, off the map, absurd speeds).
    BadData,
    /// The game returned no entity.
    Failed,
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnError::Unavailable { signature, reason } => write!(f, "{signature} unavailable: {reason}"),
            SpawnError::BadData => f.write_str("the throw's values are not a real throw (NaN, off the map or too fast)"),
            SpawnError::Failed => f.write_str("the game didn't create the grenade"),
        }
    }
}

impl std::error::Error for SpawnError {}

/// Creates the grenade through the game's own factory: it flies, bounces and
/// detonates like a real throw. A flashbang whose factory is unavailable is
/// created as a plain launched entity instead ([`flash_entity`], needs the
/// `entities` capability); for the other kinds the error names the missing
/// signature.
pub fn spawn(ctx: &Ctx, t: &Throw) -> Result<Entity, SpawnError> {
    match spawn_with_factory(ctx, t) {
        Err(e @ SpawnError::Unavailable { .. }) if t.kind == GrenadeKind::Flash => flash_entity(ctx, t).ok_or(e),
        other => other,
    }
}

/// Like [`spawn`], without the flashbang fallback.
pub fn spawn_with_factory(ctx: &Ctx, t: &Throw) -> Result<Entity, SpawnError> {
    if !t.is_sane() {
        return Err(SpawnError::BadData);
    }
    let addr = factory(ctx, t.kind)?;
    let (o, a, v, av) = (V4::new(t.origin), V4::new(t.angles), V4::new(t.velocity), V4::new(t.ang_velocity));
    let thrower = t.thrower.map(|p| EntityClass::as_entity(&p).as_ptr()).unwrap_or(std::ptr::null_mut());
    let item_def = i32::from(t.item_def_or_default());
    // SAFETY: `addr` matched the gamedata signature and loads this kind's
    // projectile classname (checked in `factory`); the arguments follow the
    // game's own call sites (see the module docs).
    let ent = unsafe {
        if t.kind == GrenadeKind::Smoke {
            let f: Create7 = std::mem::transmute::<usize, Create7>(addr);
            f(&o, &a, &v, &av, thrower, item_def, t.team as i32)
        } else {
            let f: Create6 = std::mem::transmute::<usize, Create6>(addr);
            f(&o, &a, &v, &av, thrower, item_def)
        }
    };
    if ent.is_null() {
        return Err(SpawnError::Failed);
    }
    let e = Entity::from_ptr(ent);
    let class = e.classname();
    if class != t.kind.projectile_class() {
        crate::warn!("grenades: {} returned a '{class}', expected '{}'", t.kind.signature_name(), t.kind.projectile_class());
    }
    Ok(e)
}

/// A flashbang without the factory: a plain entity, spawned then launched
/// (MatchZy and the CS2 executes ports do the same). It pops like a thrown
/// one but doesn't bounce quite the same. Needs the `entities` capability.
pub fn flash_entity(ctx: &Ctx, t: &Throw) -> Option<Entity> {
    if !t.is_sane() {
        return None;
    }
    let e = ctx.create_entity("flashbang_projectile")?;
    e.spawn();
    // SAFETY: just created as a flashbang_projectile.
    let g = unsafe { CBaseCSGrenadeProjectile::from_entity(e) };
    g.set_initial_position(t.origin);
    g.set_initial_velocity(t.velocity);
    if let Some(pawn) = t.thrower {
        g.set_thrower(Some(&pawn));
        g.set_original_thrower(Some(&pawn));
        // SAFETY: a player pawn is a CBaseEntity.
        g.set_owner_entity(Some(&unsafe { CBaseEntity::from_entity(pawn.as_entity()) }));
    }
    g.set_team_num(t.team as u8);
    e.teleport(Some(t.origin), Some(t.angles), Some(t.velocity));
    Some(e)
}

/// Whether `kind`'s factory can be used (resolving it if needed), or why not.
pub fn available(ctx: &Ctx, kind: GrenadeKind) -> Result<(), SpawnError> {
    factory(ctx, kind).map(|_| ())
}

type Create6 = unsafe extern "C" fn(*const V4, *const V4, *const V4, *const V4, *mut c_void, i32) -> *mut c_void;
type Create7 = unsafe extern "C" fn(*const V4, *const V4, *const V4, *const V4, *mut c_void, i32, i32) -> *mut c_void;

/// Vector/QAngle as the engine reads it (padded, 16-byte aligned).
#[repr(C, align(16))]
struct V4([f32; 4]);

impl V4 {
    fn new(v: Vector) -> V4 {
        V4([v.x, v.y, v.z, 0.0])
    }
}

/// Each kind's factory once resolved (address, or why not), for this plugin load.
static FACTORIES: Mutex<[Option<Result<usize, String>>; 5]> = Mutex::new([None, None, None, None, None]);

/// The factory's address, or why it can't be used (logged once per plugin load).
fn factory(ctx: &Ctx, kind: GrenadeKind) -> Result<usize, SpawnError> {
    let signature = kind.signature_name();
    let mut cache = FACTORIES.lock().unwrap_or_else(|p| p.into_inner());
    let slot = &mut cache[kind.index()];
    let r = match slot {
        Some(r) => r.clone(),
        None => {
            let r = resolve(ctx, kind);
            if let Err(e) = &r {
                crate::warn!("grenades: {signature} unavailable: {e}");
            }
            *slot = Some(r.clone());
            r
        }
    };
    r.map_err(|reason| SpawnError::Unavailable { signature, reason })
}

fn resolve(ctx: &Ctx, kind: GrenadeKind) -> Result<usize, String> {
    let name = kind.signature_name();
    let addr = ctx
        .gamedata_address(name)
        .ok_or_else(|| format!("gamedata signature '{name}' not found (missing from gamedata/gamedata.json, or outdated for this CS2 build: see cr_gamedata)"))? as usize;
    let class = kind.projectile_class();
    let maps = std::fs::read_to_string("/proc/self/maps").map_err(|e| format!("can't check '{name}' before calling it: /proc/self/maps: {e}"))?;
    if !anchored(&parse_maps(&maps), addr, class) {
        return Err(format!("the function found for '{name}' doesn't load \"{class}\" (wrong signature?): not called"));
    }
    Ok(addr)
}

/// `start-end perms ...` lines of /proc/<pid>/maps with read permission.
fn parse_maps(maps: &str) -> Vec<(usize, usize)> {
    maps.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (range, perms) = (it.next()?, it.next()?);
            if !perms.starts_with('r') {
                return None;
            }
            let (a, b) = range.split_once('-')?;
            Some((usize::from_str_radix(a, 16).ok()?, usize::from_str_radix(b, 16).ok()?))
        })
        .collect()
}

fn readable(ranges: &[(usize, usize)], addr: usize, len: usize) -> bool {
    ranges.iter().any(|&(a, b)| addr >= a && addr.saturating_add(len) <= b)
}

/// True if the first bytes of the function at `addr` hold a RIP-relative
/// `lea reg, [rip+disp32]` of the C string `expected`. Only reads memory
/// `ranges` (from /proc/self/maps) says is readable.
fn anchored(ranges: &[(usize, usize)], addr: usize, expected: &str) -> bool {
    const WINDOW: usize = 640;
    if !readable(ranges, addr, WINDOW + 8) {
        return false;
    }
    // SAFETY: the range is mapped readable.
    let code = unsafe { std::slice::from_raw_parts(addr as *const u8, WINDOW + 8) };
    let want = expected.as_bytes();
    lea_targets(code, addr).into_iter().any(|target| {
        readable(ranges, target, want.len() + 1) && {
            // SAFETY: the range is mapped readable.
            let bytes = unsafe { std::slice::from_raw_parts(target as *const u8, want.len() + 1) };
            &bytes[..want.len()] == want && bytes[want.len()] == 0
        }
    })
}

/// Targets of `lea r64, [rip+disp32]` (REX.W / REX.WR 8D, ModRM mod=00 rm=101)
/// in `code`, which starts at address `base`.
fn lea_targets(code: &[u8], base: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for i in 0..code.len().saturating_sub(7) {
        let (rex, op, modrm) = (code[i], code[i + 1], code[i + 2]);
        if (rex == 0x48 || rex == 0x4C) && op == 0x8D && modrm & 0xC7 == 0x05 {
            let disp = i32::from_le_bytes([code[i + 3], code[i + 4], code[i + 5], code[i + 6]]);
            let next = base.wrapping_add(i + 7);
            out.push(next.wrapping_add_signed(disp as isize));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Recording real throws
// ---------------------------------------------------------------------------

/// A real throw, read from its projectile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Recorded {
    pub kind: GrenadeKind,
    pub flight: Flight,
    /// The player who threw it (`None`: no thrower, or not a player's pawn).
    pub thrower: Option<Player>,
}

/// Reads a grenade projectile (`None` for any other entity). Call it one
/// frame after the projectile spawned (`ctx.post` from
/// `#[on_entity_spawned]`, see the module docs): before that, its velocity
/// and thrower are not set yet.
pub fn record(projectile: Entity) -> Option<Recorded> {
    let kind = GrenadeKind::from_projectile(&projectile.classname())?;
    // SAFETY: the classname is a grenade projectile's.
    let proj = unsafe { CBaseCSGrenadeProjectile::from_entity(projectile) };
    let origin = projectile.origin()?;
    let angles = proj.body_component().and_then(|b| b.scene_node()).map(|n| n.abs_rotation()).unwrap_or_default();
    let flight = Flight { origin, angles, velocity: projectile.velocity().unwrap_or_default(), ang_velocity: proj.ang_velocity(), item_def: proj.item_index() };
    Some(Recorded { kind, flight, thrower: player_of(proj) })
}

/// The pawn that threw a grenade projectile.
pub fn thrower_pawn(projectile: Entity) -> Option<CCSPlayerPawn> {
    GrenadeKind::from_projectile(&projectile.classname())?;
    // SAFETY: the classname is a grenade projectile's.
    unsafe { CBaseCSGrenadeProjectile::from_entity(projectile) }.thrower()
}

/// The player who threw a grenade projectile (projectile -> pawn -> controller).
pub fn thrower(projectile: Entity) -> Option<Player> {
    GrenadeKind::from_projectile(&projectile.classname())?;
    // SAFETY: the classname is a grenade projectile's.
    player_of(unsafe { CBaseCSGrenadeProjectile::from_entity(projectile) })
}

fn player_of(proj: CBaseCSGrenadeProjectile) -> Option<Player> {
    crate::entity::Pawn::from(proj.thrower()?).player()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_agree() {
        for k in GrenadeKind::ALL {
            assert_eq!(GrenadeKind::parse(k.name()), Some(k));
            assert_eq!(GrenadeKind::from_projectile(k.projectile_class()), Some(k));
            assert!(is_projectile(k.projectile_class()) && CLEARABLE.contains(&k.projectile_class()));
            for team in [Team::Terrorist, Team::CounterTerrorist] {
                assert_eq!(GrenadeKind::from_weapon(k.weapon(team)), Some(k));
                assert_eq!(GrenadeKind::from_weapon(k.item_name(team)), Some(k));
                assert_eq!(GrenadeKind::from_item_def(k.default_item_def(team)), Some(k));
            }
        }
        assert!(!is_projectile(FIRE) && CLEARABLE.contains(&FIRE));
        assert_eq!(GrenadeKind::parse(" Molly "), Some(GrenadeKind::Molotov));
        assert_eq!(GrenadeKind::parse("ak47"), None);
        assert_eq!(GrenadeKind::from_weapon("weapon_ak47"), None);
        assert_eq!(GrenadeKind::from_item_def(7), None);
    }

    /// Each kind's factory is looked up by name in csrs's gamedata.
    #[test]
    fn signatures_are_in_the_gamedata() {
        let gamedata: serde_json::Value = serde_json::from_str(include_str!("../../../gamedata/gamedata.json")).unwrap();
        for k in GrenadeKind::ALL {
            assert!(gamedata["signatures"].get(k.signature_name()).is_some(), "{} isn't in gamedata/gamedata.json", k.signature_name());
        }
    }

    /// The catalog's grenade rows and the kinds are one list.
    #[test]
    fn catalog_rows_are_the_kinds() {
        for w in weapons::of_category(weapons::Category::Grenade) {
            assert!(GrenadeKind::of(w).is_some(), "{} has no kind", w.class);
        }
        for k in GrenadeKind::ALL {
            for c in k.weapons() {
                assert!(weapons::find(c).is_some_and(|w| w.category == weapons::Category::Grenade), "{c} isn't a catalog grenade");
            }
        }
    }

    #[test]
    fn molotov_or_incendiary() {
        let m = GrenadeKind::Molotov;
        assert_eq!(m.default_item_def(Team::Terrorist), 46);
        assert_eq!(m.default_item_def(Team::CounterTerrorist), 48);
        assert_eq!(m.weapon(Team::CounterTerrorist), "weapon_incgrenade");
        assert_eq!(m.item_name(Team::Terrorist), "molotov");
        assert_eq!(m.item_name_of(48, Team::Terrorist), "incgrenade");
        assert_eq!(m.item_name_of(46, Team::CounterTerrorist), "molotov");
        assert_eq!(m.item_name_of(0, Team::CounterTerrorist), "incgrenade");
        assert_eq!(GrenadeKind::Smoke.item_name_of(45, Team::CounterTerrorist), "smokegrenade");
        let t = Throw::new(m, Team::CounterTerrorist, Vector::default(), Vector::default(), Vector::default());
        assert_eq!(t.item_def_or_default(), 48);
        assert_eq!(t.with_item_def(46).item_def_or_default(), 46);
    }

    #[test]
    fn serde_reads_both_spellings() {
        assert_eq!(serde_json::to_string(&GrenadeKind::Molotov).unwrap(), "\"molotov\"");
        assert_eq!(serde_json::from_str::<GrenadeKind>("\"he\"").unwrap(), GrenadeKind::He);
        assert_eq!(serde_json::from_str::<GrenadeKind>("\"Smoke\"").unwrap(), GrenadeKind::Smoke);
        // A flight stored as {origin, angles, velocity[, ang_velocity, item_index]}.
        let f: Flight = serde_json::from_str(r#"{"origin":{"x":1,"y":2,"z":3},"angles":{"x":0,"y":0,"z":0},"velocity":{"x":0,"y":0,"z":0},"item_index":48}"#).unwrap();
        assert_eq!((f.origin, f.item_def, f.ang_velocity), (Vector::new(1.0, 2.0, 3.0), 48, Vector::default()));
        let t = f.to_throw(GrenadeKind::Molotov, Team::Terrorist);
        assert_eq!((t.origin, t.item_def_or_default(), t.thrower), (f.origin, 48, None));
    }

    #[test]
    fn sanity() {
        let z = Vector::default();
        let t = |o: Vector, v: Vector| Throw::new(GrenadeKind::Smoke, Team::Terrorist, o, z, v);
        assert!(t(Vector::new(100.0, -2000.0, 50.0), Vector::new(500.0, 0.0, 300.0)).is_sane());
        assert!(!t(Vector::new(f32::NAN, 0.0, 0.0), z).is_sane());
        assert!(!t(z, Vector::new(0.0, 0.0, 50000.0)).is_sane());
        assert!(!t(Vector::new(40000.0, 0.0, 0.0), z).is_sane());
        assert!(!t(z, z).with_spin(Vector::new(f32::INFINITY, 0.0, 0.0)).is_sane());
    }

    #[test]
    fn errors_name_the_signature() {
        let e = SpawnError::Unavailable { signature: GrenadeKind::Decoy.signature_name(), reason: "not found".into() }.to_string();
        assert!(e.contains(GrenadeKind::Decoy.signature_name()) && e.contains("not found"), "{e}");
    }

    #[test]
    fn estimated_throws() {
        // Looking straight ahead along +x: thrown slightly upwards at 675 u/s.
        let (o, a, v) = estimate_throw(Vector::new(0.0, 0.0, 64.0), Vector::new(0.0, 0.0, 0.0), 1.0);
        assert!((v.length() - 675.0).abs() < 0.5, "{v:?}");
        assert!(v.x > 600.0 && v.z > 0.0 && v.y.abs() < 1e-3, "{v:?}");
        assert!((a.x + 10.0).abs() < 1e-4, "pitch raised by 10 degrees");
        assert!(o.x > 15.0 && o.x < 17.0, "{o:?}");
        // Looking 90 degrees left (+y), down 45: still downwards, slower when lobbed.
        let (_, _, v) = estimate_throw(Vector::new(0.0, 0.0, 0.0), Vector::new(45.0, 90.0, 0.0), 0.0);
        assert!(v.y > 0.0 && v.z < 0.0 && v.x.abs() < 1.0, "{v:?}");
        assert!((v.length() - 202.5).abs() < 0.5);
        // Pitch wrap-around (359 = looking slightly up); NaN strength = full.
        let (_, a, _) = estimate_throw(Vector::default(), Vector::new(359.0, 0.0, 0.0), 1.0);
        assert!(a.x < -1.0);
        let (_, _, v) = estimate_throw(Vector::default(), Vector::default(), f32::NAN);
        assert!((v.length() - 675.0).abs() < 0.5);
    }

    #[test]
    fn finds_rip_relative_leas() {
        // 0x1000: push rbp; lea rdi,[rip+0x10]; lea r14,[rip-0x20]; mov rax,rbx
        let code = [0x55, 0x48, 0x8D, 0x3D, 0x10, 0, 0, 0, 0x4C, 0x8D, 0x35, 0xE0, 0xFF, 0xFF, 0xFF, 0x48, 0x89, 0xD8];
        assert_eq!(lea_targets(&code, 0x1000), vec![0x1000 + 8 + 0x10, 0x1000 + 15 - 0x20]);
        // lea rax,[rbx+8] (not RIP-relative) is ignored
        assert!(lea_targets(&[0x48, 0x8D, 0x43, 0x08, 0, 0, 0, 0, 0], 0).is_empty());
    }

    #[test]
    fn maps() {
        let m = "7f00-7f10 r-xp 0 0:0 0 /lib/x.so\n7f10-7f20 ---p 0 0:0 0\n7f20-7f30 rw-p 0 0:0 0\n";
        let r = parse_maps(m);
        assert_eq!(r, vec![(0x7f00, 0x7f10), (0x7f20, 0x7f30)]);
        assert!(readable(&r, 0x7f00, 0x10));
        assert!(!readable(&r, 0x7f08, 0x10));
    }

    #[test]
    fn anchor_check_in_process() {
        // A fake "function" in this process whose lea points at a string
        // stored after it in the same buffer.
        let mut code = vec![0x55u8, 0x48, 0x8D, 0x3D, 0, 0, 0, 0, 0xC3];
        code.resize(700, 0x90);
        let at = code.len();
        code.extend_from_slice(b"smokegrenade_projectile\0");
        code[4..8].copy_from_slice(&((at - 8) as i32).to_le_bytes());
        let base = code.as_ptr() as usize;
        let ranges = parse_maps(&std::fs::read_to_string("/proc/self/maps").unwrap());
        assert!(anchored(&ranges, base, "smokegrenade_projectile"));
        assert!(!anchored(&ranges, base, "flashbang_projectile"));
        assert!(!anchored(&ranges, 0x10, "smokegrenade_projectile"), "unmapped memory is never read");
    }
}
