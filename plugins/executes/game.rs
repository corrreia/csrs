//! The round flow while executes is on: who plays (roster and queue), the
//! scenario of each round, teleports, loadouts, the bomb, the bomb sites,
//! the scripted utility, and the team rotation at the end of a round.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::schema::CBombTarget;

use crate::grenades::{self, GrenadeKind, Throw, Unavailable};
use crate::loadout::{self, RoundKind};
use crate::scenario::{self, Grenade, Scenario, Site};
use crate::teams::{self, Roster, Seat, Side, Streak};
use crate::{announce, config, spots, tell};

const K_ROUND: &str = "round";
const K_ROSTER: &str = "roster";
const K_STREAK: &str = "streak";
const K_KILLS: &str = "kills";
const K_LAST: &str = "last_scenario";
const K_FORCE_SITE: &str = "force_site";
const K_FORCE_NEXT: &str = "force_next";
const K_BASE_ROUNDTIME: &str = "base_roundtime";
const K_WARNED: &str = "warned_no_scenarios";

/// This round.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Round {
    /// Counts rounds since the mode started (stale timers check it).
    pub id: u64,
    /// The scenario played (`None` = waiting for players or no scenarios).
    pub scenario: Option<String>,
    pub site: Option<Site>,
    pub kind: RoundKind,
}

pub fn round(ctx: &Ctx) -> Round {
    ctx.kv().get(K_ROUND).unwrap_or_default()
}

pub fn roster(ctx: &Ctx) -> Roster<i32> {
    ctx.kv().get(K_ROSTER).unwrap_or_default()
}

fn save_roster(ctx: &Ctx, r: &Roster<i32>) {
    let _ = ctx.kv().set(K_ROSTER, r);
}

/// Forgets the round state (mode start/stop, map change). The roster stays
/// across map changes (players stay connected); the mode start rebuilds it.
pub fn reset(ctx: &Ctx) {
    for k in [K_ROUND, K_STREAK, K_KILLS, K_LAST, K_FORCE_NEXT, K_WARNED] {
        ctx.kv().remove(k);
    }
}

pub fn force_site(ctx: &Ctx, site: Option<Site>) {
    match site {
        Some(s) => {
            let _ = ctx.kv().set(K_FORCE_SITE, &s);
        }
        None => {
            ctx.kv().remove(K_FORCE_SITE);
        }
    }
}

pub fn force_next(ctx: &Ctx, name: &str) {
    let _ = ctx.kv().set(K_FORCE_NEXT, &name.to_string());
}

/// Puts the server back the way the mode found it (bomb sites, round time).
pub fn restore(ctx: &Ctx) {
    set_sites(ctx, None);
    if let Some(base) = ctx.kv().get::<String>(K_BASE_ROUNDTIME) {
        ctx.set_convar("mp_roundtime_defuse", &base);
        ctx.kv().remove(K_BASE_ROUNDTIME);
    }
    ctx.kv().remove(K_ROSTER);
    ctx.kv().remove(K_FORCE_SITE);
}

fn countable(ctx: &Ctx, p: Player) -> bool {
    p.is_connected() && (config::get(ctx).count_bots || !p.is_bot())
}

pub fn humans_playing(ctx: &Ctx) -> usize {
    roster(ctx).playing.iter().map(|s| Player::from_slot(*s)).filter(|p| p.is_connected() && !p.is_bot()).count()
}

fn team_of(side: Side) -> Team {
    match side {
        Side::Attack => Team::Terrorist,
        Side::Defense => Team::CounterTerrorist,
    }
}

fn side_of(team: Team) -> Option<Side> {
    match team {
        Team::Terrorist => Some(Side::Attack),
        Team::CounterTerrorist => Some(Side::Defense),
        _ => None,
    }
}

fn seed(ctx: &Ctx) -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    now ^ (ctx.tick() as u64).rotate_left(32) ^ round(ctx).id.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

// ---------------------------------------------------------------------------
// Roster
// ---------------------------------------------------------------------------

/// The mode starts: players on a team play (up to the limit), the others wait.
pub fn seat_everyone(ctx: &Ctx) {
    let cfg = config::get(ctx);
    let mut r: Roster<i32> = Roster::default();
    for p in ctx.players().filter(|p| countable(ctx, *p)) {
        if side_of(p.team()).is_some() {
            r.join(p.slot, p.has_permission(&cfg.queue_priority_permission));
        }
    }
    r.fill(cfg.max_players as usize);
    for w in &r.waiting {
        let p = Player::from_slot(w.key);
        p.switch_team(Team::Spectator);
        tell(ctx, p, "queued", &[("pos", &r.position(&w.key).unwrap_or(0).to_string())]);
    }
    assign_sides(ctx, &r, None, false);
    save_roster(ctx, &r);
}

/// Sides for everyone playing, applied now.
fn assign_sides(ctx: &Ctx, r: &Roster<i32>, winner: Option<Side>, scramble: bool) -> Vec<(i32, Side)> {
    let cfg = config::get(ctx);
    let kills: BTreeMap<i32, i32> = ctx.kv().get(K_KILLS).unwrap_or_default();
    let seats: Vec<Seat<i32>> =
        r.playing.iter().map(|&slot| Seat { key: slot, side: side_of(Player::from_slot(slot).team()), points: kills.get(&slot).copied().unwrap_or(0) }).collect();
    let next = teams::next_sides(&seats, cfg.t_ratio, winner, scramble, seed(ctx));
    for (slot, side) in &next {
        let p = Player::from_slot(*slot);
        let team = team_of(*side);
        if p.team() != team {
            p.switch_team(team);
            if seats.iter().any(|s| s.key == *slot && s.side.is_some()) {
                tell(ctx, p, if *side == Side::Defense { "moved_ct" } else { "moved_t" }, &[]);
            }
        }
    }
    next
}

/// A player wants to play: seated now while there aren't enough players,
/// otherwise queued (and moved to spectators until a seat is free).
pub fn admit(ctx: &Ctx, p: Player) -> String {
    let cfg = config::get(ctx);
    let mut r = roster(ctx);
    if r.is_playing(&p.slot) {
        return ctx.t(Some(p), "already_playing", &[]);
    }
    let min = cfg.min_players.max(1) as usize;
    let max = cfg.max_players as usize;
    let waiting = r.playing.len() < min;
    if waiting && (max == 0 || r.playing.len() < max) {
        r.seat(p.slot);
        assign_sides(ctx, &r, None, false);
        save_roster(ctx, &r);
        if r.playing.len() >= min {
            // Enough players now: start the scenarios.
            announce(ctx, "starting", &[]);
            ctx.server_command("mp_restartgame 1");
        }
        return ctx.t(Some(p), "seated_now", &[]);
    }
    r.join(p.slot, p.has_permission(&cfg.queue_priority_permission));
    let pos = r.position(&p.slot).unwrap_or(0);
    save_roster(ctx, &r);
    if side_of(p.team()).is_some() {
        p.switch_team(Team::Spectator);
    }
    ctx.t(Some(p), "queued", &[("pos", &pos.to_string())])
}

/// Team choices while executes is on: spectating leaves the game, anything
/// else joins it (or the queue). Teams themselves are the plugin's call.
#[command_listener("jointeam")]
fn on_jointeam(ctx: &mut Ctx, args: Args) -> HookResult {
    if !crate::active(ctx) {
        return HookResult::Continue;
    }
    let Some(p) = ctx.caller().player() else { return HookResult::Continue };
    let team: i32 = args.get(0).and_then(|a| a.trim().parse().ok()).unwrap_or(0);
    let mut r = roster(ctx);
    if team == Team::Spectator as i32 {
        if r.leave(&p.slot) {
            save_roster(ctx, &r);
            tell(ctx, p, "left_game", &[]);
        }
        return HookResult::Continue;
    }
    if r.is_playing(&p.slot) && side_of(p.team()).is_some() {
        tell(ctx, p, "teams_auto", &[]);
        return HookResult::Handled;
    }
    if !countable(ctx, p) {
        return HookResult::Continue;
    }
    r.leave(&p.slot);
    save_roster(ctx, &r);
    let msg = admit(ctx, p);
    p.print_chat(msg);
    HookResult::Handled
}

/// Someone got onto a team without `jointeam` (bots, auto-assign): handled
/// like a team choice, on the next frame (not inside the team event).
#[event]
fn on_player_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) -> Result<()> {
    if !crate::active(ctx) || ev.disconnect() {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    if !matches!(ev.team(), 2 | 3) || !countable(ctx, p) || roster(ctx).is_playing(&p.slot) {
        return Ok(());
    }
    ctx.post("admit_player", &p.slot)
}

#[handler]
fn admit_player(ctx: &mut Ctx, slot: i32) {
    let p = Player::from_slot(slot);
    if crate::active(ctx) && countable(ctx, p) && !roster(ctx).is_playing(&slot) {
        let msg = admit(ctx, p);
        tell_raw(p, &msg);
    }
}

fn tell_raw(p: Player, msg: &str) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(msg);
    }
}

#[on_player_disconnect]
fn disconnected(ctx: &mut Ctx, p: Player) {
    let mut r = roster(ctx);
    if r.leave(&p.slot) {
        save_roster(ctx, &r);
    }
}

// ---------------------------------------------------------------------------
// Round start
// ---------------------------------------------------------------------------

#[event]
fn on_round_prestart(ctx: &mut Ctx, _ev: events::EventRoundPrestart) {
    if crate::active(ctx) {
        prepare_round(ctx);
    }
}

/// Picks this round's scenario and type.
pub fn prepare_round(ctx: &Ctx) -> Round {
    let cfg = config::get(ctx);
    ctx.kv().remove(K_KILLS);
    let mut r = roster(ctx);
    r.retain(|s| countable(ctx, Player::from_slot(*s)));
    save_roster(ctx, &r);
    let players = r.playing.len();
    let prev = round(ctx);
    let mut next = Round { id: prev.id + 1, ..Round::default() };
    let roll = seed(ctx);
    let mut round_time = 0;
    if players >= cfg.min_players.max(1) as usize {
        let loaded = crate::scenarios(ctx);
        let list = &loaded.data.scenarios;
        let forced = ctx.kv().get::<String>(K_FORCE_NEXT).and_then(|n| loaded.data.find(&n));
        ctx.kv().remove(K_FORCE_NEXT);
        let site = ctx.kv().get::<Site>(K_FORCE_SITE);
        let last = ctx.kv().get::<String>(K_LAST);
        let picked = forced.filter(|&i| !list[i].t_spawns.is_empty() && !list[i].ct_spawns.is_empty()).or_else(|| scenario::pick(list, players, site, last.as_deref(), roll));
        if let Some(i) = picked {
            let s = &list[i];
            next.scenario = Some(s.name.clone());
            next.site = Some(s.site);
            next.kind = loadout::pick_kind(cfg.round_weights(), roll >> 7);
            round_time = if s.round_time > 0 { s.round_time } else { cfg.round_time_secs };
            let _ = ctx.kv().set(K_LAST, &s.name);
        } else if ctx.kv().get::<bool>(K_WARNED) != Some(true) {
            let _ = ctx.kv().set(K_WARNED, &true);
            if list.is_empty() {
                announce(ctx, "no_scenarios", &[("map", &loaded.map)]);
            } else {
                announce(ctx, "no_playable", &[("n", &players.to_string())]);
            }
        }
    }
    set_round_time(ctx, round_time);
    let _ = ctx.kv().set(K_ROUND, &next);
    next
}

/// Round time for the coming round (0 = the server's own value back).
fn set_round_time(ctx: &Ctx, secs: u32) {
    if secs > 0 {
        if ctx.kv().get::<String>(K_BASE_ROUNDTIME).is_none() {
            let base = ctx.convar("mp_roundtime_defuse").unwrap_or_else(|| "1.92".into());
            let _ = ctx.kv().set(K_BASE_ROUNDTIME, &base);
        }
        ctx.set_convar("mp_roundtime_defuse", format!("{:.3}", secs as f32 / 60.0));
    } else if let Some(base) = ctx.kv().get::<String>(K_BASE_ROUNDTIME) {
        ctx.set_convar("mp_roundtime_defuse", &base);
        ctx.kv().remove(K_BASE_ROUNDTIME);
    }
}

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
    if !crate::active(ctx) {
        return Ok(());
    }
    let r = round(ctx);
    if r.scenario.is_none() {
        set_sites(ctx, None);
        return Ok(());
    }
    // Players have spawned by now; move them a moment later (like practice's dry run).
    ctx.schedule_in_map(Duration::from_millis(100), "setup_round", &r.id)?;
    if config::get(ctx).utility_at_round_start() {
        schedule_utility(ctx, &r, 0.2)?;
    }
    Ok(())
}

#[event]
fn on_freeze_end(ctx: &mut Ctx, _ev: events::EventRoundFreezeEnd) -> Result<()> {
    if !crate::active(ctx) || config::get(ctx).utility_at_round_start() {
        return Ok(());
    }
    let r = round(ctx);
    if r.scenario.is_some() {
        schedule_utility(ctx, &r, 0.0)?;
    }
    Ok(())
}

fn current_scenario(ctx: &Ctx, r: &Round) -> Option<Scenario> {
    let name = r.scenario.as_deref()?;
    let loaded = crate::scenarios(ctx);
    loaded.data.find(name).map(|i| loaded.data.scenarios[i].clone())
}

/// Live players of the roster on `team`.
fn on_team(ctx: &Ctx, team: Team) -> Vec<Player> {
    roster(ctx).playing.iter().map(|s| Player::from_slot(*s)).filter(|p| p.is_connected() && p.team() == team && p.is_alive()).collect()
}

#[handler]
fn setup_round(ctx: &mut Ctx, id: u64) {
    let r = round(ctx);
    if !crate::active(ctx) || r.id != id {
        return;
    }
    let Some(s) = current_scenario(ctx, &r) else { return };
    let cfg = config::get(ctx);
    let mut x = seed(ctx);
    let ts = on_team(ctx, Team::Terrorist);
    let cts = on_team(ctx, Team::CounterTerrorist);
    for (players, spawns) in [(&ts, &s.t_spawns), (&cts, &s.ct_spawns)] {
        x = x.rotate_left(17) ^ 0x5851_F42D_4C95_7F2D;
        for (p, i) in players.iter().zip(spots::assign(players.len(), spawns.len(), x)) {
            spots::teleport(*p, &spawns[i]);
        }
    }
    // Loadouts.
    let (t_list, ct_list) = match r.kind {
        RoundKind::Pistol => (&cfg.loadout_pistol_t, &cfg.loadout_pistol_ct),
        RoundKind::Force => (&cfg.loadout_force_t, &cfg.loadout_force_ct),
        RoundKind::Full => (&cfg.loadout_full_t, &cfg.loadout_full_ct),
    };
    for (players, list) in [(&ts, t_list), (&cts, ct_list)] {
        x = x.rotate_left(23) ^ 0x1405_7B7E_F767_814F;
        let awps = if r.kind == RoundKind::Full { loadout::choose_awps(players.len(), cfg.awps_per_team as usize, cfg.awp_chance, x) } else { Vec::new() };
        for (i, p) in players.iter().enumerate() {
            let mut items = loadout::resolve(list, x.wrapping_add(i as u64 * 7919));
            if awps.contains(&i) {
                items = loadout::with_awp(items, "weapon_awp");
            }
            loadout::give(*p, &items, cfg.strip_weapons, true);
        }
    }
    if cfg.give_bomb && !ts.is_empty() {
        ts[(x % ts.len() as u64) as usize].give_item("weapon_c4");
    }
    let disable = s.disable_other_site.unwrap_or(cfg.disable_other_site);
    set_sites(ctx, if disable { Some(s.site) } else { None });
    // Tell everyone what this round is.
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let kind = ctx.t(Some(p), r.kind.key(), &[]);
        let site = s.site.letter();
        match p.team() {
            Team::Terrorist => {
                p.print_chat(ctx.t(Some(p), "round_t", &[("name", &s.name), ("site", site), ("kind", &kind)]));
                p.print_center(ctx.t(Some(p), "center_t", &[("name", &s.name), ("site", site)]));
            }
            Team::CounterTerrorist if cfg.tell_ct_site => {
                p.print_chat(ctx.t(Some(p), "round_ct_site", &[("site", site), ("kind", &kind)]));
                p.print_center(ctx.t(Some(p), "center_ct_site", &[("site", site)]));
            }
            Team::CounterTerrorist => {
                p.print_chat(ctx.t(Some(p), "round_ct", &[("kind", &kind)]));
                p.print_center(ctx.t(Some(p), "center_ct", &[]));
            }
            _ => p.print_chat(ctx.t(Some(p), "round_spec", &[("name", &s.name), ("site", site)])),
        }
    }
}

/// Turns every bomb site on, or only `keep` (the other off).
pub fn set_sites(ctx: &Ctx, keep: Option<Site>) {
    for e in ctx.entities_by_class("func_bomb_target") {
        let b = unsafe { CBombTarget::from_entity(e) };
        let site = if b.is_bomb_site_b() { Site::B } else { Site::A };
        let on = keep.is_none_or(|k| k == site);
        e.accept_input(if on { "Enable" } else { "Disable" }, "", None, None);
    }
}

// ---------------------------------------------------------------------------
// Utility
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
struct NadeJob {
    round: u64,
    scenario: String,
    index: usize,
}

fn schedule_utility(ctx: &Ctx, r: &Round, extra: f32) -> Result<()> {
    let Some(s) = current_scenario(ctx, r) else { return Ok(()) };
    let cfg = config::get(ctx);
    let ts = on_team(ctx, Team::Terrorist).len();
    for i in s.utility(ts, cfg.utility_per_terrorist) {
        let delay = (extra + cfg.utility_delay_secs + s.grenades[i].delay).clamp(0.0, 120.0);
        let job = NadeJob { round: r.id, scenario: s.name.clone(), index: i };
        ctx.schedule_in_map(Duration::from_secs_f32(delay), "throw_nade", &job)?;
    }
    Ok(())
}

#[handler]
fn throw_nade(ctx: &mut Ctx, job: NadeJob) {
    let r = round(ctx);
    if !crate::active(ctx) || r.id != job.round || r.scenario.as_deref() != Some(job.scenario.as_str()) {
        return;
    }
    let Some(s) = current_scenario(ctx, &r) else { return };
    if let Some(g) = s.grenades.get(job.index)
        && let Err(e) = throw(ctx, g, Team::Terrorist)
    {
        warn!("scenario '{}': grenade {} ({}) not thrown: {e:?}", s.name, job.index + 1, g.kind.name());
    }
}

/// Throws one scripted grenade for `team` (no thrower).
pub fn throw(ctx: &Ctx, g: &Grenade, team: Team) -> std::result::Result<Entity, Unavailable> {
    let v = |a: [f32; 3]| Vector::new(a[0], a[1], a[2]);
    let item_def = if g.item_def != 0 { i32::from(g.item_def) } else { g.kind.default_item_def(team) };
    let t = Throw { kind: g.kind, origin: v(g.pos), angles: v(g.ang), velocity: v(g.velocity), ang_velocity: v(g.spin), item_def, team, thrower: std::ptr::null_mut() };
    match grenades::spawn(&ctx.plugin_dir(), &t) {
        Err(Unavailable::Factory) if g.kind == GrenadeKind::Flash => grenades::flash_entity(ctx, t.origin, t.angles, t.velocity, team).ok_or(Unavailable::Failed),
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Round end: kills, streaks, rotation, the queue
// ---------------------------------------------------------------------------

#[event]
fn on_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    if !crate::active(ctx) {
        return;
    }
    let (Some(victim), Some(attacker)) = (ev.userid(), ev.attacker()) else { return };
    if attacker == victim || attacker.team() == victim.team() {
        return;
    }
    let _ = ctx.kv().update(K_KILLS, |m: &mut BTreeMap<i32, i32>| *m.entry(attacker.slot).or_insert(0) += 1);
}

#[event]
fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    if crate::active(ctx) {
        end_round(ctx, ev.winner());
    }
}

/// Next round's teams: the queue fills free seats, the winners' best move
/// over after a Terrorist win, a CT win streak scrambles.
pub fn end_round(ctx: &Ctx, winner_team: i32) -> Vec<(i32, Side)> {
    let cfg = config::get(ctx);
    let played = round(ctx).scenario.is_some();
    let winner = if played { side_of(Team::from_num(winner_team.clamp(0, 3) as u8)) } else { None };
    let mut streak: Streak = ctx.kv().get(K_STREAK).unwrap_or_default();
    let mut scramble = false;
    if let Some(w) = winner {
        let n = streak.record(w);
        if streak.reached(Side::Defense, cfg.scramble_after_ct_wins) {
            scramble = true;
            streak.reset();
            announce(ctx, "scramble", &[("n", &n.to_string())]);
        } else if w == Side::Defense && n >= 2 {
            announce(ctx, "ct_streak", &[("n", &n.to_string())]);
        }
    }
    let _ = ctx.kv().set(K_STREAK, &streak);
    let mut r = roster(ctx);
    r.retain(|s| countable(ctx, Player::from_slot(*s)));
    let max = cfg.max_players as usize;
    for slot in r.trim(max) {
        let p = Player::from_slot(slot);
        p.switch_team(Team::Spectator);
        tell(ctx, p, "queued", &[("pos", "1")]);
    }
    for slot in r.fill(max) {
        tell(ctx, Player::from_slot(slot), "seated", &[]);
    }
    for (i, w) in r.waiting.iter().enumerate() {
        tell(ctx, Player::from_slot(w.key), "still_queued", &[("pos", &(i + 1).to_string()), ("n", &r.waiting.len().to_string())]);
    }
    let rotate_winner = match winner {
        Some(Side::Attack) if !cfg.rotate_on_t_win => None,
        w => w,
    };
    if rotate_winner == Some(Side::Attack) {
        announce(ctx, "t_win_rotate", &[]);
    }
    let next = assign_sides(ctx, &r, rotate_winner, scramble);
    save_roster(ctx, &r);
    next
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use crate::spots::Spot;

    fn scenario(name: &str) -> crate::scenario::Scenario {
        let mut s = crate::scenario::Scenario::new(name, crate::scenario::Site::A);
        s.t_spawns.push(Spot::default());
        s.ct_spawns.push(Spot::default());
        s
    }

    #[test]
    fn rounds_pick_scenarios_once_enough_play() {
        let t = TestServer::start();
        assert!(t.console_action("executes", &[]).ok);
        let (a, b) = (t.player("A"), t.player("B"));
        t.run(|ctx| {
            crate::store(ctx, crate::scenario::MapScenarios { scenarios: vec![scenario("one"), scenario("two")] }).unwrap();
        });
        // Nobody plays: waiting.
        assert!(t.run(|ctx| super::prepare_round(ctx).scenario.is_none()));
        assert!(t.action(a, "exjoin", &[]).ok);
        assert!(t.action(b, "exjoin", &[]).ok);
        assert!(t.server_commands().iter().any(|c| c == "mp_restartgame 1"), "enough players: the game restarts");
        let first = t.run(|ctx| super::prepare_round(ctx)).scenario.expect("a scenario");
        for _ in 0..10 {
            let next = t.run(|ctx| super::prepare_round(ctx)).scenario.expect("a scenario");
            assert_ne!(next, first.clone().to_string(), "no immediate repeat");
            let again = t.run(|ctx| super::prepare_round(ctx)).scenario.unwrap();
            assert_eq!(again, first, "two scenarios alternate");
        }
        // A forced next scenario and a forced site.
        assert!(t.console_action("exnext", &["two"]).ok);
        assert_eq!(t.run(|ctx| super::prepare_round(ctx)).scenario.as_deref(), Some("two"));
        assert!(t.console_action("exsite", &["B"]).ok);
        assert!(t.run(|ctx| super::prepare_round(ctx)).scenario.is_none(), "no B scenarios");
        // The state export follows.
        assert!(t.console_action("exsite", &["any"]).ok);
        t.run(|ctx| super::prepare_round(ctx));
        assert_eq!(t.run(|ctx| crate::state(ctx, ()).unwrap()), "playing");
    }

    #[test]
    fn queue_fills_at_round_end() {
        let t = TestServer::start();
        t.set_convar("crs_executes_max_players", "2");
        t.tick();
        assert!(t.console_action("executes", &[]).ok);
        let (a, b, c) = (t.player("A"), t.player("B"), t.player("C"));
        assert!(t.action(a, "exjoin", &[]).ok);
        assert!(t.action(b, "exjoin", &[]).ok);
        let out = t.action(c, "exjoin", &[]);
        assert!(out.message.contains('1'), "C waits first in line: {}", out.message);
        assert!(t.run(|ctx| !super::roster(ctx).is_playing(&c.slot)));
        // B leaves: C gets the seat when the round ends.
        t.disconnect(b);
        t.run(|ctx| super::end_round(ctx, 2));
        assert!(t.run(|ctx| super::roster(ctx).is_playing(&c.slot)));
        assert!(t.printed_to(c).iter().any(|l| l.contains("seat") || l.contains("in")), "{:?}", t.printed_to(c));
    }

    #[test]
    fn ct_streak_scrambles() {
        let t = TestServer::start();
        t.set_convar("crs_executes_scramble_after_ct_wins", "2");
        t.tick();
        assert!(t.console_action("executes", &[]).ok);
        let watcher = t.player("W");
        t.run(|ctx| {
            crate::store(ctx, crate::scenario::MapScenarios { scenarios: vec![scenario("one")] }).unwrap();
            let _ = ctx.kv().set(super::K_ROSTER, &crate::teams::Roster { playing: vec![60, 61], waiting: vec![] });
            super::prepare_round(ctx);
        });
        // Slots 60/61 are empty in the fake server, so the roster drops them;
        // the streak still counts rounds that were played.
        t.run(|ctx| {
            let _ = ctx.kv().set(super::K_ROUND, &super::Round { id: 1, scenario: Some("one".into()), ..Default::default() });
            super::end_round(ctx, 3);
            let _ = ctx.kv().set(super::K_ROUND, &super::Round { id: 2, scenario: Some("one".into()), ..Default::default() });
            super::end_round(ctx, 3);
        });
        assert!(t.printed_to(watcher).iter().any(|l| l.to_lowercase().contains("scrambl")), "{:?}", t.printed_to(watcher));
    }
}
