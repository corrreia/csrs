//! The round flow while executes is on: who plays (roster and queue), the
//! scenario of each round, teleports, loadouts, the bomb, the bomb sites,
//! the scripted utility, and the team rotation at the end of a round.

use std::collections::BTreeMap;

use csrs::bomb::{self, SiteRole};
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::schema::CBombTarget;
use csrs::teams::{self, Change, Roster, Side, Streak, Teams};
use csrs::weapons::alloc::{self, RoundType, Seat};
use csrs::weapons::{self, Prefs};
use csrs::{grenades, spawns};

use crate::scenario::{self, Scenario, Site};
use crate::{announce, config, tell};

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
    pub kind: RoundType,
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

// ---------------------------------------------------------------------------
// Roster
// ---------------------------------------------------------------------------

/// The mode starts: players on a team play (up to the limit), the others wait.
pub fn seat_everyone(ctx: &Ctx) {
    let cfg = config::get(ctx);
    let mut r: Roster<i32> = Roster::default();
    for p in ctx.players().filter(|p| countable(ctx, *p)) {
        if teams::side_of(p).is_some() {
            r.join(p.slot, p.has_permission(&cfg.queue_priority_permission));
        }
    }
    r.fill(cfg.max_players as usize);
    for w in &r.waiting {
        tell(ctx, Player::from_slot(w.key), "queued", &[("pos", &r.position(&w.key).unwrap_or(0).to_string())]);
    }
    assign_sides(ctx, &r, None, &mut Streak::default());
    save_roster(ctx, &r);
}

/// Next round's sides for everyone playing (`csrs::teams::rotate` with the
/// settings' rules), applied now: the players who don't play go to the
/// spectators.
fn assign_sides(ctx: &Ctx, r: &Roster<i32>, winner: Option<Side>, streak: &mut Streak) -> (Teams<i32>, Change) {
    let kills: BTreeMap<i32, i64> = ctx.kv().get(K_KILLS).unwrap_or_default();
    let seats = r.seats(|slot| teams::side_of(Player::from_slot(*slot)), |slot| kills.get(slot).copied().unwrap_or(0));
    let (next, change) = teams::rotate(&seats, winner, streak, &config::get(ctx).rotation(), false, &mut Rng::from_time());
    for m in teams::apply(ctx, &next, |p| countable(ctx, p).then_some(p.slot)).moved.iter().filter(|m| m.from.is_some()) {
        tell(ctx, Player::from_slot(m.key), if m.to == Side::Ct { "moved_ct" } else { "moved_t" }, &[]);
    }
    (next, change)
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
        assign_sides(ctx, &r, None, &mut Streak::default());
        save_roster(ctx, &r);
        if r.playing.len() >= min {
            // Enough players now: start the scenarios.
            announce(ctx, "starting", &[]);
            ctx.server_command(format!("mp_restartgame {}", cfg.start_countdown_secs.clamp(3, 30)));
        }
        return ctx.t(Some(p), "seated_now", &[]);
    }
    r.join(p.slot, p.has_permission(&cfg.queue_priority_permission));
    let pos = r.position(&p.slot).unwrap_or(0);
    save_roster(ctx, &r);
    teams::to_spectator(p);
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
    let mut r = roster(ctx);
    if teams::requested_team(args.get(0)) == Team::Spectator {
        if r.leave(&p.slot) {
            save_roster(ctx, &r);
            tell(ctx, p, "left_game", &[]);
        }
        return HookResult::Continue;
    }
    if r.is_playing(&p.slot) && teams::side_of(p).is_some() {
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
    let mut rng = Rng::from_time();
    let mut round_time = 0;
    if players >= cfg.min_players.max(1) as usize {
        let loaded = crate::scenarios(ctx);
        let list = &loaded.data.scenarios;
        let forced = ctx.kv().get::<String>(K_FORCE_NEXT).and_then(|n| loaded.data.find(&n));
        ctx.kv().remove(K_FORCE_NEXT);
        let site = ctx.kv().get::<Site>(K_FORCE_SITE);
        let last = ctx.kv().get::<String>(K_LAST);
        let picked = forced.filter(|&i| !list[i].t_spawns.is_empty() && !list[i].ct_spawns.is_empty()).or_else(|| scenario::pick(list, players, site, last.as_deref(), rng.next_u64()));
        if let Some(i) = picked {
            let s = &list[i];
            next.scenario = Some(s.name.clone());
            next.site = Some(s.site);
            next.kind = RoundType::pick(cfg.round_weights(), &mut rng);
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
    let mut rng = Rng::from_time();
    let ts = on_team(ctx, Team::Terrorist);
    let cts = on_team(ctx, Team::CounterTerrorist);
    for (players, spots) in [(&ts, &s.t_spawns), (&cts, &s.ct_spawns)] {
        for (p, spot) in spawns::distribute(players, spots, &mut rng) {
            spawns::teleport(p, &spot);
        }
    }
    // Loadouts: what each player chose in !guns for this round type (one of
    // the list's "a|b" otherwise); the sniper rifles go to players who want one.
    let seats: Vec<Seat> = ts
        .iter()
        .map(|p| (*p, Side::T))
        .chain(cts.iter().map(|p| (*p, Side::Ct)))
        .map(|(p, side)| Seat { id: p.slot as u64, side, prefs: Prefs::load(ctx, crate::PREFS, p) })
        .collect();
    for (id, mut l) in alloc::allocate(&cfg.table(), r.kind, &seats, &mut rng) {
        l.strip = cfg.strip_weapons;
        weapons::give(Player::from_slot(id as i32), &l);
    }
    if cfg.give_bomb
        && let Some(p) = rng.pick(&ts)
    {
        p.give_item("weapon_c4");
    }
    let disable = s.disable_other_site.unwrap_or(cfg.disable_other_site);
    set_sites(ctx, if disable { Some(s.site) } else { None });
    // Tell everyone what this round is: the site badge (`center_style`: the
    // game's own "Bombsite A!" / "Defend Site A!", or the picture with our text).
    let style = cfg.badge_style();
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let kind = ctx.t(Some(p), r.kind.key(), &[]);
        let site = s.site.letter();
        match p.team() {
            Team::Terrorist => {
                p.print_chat(ctx.t(Some(p), "round_t", &[("name", &s.name), ("site", site), ("kind", &kind)]));
                let title = ctx.t(Some(p), "center_t", &[("name", &s.name), ("site", site)]);
                bomb::show_site(p, style, site, SiteRole::Attack, &title, &kind, &cfg.site_image, 5);
            }
            Team::CounterTerrorist if cfg.tell_ct_site => {
                p.print_chat(ctx.t(Some(p), "round_ct_site", &[("site", site), ("kind", &kind)]));
                let title = ctx.t(Some(p), "center_ct_site", &[("site", site)]);
                bomb::show_site(p, style, site, SiteRole::Defend, &title, &kind, &cfg.site_image, 5);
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
        && let Err(e) = grenades::spawn(ctx, &g.throw(Team::Terrorist))
    {
        warn!("scenario '{}': grenade {} ({}) not thrown: {e}", s.name, job.index + 1, g.kind.name());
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
    let _ = ctx.kv().update(K_KILLS, |m: &mut BTreeMap<i32, i64>| *m.entry(attacker.slot).or_insert(0) += 1);
}

#[event]
fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    if crate::active(ctx) {
        end_round(ctx, ev.winner());
    }
}

/// Next round's teams: the queue fills free seats, the winners' best move
/// over after a Terrorist win, a CT win streak scrambles.
pub fn end_round(ctx: &Ctx, winner_team: i32) -> Teams<i32> {
    let cfg = config::get(ctx);
    let played = round(ctx).scenario.is_some();
    let winner = if played { Side::from_team_num(winner_team.clamp(0, 3) as u8) } else { None };
    let mut streak: Streak = ctx.kv().get(K_STREAK).unwrap_or_default();
    let wins = streak.record(winner).to_string();
    let mut r = roster(ctx);
    r.retain(|s| countable(ctx, Player::from_slot(*s)));
    let max = cfg.max_players as usize;
    for (i, slot) in r.trim(max).into_iter().enumerate() {
        tell(ctx, Player::from_slot(slot), "queued", &[("pos", &(i + 1).to_string())]);
    }
    for slot in r.fill(max) {
        tell(ctx, Player::from_slot(slot), "seated", &[]);
    }
    for (i, w) in r.waiting.iter().enumerate() {
        tell(ctx, Player::from_slot(w.key), "still_queued", &[("pos", &(i + 1).to_string()), ("n", &r.waiting.len().to_string())]);
    }
    let (next, change) = assign_sides(ctx, &r, winner, &mut streak);
    match change {
        Change::Scrambled => announce(ctx, "scramble", &[("n", &wins)]),
        Change::Promoted => announce(ctx, "t_win_rotate", &[]),
        Change::Kept if winner == Some(Side::Ct) && streak.of(Side::Ct) >= 2 => announce(ctx, "ct_streak", &[("n", &wins)]),
        Change::Kept => {}
    }
    let _ = ctx.kv().set(K_STREAK, &streak);
    save_roster(ctx, &r);
    next
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use csrs::spawns::Spot;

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
        // Joining is the game's team menu.
        t.command(a, "jointeam 2");
        t.command(b, "jointeam 3");
        assert!(t.server_commands().iter().any(|c| c == "mp_restartgame 5"), "enough players: the game restarts");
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
        assert!(t.console_action("site", &["B"]).ok);
        assert!(t.run(|ctx| super::prepare_round(ctx)).scenario.is_none(), "no B scenarios");
        assert!(t.console_action("site", &["any"]).ok);
        assert!(t.run(|ctx| super::prepare_round(ctx)).scenario.is_some());
    }

    #[test]
    fn queue_fills_at_round_end() {
        let t = TestServer::start();
        t.set_convar("crs_executes_max_players", "2");
        t.tick();
        assert!(t.console_action("executes", &[]).ok);
        let (a, b, c) = (t.player("A"), t.player("B"), t.player("C"));
        t.command(a, "jointeam 2");
        t.command(b, "jointeam 3");
        let out = t.command(c, "jointeam 2");
        assert!(out.iter().any(|l| l.contains('1')), "C waits first in line: {out:?}");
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
            let _ = ctx.kv().set(super::K_ROSTER, &csrs::teams::Roster { playing: vec![60, 61], ..Default::default() });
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
