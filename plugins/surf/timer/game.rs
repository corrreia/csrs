//! The game side of the timer: who touched a trigger, where a trigger is,
//! where a player is and how fast they go, putting them somewhere. Thin on
//! purpose (none of it runs in unit tests).

use csrs::Player;
use csrs::entity::{Entity, Pawn, Vector};
use csrs::schema::{CBaseModelEntity, EntityClass};

use super::zones::{Aabb, NamePatterns, ZoneKind};

pub fn arr(v: Vector) -> [f32; 3] {
    [v.x, v.y, v.z]
}

pub fn vec3(a: [f32; 3]) -> Vector {
    Vector::new(a[0], a[1], a[2])
}

/// The player whose pawn is `e` (a trigger output's activator), if a human or bot pawn.
pub fn player_of(e: Entity) -> Option<Player> {
    if e.classname() != "player" {
        return None;
    }
    let c = Pawn(e).controller()?;
    let p = Player::from_slot(c.index() - 1);
    p.is_connected().then_some(p)
}

/// The live pawn of a player.
pub fn live_pawn(p: Player) -> Option<Pawn> {
    p.pawn().filter(|pw| pw.is_alive())
}

/// Feet position of a live player.
pub fn position(p: Player) -> Option<[f32; 3]> {
    live_pawn(p)?.origin().map(arr)
}

pub fn velocity(p: Player) -> Option<[f32; 3]> {
    live_pawn(p)?.velocity().map(arr)
}

/// View angles of a player.
pub fn angles(p: Player) -> Option<[f32; 3]> {
    p.eye_angles().map(arr)
}

/// Puts a live player at `pos` (looking along `ang` if given), standing still.
pub fn teleport(p: Player, pos: [f32; 3], ang: Option<[f32; 3]>) -> bool {
    let Some(pawn) = live_pawn(p) else { return false };
    pawn.teleport(Some(vec3(pos)), ang.map(vec3), Some(Vector::default()))
}

/// Sets a live player's velocity.
pub fn set_velocity(p: Player, v: [f32; 3]) -> bool {
    let Some(pawn) = live_pawn(p) else { return false };
    pawn.teleport(None, None, Some(vec3(v)))
}

/// World-space bounds of a brush entity (a trigger): origin + collision mins/maxs.
pub fn bounds(e: Entity) -> Option<Aabb> {
    let origin = e.origin()?;
    // Every trigger is a CBaseModelEntity (it has the embedded collision property).
    let model = unsafe { CBaseModelEntity::from_entity(e) };
    let c = model.collision()?;
    let (mn, mx) = (c.mins(), c.maxs());
    if mn == mx {
        return None;
    }
    Some(Aabb::new([origin.x + mn.x, origin.y + mn.y, origin.z + mn.z], [origin.x + mx.x, origin.y + mx.y, origin.z + mx.z]))
}

/// A zone the map provides.
#[derive(Debug, Clone)]
pub struct TriggerZone {
    pub name: String,
    pub kind: ZoneKind,
    pub bounds: Option<Aabb>,
}

/// Trigger classes zones are made of.
pub const TRIGGER_CLASSES: [&str; 1] = ["trigger_multiple"];

/// Every trigger whose name is a zone. Walks the entity list: once per map, not per tick.
pub fn scan_triggers(ctx: &csrs::Ctx, patterns: &NamePatterns) -> Vec<TriggerZone> {
    let mut out = Vec::new();
    for class in TRIGGER_CLASSES {
        for e in ctx.entities_by_class(class) {
            let name = e.name();
            if let Some(kind) = patterns.classify(&name) {
                out.push(TriggerZone { name, kind, bounds: bounds(e) });
            }
        }
    }
    out
}

/// A standing spot on the floor of a box: traces down from its centre (the
/// floor may be below the box's bottom or the box may sit in the ground).
pub fn floor_spot(b: &Aabb) -> [f32; 3] {
    let c = b.center();
    let top = Vector::new(c[0], c[1], b.max[2] - 1.0);
    let below = Vector::new(c[0], c[1], b.min[2] - 64.0);
    match csrs::trace::line(top, below, csrs::trace::MASK_PLAYERSOLID, None) {
        Some(h) if h.did_hit && !h.start_in_solid => [h.end.x, h.end.y, h.end.z + 2.0],
        _ => b.floor_center(),
    }
}
