//! The round flow while executes is on (the shared bomb-mode flow of
//! `csrs::bombmode`, with CT defending): who plays (the lineup and its
//! queue), the scenario of each round, teleports, loadouts, the bomb, the
//! bomb sites, the scripted utility, and the team rotation before each round.

use csrs::bomb::{Site, SiteRole};
use csrs::bombmode::{self, JoinTeam, Lineup};
use csrs::grenades;
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::schema::CBombTarget;
use csrs::spawns;
use csrs::teams::{self, Change, Side, stable_key};
use csrs::weapons::alloc::RoundType;

use crate::scenario::{self, Scenario};
use crate::config;

const K_ROUND: &str = "round";
/// Who plays, who waits, the streak: kept across map changes (players stay
/// connected), until the mode stops.
const K_LINEUP: &str = "lineup";
const K_LAST: &str = "last_scenario";
const K_FORCE_SITE: &str = "force_site";
const K_FORCE_NEXT: &str = "force_next";
const K_BASE_ROUNDTIME: &str = "base_roundtime";
const K_WARNED: &str = "warned_no_scenarios";
/// The game was restarted to start the scenarios; cleared when the next
/// round is prepared.
const K_RESTART_PENDING: &str = "restart_pending";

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

pub fn lineup(ctx: &Ctx) -> Lineup {
    ctx.kv().get(K_LINEUP).unwrap_or_default()
}

fn save_lineup(ctx: &Ctx, l: &Lineup) {
    if let Err(e) = ctx.kv().set(K_LINEUP, l) {
        error!("the queue and the teams were not kept: {}", e.message());
    }
}

fn keep(ctx: &Ctx, key: &str, value: &impl Serialize) {
    if let Err(e) = ctx.kv().set(key, value) {
        error!("{key} was not kept: {}", e.message());
    }
}

/// Forgets the round state.
fn forget_rounds(ctx: &Ctx) {
    for k in [K_ROUND, K_LAST, K_FORCE_NEXT, K_WARNED, K_RESTART_PENDING] {
        ctx.kv().remove(k);
    }
}

/// The mode starts: the players on a team play (up to the limit) from the
/// first round, the others wait.
pub fn start(ctx: &Ctx) {
    forget_rounds(ctx);
    save_lineup(ctx, &Lineup::start(ctx, &config::get(ctx).seating()));
}

/// A new map: same players, a fresh streak and rounds.
pub fn new_map(ctx: &Ctx) {
    forget_rounds(ctx);
    let mut l = lineup(ctx);
    l.new_map();
    save_lineup(ctx, &l);
}

/// The mode ends: the bomb sites back on and the mode's state forgotten (the
/// exit cfg puts the round time back).
pub fn stop(ctx: &Ctx) {
    set_sites(ctx, None);
    forget_rounds(ctx);
    for k in [K_LINEUP, K_BASE_ROUNDTIME, K_FORCE_SITE] {
        ctx.kv().remove(k);
    }
}

pub fn force_site(ctx: &Ctx, site: Option<Site>) {
    match site {
        Some(s) => keep(ctx, K_FORCE_SITE, &s),
        None => {
            ctx.kv().remove(K_FORCE_SITE);
        }
    }
}

pub fn force_next(ctx: &Ctx, name: &str) {
    keep(ctx, K_FORCE_NEXT, &name.to_string());
}

pub fn humans_playing(ctx: &Ctx) -> usize {
    lineup(ctx).roster.playing.iter().filter_map(|k| teams::player_by_key(ctx, *k)).filter(|p| !p.is_bot()).count()
}

// ---------------------------------------------------------------------------
// Joining
// ---------------------------------------------------------------------------

/// A player picked a side (or the game put them on one): seated now while
/// there aren't enough players, otherwise queued. What they are told.
fn admit(ctx: &Ctx, p: Player, requested: Team) -> (JoinTeam, Option<String>) {
    let cfg = config::get(ctx);
    let mut l = lineup(ctx);
    let was_in = l.roster.is_playing(&stable_key(p)) || l.roster.position(&stable_key(p)).is_some();
    let choice = l.join_team(ctx, p, requested, &cfg.seating());
    save_lineup(ctx, &l);
    let msg = match choice {
        JoinTeam::Watch => was_in.then(|| ctx.t(Some(p), "left_game", &[])),
        JoinTeam::Locked => Some(ctx.t(Some(p), "teams_auto", &[])),
        JoinTeam::Queued(pos) => Some(ctx.t(Some(p), "queued", &[("pos", &pos.to_string())])),
        JoinTeam::Seated => {
            // Enough players now: start the scenarios, only from a waiting
            // round (no scenario) and once. A player who sits out and comes
            // back during a played round doesn't restart the game.
            let waiting = round(ctx).scenario.is_none() && ctx.kv().get::<bool>(K_RESTART_PENDING) != Some(true);
            if waiting && l.roster.playing.len() >= cfg.min_players.max(1) as usize {
                keep(ctx, K_RESTART_PENDING, &true);
                ctx.announce("starting", &[]);
                ctx.server_command(format!("mp_restartgame {}", cfg.start_countdown_secs.clamp(3, 30)));
            }
            Some(ctx.t(Some(p), "seated_now", &[]))
        }
    };
    (choice, msg)
}

/// Team choices while executes is on: spectating leaves the game, anything
/// else joins it (or the queue). Teams themselves are the plugin's call.
#[command_listener("jointeam")]
fn on_jointeam(ctx: &mut Ctx, args: Args) -> HookResult {
    let Some(p) = ctx.caller().player() else { return HookResult::Continue };
    if !csrs::modes::is_on(ctx) || !config::get(ctx).seating().counts(p) {
        return HookResult::Continue;
    }
    let (choice, msg) = admit(ctx, p, teams::requested_team(args.get(0)));
    if let Some(msg) = msg {
        p.print_chat(msg);
    }
    choice.hook()
}

/// Someone got onto a team without `jointeam` (bots, auto-assign): handled
/// like a team choice, on the next frame (not inside the team event).
#[event]
fn on_player_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) -> Result<()> {
    if !csrs::modes::is_on(ctx) || ev.disconnect() {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    if !Team::from_num(ev.team().clamp(0, 3) as u8).is_playing() || !config::get(ctx).seating().counts(p) || lineup(ctx).roster.is_playing(&stable_key(p)) {
        return Ok(());
    }
    ctx.post("admit_player", &p.slot)
}

#[handler]
fn admit_player(ctx: &mut Ctx, slot: i32) {
    let p = Player::from_slot(slot);
    if csrs::modes::is_on(ctx) && config::get(ctx).seating().counts(p) && !lineup(ctx).roster.is_playing(&stable_key(p)) {
        let team = p.side().map_or(Team::None, Side::team);
        if let (_, Some(msg)) = admit(ctx, p, team)
            && !p.is_bot()
        {
            p.print_chat(msg);
        }
    }
}

#[on_player_disconnect]
fn disconnected(ctx: &mut Ctx, p: Player) {
    let mut l = lineup(ctx);
    if l.roster.leave(&stable_key(p)) {
        save_lineup(ctx, &l);
    }
}

// ---------------------------------------------------------------------------
// Round start
// ---------------------------------------------------------------------------

#[event]
fn on_round_prestart(ctx: &mut Ctx, _ev: events::EventRoundPrestart) {
    if csrs::modes::is_on(ctx) {
        prepare_round(ctx);
    }
}

/// Next round's teams (the queue fills free seats, the winners' best move
/// over after a Terrorist win, a CT win streak scrambles), then this round's
/// scenario and type.
pub fn prepare_round(ctx: &Ctx) -> Round {
    let cfg = config::get(ctx);
    ctx.kv().remove(K_RESTART_PENDING);
    let mut l = lineup(ctx);
    let mut rng = Rng::from_time();
    let last = l.last_winner;
    let wins = last.map_or(0, |w| l.streak.of(w));
    let next = l.next_round(ctx, &cfg.seating(), &mut rng);
    save_lineup(ctx, &l);
    let tell = |k: &u64, key: &str, args: &[(&str, &str)]| {
        if let Some(p) = teams::player_by_key(ctx, *k) {
            ctx.tell(p, key, args);
        }
    };
    for k in &next.seated {
        tell(k, "seated", &[]);
    }
    let waiting = l.roster.waiting.len().to_string();
    for (i, w) in l.roster.waiting.iter().enumerate() {
        let pos = (i + 1).to_string();
        if next.benched.contains(&w.key) {
            tell(&w.key, "queued", &[("pos", &pos)]);
        } else {
            tell(&w.key, "still_queued", &[("pos", &pos), ("n", &waiting)]);
        }
    }
    for m in next.moved.iter().filter(|m| m.from.is_some()) {
        tell(&m.key, if m.to == Side::Ct { "moved_ct" } else { "moved_t" }, &[]);
    }
    match next.change {
        Change::Scrambled => ctx.announce("scramble", &[("n", &wins.to_string())]),
        Change::Promoted => ctx.announce("t_win_rotate", &[]),
        Change::Kept if last == Some(Side::Ct) && wins >= 2 => ctx.announce("ct_streak", &[("n", &wins.to_string())]),
        Change::Kept => {}
    }

    let players = l.roster.playing.len();
    let prev = round(ctx);
    let mut next = Round { id: prev.id + 1, ..Round::default() };
    let mut round_time = 0;
    if players >= cfg.min_players.max(1) as usize {
        let loaded = crate::scenarios(ctx);
        let list = &loaded.data.scenarios;
        let forced = ctx.kv().get::<String>(K_FORCE_NEXT).and_then(|n| loaded.data.find(&n));
        ctx.kv().remove(K_FORCE_NEXT);
        let site = ctx.kv().get::<Site>(K_FORCE_SITE);
        let last = ctx.kv().get::<String>(K_LAST);
        let picked = forced.filter(|&i| !list[i].t_spawns.is_empty() && !list[i].ct_spawns.is_empty()).or_else(|| scenario::pick(list, players, site, last.as_deref(), &mut rng));
        if let Some(i) = picked {
            let s = &list[i];
            next.scenario = Some(s.name.clone());
            next.site = Some(s.site);
            next.kind = RoundType::pick(cfg.round_weights(), &mut rng);
            round_time = if s.round_time > 0 { s.round_time } else { cfg.round_time_secs };
            keep(ctx, K_LAST, &s.name);
        } else if ctx.kv().get::<bool>(K_WARNED) != Some(true) {
            keep(ctx, K_WARNED, &true);
            if list.is_empty() {
                ctx.announce("no_scenarios", &[("map", &loaded.map)]);
            } else {
                ctx.announce("no_playable", &[("n", &players.to_string())]);
            }
        }
    }
    set_round_time(ctx, round_time);
    keep(ctx, K_ROUND, &next);
    next
}

/// Round time for the coming round (0 = the server's own value back).
fn set_round_time(ctx: &Ctx, secs: u32) {
    if secs > 0 {
        if ctx.kv().get::<String>(K_BASE_ROUNDTIME).is_none() {
            let base = ctx.convar("mp_roundtime_defuse").unwrap_or_else(|| "1.92".into());
            keep(ctx, K_BASE_ROUNDTIME, &base);
        }
        ctx.set_convar("mp_roundtime_defuse", format!("{:.3}", secs as f32 / 60.0));
    } else if let Some(base) = ctx.kv().get::<String>(K_BASE_ROUNDTIME) {
        ctx.set_convar("mp_roundtime_defuse", &base);
        ctx.kv().remove(K_BASE_ROUNDTIME);
    }
}

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
    if !csrs::modes::is_on(ctx) {
        return Ok(());
    }
    let r = round(ctx);
    if r.scenario.is_none() {
        set_sites(ctx, None);
        return Ok(());
    }
    ctx.schedule_in_map(bombmode::setup_delay(config::get(ctx).setup_delay_ms), "setup_round", &r.id)?;
    if config::get(ctx).utility_at_round_start() {
        schedule_utility(ctx, &r, 0.2)?;
    }
    Ok(())
}

#[event]
fn on_freeze_end(ctx: &mut Ctx, _ev: events::EventRoundFreezeEnd) -> Result<()> {
    if !csrs::modes::is_on(ctx) || config::get(ctx).utility_at_round_start() {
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

#[handler]
fn setup_round(ctx: &mut Ctx, id: u64) {
    let r = round(ctx);
    if !csrs::modes::is_on(ctx) || r.id != id {
        return;
    }
    let Some(s) = current_scenario(ctx, &r) else { return };
    let cfg = config::get(ctx);
    let mut rng = Rng::from_time();
    let (ts, cts) = bombmode::alive_sides(ctx, &lineup(ctx).roster);
    for (players, spots) in [(&ts, &s.t_spawns), (&cts, &s.ct_spawns)] {
        for (p, spot) in spawns::distribute(players, spots, &mut rng) {
            spawns::teleport(p, &spot);
        }
    }
    // Loadouts: what each player chose in !guns for this round type (one of
    // the list's "a|b" otherwise); the sniper rifles go to players who want one.
    bombmode::equip(ctx, &cfg.table(), r.kind, &ts, &cts, crate::PREFS, cfg.strip_weapons, &mut rng);
    if cfg.give_bomb
        && let Some(p) = rng.pick(&ts)
    {
        p.give_item("weapon_c4");
    }
    let disable = s.disable_other_site.unwrap_or(cfg.disable_other_site);
    set_sites(ctx, if disable { Some(s.site) } else { None });
    // Tell everyone what this round is, and the site badge (`center_style`:
    // the game's own "Bombsite A!" / "Defend Site A!", or the picture with our text).
    let site = s.site.letter();
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let kind = ctx.t(Some(p), r.kind.key(), &[]);
        let line = match p.side() {
            Some(Side::T) => ctx.t(Some(p), "round_t", &[("name", &s.name), ("site", site), ("kind", &kind)]),
            Some(Side::Ct) if cfg.tell_ct_site => ctx.t(Some(p), "round_ct_site", &[("site", site), ("kind", &kind)]),
            Some(Side::Ct) => {
                p.print_center(ctx.t(Some(p), "center_ct", &[]));
                ctx.t(Some(p), "round_ct", &[("kind", &kind)])
            }
            None => ctx.t(Some(p), "round_spec", &[("name", &s.name), ("site", site)]),
        };
        p.print_chat(line);
    }
    let role = |side: Option<Side>| match side {
        Some(Side::T) => Some(SiteRole::Attack),
        Some(Side::Ct) if cfg.tell_ct_site => Some(SiteRole::Defend),
        _ => None,
    };
    bombmode::show_badges(ctx, cfg.badge_style(), site, &cfg.site_image, 5, role, |p, role| {
        let kind = ctx.t(Some(p), r.kind.key(), &[]);
        let title = match role {
            SiteRole::Attack => ctx.t(Some(p), "center_t", &[("name", &s.name), ("site", site)]),
            _ => ctx.t(Some(p), "center_ct_site", &[("site", site)]),
        };
        (title, kind)
    });
}

/// Turns every bomb site on, or only `keep`.
pub fn set_sites(ctx: &Ctx, keep: Option<Site>) {
    for e in ctx.entities_by_class("func_bomb_target") {
        // SAFETY: "func_bomb_target" entities are CBombTarget.
        let site = Site::of_target(unsafe { CBombTarget::from_entity(e) });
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
    let ts = bombmode::alive_sides(ctx, &lineup(ctx).roster).0.len();
    for i in s.utility(ts, cfg.utility_per_terrorist) {
        let delay = csrs::time::delay((extra + cfg.utility_delay_secs + s.grenades[i].delay).min(120.0), 0.0);
        let job = NadeJob { round: r.id, scenario: s.name.clone(), index: i };
        ctx.schedule_in_map(delay, "throw_nade", &job)?;
    }
    Ok(())
}

#[handler]
fn throw_nade(ctx: &mut Ctx, job: NadeJob) {
    let r = round(ctx);
    if !csrs::modes::is_on(ctx) || r.id != job.round || r.scenario.as_deref() != Some(job.scenario.as_str()) {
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
// Round end: kills and the winner (the next round's rotation ranks by them)
// ---------------------------------------------------------------------------

#[event]
fn on_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    if !csrs::modes::is_on(ctx) {
        return;
    }
    let (Some(victim), Some(attacker)) = (ev.userid(), ev.attacker()) else { return };
    if attacker == victim || attacker.team() == victim.team() {
        return;
    }
    let mut l = lineup(ctx);
    l.add_points(stable_key(attacker), 1);
    save_lineup(ctx, &l);
}

#[event]
fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
    if csrs::modes::is_on(ctx) {
        end_round(ctx, ev.winner());
    }
}

/// A round ended: its winner counts if a scenario was played.
pub fn end_round(ctx: &Ctx, winner_team: i32) {
    let played = round(ctx).scenario.is_some();
    let winner = if played { Side::from_team_num(winner_team.clamp(0, 3) as u8) } else { None };
    let mut l = lineup(ctx);
    l.round_ended(winner);
    save_lineup(ctx, &l);
}

#[cfg(test)]
mod tests {
    use csrs::GameEvent;
    use csrs::events::{EventRoundEnd, EventRoundPrestart};
    use csrs::testing::TestServer;

    use csrs::spawns::Spot;

    fn scenario(name: &str) -> crate::scenario::Scenario {
        let mut s = crate::scenario::Scenario::new(name, csrs::bomb::Site::A);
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
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "max_players"), "2");
        t.tick();
        assert!(t.console_action("executes", &[]).ok);
        let (a, b, c) = (t.player("A"), t.player("B"), t.player("C"));
        let key = t.run(|_| csrs::teams::stable_key(c));
        t.command(a, "jointeam 2");
        t.command(b, "jointeam 3");
        let text = |key: &str, args: &[(&str, &str)]| csrs::colors::strip(&t.run(|ctx| ctx.t(Some(c), key, args)));
        let out = t.command(c, "jointeam 2");
        let queued = text("queued", &[("pos", "1")]);
        assert!(out.iter().any(|l| l.ends_with(&queued)), "C waits first in line: {out:?}");
        assert!(t.run(|ctx| !super::lineup(ctx).roster.is_playing(&key)));
        // B leaves: C gets the seat for the next round.
        t.disconnect(b);
        t.event(EventRoundEnd::NAME, &[("winner", 2.into())]);
        t.event(EventRoundPrestart::NAME, &[]);
        assert!(t.run(|ctx| super::lineup(ctx).roster.is_playing(&key)));
        let seated = text("seated", &[]);
        assert!(t.printed_to(c).iter().any(|l| l.ends_with(&seated)), "told: {:?}", t.printed_to(c));
    }

    #[test]
    fn ct_streak_scrambles() {
        let t = TestServer::start();
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "scramble_after_ct_wins"), "2");
        t.tick();
        assert!(t.console_action("executes", &[]).ok);
        let (a, b) = (t.player("A"), t.player("B"));
        t.command(a, "jointeam 2");
        t.command(b, "jointeam 3");
        let scrambled = csrs::colors::strip(&t.run(|ctx| ctx.t(Some(a), "scramble", &[("n", "2")])));
        // Two played rounds (de_dust2's bundled scenarios) won by the CTs.
        for _ in 0..2 {
            t.event(EventRoundPrestart::NAME, &[]);
            assert!(t.run(|ctx| super::round(ctx).scenario.is_some()), "a scenario is played");
            t.event(EventRoundEnd::NAME, &[("winner", 3.into())]);
        }
        assert!(!t.printed_to(a).iter().any(|l| l.ends_with(&scrambled)));
        t.event(EventRoundPrestart::NAME, &[]);
        assert!(t.printed_to(a).iter().any(|l| l.ends_with(&scrambled)), "{:?}", t.printed_to(a));
    }

    fn restarts(t: &TestServer) -> usize {
        t.server_commands().iter().filter(|c| c.starts_with("mp_restartgame")).count()
    }

    /// The game restarts once when enough players are seated, not again when
    /// a seated player sits out and comes back (finding
    /// plugins/executes/game.rs:admit:jointeam-reseat-mp_restartgame).
    #[test]
    fn sitting_out_and_back_does_not_restart_the_game() {
        let t = TestServer::start();
        assert!(t.console_action("executes", &[]).ok);
        let (a, b) = (t.player("A"), t.player("B"));
        let before = restarts(&t);
        t.command(a, "jointeam 2");
        t.command(b, "jointeam 3");
        assert_eq!(restarts(&t), before + 1, "enough players: one restart");
        // Before the restart's round: no second restart.
        t.command(b, "jointeam 1");
        t.command(b, "jointeam 3");
        assert_eq!(restarts(&t), before + 1, "a restart is already pending");
        // A scenario round (de_dust2's bundled scenarios) is being played.
        t.event(EventRoundPrestart::NAME, &[]);
        assert!(t.run(|ctx| super::round(ctx).scenario.is_some()));
        for _ in 0..3 {
            t.command(b, "jointeam 1");
            t.command(b, "jointeam 3");
        }
        let key = t.run(|_| csrs::teams::stable_key(b));
        assert!(t.run(|ctx| super::lineup(ctx).roster.is_playing(&key)), "B is seated again");
        assert_eq!(restarts(&t), before + 1, "no restart during a played round");
    }

    /// The players and the queue stay across map changes.
    #[test]
    fn the_lineup_stays_across_maps() {
        let t = TestServer::start();
        assert!(t.console_action("executes", &[]).ok);
        let a = t.player("A");
        let key = t.run(|_| csrs::teams::stable_key(a));
        t.command(a, "jointeam 2");
        t.change_map("de_inferno");
        t.advance(csrs::modes::REAPPLY_DELAY.as_secs_f32() + 1.0);
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)));
        assert!(t.run(|ctx| super::lineup(ctx).roster.is_playing(&key)), "still seated after the map change");
    }
}
