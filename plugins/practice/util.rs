//! Shared helpers: the dry-run flag, settings, the practice player and their pawn.

use csrs::grenades::GrenadeKind;
use csrs::modes;
use csrs::prelude::*;
use csrs::schema::{CCSPlayerPawn, CCSPlayer_MovementServices};

use crate::config::Config;

/// kv key: a !dryrun round is being played (practice mode stays on).
pub const K_DRYRUN: &str = "dryrun";

pub fn dryrun(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_DRYRUN).unwrap_or(false)
}

/// Whether a convar value reads as "on" ("1", "true", ...).
pub fn truthy(v: &str) -> bool {
    matches!(v.trim().trim_matches('"').to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

/// The settings; defaults if the file is broken, so a typo never disables practice commands.
pub fn config(ctx: &Ctx) -> Config {
    ctx.config_or_default()
}

/// Translated short name of an optional grenade ("Smoke", or "Spot" for none).
pub fn kind_name(ctx: &Ctx, p: Option<Player>, kind: Option<GrenadeKind>) -> String {
    match kind {
        Some(k) => ctx.t(p, &format!("kind_{}", k.name()), &[]),
        None => ctx.t(p, "kind_none", &[]),
    }
}

/// The player running a practice action, or the reason they can't (in their
/// language): the console ran it, or practice mode is off.
pub fn practice_player(ctx: &Ctx) -> std::result::Result<Player, String> {
    let Some(p) = ctx.caller().player() else { return Err(ctx.tr("only_players", &[])) };
    require_active(ctx)?;
    Ok(p)
}

pub fn require_active(ctx: &Ctx) -> std::result::Result<(), String> {
    if modes::is_on(ctx) { Ok(()) } else { Err(ctx.tr("not_active", &[])) }
}

/// The player's live pawn, or why not (in the caller's language).
pub fn alive_pawn(ctx: &Ctx, p: Player) -> std::result::Result<CCSPlayerPawn, String> {
    csrs::pawns::live_pawn(p).ok_or_else(|| ctx.tr("must_be_alive", &[]))
}

/// True if the pawn is (almost) fully crouched.
pub fn is_crouched(pawn: CCSPlayerPawn) -> bool {
    movement(pawn).is_some_and(|m| m.duck_amount() >= 0.9)
}

pub fn movement(pawn: CCSPlayerPawn) -> Option<CCSPlayer_MovementServices> {
    // Player pawns always carry CCSPlayer_MovementServices.
    pawn.movement_services().map(|m| unsafe { m.cast::<CCSPlayer_MovementServices>() })
}

/// Formats seconds as "12.34".
pub fn secs(v: f64) -> String {
    format!("{v:.2}")
}
