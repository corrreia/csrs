//! Physics traces (ray casts), point contents and entity bounds.
//!
//! ```ignore
//! if let Some(hit) = player.aim(trace::MASK_SHOT) {
//!     info!("looking at {:?} ({} units away)", hit.entity.map(|e| e.classname()), hit.distance());
//! }
//! let clear = trace::line(a, b, trace::MASK_SOLID, None).is_none_or(|h| !h.did_hit);
//! ```

use csrs_abi::TraceResult;

use crate::entity::{Entity, Vector};
use crate::private::host;

pub const CONTENTS_SOLID: u64 = 0x1;
pub const CONTENTS_HITBOX: u64 = 0x2;
pub const CONTENTS_SKY: u64 = 0x8;
pub const CONTENTS_PLAYER_CLIP: u64 = 0x10;
pub const CONTENTS_WINDOW: u64 = 0x1000;
pub const CONTENTS_WATER: u64 = 0x8000;
pub const CONTENTS_PLAYER: u64 = 0x40000;
pub const CONTENTS_NPC: u64 = 0x80000;
pub const CONTENTS_DEBRIS: u64 = 0x100000;
/// World, windows, players (like movement collisions).
pub const MASK_SOLID: u64 = 0xC3001;
pub const MASK_PLAYERSOLID: u64 = 0xC3011;
pub const MASK_WATER: u64 = 0x18000;
/// What bullets hit (incl. hitboxes).
pub const MASK_SHOT: u64 = 0x1C1003;
pub const MASK_SHOT_HULL: u64 = 0x1C3001;
pub const MASK_SHOT_BRUSHONLY: u64 = 0x101001;
pub const MASK_SOLID_BRUSHONLY: u64 = 0x3001;

/// A trace result.
#[derive(Debug, Clone, Copy)]
pub struct Hit {
    pub start: Vector,
    pub end: Vector,
    pub normal: Vector,
    /// Fraction of the way from start to end (1.0 = nothing hit).
    pub fraction: f32,
    pub did_hit: bool,
    pub start_in_solid: bool,
    /// The entity that was hit (the world is an entity too).
    pub entity: Option<Entity>,
    pub contents: u64,
    pub hitbox_bone: i32,
}

impl Hit {
    pub fn distance(&self) -> f32 {
        let d = Vector::new(self.end.x - self.start.x, self.end.y - self.start.y, self.end.z - self.start.z);
        d.length()
    }
}

fn v(a: [f32; 3]) -> Vector {
    Vector::new(a[0], a[1], a[2])
}

fn run(start: Vector, end: Vector, hull: Option<(Vector, Vector)>, mask: u64, ignore: Option<&Entity>) -> Option<Hit> {
    let s = [start.x, start.y, start.z];
    let e = [end.x, end.y, end.z];
    let (mins, maxs) = hull.map(|(a, b)| ([a.x, a.y, a.z], [b.x, b.y, b.z])).unwrap_or_default();
    let (pm, px) = if hull.is_some() { (mins.as_ptr(), maxs.as_ptr()) } else { (std::ptr::null(), std::ptr::null()) };
    let ig = ignore.map(|e| e.as_ptr()).unwrap_or(std::ptr::null_mut());
    let mut out = TraceResult::default();
    // Interact as "everything solid" by default, with the given mask.
    let ok = unsafe { (host().trace)(s.as_ptr(), e.as_ptr(), pm, px, ig, CONTENTS_SOLID, mask, 0, &mut out) };
    ok.then(|| Hit {
        start: v(out.start),
        end: v(out.end),
        normal: v(out.normal),
        fraction: out.fraction,
        did_hit: out.did_hit,
        start_in_solid: out.start_in_solid,
        entity: std::ptr::NonNull::new(out.entity).map(|p| Entity::from_ptr(p.as_ptr())),
        contents: out.contents,
        hitbox_bone: out.hitbox_bone,
    })
}

/// Line trace from `start` to `end` against `mask`, optionally ignoring an entity.
pub fn line(start: Vector, end: Vector, mask: u64, ignore: Option<&Entity>) -> Option<Hit> {
    run(start, end, None, mask, ignore)
}

/// Box (hull) trace with the given bounds relative to the moving point.
pub fn hull(start: Vector, end: Vector, mins: Vector, maxs: Vector, mask: u64, ignore: Option<&Entity>) -> Option<Hit> {
    run(start, end, Some((mins, maxs)), mask, ignore)
}

/// Unit direction for pitch/yaw angles (degrees).
pub fn forward(angles: Vector) -> Vector {
    let (p, y) = (angles.x.to_radians(), angles.y.to_radians());
    Vector::new(p.cos() * y.cos(), p.cos() * y.sin(), -p.sin())
}

/// Trace from `start` along `angles` for `distance` units.
pub fn along(start: Vector, angles: Vector, distance: f32, mask: u64, ignore: Option<&Entity>) -> Option<Hit> {
    let f = forward(angles);
    line(start, Vector::new(start.x + f.x * distance, start.y + f.y * distance, start.z + f.z * distance), mask, ignore)
}

/// Contents bits (CONTENTS_*) at a point, filtered by `mask`.
pub fn point_contents(pos: Vector, mask: u64) -> u64 {
    let p = [pos.x, pos.y, pos.z];
    unsafe { (host().point_contents)(p.as_ptr(), mask) }
}

/// World-space bounding box of an entity.
pub fn bounds(entity: &Entity) -> Option<(Vector, Vector)> {
    let (mut a, mut b) = ([0f32; 3], [0f32; 3]);
    unsafe { (host().entity_aabb)(entity.as_ptr(), a.as_mut_ptr(), b.as_mut_ptr()) }.then(|| (v(a), v(b)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn forward_vectors() {
        let f = super::forward(crate::entity::Vector::new(0.0, 90.0, 0.0));
        assert!(f.x.abs() < 1e-5 && (f.y - 1.0).abs() < 1e-5);
        let down = super::forward(crate::entity::Vector::new(90.0, 0.0, 0.0));
        assert!((down.z + 1.0).abs() < 1e-5);
    }
}
