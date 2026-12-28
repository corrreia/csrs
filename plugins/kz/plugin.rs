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
//! convention, `csrs::modes`), `is_active(()) -> bool` (the same as `mode_active`).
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
use csrs::modes::{self, Hints, OnMap};
use csrs::schema::DamageTypes_t;
use csrs::timer::ZoneEvent;
use csrs::pawns;
use csrs::timer::game::output_zone;


plugin! {
    name: "KZ",
    author: "csrs",
    description: "KZ / climb mode: map timer, checkpoints and teleports, PRO/TP records, jump stats",
    chat_prefix: "{green}[KZ]{default}",
}

permissions! {
    "kz.toggle" => { default: op, description: "Start and stop KZ mode (!kz, !kzoff)" },
    "kz.use" => { default: true, description: "Use the timer, checkpoints, records and KZ tools while KZ mode is on" },
    "kz.zones" => { default: op, description: "Draw and delete start/end zones on maps without timer buttons" },
    "kz.records.admin" => { default: op, description: "Remove a player's times on a map" },
}

const HINTS: Hints = Hints {
    keys: &["hint_1", "hint_2", "hint_3", "hint_4", "hint_5"],
    min_every_secs: 30,
    handler: "kz_hint",
    timer_key: "tips_timer",
    turn_key: "tips_n",
};
const HELP: &[&str] = &["help_1", "help_2", "help_3", "help_4"];

#[on_load]
fn loaded(ctx: &mut Ctx) {
    game::refresh_zones();
    if !ctx.is_reload() {
        schedule_map_check(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) {
        leave(ctx);
        ctx.announce("msg_mode_off_unload", &[]);
    }
}

// ---------------------------------------------------------------------------
// Entering / leaving
// ---------------------------------------------------------------------------

fn enter(ctx: &Ctx) -> Result<()> {
    modes::turn_on(ctx);
    let cfg = config::get(ctx);
    cfgfile::remember(ctx, &cfg.exit_cfg, include_str!("cfg/kz_exit.cfg"));
    cfgfile::exec(ctx, &cfg.enter_cfg, include_str!("cfg/kz.cfg"));
    for p in ctx.players() {
        player::reset(p);
    }
    HINTS.start(ctx, cfg.hint_interval_secs.into())?;
    // Pawns respawn after the cfg's restart: noblock them then.
    ctx.schedule_in(Duration::from_millis(1500), "kz_noblock_all", &())?;
    Ok(())
}

/// Leaves KZ mode. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !modes::turn_off(ctx) {
        return false;
    }
    HINTS.stop(ctx);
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
    cfgfile::leave(ctx, &cfg.exit_cfg, include_str!("cfg/kz_exit.cfg"));
    true
}


fn print_help(ctx: &Ctx) {
    for key in HELP {
        ctx.announce(key, &[]);
    }
}

/// Start KZ mode for everyone: climb movement settings, timer, checkpoints, records.
/// (Another running game mode: csrs asks before stopping it, and refuses while it's busy.)
#[action(mode, group = "mode", permission = "kz.toggle", image = "i-exojump", order = 1, title = "Start KZ", confirm = "Start KZ mode for everyone?")]
fn kz(ctx: &mut Ctx) -> Result<String> {
    if modes::is_on(ctx) {
        return Err(ctx.tr("err_already_active", &[]).into());
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "msg_mode_on", &[("name", &by)]);
    print_help(ctx);
    Ok(ctx.tr("msg_mode_on", &[("name", &by)]))
}

/// Leave KZ mode and restore the normal server settings.
#[action(group = "mode", permission = "kz.toggle", image = "i-exit", order = 2, mode_stop, danger, title = "Exit KZ", confirm = "Turn KZ mode off for everyone?")]
fn kzoff(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(ctx.tr("err_not_active", &[]).into());
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "msg_mode_off", &[("name", &by)]);
    Ok(ctx.tr("msg_mode_off", &[("name", &by)]))
}

#[handler]
fn kz_hint(ctx: &mut Ctx) -> Result<()> {
    HINTS.show_next(ctx)
}

#[handler]
fn kz_noblock_all(ctx: &mut Ctx) {
    if modes::is_on(ctx) {
        for p in ctx.players() {
            game::apply_noblock(ctx, p);
        }
    }
}

// ---------------------------------------------------------------------------
// Map changes: climb maps start KZ mode, other maps end it
// ---------------------------------------------------------------------------

fn schedule_map_check(ctx: &Ctx) {
    if let Err(e) = modes::map_ready(ctx, config::get(ctx).map_start_delay_secs, "kz_map_check") {
        warn!("kz: map check timer (the map's settings aren't applied): {}", e.message());
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) {
    for p in ctx.players() {
        player::reset(p);
    }
    game::refresh_zones();
    schedule_map_check(ctx);
}

#[handler]
fn kz_map_check(ctx: &mut Ctx) -> Result<()> {
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    match modes::on_map(ctx, cfg.is_climb_map(&map), cfg.auto_start, !cfg.stop_on_other_maps) {
        OnMap::Nothing => {}
        OnMap::Start => {
            enter(ctx)?;
            ctx.announce("msg_mode_auto", &[("map", &map)]);
            print_help(ctx);
        }
        OnMap::Reapply => {
            enter(ctx)?;
            ctx.announce("msg_mode_still_on", &[]);
        }
        OnMap::Leave => {
            leave(ctx);
            ctx.announce("msg_mode_off_map", &[("map", &map)]);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Exports: the game-mode convention (csrs::modes)
// ---------------------------------------------------------------------------

/// `kz::mode_maps(()) -> Vec<ModeMap>`: the climb maps on the server.
#[export]
fn mode_maps(ctx: &mut Ctx, _req: ()) -> Result<Vec<modes::ModeMap>> {
    let cfg = config::get(ctx);
    Ok(modes::maps(ctx, |map| cfg.is_climb_map(map)))
}

#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// Busy only with `busy_while_running` and someone's timer running.
fn busy(ctx: &Ctx) -> bool {
    modes::is_on(ctx) && config::get(ctx).busy_while_running && ctx.players().any(|p| player::running(p).is_some())
}

#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(busy(ctx))
}

/// Another mode is starting: leave KZ mode unless it's busy. True: it's off now.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(modes::stop(ctx, busy(ctx), |ctx| _ = leave(ctx), "msg_mode_off_reason", &reason))
}

/// `kz::is_active(()) -> bool`
#[export]
fn is_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

// ---------------------------------------------------------------------------
// The map's timer buttons and triggers
// ---------------------------------------------------------------------------

/// A timer button pressed or trigger touched: the zone event it is.
fn entity_zone(ctx: &Ctx, out: &Output, event: fn(csrs::timer::ZoneKind) -> ZoneEvent) {
    if modes::is_on(ctx)
        && let Some((p, kind)) = output_zone(out, |name| game::entity_kind(ctx, name))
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
    if !modes::is_on(ctx) {
        return;
    }
    let cfg = ctx.config_shared::<config::Settings>();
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
    if modes::is_on(ctx)
        && let Some(p) = ev.userid()
    {
        game::stop_timer(ctx, p, Some("msg_stopped_death"));
        game::forget_zones(ctx, p);
        player::set_noblock_saved(p, None);
    }
}

#[event]
fn on_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) {
    if modes::is_on(ctx)
        && let Some(p) = ev.userid()
    {
        let key = if ev.team() == Team::Spectator as i32 { "msg_stopped_spectate" } else { "msg_stopped_team" };
        game::stop_timer(ctx, p, Some(key));
    }
}

#[event]
fn on_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    if !modes::is_on(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    player::set_pause_spot(p, None);
    player::reset_jump(p);
    game::forget_zones(ctx, p);
    // After the game has finished setting the pawn up.
    ctx.schedule_in(Duration::from_millis(100), "kz_spawned", &p.slot)?;
    Ok(())
}

#[handler]
fn kz_spawned(ctx: &mut Ctx, slot: i32) {
    if !modes::is_on(ctx) {
        return;
    }
    let p = Player::from_slot(slot);
    game::apply_noblock(ctx, p);
    // Everyone on one team: teammates don't block each other (mp_solid_teammates 0).
    if let Some(team) = config::get(ctx).single_team()
        && p.team().is_playing()
        && p.team() != team
        && let Some(c) = p.controller()
    {
        c.switch_team(team);
    }
}

#[on_player_connect]
fn connected(ctx: &mut Ctx, p: Player) {
    player::reset(p);
    player::set_noblock_saved(p, None);
    game::forget_zones(ctx, p);
}

#[on_take_damage]
fn no_damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
    if !modes::is_on(ctx) || !config::get(ctx).block_damage || dmg.victim_player().is_none() {
        return HookResult::Continue;
    }
    // Other players and falls; the map's own hazards (trigger_hurt resets) still work.
    if dmg.attacker_player().is_some() || dmg.damage_type() & DamageTypes_t::DMG_FALL.0 != 0 {
        return HookResult::Handled;
    }
    HookResult::Continue
}

#[cfg(test)]
mod tests {
    use csrs::prelude::Player;
    use csrs::testing::TestServer;
    use csrs::timer::ZoneEvent;

    use csrs::modes;

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = csrs::testing::lang::sources(&t);
        csrs::testing::lang::check(&t, &sources, &["msg_", "err_", "ui_", "hud_", "hub_", "view_", "jump_", "hint_", "help_"]);
        let lang = csrs::testing::lang::Lang::of(&t);
        assert!(lang.missing(super::HELP.iter().chain(super::HINTS.keys).copied()).is_empty());
    }

    /// Everything the enter cfg sets, the exit cfg sets back (bots aren't added back).
    #[test]
    fn exit_cfg_undoes_enter_cfg() {
        assert_eq!(csrs::cfgfile::not_restored(&[include_str!("cfg/kz.cfg")], include_str!("cfg/kz_exit.cfg"), &["bot_quota"]), Vec::<String>::new());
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
        assert!(t.run(|ctx| modes::is_on(ctx)));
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
        assert!(t.run(|ctx| modes::is_on(ctx)), "auto start on kz_ maps");
        t.change_map("de_dust2");
        t.advance(4.0);
        assert!(!t.run(|ctx| modes::is_on(ctx)), "off again on other maps");
    }

    #[test]
    fn exports_stop_it() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        assert!(t.action(admin, "kz", &[]).ok);
        let stopped = t.run(|ctx| super::mode_stop(ctx, "test".into()).unwrap());
        assert!(stopped);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
    }

    /// With `busy_while_running`, a running timer keeps another mode from ending KZ.
    #[test]
    fn running_timers_refuse_mode_stop() {
        use csrs::timer::{Run, Track};
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "busy_while_running"), "1");
        assert!(t.action(admin, "kz", &[]).ok);
        t.run(|ctx| {
            let mut r = Run::default();
            r.start(Track::Main, super::game::now(ctx));
            crate::player::set_run(admin, &r);
        });
        assert!(!t.run(|ctx| super::mode_stop(ctx, "test".into()).unwrap()), "busy: stays on");
        assert!(t.run(|ctx| modes::is_on(ctx)));
    }

    /// Started by an admin during the map's start delay on a non-climb map:
    /// the map check leaves it on.
    #[test]
    fn started_before_the_map_check_stays_on() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        t.change_map("de_dust2");
        assert!(t.action(admin, "kz", &[]).ok);
        t.advance(4.0);
        assert!(t.run(|ctx| modes::is_on(ctx)), "not undone by the map check");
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
        assert!(t.run(|ctx| modes::is_on(ctx)));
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

    /// The times as a table, with switches for the board, a page at a time.
    #[test]
    fn times_as_tables() {
        use csrs::timer::Track;
        use csrs::timer::records::Time;
        let t = TestServer::start();
        let bob = t.player("Bob");
        t.change_map("kz_test");
        t.advance(4.0);
        t.run(|ctx| {
            let store = ctx.store();
            super::game::course(ctx, |w| {
                for i in 0..12u64 {
                    let steamid = if i == 4 { bob.steamid() } else { 100 + i };
                    let time = Time { steamid, name: format!("Climber {i}"), ms: 83_450 + 2_310 * i, teleports: i as u32, ..Default::default() };
                    w.records.submit(&store, Track::Main, "tp", time, 0).unwrap();
                }
            })
        });
        let top = t.view_window("kz-1-top", &t.action(bob, "top", &["tp"]));
        assert_eq!(top.blocks[0].blocks.iter().map(|b| (b.title.as_str(), b.active)).collect::<Vec<_>>(), [("PRO", false), ("TP", true)]);
        assert_eq!(top.blocks[6].blocks.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["5", "Climber 4", "1:32.69", "+9.24", "4"]);
        let none = t.view_window("kz-2-top-none", &t.action(bob, "top", &["pro"]));
        assert_eq!(none.blocks.len(), 2, "the switches, and that there are no times");
        t.view_window("kz-3-pb", &t.action(bob, "pb", &[]));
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
