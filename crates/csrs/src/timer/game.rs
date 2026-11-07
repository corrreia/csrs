//! The game side of the timer: who touched a trigger or pressed a button,
//! where a trigger is, the speed cap, jump samples and the map scan. The
//! general pawn helpers (positions, teleports, move types, the player a
//! spectator watches) live in [`crate::pawns`] and are re-exported here.
//! Thin on purpose: none of it runs in unit tests.

use crate::entity::{Entity, Vector};
use crate::schema::{CBaseModelEntity, CCSPlayerPawn, EntityClass};
use crate::{Ctx, Output, Player};

pub use crate::pawns::*;

use super::jumps::Sample;
use super::zones::{Aabb, EntityZone, NamePatterns, ZoneKind, ZoneSource};

/// Slows a live player down to `cap` horizontal speed (vertical kept). True if it did.
pub fn enforce_cap(p: Player, cap: f32) -> bool {
    match velocity(p).and_then(|v| super::speed::capped(v, cap)) {
        Some(v) => set_velocity(p, v),
        None => false,
    }
}

/// This tick's movement sample for [`super::jumps::Tracker`].
pub fn sample(pawn: CCSPlayerPawn, tick: i64) -> Option<Sample> {
    let e = pawn.as_entity();
    Some(Sample { tick, on_ground: on_ground(pawn), pos: e.origin()?, vel: e.velocity().unwrap_or_default(), walking: is_walking(pawn) })
}

/// World-space bounds of a brush entity (a `trigger_*` or `func_*`, such as a
/// trigger or a button): origin + collision mins/maxs. None for other
/// entities and without a collision box.
pub fn bounds(e: Entity) -> Option<Aabb> {
    let class = e.classname();
    if !(class.starts_with("trigger_") || class.starts_with("func_")) {
        return None;
    }
    let origin = e.origin()?;
    // SAFETY: trigger_* and func_* entities are CBaseModelEntity (with the embedded collision property).
    let model = unsafe { CBaseModelEntity::from_entity(e) };
    let c = model.collision()?;
    let (mn, mx) = (c.mins(), c.maxs());
    if mn == mx {
        return None;
    }
    Some(Aabb::new(origin + mn, origin + mx))
}

/// The entity classes zones are made of, and how they report players.
pub const ZONE_CLASSES: [(&str, ZoneSource); 2] = [("trigger_multiple", ZoneSource::Trigger), ("func_button", ZoneSource::Button)];

/// Every trigger and button whose name is a zone. Walks the entity list:
/// once per map, not per tick.
pub fn scan(ctx: &Ctx, patterns: &NamePatterns) -> Vec<EntityZone> {
    let mut out = Vec::new();
    for e in ctx.entities() {
        let class = e.classname();
        let Some(source) = ZONE_CLASSES.iter().find(|c| c.0 == class).map(|c| c.1) else { continue };
        let name = e.name();
        if let Some(kind) = patterns.classify(&name) {
            out.push(EntityZone { name, kind, source, bounds: bounds(e) });
        }
    }
    out
}

/// The player and zone of an entity output (`OnStartTouch`, `OnEndTouch`,
/// `OnPressed`): the caller's name through `classify` (e.g.
/// `|n| zones.entity_kind(n)`), the activator as a connected player.
pub fn output_zone(out: &Output, classify: impl FnOnce(&str) -> Option<ZoneKind>) -> Option<(Player, ZoneKind)> {
    let kind = classify(&out.caller?.name())?;
    let p = player_of(out.activator?)?;
    Some((p, kind))
}

/// A standing spot on the floor of a box: traces down from its centre (the
/// floor may be below the box's bottom, or the box may sit in the ground).
pub fn floor_spot(b: &Aabb) -> Vector {
    let c = b.center();
    let top = Vector::new(c.x, c.y, b.max.z - 1.0);
    let below = Vector::new(c.x, c.y, b.min.z - 64.0);
    match crate::trace::line(top, below, crate::trace::MASK_PLAYERSOLID, None) {
        Some(h) if h.did_hit && !h.start_in_solid => Vector::new(h.end.x, h.end.y, h.end.z + 2.0),
        _ => b.floor_center(),
    }
}
