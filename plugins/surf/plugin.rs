//! Surf mode for CS2.
//!
//! `!surf` (or a `surf_` map, with `auto_start` on) runs `cfg/surf.cfg`: surf
//! physics (air acceleration 150, no stamina, no fall damage), respawns and an
//! endless round. Ending it (`!exitsurf`, another mode starting, a non-surf
//! map) runs `cfg/surf_exit.cfg`.
//!
//! While it is on, every player has a run timer: the map's own zone triggers
//! (`map_start`, `s2_start`, `b1_end`... by name) or zones an admin drew start,
//! split and stop it. Personal bests, map records and stage records are kept
//! per map and track; new records are announced and published to the
//! supervisor's extensions as `surf.record`. A speedometer and the timer sit
//! on the UI kit's status strip.
//!
//! Developed with inspiration from SurfTimer (github.com/surftimer/SurfTimer,
//! GPL-3.0), SharpTimer by DEAFPS (github.com/girlglock/SharpTimer and the
//! fork Letaryat/poor-sharptimer, GPL-3.0) and the CS2Surf Timer
//! (github.com/CS2Surf/Timer, AGPL-3.0). No code was copied. See README.md.
//!
//! Modes: follows `csrs::modes` (exports `mode_active` / `mode_busy` /
//! `mode_stop`; `!surf` is the mode's start action, the auto-start on surf
//! maps takes over idle modes and never a busy one, such as a match).
//!
//! Zones, runs, records, time formatting and the game glue are the SDK's
//! `csrs::timer` (shared with kz and bhop); the cfg files are `csrs::cfgfile`.

use csrs::prelude::*;

mod actions;
mod config;
mod hud;
mod menu;
mod runs;
mod util;
mod world;
mod zonedit;

use csrs::cfgfile;
use csrs::modes::{self, OnMap};
use csrs::timer::{Time, Track, records};

plugin! {
    name: "Surf",
    author: "csrs",
    description: "Surf mode: surf physics, a run timer with map and admin zones, stages, bonuses, personal bests and map records",
}

permissions! {
    "surf.toggle" => { default: op, description: "Start and stop surf mode (!surf, !exitsurf)" },
    "surf.use" => { default: true, description: "Use the timer commands (!r, !b, !top, !pb...)" },
    "surf.zones" => { default: op, description: "Draw and delete zones, set start positions" },
    "surf.records" => { default: op, description: "Delete players' times" },
}

const BUILTIN_ENTER: &str = include_str!("cfg/surf.cfg");
const BUILTIN_EXIT: &str = include_str!("cfg/surf_exit.cfg");

const K_HUD_TIMER: &str = "hud_timer";
const K_ZONE_TIMER: &str = "zone_timer";
/// The map surf mode was (re)applied on.
const K_STARTED_ON: &str = "started_on";

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) -> Result<()> {
    colors::set_prefix("{blue}[Surf]{default}");
    world::reset();
    if modes::is_on(ctx) {
        start_timers(ctx);
        // Hot reload mid-map: the map's entities exist, find its zone triggers again.
        world::with(ctx, |w| w.ensure_scanned(ctx));
    } else if !ctx.is_reload() {
        // Installed mid-map: decide about this map as on a map start.
        schedule_ready(ctx)?;
    }
    Ok(())
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) && leave(ctx) {
        ctx.announce("surf_off_unload", &[]);
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    world::reset();
    runs::reset_all(ctx);
    schedule_ready(ctx)
}

fn schedule_ready(ctx: &Ctx) -> Result<()> {
    let secs = config::get(ctx).map_start_delay_secs.clamp(0.0, 60.0);
    modes::map_ready(ctx, Duration::from_secs_f32(secs), "map_ready")
}

/// A few seconds into a map (after its own cfgs): start, re-apply or end surf mode.
#[handler]
fn map_ready(ctx: &mut Ctx) -> Result<()> {
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    // Started on this map already (by an admin before this ran): nothing to decide.
    let started_here = modes::is_on(ctx) && ctx.kv().get::<String>(K_STARTED_ON).is_some_and(|m| m == map);
    match modes::on_map(ctx, cfg.is_surf_map(&map), cfg.auto_start, cfg.stays_on_other_maps()) {
        _ if started_here => {}
        OnMap::Start => {
            enter(ctx);
            ctx.announce("surf_on_auto", &[("map", &map)]);
        }
        OnMap::Reapply => {
            enter(ctx);
            ctx.announce("surf_still_on", &[]);
        }
        OnMap::Leave => {
            leave(ctx);
            ctx.announce("surf_off_map", &[("map", &map)]);
        }
        OnMap::Nothing => {}
    }
    Ok(())
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, _changed: Vec<String>) {
    let cfg = config::get(ctx);
    // The course was built with other zone settings: build it again.
    if world::with(ctx, |w| w.zones.patterns != cfg.patterns() || w.zones.use_entities != cfg.use_map_triggers) {
        world::reset();
    }
    // With the intervals the settings have now.
    if modes::is_on(ctx) {
        stop_timers(ctx);
        start_timers(ctx);
    }
}

// ---------------------------------------------------------------------------
// The mode
// ---------------------------------------------------------------------------

fn start_timers(ctx: &Ctx) {
    let cfg = config::get(ctx);
    for (key, handler, ms) in [(K_HUD_TIMER, "tick_hud", cfg.hud_interval_ms.max(50)), (K_ZONE_TIMER, "tick_zones", cfg.zone_check_ms.max(15))] {
        if ctx.kept_timer(key).is_some() {
            continue;
        }
        if let Err(e) = ctx.keep_timer(key, ctx.schedule_every(Duration::from_millis(ms), handler, &())) {
            warn!("surf: {handler} timer: {}", e.message());
        }
    }
}

fn stop_timers(ctx: &Ctx) {
    for key in [K_HUD_TIMER, K_ZONE_TIMER] {
        ctx.cancel_kept_timer(key);
    }
}

/// Turns surf on (or re-applies it): cfg, fresh runs, timers, the map's zones.
fn enter(ctx: &Ctx) {
    if let Err(e) = modes::set_on(ctx, true).and_then(|_| ctx.kv().set(K_STARTED_ON, &ctx.map_name())) {
        warn!("surf: {}", e.message());
    }
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.enter_cfg, BUILTIN_ENTER);
    runs::reset_all(ctx);
    world::with(ctx, |w| {
        // Again each time: a map's zones are looked for once its entities exist.
        w.zones.scan(ctx);
        // Loaded now, so the HUD can show the best times without reading the store.
        world::times(ctx, w, Track::Main);
    });
    start_timers(ctx);
}

/// Turns surf off. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !modes::is_on(ctx) {
        return false;
    }
    if let Err(e) = modes::set_on(ctx, false) {
        warn!("surf: {}", e.message());
    }
    stop_timers(ctx);
    hud::clear_all(ctx);
    runs::reset_all(ctx);
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, BUILTIN_EXIT);
    true
}

/// Start surf mode for everyone (surf physics, timer, records). The core asks
/// before ending another running mode, and refuses while one is busy.
#[action(mode, image = "i-exojump", group = "mode", permission = "surf.toggle", order = 1, confirm = "Start surf mode for everyone?", title = "Start surf")]
fn surf(ctx: &mut Ctx) -> std::result::Result<String, String> {
    if modes::is_on(ctx) {
        return Err(ctx.tr("err_already", &[]));
    }
    enter(ctx);
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "surf_on", &[("name", &by)]);
    Ok(ctx.tr("surf_on", &[("name", &by)]))
}

/// End surf mode and put the normal server settings back.
#[action(image = "i-exit", group = "zones", permission = "surf.toggle", order = 20, danger, confirm = "Turn surf mode off for everyone?", title = "Exit surf")]
fn exitsurf(ctx: &mut Ctx) -> std::result::Result<String, String> {
    if !leave(ctx) {
        return Err(ctx.tr("err_not_active", &[]));
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "surf_off", &[("name", &by)]);
    Ok(ctx.tr("surf_off", &[("name", &by)]))
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

/// `surf::mode_active(()) -> bool`: surf mode is on.
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// `surf::mode_busy(()) -> bool`: never; surf is a casual mode any other may replace.
#[export]
fn mode_busy(_ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(false)
}

/// `surf::mode_stop(reason) -> bool`: ends surf mode (exit cfg) and says why.
/// True: surf is off afterwards.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    if leave(ctx) {
        ctx.announce("surf_off_reason", &[("reason", reason.trim())]);
    }
    Ok(true)
}

/// `surf::times(TimesRequest) -> Vec<Time>`: the fastest times of a map's
/// track (for ranks, websites, Discord bots).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TimesRequest {
    /// Empty: the current map.
    pub map: String,
    /// `main`, `b1`...; empty: main.
    pub track: String,
    /// 0: 10.
    pub limit: u32,
}

#[export]
fn times(ctx: &mut Ctx, req: TimesRequest) -> Result<Vec<Time>> {
    let map = if req.map.is_empty() { ctx.map_name() } else { req.map };
    let track = Track::parse(&req.track).ok_or_else(|| Error::msg(format!("bad track '{}'", req.track)))?;
    let limit = if req.limit == 0 { 10 } else { req.limit as usize };
    Ok(records::load(&ctx.store(), &map, track, world::STYLE).top(limit).to_vec())
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use super::*;

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = [
            include_str!("plugin.rs"),
            include_str!("actions.rs"),
            include_str!("hud.rs"),
            include_str!("menu.rs"),
            include_str!("runs.rs"),
            include_str!("util.rs"),
            include_str!("zonedit.rs"),
            include_str!("world.rs"),
            include_str!("config.rs"),
        ];
        // Not "zone_" or "hud_" alone: kv keys and settings start so too.
        let prefixes = [
            "surf_", "run_", "rec_", "track_", "err_", "ok_", "top_", "pb_", "menu_", "hud_badge", "hud_units", "hud_in_start", "hud_idle", "hud_stage", "hud_pb", "hud_wr",
            "zone_kind_", "zone_corner_", "zone_list_", "zone_bad_", "zone_file_", "zone_start_", "zone_trigger", "zone_added", "zone_replaced", "zone_deleted", "zone_delete",
            "zone_cleared", "zone_no_such", "zone_need_corners",
        ];
        // Not the tests (map names).
        let code = sources.map(|s| s.split("#[cfg(test)]").next().unwrap_or(s));
        csrs::testing::lang::check(&t, &code, &prefixes);
        // Keys built at run time.
        let lang = csrs::testing::lang::Lang::of(&t);
        let kinds: Vec<String> = csrs::timer::zones::KINDS.iter().map(|k| format!("zone_kind_{k}")).collect();
        assert!(lang.missing(kinds.iter().map(String::as_str)).is_empty());
    }

    #[test]
    fn builtin_cfgs() {
        let enter = cfgfile::parse(BUILTIN_ENTER);
        assert!(enter.contains(&"sv_airaccelerate 150".to_string()));
        assert!(enter.contains(&"sv_maxvelocity 3500".to_string()));
        assert_eq!(cfgfile::not_restored(&[BUILTIN_ENTER], BUILTIN_EXIT, &["bot_quota"]), Vec::<String>::new());
    }

    #[test]
    fn map_changes() {
        let on_map = |active, auto_start, keep_on_map_change, surf_map| {
            let cfg = config::Settings { auto_start, keep_on_map_change, ..Default::default() };
            modes::decide(active, surf_map, cfg.auto_start, cfg.stays_on_other_maps())
        };
        assert_eq!(on_map(false, true, true, true), OnMap::Start);
        assert_eq!(on_map(false, false, true, true), OnMap::Nothing);
        assert_eq!(on_map(false, true, true, false), OnMap::Nothing);
        assert_eq!(on_map(true, true, true, false), OnMap::Leave);
        assert_eq!(on_map(true, false, true, false), OnMap::Reapply);
        assert_eq!(on_map(true, false, false, false), OnMap::Leave);
        assert_eq!(on_map(true, true, true, true), OnMap::Reapply);
    }

    // --- against the fake server -------------------------------------------

    #[test]
    fn start_and_stop() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert!(!t.action(alice, "surf", &[]).ok, "needs surf.toggle");
        t.op(alice);
        let out = t.action(alice, "surf", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "sv_airaccelerate 150"));
        assert!(t.run(|ctx| modes::is_on(ctx)));
        // Started by hand on a non-surf map: the map-start check leaves it on.
        t.advance(4.0);
        assert!(t.run(|ctx| modes::is_on(ctx)));
        assert!(!t.action(alice, "surf", &[]).ok, "already on");
        let out = t.action(alice, "exitsurf", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "sv_airaccelerate 12"));
        assert!(!t.run(|ctx| modes::is_on(ctx)));
        assert!(!t.action(alice, "exitsurf", &[]).ok);
    }

    /// Other modes (a match being played) are the core's business: `!surf` is
    /// the mode's start action.
    #[test]
    fn surf_is_the_mode_action() {
        let t = TestServer::start();
        let mode: Vec<&str> = csrs::__private::ACTIONS.iter().filter(|r| t.run(|ctx| (r.spec)(ctx, false)).mode).map(|r| r.name).collect();
        assert_eq!(mode, ["surf"]);
        assert!(t.console_action("surf", &[]).ok);
        assert!(t.run(|ctx| super::mode_active(ctx, ()).unwrap()));
    }

    #[test]
    fn mode_exports() {
        let t = TestServer::start();
        assert!(t.console_action("surf", &[]).ok);
        // Call the exports directly, as another mode plugin would.
        let busy = t.run(|ctx| super::mode_busy(ctx, ()).unwrap());
        assert!(!busy);
        let off = t.run(|ctx| super::mode_stop(ctx, "retakes starting".into()).unwrap());
        assert!(off);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
        assert!(t.server_commands().iter().any(|c| c == "sv_airaccelerate 12"));
        // Already off: still "off afterwards".
        assert!(t.run(|ctx| super::mode_stop(ctx, String::new()).unwrap()));
    }

    #[test]
    fn auto_start_on_surf_maps() {
        let t = TestServer::start();
        let bob = t.player("Bob");
        t.advance(4.0);
        assert!(!t.run(|ctx| modes::is_on(ctx)), "de_dust2 is not a surf map");
        t.change_map("surf_beginner");
        t.advance(4.0);
        assert!(t.run(|ctx| modes::is_on(ctx)));
        assert!(t.printed_to(bob).iter().any(|l| l.contains("surf_beginner")), "{:?}", t.printed_to(bob));
        t.change_map("de_mirage");
        t.advance(4.0);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
        // Off in the settings: nothing happens by itself.
        t.set_convar("crs_surf_auto_start", "0");
        t.change_map("surf_kitsune");
        t.advance(4.0);
        assert!(!t.run(|ctx| modes::is_on(ctx)));
    }

    /// Each map gets its own decision, its delay after its own start (a map
    /// changed again quickly was decided early, or not at all).
    #[test]
    fn quick_map_changes_wait_for_the_last_map() {
        let t = TestServer::start();
        t.advance(4.0);
        t.change_map("surf_beginner");
        t.advance(2.0);
        t.change_map("surf_kitsune");
        t.advance(1.5);
        assert!(!t.run(|ctx| modes::is_on(ctx)), "surf_kitsune's own configs haven't run yet");
        t.advance(2.0);
        assert!(t.run(|ctx| modes::is_on(ctx)));
        t.change_map("de_mirage");
        t.advance(1.0);
        t.change_map("surf_beginner");
        t.advance(4.0);
        assert!(t.run(|ctx| modes::is_on(ctx)), "decided on surf_beginner, not on de_mirage");
    }

    #[test]
    fn players_actions_need_the_mode() {
        let t = TestServer::start();
        let p = t.player("Carol");
        let out = t.action(p, "restart", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("!surf"), "{}", out.message);
        // Views work any time.
        assert!(t.action(p, "top", &[]).ok);
        assert!(t.action(p, "wr", &[]).ok);
        assert!(!t.action(p, "top", &["nonsense"]).ok);
        let out = t.action(p, "speedometer", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(!t.run(|_| csrs::timer::course::hud_on(p)));
    }

    /// A run through the timer, the records and the announcements, with the
    /// zone events fed directly (the fake server has no entities).
    #[test]
    fn finishing_sets_records() {
        let t = TestServer::start();
        let (ann, bea) = (t.player("Ann"), t.player("Bea"));
        t.console_action("surf", &[]);
        use csrs::timer::ZoneEvent::{self, Enter, Leave};
        use csrs::timer::ZoneKind;
        let feed = |p: Player, ev: ZoneEvent| t.run(|ctx| runs::zone_event(ctx, p, ev));
        let (start, end) = (ZoneKind::Start(Track::Main), ZoneKind::End(Track::Main));
        feed(ann, Enter(start));
        feed(ann, Leave(start));
        t.advance(2.0);
        feed(ann, Enter(end));
        assert!(t.printed_to(bea).iter().any(|l| l.contains("Ann") && l.contains("finished")), "{:?}", t.printed_to(bea));
        assert!(t.printed_to(bea).iter().any(|l| l.contains("NEW RECORD")));
        let published = t.published();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].0, "surf.record");
        assert_eq!(published[0].1["name"], "Ann");
        // Bea is faster: the record falls.
        feed(bea, Enter(start));
        feed(bea, Leave(start));
        t.advance(1.5);
        feed(bea, Enter(end));
        assert_eq!(t.published().len(), 2, "{:?}", t.printed_to(bea));
        assert_eq!(t.published()[1].1["previous_name"], "Ann");
        // Saved: a fresh read of the store has both, Bea first.
        let top = t.run(|ctx| records::load(&ctx.store(), &ctx.map_name(), Track::Main, world::STYLE));
        assert_eq!(top.times.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Bea", "Ann"]);
        let view = t.action(ann, "top", &[]);
        assert!(view.ok);
        let wr = t.action(ann, "wr", &[]);
        assert!(wr.message.contains("Bea"), "{}", wr.message);
        // The export other plugins use.
        let via_export = t.run(|ctx| super::times(ctx, TimesRequest::default()).unwrap());
        assert_eq!(via_export.len(), 2);
        // A run faster than min_run_ms is ignored.
        t.take_printed();
        feed(ann, Enter(start));
        feed(ann, Leave(start));
        feed(ann, Enter(end));
        assert!(t.printed_to(ann).iter().any(|l| l.contains("ignored")), "{:?}", t.printed_to(ann));
        assert_eq!(t.published().len(), 2);
    }

    #[test]
    fn deleting_times() {
        let t = TestServer::start();
        let ann = t.player("Ann");
        t.console_action("surf", &[]);
        use csrs::timer::ZoneEvent::{Enter, Leave};
        use csrs::timer::ZoneKind;
        let feed = |ev| t.run(|ctx| runs::zone_event(ctx, ann, ev));
        feed(Enter(ZoneKind::Start(Track::Main)));
        feed(Leave(ZoneKind::Start(Track::Main)));
        t.advance(2.0);
        feed(Enter(ZoneKind::End(Track::Main)));
        let sid = ann.steamid().to_string();
        assert!(!t.action(ann, "deltime", &[&sid]).ok, "needs surf.records");
        assert!(t.console_action("deltime", &[&sid]).ok);
        assert!(!t.console_action("deltime", &[&sid]).ok, "already gone");
        assert!(t.run(|ctx| records::load(&ctx.store(), &ctx.map_name(), Track::Main, world::STYLE)).times.is_empty());
    }

    #[test]
    fn zone_file_edits_from_the_console() {
        let t = TestServer::start();
        let out = t.console_action("zonetriggers", &["off"]);
        assert!(out.ok, "{}", out.message);
        let path = t.temp_dir();
        let saved = t.run(|ctx| ctx.files().read_string("zones/de_dust2.toml").unwrap());
        assert!(saved.unwrap().contains("use_map_triggers = false"), "{path:?}");
        assert!(t.console_action("zones", &[]).ok);
        assert!(!t.console_action("zonedel", &["1"]).ok, "no zone 1");
        assert!(t.console_action("zoneclear", &[]).ok);
        // Corners need a live player (the fake server has no pawns).
        let p = t.player("Admin");
        t.op(p);
        assert!(!t.action(p, "zonecorner", &[]).ok);
        assert!(!t.action(p, "zoneadd", &["start"]).ok);
    }
}
