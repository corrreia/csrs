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
//! Modes: follows `csrs::modes` (exports `mode_busy` / `mode_stop`, takes
//! over idle modes, never a match in progress).
//!
//! The `timer` module is the shared part (zones, runs, records, formatting,
//! game glue) and doesn't depend on the rest of the plugin.

use csrs::prelude::*;

mod actions;
mod cfgfile;
mod config;
mod hud;
mod menu;
mod runs;
#[allow(dead_code)] // a shared layer: some of its API is for the other movement modes
mod timer;
mod util;
mod world;
mod zonedit;

use crate::timer::records::{self, Time};
use crate::timer::zones::Track;
use crate::util::tr;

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

/// This plugin's key (its folder name), for `csrs::modes`.
pub const KEY: &str = "surf";

/// Match states surf never replaces: a match is being played.
pub const MATCH_IN_PROGRESS: &[&str] = &["knife", "side_choice", "live", "paused"];

const BUILTIN_ENTER: &str = include_str!("cfg/surf.cfg");
const BUILTIN_EXIT: &str = include_str!("cfg/surf_exit.cfg");

const K_HUD_TIMER: &str = "hud_timer";
const K_ZONE_TIMER: &str = "zone_timer";
const K_READY_PENDING: &str = "ready_pending";
/// The map surf mode was (re)applied on.
const K_STARTED_ON: &str = "started_on";

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) -> Result<()> {
    colors::set_prefix("{blue}[Surf]{default}");
    world::reset();
    world::sync_active(ctx);
    let _ = config::get(ctx); // writes config.toml the first time
    if world::active() {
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
    // Really unloaded (not a hot reload, not the server going away): put the settings back.
    if !ctx.is_reload() && !ctx.is_shutdown() && leave(ctx) {
        util::announce(ctx, "surf_off_unload", &[]);
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    world::reset();
    runs::reset_all(ctx);
    schedule_ready(ctx)
}

fn schedule_ready(ctx: &Ctx) -> Result<()> {
    if ctx.kv().get::<bool>(K_READY_PENDING).unwrap_or(false) {
        return Ok(());
    }
    ctx.kv().set(K_READY_PENDING, &true)?;
    let secs = config::get(ctx).map_start_delay_secs.clamp(0.0, 60.0);
    ctx.schedule_in(Duration::from_secs_f32(secs), "map_ready", &())?;
    Ok(())
}

/// What a new map means for the mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnMap {
    Start,
    Reapply,
    Stop,
    Nothing,
}

/// `started_here`: surf was started on this map already (by an admin, or this
/// same decision): nothing to do.
pub fn on_map(active: bool, started_here: bool, auto_start: bool, keep: bool, surf_map: bool) -> OnMap {
    if started_here {
        return OnMap::Nothing;
    }
    match (active, surf_map) {
        (false, true) if auto_start => OnMap::Start,
        (false, _) => OnMap::Nothing,
        (true, true) => OnMap::Reapply,
        (true, false) if auto_start || !keep => OnMap::Stop,
        (true, false) => OnMap::Reapply,
    }
}

/// A few seconds into a map (after its own cfgs): start, re-apply or end surf mode.
#[handler]
fn map_ready(ctx: &mut Ctx) -> Result<()> {
    ctx.kv().remove(K_READY_PENDING);
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    let started_here = world::active() && ctx.kv().get::<String>(K_STARTED_ON).is_some_and(|m| m == map);
    match on_map(world::active(), started_here, cfg.auto_start, cfg.keep_on_map_change, cfg.is_surf_map(&map)) {
        OnMap::Start => match try_start(ctx, "surf map") {
            Ok(()) => util::announce(ctx, "surf_on_auto", &[("map", &map)]),
            Err(why) => info!("surf: not starting on {map}: {}", why.text(ctx)),
        },
        OnMap::Reapply => {
            enter(ctx);
            util::announce(ctx, "surf_still_on", &[]);
        }
        OnMap::Stop => {
            leave(ctx);
            util::announce(ctx, "surf_off_map", &[("map", &map)]);
        }
        OnMap::Nothing => {}
    }
    Ok(())
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, changed: Vec<String>) {
    let zones = ["use_map_triggers", "start_triggers", "end_triggers", "stage_triggers", "checkpoint_triggers", "bonus_start_triggers", "bonus_end_triggers"];
    if changed.iter().any(|c| zones.contains(&c.as_str())) {
        world::reset();
    }
    if world::active() && changed.iter().any(|c| c == "hud_interval_ms" || c == "zone_check_ms") {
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
        if ctx.kv().get::<TimerId>(key).is_some() {
            continue;
        }
        if let Ok(id) = ctx.schedule_every(Duration::from_millis(ms), handler, &()) {
            let _ = ctx.kv().set(key, &id);
        }
    }
}

fn stop_timers(ctx: &Ctx) {
    for key in [K_HUD_TIMER, K_ZONE_TIMER] {
        if let Some(id) = ctx.kv().get::<TimerId>(key) {
            ctx.cancel(id);
            ctx.kv().remove(key);
        }
    }
}

/// Turns surf on (or re-applies it): cfg, fresh runs, timers, the map's zones.
fn enter(ctx: &Ctx) {
    world::set_active(ctx, true);
    let _ = ctx.kv().set(K_STARTED_ON, &ctx.map_name());
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.enter_cfg, BUILTIN_ENTER);
    runs::reset_all(ctx);
    world::with(ctx, |w| {
        // Again each time: a map's zones are looked for once its entities exist.
        w.zones.scan(ctx, &w.patterns);
        // Loaded now, so the HUD can show the best times without reading the store.
        w.times(ctx, Track::Main);
    });
    start_timers(ctx);
}

/// Turns surf off. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !world::active() {
        return false;
    }
    world::set_active(ctx, false);
    stop_timers(ctx);
    hud::clear_all(ctx);
    runs::reset_all(ctx);
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, BUILTIN_EXIT);
    true
}

/// Why surf can't start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    Already,
    Match(String),
    Busy(String),
}

impl Blocked {
    fn text(&self, ctx: &Ctx) -> String {
        match self {
            Blocked::Already => tr(ctx, "err_already", &[]),
            Blocked::Match(state) => tr(ctx, "err_match", &[("state", state)]),
            Blocked::Busy(plugin) => tr(ctx, "err_busy", &[("plugin", plugin)]),
        }
    }
}

/// Starts surf mode unless a match or another busy mode is in progress
/// (idle modes are ended first).
fn try_start(ctx: &Ctx, reason: &str) -> std::result::Result<(), Blocked> {
    if world::active() {
        return Err(Blocked::Already);
    }
    // No match plugin: no match.
    if let Ok(state) = ctx.call::<(), String>("match", "state", &())
        && MATCH_IN_PROGRESS.contains(&state.as_str())
    {
        return Err(Blocked::Match(state));
    }
    csrs::modes::take_over(ctx, KEY, reason).map_err(Blocked::Busy)?;
    enter(ctx);
    Ok(())
}

/// Start surf mode for everyone (surf physics, timer, records).
#[action(image = "i-exojump", group = "mode", permission = "surf.toggle", order = 1, confirm = "Start surf mode for everyone?", title = "Start surf")]
fn surf(ctx: &mut Ctx) -> std::result::Result<String, String> {
    try_start(ctx, "surf starting").map_err(|b| b.text(ctx))?;
    let by = ctx.caller().name();
    util::announce_with(ctx, ctx.caller().player(), |q| ctx.t(Some(q), "surf_on", &[("name", &by)]));
    Ok(tr(ctx, "surf_on", &[("name", &by)]))
}

/// End surf mode and put the normal server settings back.
#[action(image = "i-exit", group = "zones", permission = "surf.toggle", order = 20, danger, confirm = "Turn surf mode off for everyone?", title = "Exit surf")]
fn exitsurf(ctx: &mut Ctx) -> std::result::Result<String, String> {
    if !leave(ctx) {
        return Err(tr(ctx, "err_not_active", &[]));
    }
    let by = ctx.caller().name();
    util::announce_with(ctx, ctx.caller().player(), |q| ctx.t(Some(q), "surf_off", &[("name", &by)]));
    Ok(tr(ctx, "surf_off", &[("name", &by)]))
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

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
        let reason = if reason.trim().is_empty() { "-".to_string() } else { reason.trim().to_string() };
        util::announce(ctx, "surf_off_reason", &[("reason", &reason)]);
    }
    Ok(true)
}

/// `surf::is_active(()) -> bool`
#[export]
fn is_active(_ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(world::active())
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
    Ok(records::load(&ctx.store(), &map, track).top(limit).to_vec())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use csrs::testing::TestServer;

    use super::*;

    /// `key = "value"` pairs of a flat translation file (keys may be quoted).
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

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 17] =
            ["default", "white", "red", "green", "blue", "yellow", "orange", "purple", "grey", "gray", "lightred", "lightgreen", "lightblue", "darkblue", "darkred", "gold", "olive"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    fn en_keys() -> BTreeSet<String> {
        entries(include_str!("lang/en.toml")).into_iter().map(|e| e.0).collect()
    }

    const SOURCES: [&str; 9] = [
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

    #[test]
    fn translations_match() {
        let en = entries(include_str!("lang/en.toml"));
        let pt = entries(include_str!("lang/pt.toml"));
        let keys = |v: &[(String, String)]| v.iter().map(|e| e.0.clone()).collect::<BTreeSet<_>>();
        assert_eq!(keys(&en), keys(&pt));
        assert_eq!(keys(&en).len(), en.len(), "duplicate keys");
        assert_eq!(keys(&pt).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
    }

    /// Every key the code looks up exists in English.
    #[test]
    fn keys_used_exist() {
        let en = en_keys();
        let prefixes = ["surf_", "run_", "rec_", "hud_", "zone_", "track_", "err_", "ok_", "top_", "pb_", "menu_"];
        let mut missing = Vec::new();
        for src in SOURCES {
            // Not the tests (map names and the like).
            let src = src.split("#[cfg(test)]").next().unwrap_or(src);
            for (i, _) in src.match_indices('"') {
                let rest = &src[i + 1..];
                let Some(end) = rest.find('"') else { continue };
                let lit = &rest[..end];
                let is_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if is_key && !en.contains(lit) && !lit.ends_with('_') {
                    missing.push(lit.to_string());
                }
            }
        }
        missing.sort();
        missing.dedup();
        // Literals that look like keys but aren't (kv/player data keys, handlers, settings).
        let not_keys = ["zone_timer", "hud_timer", "hud_hidden", "zone_corners", "zone_check_ms", "zone_height", "hud_interval_ms", "hud_decimals", "run_player_death"];
        missing.retain(|m| !not_keys.contains(&m.as_str()));
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
        // Keys built at run time.
        for k in crate::timer::zones::KINDS {
            assert!(en.contains(&format!("zone_kind_{k}")), "missing zone_kind_{k}");
        }
    }

    /// Every action has a translated title, summary, confirmation and parameters.
    #[test]
    fn actions_translated() {
        let keys = en_keys();
        let mut missing = Vec::new();
        let t = TestServer::start();
        for r in csrs::__private::ACTIONS.iter() {
            let spec = t.run(|ctx| (r.spec)(ctx, false));
            let mut want = vec![format!("action.{}", r.name), format!("action.{}.summary", r.name)];
            if !spec.confirm.is_empty() {
                want.push(format!("action.{}.confirm", r.name));
            }
            want.extend(spec.params.iter().map(|p| format!("action.{}.{}", r.name, p.name)));
            missing.extend(want.into_iter().filter(|k| !keys.contains(k)));
        }
        assert!(missing.is_empty(), "missing action translations: {missing:?}");
        for k in keys.iter().filter(|k| k.starts_with("action.")) {
            let name = k.split('.').nth(1).unwrap();
            assert!(csrs::__private::ACTIONS.iter().any(|r| r.name == name), "translation for unknown action: {k}");
        }
    }

    #[test]
    fn builtin_cfgs() {
        let enter = cfgfile::parse(BUILTIN_ENTER);
        let exit = cfgfile::parse(BUILTIN_EXIT);
        assert!(enter.contains(&"sv_airaccelerate 150".to_string()));
        assert!(enter.contains(&"sv_maxvelocity 3500".to_string()));
        // Everything the enter cfg sets, the exit cfg sets back (commands without a value aside).
        let name = |l: &String| l.split_whitespace().next().unwrap().to_string();
        let exit_names: BTreeSet<String> = exit.iter().map(name).collect();
        for l in enter.iter().filter(|l| l.split_whitespace().count() > 1) {
            let n = name(l);
            if n != "bot_quota" {
                assert!(exit_names.contains(&n), "surf_exit.cfg doesn't reset {n}");
            }
        }
    }

    #[test]
    fn map_changes() {
        assert_eq!(on_map(false, false, true, true, true), OnMap::Start);
        assert_eq!(on_map(false, false, false, true, true), OnMap::Nothing);
        assert_eq!(on_map(false, false, true, true, false), OnMap::Nothing);
        assert_eq!(on_map(true, false, true, true, false), OnMap::Stop);
        assert_eq!(on_map(true, false, false, true, false), OnMap::Reapply);
        assert_eq!(on_map(true, false, false, false, false), OnMap::Stop);
        assert_eq!(on_map(true, false, true, true, true), OnMap::Reapply);
        // An admin started it on this map: a non-surf map with auto_start keeps it.
        assert_eq!(on_map(true, true, true, true, false), OnMap::Nothing);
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
        assert!(t.run(|_| world::active()));
        // Started by hand on a non-surf map: the map-start check leaves it on.
        t.advance(4.0);
        assert!(t.run(|_| world::active()));
        assert!(!t.action(alice, "surf", &[]).ok, "already on");
        let out = t.action(alice, "exitsurf", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|c| c == "sv_airaccelerate 12"));
        assert!(!t.run(|_| world::active()));
        assert!(!t.action(alice, "exitsurf", &[]).ok);
    }

    #[test]
    fn refuses_during_a_match() {
        let t = TestServer::start();
        t.mock_export("match", "state", |_: ()| "live".to_string());
        let out = t.console_action("surf", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("live"), "{}", out.message);
        t.mock_export("match", "state", |_: ()| "warmup".to_string());
        assert!(t.console_action("surf", &[]).ok);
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
        assert!(!t.run(|_| world::active()));
        assert!(t.server_commands().iter().any(|c| c == "sv_airaccelerate 12"));
        // Already off: still "off afterwards".
        assert!(t.run(|ctx| super::mode_stop(ctx, String::new()).unwrap()));
    }

    #[test]
    fn auto_start_on_surf_maps() {
        let t = TestServer::start();
        let bob = t.player("Bob");
        t.advance(4.0);
        assert!(!t.run(|_| world::active()), "de_dust2 is not a surf map");
        t.change_map("surf_beginner");
        t.advance(4.0);
        assert!(t.run(|_| world::active()));
        assert!(t.printed_to(bob).iter().any(|l| l.contains("surf_beginner")), "{:?}", t.printed_to(bob));
        t.change_map("de_mirage");
        t.advance(4.0);
        assert!(!t.run(|_| world::active()));
        // Off in the settings: nothing happens by itself.
        t.set_convar("crs_surf_auto_start", "0");
        t.change_map("surf_kitsune");
        t.advance(4.0);
        assert!(!t.run(|_| world::active()));
    }

    #[test]
    fn players_actions_need_the_mode() {
        let t = TestServer::start();
        let p = t.player("Carol");
        let out = t.action(p, "surfrestart", &[]);
        assert!(!out.ok);
        assert!(out.message.contains("!surf"), "{}", out.message);
        // Views work any time.
        assert!(t.action(p, "surftop", &[]).ok);
        assert!(t.action(p, "surfwr", &[]).ok);
        assert!(!t.action(p, "surftop", &["nonsense"]).ok);
        let out = t.action(p, "surfhud", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.run(|_| p.data().get::<bool>(hud::K_HIDDEN)) == Some(true));
    }

    /// A run through the timer, the records and the announcements, with the
    /// zone events fed directly (the fake server has no entities).
    #[test]
    fn finishing_sets_records() {
        let t = TestServer::start();
        let (ann, bea) = (t.player("Ann"), t.player("Bea"));
        t.console_action("surf", &[]);
        let feed = |p: Player, ev: timer::run::ZoneEvent| t.run(|ctx| runs::zone_event(ctx, p, ev));
        use timer::run::ZoneEvent::{Enter, Leave};
        use timer::zones::ZoneKind;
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
        let top = t.run(|ctx| records::load(&ctx.store(), &ctx.map_name(), Track::Main));
        assert_eq!(top.times.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Bea", "Ann"]);
        let view = t.action(ann, "surftop", &[]);
        assert!(view.ok);
        let wr = t.action(ann, "surfwr", &[]);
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
        use timer::run::ZoneEvent::{Enter, Leave};
        use timer::zones::ZoneKind;
        let feed = |ev| t.run(|ctx| runs::zone_event(ctx, ann, ev));
        feed(Enter(ZoneKind::Start(Track::Main)));
        feed(Leave(ZoneKind::Start(Track::Main)));
        t.advance(2.0);
        feed(Enter(ZoneKind::End(Track::Main)));
        let sid = ann.steamid().to_string();
        assert!(!t.action(ann, "deltime", &[&sid]).ok, "needs surf.records");
        assert!(t.console_action("deltime", &[&sid]).ok);
        assert!(!t.console_action("deltime", &[&sid]).ok, "already gone");
        assert!(t.run(|ctx| records::load(&ctx.store(), &ctx.map_name(), Track::Main)).times.is_empty());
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
