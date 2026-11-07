//! Coaches (MatchZy-style): a coach belongs to a team, stays on that team's
//! side, doesn't count for ready / team size, and during knife and live
//! rounds is stripped, frozen, made invisible (and moved to a coach spot when
//! the map has one) then killed just before the freeze time ends, so they
//! spectate and talk to their team for the rest of the round.

use csrs::action::Outcome;
use csrs::prelude::*;
use csrs::schema::*;
use csrs::teams::stable_key;
use csrs::{Side, pawns};

use crate::logic::{self, CoachError, Coaches, Phase};
use crate::{announce, announced, config, done, fail, game, load_state, save_state};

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
    load(ctx).team_of(stable_key(p)).is_some()
}

/// The side a team plays right now: in a running match from the match
/// state, in warmup from the series plan (team 1 on CT otherwise).
pub fn current_side_of_team(ctx: &Ctx, team: usize) -> Side {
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

/// Coach a team (warmup): you don't play, you watch and talk to your team.
#[action(group = "match", title = "Coach", image = "i-teacher", player_only, order = 10)]
fn coach(ctx: &mut Ctx, #[param(title = "Side (skip: the team you're on)", choices = "ct,t")] side: Option<String>) -> Outcome {
    let p = ctx.caller().player_only();
    if load_state(ctx).phase != Phase::Warmup {
        return fail(ctx, "coach_warmup_only", &[]);
    }
    if game::is_wingman(ctx) {
        return fail(ctx, "coach_wingman", &[]);
    }
    let side = match side.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Side::parse(raw),
        None => p.side(),
    };
    let Some(side) = side else { return fail(ctx, "coach_usage", &[]) };
    let team = logic::team_index_for_side(side, crate::veto::warmup_team1_ct(ctx));
    let c = config(ctx);
    let mut coaches = load(ctx);
    let name = team_name(ctx, team);
    match coaches.add(stable_key(p), team, c.max_coaches_per_team) {
        Ok(()) => {}
        Err(CoachError::Disabled) => return fail(ctx, "coach_disabled", &[]),
        Err(CoachError::AlreadyCoach(t)) => return fail(ctx, "coach_already", &[("team", &team_name(ctx, t))]),
        Err(CoachError::Full) => return fail(ctx, "coach_full", &[("team", &name), ("max", &c.max_coaches_per_team.to_string())]),
    }
    save(ctx, &coaches);
    // Coaches don't ready up.
    let mut s = load_state(ctx);
    if s.set_ready(stable_key(p), false) {
        save_state(ctx, &s);
    }
    if p.side() != Some(side)
        && let Some(ctrl) = p.controller()
    {
        ctrl.change_team(side.team());
    }
    announce(ctx, "coach_now", &[("name", &p.name()), ("team", &name)]);
    crate::check_start(ctx);
    done(ctx, "coach_you", &[("team", &name)])
}

/// Stop coaching (warmup).
#[action(group = "match", title = "Stop coaching", image = "i-teacher", player_only, order = 11)]
fn uncoach(ctx: &mut Ctx) -> Outcome {
    let p = ctx.caller().player_only();
    if load_state(ctx).phase != Phase::Warmup {
        return fail(ctx, "coach_warmup_only", &[]);
    }
    let mut coaches = load(ctx);
    if !coaches.remove(stable_key(p)) {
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
    ctx.players().filter(|p| !p.is_bot()).filter_map(|p| coaches.team_of(stable_key(p)).map(|t| (p, t))).collect()
}

fn set_visible(p: Player, visible: bool) {
    let Some(pawn) = p.pawn().and_then(|pw| CCSPlayerPawn::try_from(pw).ok()) else { return };
    let a = if visible { 255 } else { 0 };
    pawn.set_render(Color::rgba(255, 255, 255, a));
}

/// The map's coach spots, `spawns/coach/<map>.txt`: the admins' file in the
/// plugin's data folder, else the one the plugin ships.
fn coach_spawns(ctx: &Ctx) -> Vec<logic::CoachSpawn> {
    let rel = format!("spawns/coach/{}.txt", csrs::maps::safe_name(&ctx.map_name()));
    let admins = ctx.files().read_string(&rel).unwrap_or_else(|e| {
        warn!("{rel} in the data folder: {}", e.message());
        None
    });
    admins.or_else(|| std::fs::read_to_string(ctx.plugin_dir().join(&rel)).ok()).map(|t| logic::parse_coach_spawns(&t)).unwrap_or_default()
}

/// Gives a coach's C4 to an alive teammate who isn't a coach.
fn transfer_bomb(ctx: &Ctx, coach: Player, coaches: &Coaches) {
    if coach.side() != Some(Side::T) {
        return;
    }
    let Some(pawn) = pawns::live_pawn(coach) else { return };
    let Some(ws) = pawn.weapon_services() else { return };
    let has_bomb = ws.my_weapons().iter().flatten().any(|w| w.as_entity().classname() == "weapon_c4");
    if !has_bomb {
        return;
    }
    let target = ctx.players().find(|p| p.side() == Some(Side::T) && p.is_alive() && coaches.team_of(stable_key(*p)).is_none());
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
    let freeze = ctx.convar_as::<f64>("mp_freezetime").unwrap_or(15.0).max(2.0);
    for (delay, handler) in [(Duration::from_millis(500), "coach_setup"), (Duration::from_secs_f64(freeze - 1.0), "coach_kill")] {
        if let Err(e) = ctx.schedule_in_map(delay, handler, &s.id) {
            error!("coaches this round ({handler}): {}", e.message());
        }
    }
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
        if p.side() != Some(side) {
            // Back to their team (the game kills them: they spectate this round).
            if let Some(ctrl) = p.controller() {
                ctrl.change_team(side.team());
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
        let Some(pawn) = pawns::live_pawn(p) else { continue };
        pawns::set_move_type(pawn, MoveType_t::MOVETYPE_NONE);
        match spawns.iter().find(|sp| sp.side == side) {
            Some(sp) => {
                pawns::teleport(p, Vector::new(sp.pos[0], sp.pos[1], sp.pos[2]), Some(Vector::new(sp.ang[0], sp.ang[1], sp.ang[2])));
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
    if csrs::gamerules::in_freeze_time(ctx) && (s.is_paused() || game::timeout_active(ctx)) {
        if let Err(e) = ctx.schedule_in_map(Duration::from_secs(2), "coach_kill", &id) {
            error!("coaches this round (coach_kill): {}", e.message());
        }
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

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    /// Every shipped file reads in full (one spot per side).
    #[test]
    fn shipped_coach_spots_read() {
        let dir = TestServer::start().run(|ctx| ctx.plugin_dir()).join("spawns/coach");
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let text = std::fs::read_to_string(e.path()).unwrap();
            let spots = crate::logic::parse_coach_spawns(&text);
            assert_eq!(spots.len(), 2, "{}", e.path().display());
            assert!(spots.iter().any(|s| s.side == csrs::Side::Ct) && spots.iter().any(|s| s.side == csrs::Side::T), "{}", e.path().display());
        }
    }

    /// The admins' file in the data folder wins over the one the plugin ships.
    #[test]
    fn admins_coach_spots_win() {
        let t = TestServer::start();
        t.change_map("de_dust2");
        let shipped = t.run(|ctx| super::coach_spawns(ctx));
        assert!(!shipped.is_empty(), "the plugin ships spots for de_dust2");
        t.run(|ctx| ctx.files().write("spawns/coach/de_dust2.txt", "t 1 2 3 0 90 0\n").unwrap());
        let spots = t.run(|ctx| super::coach_spawns(ctx));
        assert_eq!(spots.len(), 1);
        assert_eq!(spots[0].pos, [1.0, 2.0, 3.0]);
    }
}
