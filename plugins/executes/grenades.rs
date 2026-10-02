//! Throwing grenades from code: the game's own projectile factories
//! (`CSmokeGrenadeProjectile::Create` and friends), so a scripted smoke flies,
//! bounces and blooms like a real throw.
//!
//! Copied from the practice plugin (`plugins/practice/natives.rs` and
//! `grenade.rs`, same project and licence), made self-contained (serde,
//! serde_json, csrs) so it can move into a shared library plugin:
//! [`GrenadeKind`], [`spawn`] (with the same safety checks), [`flash_entity`]
//! (a flashbang without the factory) and [`estimate_throw`] (a throw worked
//! out from an eye position and angles).
//!
//! Signatures come from `gamedata.json` in the plugin folder
//! (`signatures.<name>.{library,linux}`, the practice plugin's file). Nothing
//! is called unless the signature matches in the loaded library and the
//! function it points to loads the expected projectile classname (e.g.
//! "smokegrenade_projectile") within its first bytes: a wrong or outdated
//! signature that lands in another function is rejected instead of being
//! called with the wrong arguments.
//!
//! Calling convention (read from the game's point_script
//! `Instance.SpawnGrenadeProjectile()` call sites): `(const Vector* origin,
//! const QAngle* angles, const Vector* velocity, const Vector* angVelocity,
//! CCSPlayerPawn* thrower_or_null, int itemDefIndex)`, plus a 7th `int team`
//! for the smoke (2 = terrorist smoke colour).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

use csrs::entity::find_signature;
use csrs::prelude::*;
use csrs::schema::CBaseCSGrenadeProjectile;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrenadeKind {
    Smoke,
    Flash,
    He,
    Molotov,
    Decoy,
}

/// Projectile classes created by thrown grenades.
pub const PROJECTILES: &[&str] = &["smokegrenade_projectile", "flashbang_projectile", "hegrenade_projectile", "molotov_projectile", "decoy_projectile"];

impl GrenadeKind {
    pub const ALL: [GrenadeKind; 5] = [GrenadeKind::Smoke, GrenadeKind::Flash, GrenadeKind::He, GrenadeKind::Molotov, GrenadeKind::Decoy];

    pub fn from_projectile(class: &str) -> Option<GrenadeKind> {
        Some(match class {
            "smokegrenade_projectile" => GrenadeKind::Smoke,
            "flashbang_projectile" => GrenadeKind::Flash,
            "hegrenade_projectile" => GrenadeKind::He,
            "molotov_projectile" => GrenadeKind::Molotov,
            "decoy_projectile" => GrenadeKind::Decoy,
            _ => return None,
        })
    }

    /// What people type ("smoke", "molly", "he", ...).
    pub fn parse(s: &str) -> Option<GrenadeKind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "smoke" | "smokes" | "smokegrenade" => GrenadeKind::Smoke,
            "flash" | "flashes" | "flashbang" => GrenadeKind::Flash,
            "he" | "hes" | "nade" | "grenade" | "hegrenade" => GrenadeKind::He,
            "molly" | "mollies" | "molotov" | "molotovs" | "inc" | "incendiary" | "incgrenade" | "fire" => GrenadeKind::Molotov,
            "decoy" | "decoys" => GrenadeKind::Decoy,
            _ => return None,
        })
    }

    /// The name used in files and commands.
    pub fn name(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "smoke",
            GrenadeKind::Flash => "flash",
            GrenadeKind::He => "he",
            GrenadeKind::Molotov => "molotov",
            GrenadeKind::Decoy => "decoy",
        }
    }

    /// Designer name of the projectile.
    pub fn projectile_class(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "smokegrenade_projectile",
            GrenadeKind::Flash => "flashbang_projectile",
            GrenadeKind::He => "hegrenade_projectile",
            GrenadeKind::Molotov => "molotov_projectile",
            GrenadeKind::Decoy => "decoy_projectile",
        }
    }

    /// Weapon name (for UI pictures and giving it).
    pub fn weapon(self, team: Team) -> &'static str {
        match self {
            GrenadeKind::Smoke => "smokegrenade",
            GrenadeKind::Flash => "flashbang",
            GrenadeKind::He => "hegrenade",
            GrenadeKind::Decoy => "decoy",
            GrenadeKind::Molotov if team == Team::CounterTerrorist => "incgrenade",
            GrenadeKind::Molotov => "molotov",
        }
    }

    /// Signature name in gamedata.json.
    pub fn signature_name(self) -> &'static str {
        match self {
            GrenadeKind::Smoke => "CSmokeGrenadeProjectile::Create",
            GrenadeKind::Flash => "CFlashbangProjectile::Create",
            GrenadeKind::He => "CHEGrenadeProjectile::Create",
            GrenadeKind::Molotov => "CMolotovProjectile::Create",
            GrenadeKind::Decoy => "CDecoyProjectile::Create",
        }
    }

    /// Item definition index the factory gets when none was recorded.
    pub fn default_item_def(self, team: Team) -> i32 {
        match self {
            GrenadeKind::Flash => 43,
            GrenadeKind::He => 44,
            GrenadeKind::Smoke => 45,
            GrenadeKind::Molotov if team == Team::CounterTerrorist => 48, // incendiary
            GrenadeKind::Molotov => 46,
            GrenadeKind::Decoy => 47,
        }
    }
}

/// Rejects values no real throw has (NaN, off-map, absurd speeds).
pub fn sane(origin: Vector, angles: Vector, velocity: Vector, ang_velocity: Vector) -> bool {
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

#[derive(serde::Deserialize)]
struct Sig {
    library: String,
    linux: String,
}

#[derive(serde::Deserialize)]
struct GameData {
    #[serde(default)]
    signatures: HashMap<String, Sig>,
}

/// Resolved factories (address or why not), per plugin load.
static RESOLVED: Mutex<Option<HashMap<GrenadeKind, Result<usize, String>>>> = Mutex::new(None);

/// The factory's address, or why it can't be used (logged once).
pub fn factory(dir: &std::path::Path, kind: GrenadeKind) -> Result<usize, String> {
    let mut cache = RESOLVED.lock().unwrap_or_else(|p| p.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(r) = cache.get(&kind) {
        return r.clone();
    }
    let r = resolve(dir, kind);
    match &r {
        Ok(addr) => info!("{} resolved at {addr:#x}", kind.signature_name()),
        Err(e) => warn!("{} unavailable: {e}", kind.signature_name()),
    }
    cache.insert(kind, r.clone());
    r
}

fn resolve(dir: &std::path::Path, kind: GrenadeKind) -> Result<usize, String> {
    let path = dir.join("gamedata.json");
    let text = std::fs::read_to_string(&path).map_err(|_| format!("{} not found", path.display()))?;
    let gd: GameData = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = kind.signature_name();
    let sig = gd.signatures.get(name).ok_or_else(|| format!("no signature '{name}' in gamedata.json"))?;
    let addr = find_signature(&sig.library, &sig.linux).ok_or("signature not found (outdated gamedata?)")? as usize;
    let class = kind.projectile_class();
    if !anchored(addr, class) {
        return Err(format!("the function found doesn't reference \"{class}\" (wrong signature?)"));
    }
    Ok(addr)
}

/// `start-end perms ...` lines of /proc/<pid>/maps with read permission.
pub fn parse_maps(maps: &str) -> Vec<(usize, usize)> {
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

/// True if one of the first bytes of the function at `addr` is a RIP-relative
/// `lea reg, [rip+disp32]` of the C string `expected`.
fn anchored(addr: usize, expected: &str) -> bool {
    const WINDOW: usize = 640;
    let ranges = parse_maps(&std::fs::read_to_string("/proc/self/maps").unwrap_or_default());
    if !readable(&ranges, addr, WINDOW + 8) {
        return false;
    }
    let code = unsafe { std::slice::from_raw_parts(addr as *const u8, WINDOW + 8) };
    lea_targets(code, addr).into_iter().any(|target| {
        let want = expected.as_bytes();
        readable(&ranges, target, want.len() + 1) && {
            let bytes = unsafe { std::slice::from_raw_parts(target as *const u8, want.len() + 1) };
            &bytes[..want.len()] == want && bytes[want.len()] == 0
        }
    })
}

/// Targets of `lea r64, [rip+disp32]` (REX.W / REX.WR 8D, ModRM mod=00 rm=101)
/// in `code`, which starts at address `base`.
pub fn lea_targets(code: &[u8], base: usize) -> Vec<usize> {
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

/// Why a throw couldn't be spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// The factory isn't usable (no/bad gamedata); the reason is logged.
    Factory,
    /// The values are not a real throw.
    BadData,
    /// The game returned nothing.
    Failed,
}

/// What to spawn.
pub struct Throw {
    pub kind: GrenadeKind,
    pub origin: Vector,
    pub angles: Vector,
    pub velocity: Vector,
    pub ang_velocity: Vector,
    pub item_def: i32,
    pub team: Team,
    /// The thrower's live pawn (null = no thrower).
    pub thrower: *mut c_void,
}

/// Creates the projectile through the game's own factory.
pub fn spawn(plugin_dir: &std::path::Path, t: &Throw) -> Result<Entity, Unavailable> {
    if !sane(t.origin, t.angles, t.velocity, t.ang_velocity) {
        return Err(Unavailable::BadData);
    }
    let addr = factory(plugin_dir, t.kind).map_err(|_| Unavailable::Factory)?;
    let (o, a, v, av) = (V4::new(t.origin), V4::new(t.angles), V4::new(t.velocity), V4::new(t.ang_velocity));
    let ent = unsafe {
        if t.kind == GrenadeKind::Smoke {
            let f: Create7 = std::mem::transmute::<usize, Create7>(addr);
            f(&o, &a, &v, &av, t.thrower, t.item_def, t.team as i32)
        } else {
            let f: Create6 = std::mem::transmute::<usize, Create6>(addr);
            f(&o, &a, &v, &av, t.thrower, t.item_def)
        }
    };
    if ent.is_null() {
        return Err(Unavailable::Failed);
    }
    let e = Entity::from_ptr(ent);
    let class = e.classname();
    if class != t.kind.projectile_class() {
        warn!("{} returned a '{class}', expected '{}'", t.kind.signature_name(), t.kind.projectile_class());
    }
    Ok(e)
}

/// A flashbang without the factory (a plain entity, launched; MatchZy and
/// the CS2 executes ports do the same). Needs the `entities` capability.
pub fn flash_entity(ctx: &Ctx, origin: Vector, angles: Vector, velocity: Vector, team: Team) -> Option<Entity> {
    if !sane(origin, angles, velocity, Vector::default()) {
        return None;
    }
    let e = ctx.create_entity("flashbang_projectile")?;
    e.spawn();
    let g = unsafe { CBaseCSGrenadeProjectile::from_entity(e) };
    g.set_initial_position(origin);
    g.set_initial_velocity(velocity);
    g.set_team_num(team as u8);
    e.teleport(Some(origin), Some(angles), Some(velocity));
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for k in GrenadeKind::ALL {
            assert_eq!(GrenadeKind::parse(k.name()), Some(k));
            assert_eq!(GrenadeKind::from_projectile(k.projectile_class()), Some(k));
            assert!(PROJECTILES.contains(&k.projectile_class()));
        }
        assert_eq!(GrenadeKind::parse("Molly"), Some(GrenadeKind::Molotov));
        assert_eq!(GrenadeKind::parse("ak47"), None);
        assert_eq!(GrenadeKind::Molotov.default_item_def(Team::Terrorist), 46);
        assert_eq!(GrenadeKind::Molotov.default_item_def(Team::CounterTerrorist), 48);
        assert_eq!(GrenadeKind::Molotov.weapon(Team::CounterTerrorist), "incgrenade");
    }

    #[test]
    fn sanity() {
        let z = Vector::default();
        assert!(sane(Vector::new(100.0, -2000.0, 50.0), z, Vector::new(500.0, 0.0, 300.0), z));
        assert!(!sane(Vector::new(f32::NAN, 0.0, 0.0), z, z, z));
        assert!(!sane(z, z, Vector::new(0.0, 0.0, 50000.0), z));
        assert!(!sane(Vector::new(40000.0, 0.0, 0.0), z, z, z));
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
        // Pitch wrap-around (359 = looking slightly up).
        let (_, a, _) = estimate_throw(Vector::default(), Vector::new(359.0, 0.0, 0.0), 1.0);
        assert!(a.x < -1.0);
    }

    #[test]
    fn finds_rip_relative_leas() {
        let code = [0x55, 0x48, 0x8D, 0x3D, 0x10, 0, 0, 0, 0x4C, 0x8D, 0x35, 0xE0, 0xFF, 0xFF, 0xFF, 0x48, 0x89, 0xD8];
        assert_eq!(lea_targets(&code, 0x1000), vec![0x1000 + 8 + 0x10, 0x1000 + 15 - 0x20]);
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
        let mut code = vec![0x55u8, 0x48, 0x8D, 0x3D, 0, 0, 0, 0, 0xC3];
        code.resize(700, 0x90);
        let at = code.len();
        code.extend_from_slice(b"smokegrenade_projectile\0");
        code[4..8].copy_from_slice(&((at - 8) as i32).to_le_bytes());
        let base = code.as_ptr() as usize;
        assert!(anchored(base, "smokegrenade_projectile"));
        assert!(!anchored(base, "flashbang_projectile"));
    }
}
