//! More MatchZy practice tools: !savepos/!loadpos, !ff/!fastforward,
//! !noflash, !break, !solid, !impacts, !traj, plus the practice messages for
//! damage to bots and blinded players.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::schema::MoveType_t;

use csrs::modes;
use csrs::pawns::{self, Spot};

use crate::util;

// ---------------------------------------------------------------------------
// savepos / loadpos
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedPos {
    map: String,
    spot: Spot,
}

const K_SAVEDPOS: &str = "savedpos";

/// Remember where you stand and look (!loadpos brings you back).
#[action(group = "tools", permission = "practice.use", image = "i-bookmark_filled", order = 37, player_only, title = "Save position", when = "csrs::modes::is_on")]
fn savepos(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let pawn = util::alive_pawn(ctx, p)?;
    let spot = pawns::spot_of(pawn).ok_or_else(|| ctx.tr("must_be_alive", &[]))?;
    p.data().set(K_SAVEDPOS, &SavedPos { map: ctx.map_name(), spot })?;
    Ok(ctx.tr("pos_saved", &[]))
}

/// Go back to the position saved with !savepos.
#[action(group = "tools", permission = "practice.use", image = "i-bookmark_outline", order = 38, player_only, title = "Load position", close, when = "csrs::modes::is_on")]
fn loadpos(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let saved = p.data().get::<SavedPos>(K_SAVEDPOS).filter(|s| s.map == ctx.map_name());
    let saved = saved.ok_or_else(|| ctx.tr("pos_none", &[]))?;
    let pawn = util::alive_pawn(ctx, p)?;
    pawns::teleport_to(pawn, &saved.spot, false);
    Ok(ctx.tr("pos_loaded", &[]))
}

// ---------------------------------------------------------------------------
// fast forward
// ---------------------------------------------------------------------------

/// Move types of the players frozen during a fast forward (slot -> MoveType_t).
const K_FF: &str = "fastforward";

/// Skip ahead in time (smokes, fires); everyone is frozen meanwhile.
#[action(group = "throws", permission = "practice.use", image = "i-fast", order = 28, player_only, aliases = "fastforward", title = "Fast forward", when = "csrs::modes::is_on")]
fn ff(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    if ctx.kv().get::<BTreeMap<i32, u8>>(K_FF).is_some() {
        return Err(ctx.tr("ff_running", &[]).into());
    }
    let cfg = util::config(ctx);
    let (secs, scale) = (cfg.ff_seconds.clamp(1.0, 120.0), cfg.ff_timescale.clamp(2.0, 20.0));
    // Everyone stands still while time runs fast (like MatchZy).
    let mut frozen = BTreeMap::new();
    for q in ctx.players().filter(|q| !q.is_bot()) {
        if let Some(pawn) = pawns::live_pawn(q) {
            frozen.insert(q.slot, pawn.move_type().0);
            pawn.set_move_type(MoveType_t::MOVETYPE_NONE);
            pawn.set_actual_move_type(MoveType_t::MOVETYPE_NONE);
        }
    }
    ctx.kv().set(K_FF, &frozen)?;
    ctx.server_command(format!("host_timescale {scale}"));
    // Timers run on real time: `secs` of game time take secs/scale seconds.
    ctx.schedule_in(Duration::from_secs_f32(secs / scale), "fast_forward_over", &())?;
    let (name, secs) = (p.name(), format!("{secs:.0}"));
    ctx.announce_except(Some(p), "ff_started", &[("player", &name), ("secs", &secs)]);
    Ok(ctx.tr("ff_started", &[("player", &name), ("secs", &secs)]))
}

/// Ends a running fast forward (timer, practice end). Returns whether one ran.
pub fn end_fast_forward(ctx: &Ctx) -> bool {
    let Some(frozen) = ctx.kv().get::<BTreeMap<i32, u8>>(K_FF) else { return false };
    ctx.kv().remove(K_FF);
    ctx.server_command("host_timescale 1");
    for (slot, mt) in frozen {
        if let Some(pawn) = pawns::live_pawn(Player::from_slot(slot))
            && pawn.move_type() == MoveType_t::MOVETYPE_NONE
        {
            pawn.set_move_type(MoveType_t(mt));
            pawn.set_actual_move_type(MoveType_t(mt));
        }
    }
    true
}

#[handler]
fn fast_forward_over(ctx: &mut Ctx) {
    if end_fast_forward(ctx) && modes::is_on(ctx) {
        ctx.announce("ff_done", &[]);
    }
}

// ---------------------------------------------------------------------------
// noflash, blind and damage messages
// ---------------------------------------------------------------------------

const K_NOFLASH: &str = "noflash";

pub fn noflash_on(p: Player) -> bool {
    p.data().get::<bool>(K_NOFLASH).unwrap_or(false)
}

fn set_flash_alpha(p: Player, alpha: f32) {
    if let Some(pawn) = pawns::live_pawn(p) {
        pawn.set_flash_max_alpha(alpha);
    }
}

/// Flashbangs don't blind you (toggle).
#[action(group = "tools", permission = "practice.use", image = "w-flashbang", order = 32, player_only, title = "No flash", when = "csrs::modes::is_on")]
fn noflash(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let on = !noflash_on(p);
    p.data().set(K_NOFLASH, &on)?;
    if on {
        ctx.post("kill_flash", &p.slot)?;
        Ok(ctx.tr("noflash_on", &[]))
    } else {
        set_flash_alpha(p, 255.0);
        Ok(ctx.tr("noflash_off", &[]))
    }
}

/// Turns noflash off for a player (practice end).
pub fn clear_noflash(p: Player) {
    if noflash_on(p) {
        let _ = p.data().set(K_NOFLASH, &false);
        set_flash_alpha(p, 255.0);
    }
}

/// MatchZy's trick: a flash can't turn the screen more than 0.5/255 white.
#[handler]
fn kill_flash(_ctx: &mut Ctx, slot: i32) {
    let p = Player::from_slot(slot);
    if noflash_on(p) {
        set_flash_alpha(p, 0.5);
    }
}

#[event]
fn on_player_blind(ctx: &mut Ctx, ev: events::EventPlayerBlind) -> Result<()> {
    if !modes::is_on(ctx) {
        return Ok(());
    }
    let Some(victim) = ev.userid() else { return Ok(()) };
    if let Some(attacker) = ev.attacker() {
        let secs = util::secs(f64::from(ev.blind_duration()));
        ctx.tell(attacker, "blinded", &[("player", &victim.name()), ("secs", &secs)]);
    }
    if noflash_on(victim) {
        ctx.post("kill_flash", &victim.slot)?;
    }
    Ok(())
}

#[event]
fn on_player_hurt(ctx: &mut Ctx, ev: events::EventPlayerHurt) {
    if !modes::is_on(ctx) {
        return;
    }
    let (Some(victim), Some(attacker)) = (ev.userid(), ev.attacker()) else { return };
    if victim.is_bot() && !attacker.is_bot() {
        let (dmg, hp) = (ev.dmg_health().to_string(), ev.health().to_string());
        ctx.tell(attacker, "bot_damage", &[("dmg", &dmg), ("player", &victim.name()), ("hp", &hp)]);
    }
}

// ---------------------------------------------------------------------------
// break, solid, impacts, traj
// ---------------------------------------------------------------------------

/// Break every breakable (windows, vents, ...).
#[action(name = "break", group = "tools", permission = "practice.use", image = "i-kill", order = 36, player_only, title = "Break glass", when = "csrs::modes::is_on")]
fn break_all(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    let targets: Vec<Entity> = ctx.entities().filter(|e| matches!(e.classname().as_str(), "prop_dynamic" | "func_breakable")).collect();
    for e in &targets {
        e.accept_input("Break", "", None, None);
    }
    Ok(ctx.tr("break_done", &[("count", &targets.len().to_string())]))
}

const SOLID: &str = "mp_solid_teammates";
const IMPACTS: &str = "sv_showimpacts";
const TRAJECTORY: &str = "sv_grenade_trajectory_prac_pipreview";
/// `mp_solid_teammates` while teammates can be walked through.
const GHOSTS: i32 = 2;

/// mp_solid_teammates 0/1 -> 2 (walk through teammates), anything else -> 1.
pub fn next_solid(current: i32) -> i32 {
    if current == 0 || current == 1 { GHOSTS } else { 1 }
}

/// Teammates can be walked through (`!solid`).
pub fn ghosts_on(ctx: &Ctx) -> bool {
    ctx.convar_as::<i32>(SOLID).unwrap_or(1) == GHOSTS
}

/// Bullet impacts show (`!impacts`).
pub fn impacts_on(ctx: &Ctx) -> bool {
    ctx.convar(IMPACTS).as_deref().is_some_and(util::truthy)
}

/// The grenade trajectory preview shows (`!traj`).
pub fn trajectory_on(ctx: &Ctx) -> bool {
    ctx.convar(TRAJECTORY).as_deref().is_some_and(util::truthy)
}

/// Tells everyone a server setting changed; the caller gets it as the result.
fn convar_changed(ctx: &Ctx, name: &str, value: &str) -> String {
    ctx.announce_except(ctx.caller().player(), "convar_set", &[("cvar", name), ("value", value)]);
    ctx.tr("convar_set", &[("cvar", name), ("value", value)])
}

/// Walk through teammates (toggles mp_solid_teammates, for everyone).
#[action(group = "tools", permission = "practice.use", image = "i-team_team", order = 35, player_only, title = "Ghost team", when = "csrs::modes::is_on")]
fn solid(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    let v = next_solid(ctx.convar_as::<i32>(SOLID).unwrap_or(1));
    ctx.set_convar(SOLID, v);
    Ok(convar_changed(ctx, SOLID, &v.to_string()))
}

/// Flips a 0/1 convar through the console (works for cheat convars too).
fn toggle_convar(ctx: &Ctx, name: &str) -> Result<String> {
    util::practice_player(ctx)?;
    let on = !ctx.convar(name).as_deref().is_some_and(util::truthy);
    let v = if on { "1" } else { "0" };
    ctx.server_command(format!("{name} {v}"));
    Ok(convar_changed(ctx, name, v))
}

/// Show where bullets hit (toggles sv_showimpacts, for everyone).
#[action(group = "tools", permission = "practice.use", image = "i-bullet", order = 33, player_only, title = "Impacts", when = "csrs::modes::is_on")]
fn impacts(ctx: &mut Ctx) -> Result<String> {
    toggle_convar(ctx, IMPACTS)
}

/// Preview where a grenade will land while you aim (toggle, for everyone).
#[action(group = "tools", permission = "practice.use", image = "i-arrow_head", order = 34, player_only, title = "Trajectory", when = "csrs::modes::is_on")]
fn traj(ctx: &mut Ctx) -> Result<String> {
    toggle_convar(ctx, TRAJECTORY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_cycle() {
        assert_eq!(next_solid(0), 2);
        assert_eq!(next_solid(1), 2);
        assert_eq!(next_solid(2), 1);
    }

    #[test]
    fn truthy_values() {
        assert!(util::truthy("1"));
        assert!(util::truthy("true"));
        assert!(util::truthy("\"True\""));
        assert!(!util::truthy("0"));
        assert!(!util::truthy("false"));
    }
}
