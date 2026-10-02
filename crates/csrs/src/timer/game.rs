//! The game side of the timer: who touched a trigger or pressed a button,
//! where a trigger is, where a player is, how they move and look, putting
//! them somewhere, ground / noclip / move type, who a spectator watches.
//! Thin on purpose: none of it runs in unit tests.

use crate::entity::{Entity, Vector};
use crate::schema::{CBaseModelEntity, CCSPlayerController, CCSPlayerPawn, EntityClass, MoveType_t};
use crate::{Ctx, Output, Player};

use super::jumps::Sample;
use super::zones::{Aabb, EntityZone, NamePatterns, ZoneKind, ZoneSource};

/// `FL_ONGROUND` in `m_fFlags`.
const FL_ONGROUND: u32 = 1;

/// Where a pawn is, where it looks and how it moves (a checkpoint, a pause,
/// a start position). Serializable.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Spot {
    /// Feet position.
    pub pos: Vector,
    /// View angles.
    pub ang: Vector,
    /// Velocity.
    pub vel: Vector,
}

/// The connected player whose pawn (or controller) `e` is: a trigger
/// output's activator, a button's presser, a spectator's target.
pub fn player_of(e: Entity) -> Option<Player> {
    let p = match e.classname().as_str() {
        "player" => crate::Pawn(e).controller().map(|c| Player::from_slot(c.index() - 1))?,
        "cs_player_controller" => Player::from_slot(e.index() - 1),
        _ => return None,
    };
    p.is_connected().then_some(p)
}

/// The player's live pawn.
pub fn live_pawn(p: Player) -> Option<CCSPlayerPawn> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    CCSPlayerPawn::try_from(pawn).ok()
}

/// A live pawn's spot.
pub fn spot_of(pawn: CCSPlayerPawn) -> Option<Spot> {
    let e = pawn.as_entity();
    Some(Spot { pos: e.origin()?, ang: pawn.eye_angles(), vel: e.velocity().unwrap_or_default() })
}

/// A live player's spot.
pub fn spot(p: Player) -> Option<Spot> {
    spot_of(live_pawn(p)?)
}

/// Feet position of a live player.
pub fn position(p: Player) -> Option<Vector> {
    live_pawn(p)?.as_entity().origin()
}

/// Velocity of a live player.
pub fn velocity(p: Player) -> Option<Vector> {
    live_pawn(p)?.as_entity().velocity()
}

/// View angles of a live player.
pub fn angles(p: Player) -> Option<Vector> {
    Some(live_pawn(p)?.eye_angles())
}

/// Puts a live player at `pos` (looking along `ang` if given), standing still.
pub fn teleport(p: Player, pos: Vector, ang: Option<Vector>) -> bool {
    let Some(pawn) = live_pawn(p) else { return false };
    pawn.as_entity().teleport(Some(pos), ang, Some(Vector::default()))
}

/// Puts a pawn at a spot, standing still or (`keep_velocity`) moving as it was.
pub fn teleport_to(pawn: CCSPlayerPawn, spot: &Spot, keep_velocity: bool) -> bool {
    let vel = if keep_velocity { spot.vel } else { Vector::default() };
    pawn.as_entity().teleport(Some(spot.pos), Some(spot.ang), Some(vel))
}

/// Sets a live player's velocity.
pub fn set_velocity(p: Player, v: Vector) -> bool {
    let Some(pawn) = live_pawn(p) else { return false };
    pawn.as_entity().teleport(None, None, Some(v))
}

/// Slows a live player down to `cap` horizontal speed (vertical kept). True if it did.
pub fn enforce_cap(p: Player, cap: f32) -> bool {
    match velocity(p).and_then(|v| super::speed::capped(v, cap)) {
        Some(v) => set_velocity(p, v),
        None => false,
    }
}

/// Standing on something.
pub fn on_ground(pawn: CCSPlayerPawn) -> bool {
    pawn.flags() & FL_ONGROUND != 0
}

/// Flying through walls.
pub fn is_noclip(pawn: CCSPlayerPawn) -> bool {
    pawn.move_type() == MoveType_t::MOVETYPE_NOCLIP
}

/// Moving normally (not noclip, ladder, frozen...).
pub fn is_walking(pawn: CCSPlayerPawn) -> bool {
    pawn.move_type() == MoveType_t::MOVETYPE_WALK
}

/// Sets how a pawn moves (`MOVETYPE_NONE` freezes, `MOVETYPE_NOCLIP`,
/// `MOVETYPE_WALK` back to normal): both the move type and the actual one.
pub fn set_move_type(pawn: CCSPlayerPawn, mt: MoveType_t) {
    pawn.set_move_type(mt);
    pawn.set_actual_move_type(mt);
}

/// This tick's movement sample for [`super::jumps::Tracker`].
pub fn sample(pawn: CCSPlayerPawn, tick: i64) -> Option<Sample> {
    let e = pawn.as_entity();
    Some(Sample { tick, on_ground: on_ground(pawn), pos: e.origin()?, vel: e.velocity().unwrap_or_default(), walking: is_walking(pawn) })
}

/// The player a dead player or spectator is watching (for their HUD).
pub fn observed(p: Player) -> Option<Player> {
    let c = CCSPlayerController::from(p.controller()?);
    let target = c.observer_pawn()?.observer_services()?.observer_target()?;
    player_of(target.as_entity()).filter(|q| *q != p)
}

/// World-space bounds of a brush entity (a trigger, a button): origin +
/// collision mins/maxs. None without a collision box.
pub fn bounds(e: Entity) -> Option<Aabb> {
    let origin = e.origin()?;
    // Triggers and buttons are CBaseModelEntity (with the embedded collision property).
    let model = unsafe { CBaseModelEntity::from_entity(e) };
    let c = model.collision()?;
    let (mn, mx) = (c.mins(), c.maxs());
    if mn == mx {
        return None;
    }
    Some(Aabb::new(Vector::new(origin.x + mn.x, origin.y + mn.y, origin.z + mn.z), Vector::new(origin.x + mx.x, origin.y + mx.y, origin.z + mx.z)))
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
