//! Small practice tools: !noclip, !god, !clear, !spawn/!ctspawn/!tspawn,
//! !bestspawn/!worstspawn, !showspawns/!hidespawns, !timer, !ct/!t/!spec.

use std::collections::BTreeMap;

use csrs::action::Choice;
use csrs::prelude::*;
use csrs::schema::{CBaseEntity, CBeam, Color, MoveType_t, SpawnPoint};

use crate::grenade::CLEARABLE;
use crate::util::{self, Spot};

pub const K_GOD: &str = "god";

// ---------------------------------------------------------------------------
// noclip / god
// ---------------------------------------------------------------------------

/// Fly through walls (toggle).
#[action(group = "tools", permission = "practice.use", image = "i-exojump", order = 30, player_only, title = "Noclip", when = "crate::util::active")]
fn noclip(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let pawn = util::alive_pawn(ctx, p)?;
    let on = pawn.move_type() != MoveType_t::MOVETYPE_NOCLIP;
    let mt = if on { MoveType_t::MOVETYPE_NOCLIP } else { MoveType_t::MOVETYPE_WALK };
    pawn.set_move_type(mt);
    pawn.set_actual_move_type(mt);
    Ok(util::tr(ctx, if on { "noclip_on" } else { "noclip_off" }, &[]))
}

/// Puts a noclipping player back on their feet.
pub fn walk(p: Player) {
    if let Some(pawn) = util::live_pawn(p)
        && pawn.move_type() == MoveType_t::MOVETYPE_NOCLIP
    {
        pawn.set_move_type(MoveType_t::MOVETYPE_WALK);
        pawn.set_actual_move_type(MoveType_t::MOVETYPE_WALK);
    }
}

/// Take no damage (toggle).
#[action(group = "tools", permission = "practice.use", image = "i-shield", order = 31, player_only, title = "God mode", when = "crate::util::active")]
fn god(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let on = !p.data().get::<bool>(K_GOD).unwrap_or(false);
    p.data().set(K_GOD, &on)?;
    Ok(util::tr(ctx, if on { "god_on" } else { "god_off" }, &[]))
}

pub fn clear_god(p: Player) {
    let _ = p.data().set(K_GOD, &false);
}

#[on_take_damage]
fn block_god_damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
    // Only player pawns have a controller to look up.
    if dmg.victim.classname() != "player" {
        return HookResult::Continue;
    }
    let Some(p) = dmg.victim_player() else { return HookResult::Continue };
    if p.data().get::<bool>(K_GOD).unwrap_or(false) && util::active(ctx) {
        return HookResult::Handled;
    }
    HookResult::Continue
}

// ---------------------------------------------------------------------------
// clear
// ---------------------------------------------------------------------------

/// Remove all smokes, fires and grenades in flight.
#[action(group = "throws", permission = "practice.use", image = "i-remove", order = 27, player_only, title = "Clear nades", when = "crate::util::active")]
fn clear(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    let doomed: Vec<Entity> = ctx.entities().filter(|e| CLEARABLE.contains(&e.classname().as_str())).collect();
    for e in &doomed {
        e.remove();
    }
    Ok(util::tr(ctx, "clear_done", &[("count", &doomed.len().to_string())]))
}

// ---------------------------------------------------------------------------
// spawns
// ---------------------------------------------------------------------------

/// The team's competitive spawns (enabled, lowest priority value), by entity index.
pub fn team_spawns(ctx: &Ctx, team: Team) -> Vec<Spot> {
    let class = match team {
        Team::CounterTerrorist => "info_player_counterterrorist",
        Team::Terrorist => "info_player_terrorist",
        _ => return Vec::new(),
    };
    let mut spawns: Vec<(i32, i32, Spot)> = ctx
        .entities_by_class(class)
        .into_iter()
        .filter_map(|e| {
            let sp = unsafe { SpawnPoint::from_entity(e) };
            if !sp.enabled() {
                return None;
            }
            let pos = e.origin()?;
            let base = unsafe { CBaseEntity::from_entity(e) };
            let rot = base.body_component().and_then(|b| b.scene_node()).map(|n| n.abs_rotation()).unwrap_or_default();
            Some((sp.priority(), e.index(), Spot { pos, ang: Vector::new(0.0, rot.y, 0.0) }))
        })
        .collect();
    let best = spawns.iter().map(|s| s.0).min();
    spawns.retain(|s| Some(s.0) == best);
    spawns.sort_by_key(|s| s.1);
    spawns.into_iter().map(|s| s.2).collect()
}

fn side(team: Team) -> &'static str {
    if team == Team::CounterTerrorist { "CT" } else { "T" }
}

/// Numbers of a team's spawns, for the UI's pickers.
fn spawn_choices(ctx: &Ctx, team: Team) -> Vec<Choice> {
    (1..=team_spawns(ctx, team).len()).map(|n| Choice { value: n.to_string(), label: format!("{} {n}", side(team)), ..Default::default() }).collect()
}

pub fn own_spawn_choices(ctx: &Ctx) -> Vec<Choice> {
    match ctx.caller().player().map(|p| p.team()) {
        Some(team @ (Team::CounterTerrorist | Team::Terrorist)) => spawn_choices(ctx, team),
        _ => Vec::new(),
    }
}

pub fn ct_spawn_choices(ctx: &Ctx) -> Vec<Choice> {
    spawn_choices(ctx, Team::CounterTerrorist)
}

pub fn t_spawn_choices(ctx: &Ctx) -> Vec<Choice> {
    spawn_choices(ctx, Team::Terrorist)
}

fn go_to_spawn(ctx: &Ctx, number: u32, team: Option<Team>, cmd: &str) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let team = team.unwrap_or_else(|| p.team());
    let spawns = team_spawns(ctx, team);
    if spawns.is_empty() {
        return Err(util::tr(ctx, "spawn_none", &[]).into());
    }
    let count = spawns.len().to_string();
    let n = number as usize;
    if !(1..=spawns.len()).contains(&n) {
        return Err(util::tr(ctx, "spawn_usage", &[("cmd", cmd), ("count", &count)]).into());
    }
    let pawn = util::alive_pawn(ctx, p)?;
    util::teleport(pawn, &spawns[n - 1]);
    Ok(util::tr(ctx, "spawn_moved", &[("side", side(team)), ("n", &n.to_string()), ("count", &count)]))
}

/// Teleport to your team's competitive spawn N.
#[action(group = "spawns", permission = "practice.use", image = "i-map_onmap", order = 40, player_only, title = "Spawn", close, when = "crate::util::active")]
fn spawn(ctx: &mut Ctx, #[param(presets_from = "own_spawn_choices", min = 1)] number: u32) -> Result<String> {
    go_to_spawn(ctx, number, None, "spawn")
}

/// Teleport to CT spawn N.
#[action(group = "spawns", permission = "practice.use", image = "i-map_ct_onmap", order = 41, player_only, title = "CT spawn", close, when = "crate::util::active")]
fn ctspawn(ctx: &mut Ctx, #[param(presets_from = "ct_spawn_choices", min = 1)] number: u32) -> Result<String> {
    go_to_spawn(ctx, number, Some(Team::CounterTerrorist), "ctspawn")
}

/// Teleport to T spawn N.
#[action(group = "spawns", permission = "practice.use", image = "i-map_t_onmap", order = 42, player_only, title = "T spawn", close, when = "crate::util::active")]
fn tspawn(ctx: &mut Ctx, #[param(presets_from = "t_spawn_choices", min = 1)] number: u32) -> Result<String> {
    go_to_spawn(ctx, number, Some(Team::Terrorist), "tspawn")
}

/// Index of the spawn closest to (or farthest from) `from`.
pub fn pick_spawn(spawns: &[Spot], from: Vector, farthest: bool) -> Option<usize> {
    let d2 = |s: &Spot| {
        let (dx, dy, dz) = (s.pos.x - from.x, s.pos.y - from.y, s.pos.z - from.z);
        dx * dx + dy * dy + dz * dz
    };
    let it = spawns.iter().enumerate();
    let best = if farthest { it.max_by(|a, b| d2(a.1).total_cmp(&d2(b.1))) } else { it.min_by(|a, b| d2(a.1).total_cmp(&d2(b.1))) };
    best.map(|(i, _)| i)
}

fn best_spawn(ctx: &Ctx, farthest: bool) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let team = p.team();
    let spawns = team_spawns(ctx, team);
    let pawn = util::alive_pawn(ctx, p)?;
    let from = pawn.as_entity().origin().unwrap_or_default();
    let i = pick_spawn(&spawns, from, farthest).ok_or_else(|| util::tr(ctx, "spawn_none", &[]))?;
    util::teleport(pawn, &spawns[i]);
    Ok(util::tr(ctx, "spawn_moved", &[("side", side(team)), ("n", &(i + 1).to_string()), ("count", &spawns.len().to_string())]))
}

/// Teleport to your team's spawn closest to you.
#[action(group = "spawns", permission = "practice.use", image = "i-map_direction_indicator", order = 43, player_only, title = "Best spawn", close, when = "crate::util::active")]
fn bestspawn(ctx: &mut Ctx) -> Result<String> {
    best_spawn(ctx, false)
}

/// Teleport to your team's spawn farthest from you.
#[action(group = "spawns", permission = "practice.use", image = "i-map_direction_indicator", order = 44, player_only, title = "Worst spawn", close, when = "crate::util::active")]
fn worstspawn(ctx: &mut Ctx) -> Result<String> {
    best_spawn(ctx, true)
}

/// Beam entities marking spawns (handles), so !hidespawns removes only ours.
pub const K_BEAMS: &str = "spawn_beams";

/// Removes the spawn markers. Returns how many were removed.
pub fn hide_spawns(ctx: &Ctx) -> usize {
    let beams: Vec<u32> = ctx.kv().get(K_BEAMS).unwrap_or_default();
    ctx.kv().remove(K_BEAMS);
    let mut removed = 0;
    for e in beams.into_iter().filter_map(Entity::from_handle).filter(|e| e.classname() == "beam") {
        e.remove();
        removed += 1;
    }
    removed
}

/// A 100-unit vertical beam on each competitive spawn (CT blue, T orange).
fn show_spawns(ctx: &Ctx) -> usize {
    hide_spawns(ctx);
    let mut handles = Vec::new();
    for (team, color) in [(Team::CounterTerrorist, Color::rgba(0, 0, 255, 255)), (Team::Terrorist, Color::rgba(255, 165, 0, 255))] {
        for s in team_spawns(ctx, team) {
            let Some(e) = ctx.create_entity("beam") else { continue };
            let beam = unsafe { CBeam::from_entity(e) };
            beam.set_life_state(1);
            beam.set_width(5.0);
            beam.set_render(color);
            beam.set_end_pos(Vector::new(s.pos.x, s.pos.y, s.pos.z + 100.0));
            e.teleport(Some(s.pos), Some(Vector::default()), Some(Vector::default()));
            e.spawn();
            handles.push(e.handle());
        }
    }
    let n = handles.len();
    let _ = ctx.kv().set(K_BEAMS, &handles);
    n
}

/// Mark every competitive spawn with a beam (CT blue, T orange).
#[action(group = "spawns", permission = "practice.use", image = "i-find", order = 45, player_only, title = "Show spawns", when = "crate::util::active")]
fn showspawns(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    let n = show_spawns(ctx);
    Ok(util::tr(ctx, "spawns_shown", &[("count", &n.to_string())]))
}

/// Remove the spawn markers.
#[action(group = "spawns", permission = "practice.use", image = "i-zoom_out", order = 46, player_only, title = "Hide spawns", when = "crate::util::active")]
fn hidespawns(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    hide_spawns(ctx);
    Ok(util::tr(ctx, "spawns_hidden", &[]))
}

// ---------------------------------------------------------------------------
// stopwatch
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Stopwatch {
    timer: TimerId,
    started_ms: u64,
}

/// slot -> running stopwatch (kv, so the display timer can be found and cancelled).
pub const K_WATCHES: &str = "stopwatches";

pub fn elapsed(w: &Stopwatch) -> String {
    util::secs(util::now_ms().saturating_sub(w.started_ms) as f64 / 1000.0)
}

/// Start or stop a stopwatch (shown in the centre of the screen).
#[action(group = "tools", permission = "practice.use", image = "i-timer", order = 39, player_only, title = "Stopwatch", when = "crate::util::active")]
fn timer(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let mut all: BTreeMap<i32, Stopwatch> = ctx.kv().get(K_WATCHES).unwrap_or_default();
    if let Some(w) = all.remove(&p.slot) {
        ctx.cancel(w.timer);
        ctx.kv().set(K_WATCHES, &all)?;
        let secs = elapsed(&w);
        p.print_center(ctx.t(Some(p), "timer_center", &[("secs", &secs)]));
        return Ok(util::tr(ctx, "timer_stopped", &[("secs", &secs)]));
    }
    let timer = ctx.schedule_every(Duration::from_millis(100), "stopwatch_tick", &p.slot)?;
    all.insert(p.slot, Stopwatch { timer, started_ms: util::now_ms() });
    ctx.kv().set(K_WATCHES, &all)?;
    Ok(util::tr(ctx, "timer_started", &[]))
}

#[handler]
fn stopwatch_tick(ctx: &mut Ctx, slot: i32) -> Result<()> {
    let mut all: BTreeMap<i32, Stopwatch> = ctx.kv().get(K_WATCHES).unwrap_or_default();
    let Some(w) = all.get(&slot).copied() else { return Ok(()) };
    let p = Player::from_slot(slot);
    if !p.is_connected() || !util::active(ctx) {
        ctx.cancel(w.timer);
        all.remove(&slot);
        return ctx.kv().set(K_WATCHES, &all);
    }
    p.print_center(ctx.t(Some(p), "timer_center", &[("secs", &elapsed(&w))]));
    Ok(())
}

/// Stops one player's stopwatch (disconnect) or everyone's (`None`).
pub fn stop_watches(ctx: &Ctx, only: Option<Player>) {
    let mut all: BTreeMap<i32, Stopwatch> = ctx.kv().get(K_WATCHES).unwrap_or_default();
    all.retain(|slot, w| {
        let hit = only.is_none_or(|p| p.slot == *slot);
        if hit {
            ctx.cancel(w.timer);
        }
        !hit
    });
    let _ = ctx.kv().set(K_WATCHES, &all);
}

#[on_player_disconnect]
fn watch_owner_left(ctx: &mut Ctx, player: Player) {
    stop_watches(ctx, Some(player));
}

// ---------------------------------------------------------------------------
// teams
// ---------------------------------------------------------------------------

fn join(ctx: &Ctx, team: Team) -> Result<String> {
    let p = util::practice_player(ctx)?;
    if p.team() == team {
        return Err(util::tr(ctx, "team_already", &[]).into());
    }
    let c = p.controller().ok_or_else(|| util::tr(ctx, "only_players", &[]))?;
    c.change_team(team);
    if team != Team::Spectator {
        // Don't wait for the respawn timer.
        ctx.schedule_in(Duration::from_millis(200), "respawn_player", &p.slot)?;
    }
    let key = match team {
        Team::CounterTerrorist => "team_joined_ct",
        Team::Terrorist => "team_joined_t",
        _ => "team_joined_spec",
    };
    Ok(util::tr(ctx, key, &[]))
}

#[handler]
fn respawn_player(ctx: &mut Ctx, slot: i32) {
    let p = Player::from_slot(slot);
    if !util::active(ctx) || !p.is_connected() || p.is_alive() || !matches!(p.team(), Team::Terrorist | Team::CounterTerrorist) {
        return;
    }
    let Some(c) = p.controller() else { return };
    // Respawn needs an existing player pawn (players who only ever spectated
    // have none; the game respawns them itself).
    if csrs::schema::CCSPlayerController::from(c).player_pawn().is_some() {
        c.respawn();
    }
}

/// Move every other player to spectators, so only you play.
#[action(group = "mode", permission = "practice.use", image = "i-followme", order = 8, player_only, title = "Focus on me",
         confirm = "Move everyone else to spectators?")]
fn fas(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let mut n = 0;
    for q in ctx.players().filter(|q| *q != p && !q.is_bot() && q.team() != Team::Spectator) {
        if let Some(c) = q.controller() {
            c.change_team(Team::Spectator);
            n += 1;
        }
    }
    let args = [("player", p.name()), ("count", n.to_string())];
    let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    util::announce_except(ctx, Some(p), "fas_done", &args);
    Ok(util::tr(ctx, "fas_done", &args))
}

/// Join the CT side.
#[action(name = "ct", group = "mode", permission = "practice.use", image = "i-ct_logo_1c", order = 5, player_only, title = "Join CT")]
fn join_ct(ctx: &mut Ctx) -> Result<String> {
    join(ctx, Team::CounterTerrorist)
}

/// Join the T side.
#[action(name = "t", group = "mode", permission = "practice.use", image = "i-t_logo_1c", order = 6, player_only, title = "Join T")]
fn join_t(ctx: &mut Ctx) -> Result<String> {
    join(ctx, Team::Terrorist)
}

/// Go to spectators.
#[action(name = "spec", group = "mode", permission = "practice.use", image = "i-watch_tv", order = 7, player_only, title = "Spectate")]
fn join_spec(ctx: &mut Ctx) -> Result<String> {
    join(ctx, Team::Spectator)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_spawns() {
        let at = |x: f32| Spot { pos: Vector::new(x, 0.0, 0.0), ang: Vector::default() };
        let spawns = [at(0.0), at(100.0), at(-500.0)];
        assert_eq!(pick_spawn(&spawns, Vector::new(90.0, 0.0, 0.0), false), Some(1));
        assert_eq!(pick_spawn(&spawns, Vector::new(90.0, 0.0, 0.0), true), Some(2));
        assert_eq!(pick_spawn(&[], Vector::default(), false), None);
    }
}
