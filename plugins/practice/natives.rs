//! The game's grenade projectile factories (`CSmokeGrenadeProjectile::Create`
//! and friends), used by !rethrow and !throwindex.
//!
//! Signatures come from an optional `gamedata.json` in the plugin folder
//! (same format as other csrs plugins: `signatures.<name>.{library,linux}`).
//! Nothing is called unless:
//! - the signature matches in the loaded library, and
//! - the function it points to loads the expected projectile classname
//!   (e.g. "smokegrenade_projectile") within its first bytes: a wrong or
//!   outdated signature that lands in another function is rejected instead of
//!   being called with the wrong arguments.
//!
//! Calling convention, read from the game's own point_script
//! `Instance.SpawnGrenadeProjectile()` call sites: `(const Vector* origin,
//! const QAngle* angles, const Vector* velocity, const Vector* angVelocity,
//! CCSPlayerPawn* thrower_or_null, int itemDefIndex)`, plus a 7th `int team`
//! for the smoke (2 = terrorist smoke colour). The HE factory ignores the
//! `xmm0` float the script passes. The bundled `gamedata.json` holds our own
//! signatures for these five functions.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

use csrs::entity::find_signature;
use csrs::prelude::*;

use crate::grenade::GrenadeKind;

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

/// Signature name in gamedata.json for each grenade.
pub fn signature_name(kind: GrenadeKind) -> &'static str {
    match kind {
        GrenadeKind::Smoke => "CSmokeGrenadeProjectile::Create",
        GrenadeKind::Flash => "CFlashbangProjectile::Create",
        GrenadeKind::He => "CHEGrenadeProjectile::Create",
        GrenadeKind::Molotov => "CMolotovProjectile::Create",
        GrenadeKind::Decoy => "CDecoyProjectile::Create",
    }
}

/// Item definition index the factory gets when the throw didn't record one.
pub fn default_item_def(kind: GrenadeKind, team: Team) -> i32 {
    match kind {
        GrenadeKind::Flash => 43,
        GrenadeKind::He => 44,
        GrenadeKind::Smoke => 45,
        GrenadeKind::Molotov if team == Team::CounterTerrorist => 48, // incendiary
        GrenadeKind::Molotov => 46,
        GrenadeKind::Decoy => 47,
    }
}

/// Rejects values no real throw has (NaN, off-map, absurd speeds).
pub fn sane(origin: Vector, angles: Vector, velocity: Vector, ang_velocity: Vector) -> bool {
    let ok = |v: Vector, limit: f32| [v.x, v.y, v.z].iter().all(|c| c.is_finite() && c.abs() < limit);
    ok(origin, 32768.0) && ok(angles, 360.0 * 16.0) && ok(velocity, 10000.0) && ok(ang_velocity, 1.0e5)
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

/// Why a factory can't be used, or its address.
fn factory(dir: &std::path::Path, kind: GrenadeKind) -> Result<usize, String> {
    let mut cache = RESOLVED.lock().unwrap_or_else(|p| p.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(r) = cache.get(&kind) {
        return r.clone();
    }
    let r = resolve(dir, kind);
    match &r {
        Ok(addr) => info!("practice: {} resolved at {addr:#x}", signature_name(kind)),
        Err(e) => warn!("practice: {} unavailable: {e}", signature_name(kind)),
    }
    cache.insert(kind, r.clone());
    r
}

fn resolve(dir: &std::path::Path, kind: GrenadeKind) -> Result<usize, String> {
    let path = dir.join("gamedata.json");
    let text = std::fs::read_to_string(&path).map_err(|_| format!("{} not found", path.display()))?;
    let gd: GameData = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let name = signature_name(kind);
    let sig = gd.signatures.get(name).ok_or_else(|| format!("no signature '{name}' in gamedata.json"))?;
    let addr = find_signature(&sig.library, &sig.linux).ok_or("signature not found (outdated gamedata?)")? as usize;
    let class = crate::grenade::projectile_class(kind);
    if !anchored(addr, class) {
        return Err(format!("the function found doesn't reference \"{class}\" (wrong signature?)"));
    }
    Ok(addr)
}

/// Readable address ranges of this process.
fn readable_ranges() -> Vec<(usize, usize)> {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    parse_maps(&maps)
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
    let ranges = readable_ranges();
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
pub enum Unavailable {
    /// The factory isn't usable (no/bad gamedata); the reason is logged.
    Factory,
    /// The recorded values are not a real throw.
    BadData,
    /// The game returned nothing.
    Failed,
}

/// What to spawn.
pub struct Spawn {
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

/// Creates the projectile through the game's own factory (it flies, bounces
/// and detonates like a real throw).
pub fn spawn(ctx: &Ctx, s: &Spawn) -> Result<Entity, Unavailable> {
    if !sane(s.origin, s.angles, s.velocity, s.ang_velocity) {
        return Err(Unavailable::BadData);
    }
    let addr = factory(&ctx.plugin_dir(), s.kind).map_err(|_| Unavailable::Factory)?;
    let (o, a, v, av) = (V4::new(s.origin), V4::new(s.angles), V4::new(s.velocity), V4::new(s.ang_velocity));
    let ent = unsafe {
        if s.kind == GrenadeKind::Smoke {
            let f: Create7 = std::mem::transmute::<usize, Create7>(addr);
            f(&o, &a, &v, &av, s.thrower, s.item_def, s.team as i32)
        } else {
            let f: Create6 = std::mem::transmute::<usize, Create6>(addr);
            f(&o, &a, &v, &av, s.thrower, s.item_def)
        }
    };
    if ent.is_null() {
        return Err(Unavailable::Failed);
    }
    let e = Entity::from_ptr(ent);
    let class = e.classname();
    let want = crate::grenade::projectile_class(s.kind);
    if class != want {
        warn!("practice: {} returned a '{class}', expected '{want}'", signature_name(s.kind));
    }
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_defs() {
        assert_eq!(default_item_def(GrenadeKind::Molotov, Team::Terrorist), 46);
        assert_eq!(default_item_def(GrenadeKind::Molotov, Team::CounterTerrorist), 48);
        assert_eq!(default_item_def(GrenadeKind::Smoke, Team::Terrorist), 45);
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
        assert!(anchored(base, "smokegrenade_projectile"));
        assert!(!anchored(base, "flashbang_projectile"));
    }
}
