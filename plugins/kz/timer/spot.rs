//! Positions and the pawn reads/teleports the timer needs (the only part of
//! the layer that touches the game).

use csrs::prelude::*;
use csrs::schema::{CCSPlayerController, CCSPlayerPawn, MoveType_t};
use serde::{Deserialize, Serialize};

use super::jumps::Sample;

/// Where a pawn is, where it looks and how it moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spot {
    pub pos: Vector,
    pub ang: Vector,
    pub vel: Vector,
}

/// `FL_ONGROUND` in `m_fFlags`.
const FL_ONGROUND: u32 = 1;

/// The player's live pawn.
pub fn live_pawn(p: Player) -> Option<CCSPlayerPawn> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    CCSPlayerPawn::try_from(pawn).ok()
}

/// The player whose pawn (or controller) this entity is.
pub fn player_of(e: Entity) -> Option<Player> {
    match e.classname().as_str() {
        "player" => Pawn(e).controller().map(|c| Player::from_slot(c.index() - 1)),
        "cs_player_controller" => Some(Player::from_slot(e.index() - 1)),
        _ => None,
    }
}

pub fn spot_of(pawn: CCSPlayerPawn) -> Option<Spot> {
    let e = pawn.as_entity();
    Some(Spot { pos: e.origin()?, ang: pawn.eye_angles(), vel: e.velocity().unwrap_or_default() })
}

/// Teleports to the spot, standing still or (`keep_velocity`) with its velocity.
pub fn teleport(pawn: CCSPlayerPawn, spot: &Spot, keep_velocity: bool) -> bool {
    let vel = if keep_velocity { spot.vel } else { Vector::default() };
    pawn.as_entity().teleport(Some(spot.pos), Some(spot.ang), Some(vel))
}

pub fn on_ground(pawn: CCSPlayerPawn) -> bool {
    pawn.flags() & FL_ONGROUND != 0
}

pub fn move_type(pawn: CCSPlayerPawn) -> MoveType_t {
    pawn.move_type()
}

pub fn set_move_type(pawn: CCSPlayerPawn, mt: MoveType_t) {
    pawn.set_move_type(mt);
    pawn.set_actual_move_type(mt);
}

pub fn is_noclip(pawn: CCSPlayerPawn) -> bool {
    pawn.move_type() == MoveType_t::MOVETYPE_NOCLIP
}

/// This tick's movement sample for [`super::jumps::Tracker`].
pub fn sample(pawn: CCSPlayerPawn, tick: i64) -> Option<Sample> {
    let e = pawn.as_entity();
    Some(Sample {
        tick,
        on_ground: on_ground(pawn),
        pos: e.origin()?,
        vel: e.velocity().unwrap_or_default(),
        walking: pawn.move_type() == MoveType_t::MOVETYPE_WALK,
    })
}

/// The player a dead player or spectator is watching (for their HUD).
pub fn observed(p: Player) -> Option<Player> {
    let c = CCSPlayerController::from(p.controller()?);
    let target = c.observer_pawn()?.observer_services()?.observer_target()?;
    player_of(target.as_entity()).filter(|q| *q != p)
}
