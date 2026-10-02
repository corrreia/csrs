//! Shared helpers: practice state, translated output, pawn access, teleports.

use csrs::grenades::GrenadeKind;
use csrs::prelude::*;
use csrs::schema::{CCSPlayerPawn, CCSPlayer_MovementServices};

use crate::config::Config;

/// kv key: whether practice mode is on (memory: survives hot reloads, not restarts).
pub const K_ACTIVE: &str = "active";

pub fn active(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false)
}

/// kv key: a !dryrun round is being played (practice mode stays on).
pub const K_DRYRUN: &str = "dryrun";

pub fn dryrun(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_DRYRUN).unwrap_or(false)
}

/// Whether a convar value reads as "on" ("1", "true", ...).
pub fn truthy(v: &str) -> bool {
    matches!(v.trim().trim_matches('"').to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
}

/// Plugin config (config.toml next to plugin.rs). Falls back to defaults if the
/// file is broken, so a typo never disables practice commands.
pub fn config(ctx: &Ctx) -> Config {
    ctx.config::<Config>().unwrap_or_else(|e| {
        warn!("practice: bad config, using defaults: {}", e.message());
        Config::default()
    })
}

/// Text in the language of whoever runs the current action or command.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Translated short name of an optional grenade ("Smoke", or "Spot" for none).
pub fn kind_name(ctx: &Ctx, p: Option<Player>, kind: Option<GrenadeKind>) -> String {
    match kind {
        Some(k) => ctx.t(p, &format!("kind_{}", k.name()), &[]),
        None => ctx.t(p, "kind_none", &[]),
    }
}

/// Chat message to one player, in their language (bots are skipped).
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// Every human gets `key` in their own language.
pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    announce_except(ctx, None, key, args);
}

/// Like [`announce`], but not to `except` (who gets the action's own result instead).
pub fn announce_except(ctx: &Ctx, except: Option<Player>, key: &str, args: &[(&str, &str)]) {
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != except) {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// The player running a practice action, or the reason they can't (in their
/// language): the console ran it, or practice mode is off.
pub fn practice_player(ctx: &Ctx) -> std::result::Result<Player, String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "only_players", &[])) };
    require_active(ctx)?;
    Ok(p)
}

/// Fails with "practice mode is off" unless it is on.
pub fn require_active(ctx: &Ctx) -> std::result::Result<(), String> {
    if active(ctx) { Ok(()) } else { Err(tr(ctx, "not_active", &[])) }
}

/// The player's live `CCSPlayerPawn`, if any.
pub fn live_pawn(p: Player) -> Option<CCSPlayerPawn> {
    let pawn = p.pawn().filter(|pw| pw.is_alive())?;
    CCSPlayerPawn::try_from(pawn).ok()
}

/// Like [`live_pawn`], but the error says they need to be alive.
pub fn alive_pawn(ctx: &Ctx, p: Player) -> std::result::Result<CCSPlayerPawn, String> {
    live_pawn(p).ok_or_else(|| tr(ctx, "must_be_alive", &[]))
}

/// A position plus view angles.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub pos: Vector,
    pub ang: Vector,
}

/// Where the pawn stands and where it looks.
pub fn spot_of(pawn: CCSPlayerPawn) -> Option<Spot> {
    let pos = pawn.as_entity().origin()?;
    Some(Spot { pos, ang: pawn.eye_angles() })
}

/// Teleports a pawn with zero velocity.
pub fn teleport(pawn: CCSPlayerPawn, spot: &Spot) -> bool {
    pawn.as_entity().teleport(Some(spot.pos), Some(spot.ang), Some(Vector::default()))
}

/// True if the pawn is (almost) fully crouched.
pub fn is_crouched(pawn: CCSPlayerPawn) -> bool {
    movement(pawn).is_some_and(|m| m.duck_amount() >= 0.9)
}

pub fn movement(pawn: CCSPlayerPawn) -> Option<CCSPlayer_MovementServices> {
    // Player pawns always carry CCSPlayer_MovementServices.
    pawn.movement_services().map(|m| unsafe { m.cast::<CCSPlayer_MovementServices>() })
}

/// Wall-clock milliseconds (for the stopwatch; game time resets on map change).
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Formats seconds as "12.34".
pub fn secs(v: f64) -> String {
    format!("{v:.2}")
}
