//! KZ / climb mode for CS2.
//!
//! `!kz` (or loading a climb map: `kz_`, `bkz_`, `xc_`...) turns the server
//! into a climb server (cfg/kz.cfg: bunnyhopping without auto-hop, no stamina,
//! no fall damage, respawns, nobody blocks anybody); `!kzoff` restores it
//! (cfg/kz_exit.cfg). While it's on:
//!
//! - the map's start and end buttons (`climb_startbutton` / `climb_endbutton`,
//!   bonus `climb_bonusN_...`) and timer triggers (`timer_startzone` /
//!   `timer_endzone`) start and stop each player's timer; maps without them get
//!   zones drawn by an admin (`!kzzone`), in `zones/<map>.toml`;
//! - `!cp` saves a checkpoint, `!tp` goes back to it (`!prev`, `!next`, `!undo`),
//!   `!pause` pauses and resumes, `!r` goes back to the start, `!nc` flies (and
//!   stops the timer, as do dying and spectating);
//! - finished runs are PRO (no teleports) or TP; each map has personal bests
//!   and records per course on a PRO and a TP board (`!pb`, `!wr`), records are
//!   announced and sent to the supervisor's extensions as `kz.record`;
//! - a speedometer with the timer (the UI kit's strip, or centre text) and jump
//!   stats (long jump and bhop distances, take-off and top speed).
//!
//! Zones, runs, records and jump stats are the SDK's `csrs::timer` (shared with
//! surf and bhop); the cfg files are `csrs::cfgfile`.
//!
//! Exports: `mode_active`, `mode_busy`, `mode_stop(reason)` (the game-mode
//! convention, `csrs::modes`), `is_active(()) -> bool`.
//!
//! Developed with inspiration from GOKZ by the KZGlobalTeam (GPL-3.0) and
//! cs2kz-metamod by the KZGlobalTeam (GPL-3.0): their commands, PRO/TP
//! boards, map entity names and jump stat conventions. No code was copied.

use csrs::prelude::*;

mod actions;
mod config;
mod game;
mod player;
mod ui;
mod util;

use csrs::cfgfile;
use csrs::timer::ZoneEvent;
use csrs::timer::game as pawns;

use crate::util::{announce, announce_except, tr};

plugin! {
    name: "KZ",
    author: "csrs",
    description: "KZ / climb mode: map timer, checkpoints and teleports, PRO/TP records, jump stats",
}

permissions! {
    "kz.toggle" => { default: op, description: "Start and stop KZ mode (!kz, !kzoff)" },
    "kz.use" => { default: true, description: "Use the timer, checkpoints, records and KZ tools while KZ mode is on" },
    "kz.zones" => { default: op, description: "Draw and delete start/end zones on maps without timer buttons" },
    "kz.records.admin" => { default: op, description: "Remove a player's times on a map" },
}

/// This plugin's key (its folder name) for `csrs::modes`.
pub(crate) const ME: &str = "kz";

const K_HINT_TIMER: &str = "tips_timer";
const K_HINT_N: &str = "tips_n";
const K_MAP_CHECK: &str = "map_check_timer";
const HINTS: &[&str] = &["hint_1", "hint_2", "hint_3", "hint_4", "hint_5"];
const HELP: &[&str] = &["help_1", "help_2", "help_3", "help_4"];

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{green}[KZ]{default}");
    let _ = config::get(ctx);
    game::refresh_zones(ctx);
    if !ctx.is_reload() {
        schedule_map_check(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload): put the server back. Not at shutdown:
    // the game is being torn down and the settings go with the process anyway.
    if !ctx.is_reload() && !ctx.is_shutdown() && util::active(ctx) {
        leave(ctx);
        announce(ctx, "msg_mode_off_unload", &[]);
    }
}

// ---------------------------------------------------------------------------
// Entering / leaving
// ---------------------------------------------------------------------------

fn enter(ctx: &Ctx) -> Result<()> {
    util::set_active(ctx, true);
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.enter_cfg, include_str!("cfg/kz.cfg"));
    for p in ctx.players() {
        player::reset(p);
    }
    restart_hints(ctx, cfg.hint_interval_secs)?;
    // Pawns respawn after the cfg's restart: noblock them then.
    ctx.schedule_in(Duration::from_millis(1500), "kz_noblock_all", &())?;
    Ok(())
}

fn restart_hints(ctx: &Ctx, every_secs: u32) -> Result<()> {
    if let Some(id) = ctx.kv().get::<TimerId>(K_HINT_TIMER) {
        ctx.cancel(id);
        ctx.kv().remove(K_HINT_TIMER);
    }
    if every_secs > 0 {
        let id = ctx.schedule_every(Duration::from_secs(every_secs.max(30) as u64), "kz_hint", &())?;
        ctx.kv().set(K_HINT_TIMER, &id)?;
    }
    Ok(())
}

/// Leaves KZ mode. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !util::active(ctx) {
        return false;
    }
    util::set_active(ctx, false);
    if let Some(id) = ctx.kv().get::<TimerId>(K_HINT_TIMER) {
        ctx.cancel(id);
        ctx.kv().remove(K_HINT_TIMER);
    }
    for p in ctx.players() {
        if let Some(pawn) = pawns::live_pawn(p)
            && pawn.move_type() != csrs::schema::MoveType_t::MOVETYPE_WALK
            && (pawns::is_noclip(pawn) || player::pause_spot(p).is_some())
        {
            pawns::set_move_type(pawn, csrs::schema::MoveType_t::MOVETYPE_WALK);
        }
        game::undo_noblock(p);
        player::reset(p);
    }
    ui::clear_all(ctx);
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, include_str!("cfg/kz_exit.cfg"));
    true
}


fn print_help(ctx: &Ctx) {
    for key in HELP {
        announce(ctx, key, &[]);
    }
}

/// Start KZ mode for everyone: climb movement settings, timer, checkpoints, records.
/// (Another running game mode: csrs asks before stopping it, and refuses while it's busy.)
#[action(mode, group = "mode", permission = "kz.toggle", image = "i-exojump", order = 1, title = "Start KZ", confirm = "Start KZ mode for everyone?")]
fn kz(ctx: &mut Ctx) -> Result<String> {
    if util::active(ctx) {
        return Err(tr(ctx, "err_already_active", &[]).into());
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    announce_except(ctx, ctx.caller().player(), "msg_mode_on", &[("name", &by)]);
    print_help(ctx);
    Ok(tr(ctx, "msg_mode_on", &[("name", &by)]))
}

/// Leave KZ mode and restore the normal server settings.
#[action(group = "mode", permission = "kz.toggle", image = "i-exit", order = 2, danger, title = "Exit KZ", confirm = "Turn KZ mode off for everyone?")]
fn kzoff(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(tr(ctx, "err_not_active", &[]).into());
    }
    let by = ctx.caller().name();
    announce_except(ctx, ctx.caller().player(), "msg_mode_off", &[("name", &by)]);
    Ok(tr(ctx, "msg_mode_off", &[("name", &by)]))
}

#[handler]
fn kz_hint(ctx: &mut Ctx) -> Result<()> {
    if !util::active(ctx) {
        if let Some(id) = ctx.kv().get::<TimerId>(K_HINT_TIMER) {
            ctx.cancel(id);
            ctx.kv().remove(K_HINT_TIMER);
        }
        return Ok(());
    }
    let n = ctx.kv().incr(K_HINT_N)?;
    announce(ctx, HINTS[(n as usize) % HINTS.len()], &[]);
    Ok(())
}

#[handler]
fn kz_noblock_all(ctx: &mut Ctx) {
    if util::active(ctx) {
        for p in ctx.players() {
            game::apply_noblock(ctx, p);
        }
    }
}

// ---------------------------------------------------------------------------
// Map changes: climb maps start KZ mode, other maps end it
// ---------------------------------------------------------------------------

fn schedule_map_check(ctx: &Ctx) {
    if let Some(id) = ctx.kv().get::<TimerId>(K_MAP_CHECK) {
        ctx.cancel(id);
    }
    let delay = config::get(ctx).map_start_delay_secs.clamp(0.0, 60.0);
    if let Ok(id) = ctx.schedule_in(Duration::from_secs_f32(delay), "kz_map_check", &()) {
        let _ = ctx.kv().set(K_MAP_CHECK, &id);
    }
}

/// What to do once a map has started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapAction {
    Nothing,
    /// Start KZ mode (a climb map, auto start on).
    Start,
    /// KZ stays on: run the enter cfg again (the map's configs may have changed things).
    Reapply,
    /// Not a climb map: leave KZ mode.
    Stop,
}

pub fn map_action(active: bool, climb_map: bool, auto_start: bool, stop_on_other_maps: bool) -> MapAction {
    match (active, climb_map) {
        (true, false) if stop_on_other_maps => MapAction::Stop,
        (true, _) => MapAction::Reapply,
        (false, true) if auto_start => MapAction::Start,
        _ => MapAction::Nothing,
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) {
    for p in ctx.players() {
        player::reset(p);
    }
    game::refresh_zones(ctx);
    schedule_map_check(ctx);
}

#[handler]
fn kz_map_check(ctx: &mut Ctx) -> Result<()> {
    ctx.kv().remove(K_MAP_CHECK);
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    match map_action(util::active(ctx), cfg.is_climb_map(&map), cfg.auto_start, cfg.stop_on_other_maps) {
        MapAction::Nothing => {}
        // Not an action: end idle modes ourselves, never a busy one (a match being played).
        MapAction::Start => match csrs::modes::take_over(ctx, ME, "kz starting") {
            Ok(()) => {
                enter(ctx)?;
                announce(ctx, "msg_mode_auto", &[("map", &map)]);
                print_help(ctx);
            }
            Err(busy) => info!("kz: not starting on {map}: {} is busy", busy),
        },
        MapAction::Reapply => {
            enter(ctx)?;
            announce(ctx, "msg_mode_still_on", &[]);
        }
        MapAction::Stop => {
            leave(ctx);
            announce(ctx, "msg_mode_off_map", &[("map", &map)]);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Exports: the game-mode convention (csrs::modes)
// ---------------------------------------------------------------------------

/// Is KZ mode on?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(util::active(ctx))
}

/// Busy only with `busy_while_running` and someone's timer running.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    let busy = util::active(ctx) && config::get(ctx).busy_while_running && ctx.players().any(|p| player::running(p).is_some());
    Ok(busy)
}

/// Another mode is starting: leave KZ mode. True: it's off now.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    if leave(ctx) {
        let reason = if reason.trim().is_empty() { "-".to_string() } else { reason.trim().to_string() };
        announce(ctx, "msg_mode_off_reason", &[("reason", &reason)]);
    }
    Ok(true)
}

/// `kz::is_active(()) -> bool`
#[export]
fn is_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(util::active(ctx))
}

// ---------------------------------------------------------------------------
// The map's timer buttons and triggers
// ---------------------------------------------------------------------------

/// A timer button pressed or trigger touched: the zone event it is.
fn entity_zone(ctx: &Ctx, out: &Output, event: fn(csrs::timer::ZoneKind) -> ZoneEvent) {
    if util::active(ctx)
        && let Some((p, kind)) = pawns::output_zone(out, |name| game::entity_kind(ctx, name))
    {
        game::zone_event(ctx, p, event(kind));
    }
}

#[entity_output("func_button", "OnPressed")]
fn button_pressed(ctx: &mut Ctx, out: Output) -> HookResult {
    entity_zone(ctx, &out, ZoneEvent::Press);
    HookResult::Continue
}

#[entity_output("trigger_multiple", "OnStartTouch")]
fn trigger_entered(ctx: &mut Ctx, out: Output) -> HookResult {
    entity_zone(ctx, &out, ZoneEvent::Enter);
    HookResult::Continue
}

#[entity_output("trigger_multiple", "OnEndTouch")]
fn trigger_left(ctx: &mut Ctx, out: Output) -> HookResult {
    entity_zone(ctx, &out, ZoneEvent::Leave);
    HookResult::Continue
}

// ---------------------------------------------------------------------------
// Every tick: noclip check, admin zones, jump stats, the HUD
// ---------------------------------------------------------------------------

#[on_tick]
fn tick(ctx: &mut Ctx) {
    if !util::active(ctx) {
        return;
    }
    let cfg = config::get(ctx);
    let now = game::now(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        match pawns::live_pawn(p) {
            Some(pawn) => {
                let r = game::tick_player(ctx, p, pawn, &cfg, now);
                for ev in r.zones {
                    game::zone_event(ctx, p, ev);
                }
                if let Some(j) = r.jump {
                    game::report_jump(ctx, p, &j, &cfg);
                }
                if r.draw_hud {
                    ui::draw_hud(ctx, p, p, Some(pawn), &cfg, now);
                }
            }
            None => {
                // Spectating (or dead): the HUD of whoever they watch.
                let mut tr = player::tracking(p);
                tr.hud_wait -= 1;
                if tr.hud_wait <= 0 {
                    tr.hud_wait = game::hud_interval_ticks(&cfg);
                    if let Some(q) = pawns::observed(p) {
                        ui::draw_hud(ctx, p, q, pawns::live_pawn(q), &cfg, now);
                    }
                }
                player::set_tracking(p, &tr);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Game events: what ends a run, spawns, damage
// ---------------------------------------------------------------------------

#[event]
fn on_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    if util::active(ctx)
        && let Some(p) = ev.userid()
    {
        game::stop_timer(ctx, p, Some("msg_stopped_death"));
        player::set_noblock_saved(p, None);
    }
}

#[event]
fn on_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) {
    if util::active(ctx)
        && let Some(p) = ev.userid()
    {
        let key = if ev.team() == Team::Spectator as i32 { "msg_stopped_spectate" } else { "msg_stopped_team" };
        game::stop_timer(ctx, p, Some(key));
    }
}

#[event]
fn on_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    if !util::active(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    player::set_pause_spot(p, None);
    player::reset_jump(p);
    // After the game has finished setting the pawn up.
    ctx.schedule_in(Duration::from_millis(100), "kz_spawned", &p.slot)?;
    Ok(())
}

#[handler]
fn kz_spawned(ctx: &mut Ctx, slot: i32) {
    if !util::active(ctx) {
        return;
    }
    let p = Player::from_slot(slot);
    game::apply_noblock(ctx, p);
    // Everyone on one team: teammates don't block each other (mp_solid_teammates 0).
    if let Some(team) = config::get(ctx).single_team()
        && matches!(p.team(), Team::Terrorist | Team::CounterTerrorist)
        && p.team() != team
        && let Some(c) = p.controller()
    {
        c.switch_team(team);
    }
}

#[on_player_connect]
fn connected(_ctx: &mut Ctx, p: Player) {
    player::reset(p);
    player::set_noblock_saved(p, None);
}

#[on_take_damage]
fn no_damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
    if dmg.victim.classname() != "player" || !util::active(ctx) || !config::get(ctx).block_damage {
        return HookResult::Continue;
    }
    // Other players and falls; the map's own hazards (trigger_hurt resets) still work.
    if dmg.attacker_player().is_some() || dmg.damage_type() & DMG_FALL != 0 {
        return HookResult::Handled;
    }
    HookResult::Continue
}

/// `DMG_FALL` in the damage type bits.
const DMG_FALL: u32 = 1 << 5;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::prelude::Player;
    use csrs::testing::TestServer;
    use csrs::timer::ZoneEvent;

    use super::{MapAction, map_action};

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 7] = [
        include_str!("plugin.rs"),
        include_str!("actions.rs"),
        include_str!("game.rs"),
        include_str!("ui.rs"),
        include_str!("util.rs"),
        include_str!("player.rs"),
        include_str!("config.rs"),
    ];

    /// `key = "value"` lines (dotted keys quoted: `"action.cp" = ...`).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                let k = k.trim();
                if k.contains('.') {
                    assert!(k.starts_with('"') && k.ends_with('"'), "dotted keys must be quoted (flat file): {l}");
                }
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> BTreeSet<String> {
        entries(text).into_iter().map(|e| e.0).collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 13] = ["default", "white", "red", "green", "blue", "gold", "olive", "lime", "grey", "lightred", "yellow", "magenta", "silver"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    #[test]
    fn translations_match() {
        let (en, pt) = (entries(EN), entries(PT));
        assert_eq!(keys(EN), keys(PT), "en and pt have different keys");
        assert_eq!(keys(EN).len(), en.len(), "duplicate keys (en)");
        assert_eq!(keys(PT).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
        for key in super::HELP.iter().chain(super::HINTS) {
            assert!(keys(EN).contains(*key), "missing {key}");
        }
    }

    /// Every message key the code uses exists in English.
    #[test]
    fn keys_used_exist() {
        let en = keys(EN);
        let prefixes = ["msg_", "err_", "ui_", "hud_", "hub_", "view_", "jump_", "hint_", "help_"];
        let mut missing = BTreeSet::new();
        for src in SOURCES {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if looks_like_key && !lit.ends_with('_') && !en.contains(lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// Every action and view has a translated title and summary (plus its
    /// group, confirmation and parameters), in both languages.
    #[test]
    fn actions_are_translated() {
        let (en, pt) = (keys(EN), keys(PT));
        let t = TestServer::start();
        let specs = t.run(|ctx| csrs::__private::ACTIONS.iter().map(|r| (r.spec)(ctx, false)).collect::<Vec<_>>());
        assert!(specs.len() >= 20, "found only {}", specs.len());
        for s in specs {
            let mut want = vec![format!("action.{}", s.name), format!("action.{}.summary", s.name)];
            if !s.group.is_empty() {
                want.push(format!("group.{}", s.group));
            }
            if !s.confirm.is_empty() {
                want.push(format!("action.{}.confirm", s.name));
            }
            for p in &s.params {
                want.push(format!("action.{}.{}", s.name, p.name));
            }
            for k in want {
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
        }
    }

    #[test]
    fn map_changes() {
        assert_eq!(map_action(false, true, true, true), MapAction::Start);
        assert_eq!(map_action(false, true, false, true), MapAction::Nothing);
        assert_eq!(map_action(false, false, true, true), MapAction::Nothing);
        assert_eq!(map_action(true, true, true, true), MapAction::Reapply);
        assert_eq!(map_action(true, false, true, true), MapAction::Stop);
        assert_eq!(map_action(true, false, true, false), MapAction::Reapply);
    }

    #[test]
    fn starts_and_stops_the_mode() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        let bob = t.player("Bob");
        assert!(!t.action(bob, "kz", &[]).ok, "needs kz.toggle");
        t.op(admin);
        let out = t.action(admin, "kz", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "sv_autobunnyhopping 0"), "the enter cfg ran");
        assert!(t.run(|ctx| super::util::active(ctx)));
        assert!(!t.action(admin, "kz", &[]).ok, "already on");
        let out = t.action(admin, "kzoff", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "sv_staminamax 80"), "the exit cfg ran");
        assert!(!t.action(admin, "kzoff", &[]).ok, "already off");
    }

    #[test]
    fn climb_maps_start_it() {
        let t = TestServer::start();
        let _p = t.player("Climber");
        t.change_map("kz_grotto");
        t.advance(4.0);
        assert!(t.run(|ctx| super::util::active(ctx)), "auto start on kz_ maps");
        t.change_map("de_dust2");
        t.advance(4.0);
        assert!(!t.run(|ctx| super::util::active(ctx)), "off again on other maps");
    }

    #[test]
    fn exports_stop_it() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        assert!(t.action(admin, "kz", &[]).ok);
        let stopped = t.run(|ctx| super::mode_stop_for_tests(ctx));
        assert!(stopped);
        assert!(!t.run(|ctx| super::util::active(ctx)));
    }

    /// A run finished at the map's end: times, PRO/TP boards, records and the event.
    #[test]
    fn finishing_records_times() {
        use csrs::timer::records::{self, Board};
        use csrs::timer::{Run, Track, ZoneKind};
        let t = TestServer::start();
        let (admin, bob) = (t.player("Admin"), t.player("Bob"));
        t.op(admin);
        t.change_map("kz_test");
        t.advance(4.0);
        assert!(t.run(|ctx| super::util::active(ctx)));
        t.take_printed();
        let start = |p: Player, teleports: u32| {
            t.run(|ctx| {
                let mut r = Run::default();
                r.start(Track::Main, super::game::now(ctx));
                r.teleports = teleports;
                crate::player::set_run(p, &r);
            })
        };
        let end = |p: Player, track: Track| t.run(|ctx| super::game::zone_event(ctx, p, ZoneEvent::Press(ZoneKind::End(track))));
        let finish = |p: Player| end(p, Track::Main);
        let board = |kind: &str| t.run(|ctx| records::load(&ctx.store(), "kz_test", Track::Main, kind));
        let size = |b: &Board| b.times.len();

        // Admin: a PRO run of 2 s, the first time on the map.
        start(admin, 0);
        t.advance(2.0);
        finish(admin);
        assert!(t.run(|_| crate::player::running(admin)).is_none(), "the run ended");
        let pro = board("pro");
        assert_eq!(size(&pro), 1);
        assert_eq!(pro.times[0].ms, 2000);
        assert_eq!(size(&board("tp")), 1, "PRO runs count overall");
        assert!(t.printed_to(bob).iter().any(|l| l.contains("NEW PRO RECORD")), "{:?}", t.printed_to(bob));
        let ev = t.published();
        assert!(ev.iter().any(|(k, b)| k == "kz.record" && b["board"] == "pro" && b["ms"] == 2000), "{ev:?}");

        // Bob: a faster TP run: TP record, PRO record untouched.
        start(bob, 1);
        t.advance(1.0);
        finish(bob);
        assert_eq!(size(&board("pro")), 1);
        assert_eq!(board("tp").record().unwrap().steamid, bob.steamid());
        assert!(t.printed_to(admin).iter().any(|l| l.contains("NEW TP RECORD")));

        // A slower TP run: no new best, Bob is told how far off he was.
        start(bob, 1);
        t.advance(3.0);
        t.take_printed();
        finish(bob);
        assert!(t.printed_to(bob).iter().any(|l| l.contains("Your best")), "{:?}", t.printed_to(bob));

        // Another course's end doesn't finish this run.
        start(bob, 0);
        end(bob, Track::Bonus(1));
        assert!(t.run(|_| crate::player::running(bob)).is_some());

        // Views and the admin's clean-up.
        let out = t.action(bob, "pb", &[]);
        assert!(out.ok, "{}", out.message);
        let out = t.action(admin, "kzdeltimes", &[&bob.steamid().to_string()]);
        assert!(out.ok, "{}", out.message);
        assert!(board("tp").pb(bob.steamid()).is_none());
    }

    #[test]
    fn actions_need_kz_mode() {
        let t = TestServer::start();
        let p = t.player("Climber");
        for a in ["cp", "tp", "pause", "r", "nc", "stop"] {
            let out = t.action(p, a, &[]);
            assert!(!out.ok, "{a} ran with KZ mode off");
        }
        // Records views work any time; nobody has a time yet.
        let out = t.action(p, "top", &[]);
        assert!(out.ok, "{}", out.message);
    }
}

#[cfg(test)]
fn mode_stop_for_tests(ctx: &mut Ctx) -> bool {
    mode_stop(ctx, "test".into()).unwrap_or(false)
}
