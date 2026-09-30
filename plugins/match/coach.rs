//! Coaches (MatchZy-style): a coach belongs to a team, stays on that team's
//! side, doesn't count for ready / team size, and during knife and live
//! rounds is stripped, frozen, made invisible (and moved to a coach spot when
//! the map has one) then killed just before the freeze time ends, so they
//! spectate and talk to their team for the rest of the round.

use csrs::prelude::*;
use csrs::schema::*;

use crate::logic::{self, CoachError, Coaches, Phase, TEAM_CT, TEAM_T};
use csrs::action::Outcome;

use crate::{announce, announced, config, done, fail, game, load_state, ready_key, save_state, side_of};

const COACHES_KEY: &str = "coaches";

pub fn load(ctx: &Ctx) -> Coaches {
    ctx.kv().get(COACHES_KEY).unwrap_or_default()
}

pub fn save(ctx: &Ctx, c: &Coaches) {
    if let Err(e) = ctx.kv().set(COACHES_KEY, c) {
        error!("could not save coaches: {e:?}");
    }
}

pub fn clear(ctx: &Ctx) {
    ctx.kv().remove(COACHES_KEY);
}

pub fn is_coach(ctx: &Ctx, p: Player) -> bool {
    load(ctx).team_of(ready_key(p)).is_some()
}

/// Side (2/3) a team plays right now: in a running match from the match
/// state, in warmup from the series plan (team 1 on CT otherwise).
pub fn current_side_of_team(ctx: &Ctx, team: usize) -> u8 {
    let s = load_state(ctx);
    let t1ct = if s.in_progress() {
        let swaps = if s.phase == Phase::Live { game::swaps(ctx, game::rounds_played(ctx)) } else { 0 };
        logic::team1_is_ct(s.team1_starts_ct, swaps)
    } else {
        crate::veto::warmup_team1_ct(ctx)
    };
    logic::side_of_team(team, t1ct)
}

fn team_name(ctx: &Ctx, team: usize) -> String {
    let ser = crate::veto::load(ctx);
    if ser.active() && !ser.teams[team].is_empty() {
        return ser.teams[team].clone();
    }
    let s = load_state(ctx);
    if s.in_progress() {
        return s.team_name(team).to_string();
    }
    crate::pick_team_name(ctx, &s, &config(ctx), team)
}

/// `coach [ct|t]`: coach the team on that side (default: the side you're on).
pub fn do_coach(ctx: &Ctx, p: Player, side: Option<&str>) -> Outcome {
    if load_state(ctx).phase != Phase::Warmup {
        return fail(ctx, "coach_warmup_only", &[]);
    }
    if game::is_wingman(ctx) {
        return fail(ctx, "coach_wingman", &[]);
    }
    let side = match side.map(|a| a.trim().to_ascii_lowercase()).as_deref() {
        Some("ct") => TEAM_CT,
        Some("t") => TEAM_T,
        None | Some("") => side_of(p),
        Some(_) => return fail(ctx, "coach_usage", &[]),
    };
    if side != TEAM_CT && side != TEAM_T {
        return fail(ctx, "coach_usage", &[]);
    }
    let t1ct = crate::veto::warmup_team1_ct(ctx);
    let Some(team) = logic::team_index_for_side(side, t1ct) else { return fail(ctx, "coach_usage", &[]) };
    let c = config(ctx);
    let mut coaches = load(ctx);
    let name = team_name(ctx, team);
    match coaches.add(ready_key(p), team, c.max_coaches_per_team) {
        Ok(()) => {}
        Err(CoachError::Disabled) => return fail(ctx, "coach_disabled", &[]),
        Err(CoachError::AlreadyCoach(t)) => return fail(ctx, "coach_already", &[("team", &team_name(ctx, t))]),
        Err(CoachError::Full) => return fail(ctx, "coach_full", &[("team", &name), ("max", &c.max_coaches_per_team.to_string())]),
    }
    save(ctx, &coaches);
    // Coaches don't ready up.
    let mut s = load_state(ctx);
    if s.set_ready(ready_key(p), false) {
        save_state(ctx, &s);
    }
    if side_of(p) != side
        && let Some(ctrl) = p.controller()
    {
        ctrl.change_team(Team::from_num(side));
    }
    announce(ctx, "coach_now", &[("name", &p.name()), ("team", &name)]);
    crate::check_start(ctx);
    done(ctx, "coach_you", &[("team", &name)])
}

/// `uncoach`: play again.
pub fn do_uncoach(ctx: &Ctx, p: Player) -> Outcome {
    if load_state(ctx).phase != Phase::Warmup {
        return fail(ctx, "coach_warmup_only", &[]);
    }
    let mut coaches = load(ctx);
    if !coaches.remove(ready_key(p)) {
        return fail(ctx, "coach_not", &[]);
    }
    save(ctx, &coaches);
    set_visible(p, true);
    announced(ctx, "coach_stopped", &[("name", &p.name())])
}

// ---------------------------------------------------------------------------
// Round handling
// ---------------------------------------------------------------------------

fn coach_players(ctx: &Ctx, coaches: &Coaches) -> Vec<(Player, usize)> {
    ctx.players().filter(|p| !p.is_bot()).filter_map(|p| coaches.team_of(ready_key(p)).map(|t| (p, t))).collect()
}

fn set_visible(p: Player, visible: bool) {
    let Some(pawn) = p.pawn() else { return };
    let Ok(pawn) = CCSPlayerPawn::try_from(pawn) else { return };
    let a = if visible { 255 } else { 0 };
    pawn.set_render(Color::rgba(255, 255, 255, a));
}

fn coach_spawns(ctx: &Ctx) -> Vec<logic::CoachSpawn> {
    let path = ctx.plugin_dir().join("spawns").join("coach").join(format!("{}.txt", logic::file_safe(&ctx.map_name())));
    std::fs::read_to_string(path).map(|t| logic::parse_coach_spawns(&t)).unwrap_or_default()
}

/// Gives a coach's C4 to an alive teammate who isn't a coach.
fn transfer_bomb(ctx: &Ctx, coach: Player, coaches: &Coaches) {
    if side_of(coach) != TEAM_T {
        return;
    }
    let Some(pawn) = coach.pawn() else { return };
    let Ok(pawn) = CCSPlayerPawn::try_from(pawn) else { return };
    let Some(ws) = pawn.weapon_services() else { return };
    let has_bomb = ws.my_weapons().iter().flatten().any(|w| w.as_entity().classname() == "weapon_c4");
    if !has_bomb {
        return;
    }
    let target = ctx.players().find(|p| side_of(*p) == TEAM_T && p.is_alive() && coaches.team_of(ready_key(*p)).is_none());
    if let Some(t) = target {
        t.give_item("weapon_c4");
        info!("moved the C4 from coach {} to {}", coach.name(), t.name());
    }
}

/// Round start: queue the coach setup and the coach kill.
#[event]
fn coach_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) {
    let s = load_state(ctx);
    if !matches!(s.phase, Phase::Knife | Phase::Live) || load(ctx).is_empty() || game::is_wingman(ctx) {
        return;
    }
    let _ = ctx.schedule_in_map(Duration::from_millis(500), "coach_setup", &s.id);
    let freeze = game::convar_num(ctx, "mp_freezetime").unwrap_or(15.0).max(2.0);
    let _ = ctx.schedule_in_map(Duration::from_secs_f64(freeze - 1.0), "coach_kill", &s.id);
}

#[handler]
fn coach_setup(ctx: &mut Ctx, id: String) {
    let s = load_state(ctx);
    if s.id != id || !matches!(s.phase, Phase::Knife | Phase::Live) {
        return;
    }
    let coaches = load(ctx);
    let spawns = coach_spawns(ctx);
    let mut no_spot = false;
    for (p, team) in coach_players(ctx, &coaches) {
        let side = current_side_of_team(ctx, team);
        if side_of(p) != side {
            // Back to their team (the game kills them: they spectate this round).
            if let Some(ctrl) = p.controller() {
                ctrl.change_team(Team::from_num(side));
            }
            continue;
        }
        if let Some(ctrl) = p.controller() {
            let c = CCSPlayerController::from(ctrl);
            if let Some(m) = c.in_game_money_services() {
                m.set_account(0);
            }
            if let Some(stats) = c.action_tracking_services().and_then(|a| a.match_stats()) {
                stats.set_kills(0);
                stats.set_deaths(0);
                stats.set_assists(0);
                stats.set_damage(0);
            }
        }
        if !p.is_alive() {
            continue;
        }
        transfer_bomb(ctx, p, &coaches);
        p.remove_weapons();
        set_visible(p, false);
        let Some(pawn) = p.pawn() else { continue };
        if let Ok(cp) = CCSPlayerPawn::try_from(pawn) {
            cp.set_move_type(MoveType_t::MOVETYPE_NONE);
            cp.set_actual_move_type(MoveType_t::MOVETYPE_NONE);
        }
        match spawns.iter().find(|sp| sp.side == side) {
            Some(sp) => {
                let pos = Vector::new(sp.pos[0], sp.pos[1], sp.pos[2]);
                let ang = Vector::new(sp.ang[0], sp.ang[1], sp.ang[2]);
                pawn.teleport(Some(pos), Some(ang), Some(Vector::new(0.0, 0.0, 0.0)));
            }
            None => no_spot = true,
        }
    }
    // Without a coach spot the coach would block a spawn: kill right away.
    if no_spot {
        kill_coaches(ctx, &coaches);
    }
}

fn kill_coaches(ctx: &Ctx, coaches: &Coaches) {
    let cvars = ["mp_suicide_penalty", "spec_freeze_time", "spec_freeze_time_lock", "spec_freeze_deathanim_time"];
    let saved: Vec<Option<String>> = cvars.iter().map(|c| ctx.convar(c)).collect();
    for c in cvars {
        ctx.set_convar(c, 0);
    }
    for (p, _) in coach_players(ctx, coaches) {
        if p.is_alive() {
            p.slay();
        }
    }
    for (c, v) in cvars.iter().zip(saved) {
        if let Some(v) = v {
            ctx.set_convar(c, v);
        }
    }
}

#[handler]
fn coach_kill(ctx: &mut Ctx, id: String) {
    let s = load_state(ctx);
    if s.id != id || !matches!(s.phase, Phase::Knife | Phase::Live) {
        return;
    }
    // Paused / timeout during freeze time: wait until it's over.
    let frozen = game::rules(ctx).is_some_and(|r| r.freeze_period());
    if frozen && (s.is_paused() || game::timeout_active(ctx)) {
        let _ = ctx.schedule_in_map(Duration::from_secs(2), "coach_kill", &id);
        return;
    }
    kill_coaches(ctx, &load(ctx));
}

/// Hide coach suicides from the kill feed.
#[event_pre]
fn coach_death_pre(ctx: &mut Ctx, ev: events::EventPlayerDeath) -> HookResult {
    let Some(victim) = ev.userid() else { return HookResult::Continue };
    let s = load_state(ctx);
    if !matches!(s.phase, Phase::Knife | Phase::Live) {
        return HookResult::Continue;
    }
    let self_kill = ev.attacker().is_none_or(|a| a == victim);
    if self_kill && is_coach(ctx, victim) {
        return HookResult::Handled;
    }
    HookResult::Continue
}

/// Coaches go back to normal when a match ends (they keep their role).
pub fn restore_visibility(ctx: &Ctx) {
    let coaches = load(ctx);
    for (p, _) in coach_players(ctx, &coaches) {
        set_visible(p, true);
    }
}
