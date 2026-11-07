//! A player's body in the world: whose pawn (or controller) an entity is,
//! where a live player is, how they move and look, putting them somewhere,
//! ground / noclip / move type, and who a spectator watches. The functions
//! that take a [`Player`] act on their live pawn: `None` / `false` while dead.

use crate::entity::{Entity, Vector};
use crate::schema::{CCSPlayerController, CCSPlayerPawn, EntityClass, Flags_t, MoveType_t};
use crate::{Controller, Pawn, Player};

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
        "player" => Pawn(e).player()?,
        "cs_player_controller" => Controller(e).player()?,
        _ => return None,
    };
    p.is_connected().then_some(p)
}

pub fn live_pawn(p: Player) -> Option<CCSPlayerPawn> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    CCSPlayerPawn::try_from(pawn).ok()
}

pub fn spot_of(pawn: CCSPlayerPawn) -> Option<Spot> {
    let e = pawn.as_entity();
    Some(Spot { pos: e.origin()?, ang: pawn.eye_angles(), vel: e.velocity().unwrap_or_default() })
}

pub fn spot(p: Player) -> Option<Spot> {
    spot_of(live_pawn(p)?)
}

pub fn position(p: Player) -> Option<Vector> {
    live_pawn(p)?.as_entity().origin()
}

pub fn velocity(p: Player) -> Option<Vector> {
    live_pawn(p)?.as_entity().velocity()
}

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

pub fn set_velocity(p: Player, v: Vector) -> bool {
    let Some(pawn) = live_pawn(p) else { return false };
    pawn.as_entity().teleport(None, None, Some(v))
}

/// Standing on something (`FL_ONGROUND`).
pub fn on_ground(pawn: CCSPlayerPawn) -> bool {
    pawn.flags() & Flags_t::FL_ONGROUND.0 != 0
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

/// The player a dead player or spectator is watching (for their HUD).
pub fn observed(p: Player) -> Option<Player> {
    let c = CCSPlayerController::from(p.controller()?);
    let target = c.observer_pawn()?.observer_services()?.observer_target()?;
    player_of(target.as_entity()).filter(|q| *q != p)
}

