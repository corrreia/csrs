//! More MatchZy practice tools: !savepos/!loadpos, !ff/!fastforward,
//! !noflash, !break, !solid, !impacts, !traj, plus the practice messages for
//! damage to bots and blinded players.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::schema::MoveType_t;

use crate::util::{self, Spot};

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
#[action(group = "tools", permission = "practice.use", image = "i-bookmark_filled", order = 37, player_only, title = "Save position", when = "crate::util::active")]
fn savepos(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let pawn = util::alive_pawn(ctx, p)?;
    let spot = util::spot_of(pawn).ok_or_else(|| util::tr(ctx, "must_be_alive", &[]))?;
    p.data().set(K_SAVEDPOS, &SavedPos { map: ctx.map_name(), spot })?;
    Ok(util::tr(ctx, "pos_saved", &[]))
}

/// Go back to the position saved with !savepos.
#[action(group = "tools", permission = "practice.use", image = "i-bookmark_outline", order = 38, player_only, title = "Load position", close, when = "crate::util::active")]
fn loadpos(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let saved = p.data().get::<SavedPos>(K_SAVEDPOS).filter(|s| s.map == ctx.map_name());
    let saved = saved.ok_or_else(|| util::tr(ctx, "pos_none", &[]))?;
    let pawn = util::alive_pawn(ctx, p)?;
    util::teleport(pawn, &saved.spot);
    Ok(util::tr(ctx, "pos_loaded", &[]))
}

// ---------------------------------------------------------------------------
// fast forward
// ---------------------------------------------------------------------------

/// Move types of the players frozen during a fast forward (slot -> MoveType_t).
const K_FF: &str = "fastforward";

/// Skip ahead in time (smokes, fires); everyone is frozen meanwhile.
#[action(group = "throws", permission = "practice.use", image = "i-fast", order = 28, player_only, aliases = "fastforward", title = "Fast forward", when = "crate::util::active")]
fn ff(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    if ctx.kv().get::<BTreeMap<i32, u8>>(K_FF).is_some() {
        return Err(util::tr(ctx, "ff_running", &[]).into());
    }
    let cfg = util::config(ctx);
    let (secs, scale) = (cfg.ff_seconds.clamp(1.0, 120.0), cfg.ff_timescale.clamp(2.0, 20.0));
    // Everyone stands still while time runs fast (like MatchZy).
    let mut frozen = BTreeMap::new();
    for q in ctx.players().filter(|q| !q.is_bot()) {
        if let Some(pawn) = util::live_pawn(q) {
            frozen.insert(q.slot, pawn.move_type().0);
            pawn.set_move_type(MoveType_t::MOVETYPE_NONE);
            pawn.set_actual_move_type(MoveType_t::MOVETYPE_NONE);
        }
    }
    ctx.kv().set(K_FF, &frozen)?;
    ctx.server_command(format!("host_timescale {scale}"));
    // Timers run on real time: `secs` of game time take secs/scale seconds.
    ctx.schedule_in(Duration::from_secs_f32(secs / scale), "ff_end", &())?;
    let (name, secs) = (p.name(), format!("{secs:.0}"));
    util::announce_except(ctx, Some(p), "ff_started", &[("player", &name), ("secs", &secs)]);
    Ok(util::tr(ctx, "ff_started", &[("player", &name), ("secs", &secs)]))
}

/// Ends a running fast forward (timer, practice end). Returns whether one ran.
pub fn end_fast_forward(ctx: &Ctx) -> bool {
    let Some(frozen) = ctx.kv().get::<BTreeMap<i32, u8>>(K_FF) else { return false };
    ctx.kv().remove(K_FF);
    ctx.server_command("host_timescale 1");
    for (slot, mt) in frozen {
        if let Some(pawn) = util::live_pawn(Player::from_slot(slot))
            && pawn.move_type() == MoveType_t::MOVETYPE_NONE
        {
            pawn.set_move_type(MoveType_t(mt));
            pawn.set_actual_move_type(MoveType_t(mt));
        }
    }
    true
}

#[handler]
fn ff_end(ctx: &mut Ctx) {
    if end_fast_forward(ctx) && util::active(ctx) {
        util::announce(ctx, "ff_done", &[]);
    }
}

// ---------------------------------------------------------------------------
// noflash, blind and damage messages
// ---------------------------------------------------------------------------

pub const K_NOFLASH: &str = "noflash";

fn set_flash_alpha(p: Player, alpha: f32) {
    if let Some(pawn) = util::live_pawn(p) {
        pawn.set_flash_max_alpha(alpha);
    }
}

/// Flashbangs don't blind you (toggle).
#[action(group = "tools", permission = "practice.use", image = "w-flashbang", order = 32, player_only, title = "No flash", when = "crate::util::active")]
fn noflash(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let on = !p.data().get::<bool>(K_NOFLASH).unwrap_or(false);
    p.data().set(K_NOFLASH, &on)?;
    if on {
        ctx.post("kill_flash", &p.slot)?;
        Ok(util::tr(ctx, "noflash_on", &[]))
    } else {
        set_flash_alpha(p, 255.0);
        Ok(util::tr(ctx, "noflash_off", &[]))
    }
}

/// Turns noflash off for a player (practice end).
pub fn clear_noflash(p: Player) {
    if p.data().get::<bool>(K_NOFLASH).unwrap_or(false) {
        let _ = p.data().set(K_NOFLASH, &false);
        set_flash_alpha(p, 255.0);
    }
}

/// MatchZy's trick: a flash can't turn the screen more than 0.5/255 white.
#[handler]
fn kill_flash(_ctx: &mut Ctx, slot: i32) {
    let p = Player::from_slot(slot);
    if p.data().get::<bool>(K_NOFLASH).unwrap_or(false) {
        set_flash_alpha(p, 0.5);
    }
}

#[event]
fn on_player_blind(ctx: &mut Ctx, ev: events::EventPlayerBlind) -> Result<()> {
    if !util::active(ctx) {
        return Ok(());
    }
    let Some(victim) = ev.userid() else { return Ok(()) };
    if let Some(attacker) = ev.attacker() {
        let secs = util::secs(f64::from(ev.blind_duration()));
        util::tell(ctx, attacker, "blinded", &[("player", &victim.name()), ("secs", &secs)]);
    }
    if victim.data().get::<bool>(K_NOFLASH).unwrap_or(false) {
        ctx.post("kill_flash", &victim.slot)?;
    }
    Ok(())
}

#[event]
fn on_player_hurt(ctx: &mut Ctx, ev: events::EventPlayerHurt) {
    if !util::active(ctx) {
        return;
    }
    let (Some(victim), Some(attacker)) = (ev.userid(), ev.attacker()) else { return };
    if victim.is_bot() && !attacker.is_bot() {
        let (dmg, hp) = (ev.dmg_health().to_string(), ev.health().to_string());
        util::tell(ctx, attacker, "bot_damage", &[("dmg", &dmg), ("player", &victim.name()), ("hp", &hp)]);
    }
}

// ---------------------------------------------------------------------------
// break, solid, impacts, traj
// ---------------------------------------------------------------------------

/// Break every breakable (windows, vents, ...).
#[action(name = "break", group = "tools", permission = "practice.use", image = "i-kill", order = 36, player_only, title = "Break glass", when = "crate::util::active")]
fn break_all(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    let targets: Vec<Entity> = ctx.entities().filter(|e| matches!(e.classname().as_str(), "prop_dynamic" | "func_breakable")).collect();
    for e in &targets {
        e.accept_input("Break", "", None, None);
    }
    Ok(util::tr(ctx, "break_done", &[("count", &targets.len().to_string())]))
}

/// mp_solid_teammates 0/1 -> 2 (walk through teammates), anything else -> 1.
pub fn next_solid(current: i32) -> i32 {
    if current == 0 || current == 1 { 2 } else { 1 }
}

/// Tells everyone a server setting changed; the caller gets it as the result.
fn convar_changed(ctx: &Ctx, name: &str, value: &str) -> String {
    util::announce_except(ctx, ctx.caller().player(), "convar_set", &[("cvar", name), ("value", value)]);
    util::tr(ctx, "convar_set", &[("cvar", name), ("value", value)])
}

/// Walk through teammates (toggles mp_solid_teammates, for everyone).
#[action(group = "tools", permission = "practice.use", image = "i-team_team", order = 35, player_only, title = "Ghost team", when = "crate::util::active")]
fn solid(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    let v = next_solid(ctx.convar_as::<i32>("mp_solid_teammates").unwrap_or(1));
    ctx.set_convar("mp_solid_teammates", v);
    Ok(convar_changed(ctx, "mp_solid_teammates", &v.to_string()))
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
#[action(group = "tools", permission = "practice.use", image = "i-bullet", order = 33, player_only, title = "Impacts", when = "crate::util::active")]
fn impacts(ctx: &mut Ctx) -> Result<String> {
    toggle_convar(ctx, "sv_showimpacts")
}

/// Preview where a grenade will land while you aim (toggle, for everyone).
#[action(group = "tools", permission = "practice.use", image = "i-arrow_head", order = 34, player_only, title = "Trajectory", when = "crate::util::active")]
fn traj(ctx: &mut Ctx) -> Result<String> {
    toggle_convar(ctx, "sv_grenade_trajectory_prac_pipreview")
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
