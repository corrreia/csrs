//! Bunny hop mode and movement tools for CS2.
//!
//! `!bhop` turns the server into a bhop server (cfg/bhop.cfg: no landing speed
//! loss, high air acceleration, no stamina, endless round), plus the settings
//! auto bhop, respawn on death and no fall damage; `!exitbhop` restores it
//! (cfg/bhop_exit.cfg). A speedometer (speed, take-off speed of the last jump,
//! best speed, hop streak) sits on the UI kit's status strip, or in centre text
//! for players without the kit; `!speed` turns it on or off per player. An
//! optional speed cap slows down anyone faster than it.
//!
//! It starts by itself on bhop maps (`auto_start`, `map_prefixes`) and ends
//! after them.
//!
//! Game modes: the start tile is in the shared "Game mode" folder and `!bhop`
//! is the `#[action(mode)]`: the core asks before stopping another running
//! mode and refuses while one is busy (a match being played). Exports
//! `mode_active`, `mode_busy` and `mode_stop` (`csrs::modes`).
//!
//! The speed maths, per-player numbers and the speed cap are
//! `csrs::timer::speed` / `csrs::timer::game`; the cfg files run through
//! `csrs::cfgfile`. `speedo.rs` only draws.
//!
//! Auto bhop is server-wide: CS2 reads `sv_autobunnyhopping` in the shared
//! movement code (server and client prediction) and has no per-player switch.
//!
//! Developed with inspiration from cs2kz-metamod (KZGlobalTeam), SharpTimer
//! (DEAFPS), MovementUnlocker (Source2ZE) and MatchZy (shobhit-pathak); see
//! README.md, "Inspired by / credits". No code was copied from them.

use csrs::modes::{self, OnMap};
use csrs::prelude::*;
use csrs::timer::{game, speed};
use std::collections::HashMap;

mod config;
mod speedo;
mod ui;

plugin! {
    name: "Bhop",
    author: "csrs",
    description: "Bunny hop mode: auto bhop, speedometer, speed cap, respawn, no fall damage",
    chat_prefix: "{lime}[Bhop]{default}",
}

permissions! {
    "bhop.toggle" => { default: op, description: "Start and stop bhop mode and change its settings (!bhop, !exitbhop, !speedcap...)" },
    "bhop.use" => { default: true, description: "Use the speedometer and the bhop window (!speed, !speedreset, !bhopmenu)" },
}

/// Built-in copies of the cfg files, used if they were deleted.
const DEFAULT_ENTER: &str = include_str!("cfg/bhop.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/bhop_exit.cfg");

const K_SESSION: &str = "session";
/// Set while the mode is on because of the map (`auto_start`).
const K_BY_ITSELF: &str = "started_by_itself";
/// The speedometer update's timer, and its interval in ms.
const K_TIMER: &str = "speedo_timer";
const K_TIMER_MS: &str = "speedo_timer_ms";
/// Where builds before `K_TIMER` kept (timer id, interval in ms): a hot
/// reload from one of them still finds that timer.
const K_OLD_TIMER: &str = "tick_timer";

/// The mode's switches for this run: start from the settings, changed by
/// admins with !autobhop, !bhoprespawn, !nofall and !speedcap until it ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub auto_bhop: bool,
    pub respawn: bool,
    pub no_fall: bool,
    pub speed_cap: f32,
}

impl Session {
    pub fn from_settings(s: &config::Settings) -> Session {
        Session { auto_bhop: s.auto_bhop, respawn: s.respawn_on_death, no_fall: s.no_fall_damage, speed_cap: s.speed_cap.max(0.0) }
    }

    /// The console commands that apply it (after the enter cfg).
    pub fn commands(&self) -> Vec<String> {
        let b = |on: bool| if on { 1 } else { 0 };
        vec![
            format!("sv_autobunnyhopping {}", b(self.auto_bhop)),
            format!("mp_respawn_on_death_ct {}", b(self.respawn)),
            format!("mp_respawn_on_death_t {}", b(self.respawn)),
            format!("sv_falldamage_scale {}", b(!self.no_fall)),
        ]
    }
}

pub fn session(ctx: &Ctx) -> Session {
    ctx.kv().get(K_SESSION).unwrap_or_else(|| Session::from_settings(&config::get(ctx)))
}

fn set_session(ctx: &Ctx, s: &Session) {
    if let Err(e) = ctx.kv().set(K_SESSION, s) {
        warn!("bhop: saving the mode's switches: {}", e.message());
    }
    for c in s.commands() {
        ctx.server_command(c);
    }
    ui::BhopScreen::redraw_all(ctx);
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) {
    if let Some((id, _)) = ctx.kv().get::<(TimerId, u64)>(K_OLD_TIMER) {
        ctx.cancel(id);
        ctx.kv().remove(K_OLD_TIMER);
    }
    ensure_timer(ctx);
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) && leave(ctx) {
        ctx.announce("msg_off_unload", &[]);
    }
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, _changed: Vec<String>) {
    ensure_timer(ctx);
}

fn enter(ctx: &Ctx) {
    let cfg = config::get(ctx);
    let s = Session::from_settings(&cfg);
    modes::turn_on(ctx);
    csrs::cfgfile::remember(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    csrs::cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
    set_session(ctx, &s);
    ensure_timer(ctx);
}

/// Leaves bhop mode (exit cfg). Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !modes::turn_off(ctx) {
        return false;
    }
    ctx.kv().remove(K_SESSION);
    ctx.kv().remove(K_BY_ITSELF);
    let cfg = config::get(ctx);
    csrs::cfgfile::leave(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    ui::BhopScreen::close_all(ctx);
    if !cfg.speedometer_outside_mode {
        for p in ctx.players().filter(|p| !p.is_bot()) {
            speedo::forget(p);
        }
    }
    ensure_timer(ctx);
    true
}

/// Runs the speedometer update while it is needed, at the configured rate.
fn ensure_timer(ctx: &Ctx) {
    let cfg = config::get(ctx);
    let want = (modes::is_on(ctx) || cfg.speedometer_outside_mode).then(|| cfg.update_interval_ms.max(50));
    let have = ctx.kept_timer(K_TIMER).and(ctx.kv().get::<u64>(K_TIMER_MS));
    if have == want {
        return;
    }
    ctx.cancel_kept_timer(K_TIMER);
    ctx.kv().remove(K_TIMER_MS);
    let Some(ms) = want else { return };
    match ctx.keep_timer(K_TIMER, ctx.schedule_every(Duration::from_millis(ms), "bhop_tick", &())) {
        Ok(_) => {
            if let Err(e) = ctx.kv().set(K_TIMER_MS, &ms) {
                warn!("bhop: speedometer interval: {}", e.message());
            }
        }
        Err(e) => warn!("bhop: speedometer timer: {}", e.message()),
    }
}

fn labels(ctx: &Ctx, p: Player) -> speedo::Labels {
    let t = |k: &str| ctx.t(Some(p), k, &[]);
    speedo::Labels {
        badge: t("speedo_badge"),
        speed: t("speedo_speed"),
        jump: t("speedo_jump"),
        max: t("speedo_max"),
        hops: t("speedo_hops"),
        center: t("speedo_center"),
    }
}

/// The periodic update: speed cap, then each speedometer.
#[handler]
fn bhop_tick(ctx: &mut Ctx) {
    let cfg = config::get(ctx);
    let on = modes::is_on(ctx);
    if !on && !cfg.speedometer_outside_mode {
        ensure_timer(ctx);
        return;
    }
    let cap = if on { session(ctx).speed_cap } else { 0.0 };
    let now = ctx.curtime();
    // Translations once per language per update.
    let mut by_lang: HashMap<String, speedo::Labels> = HashMap::new();
    for p in ctx.players() {
        if game::live_pawn(p).is_none() {
            if !p.is_bot() {
                speedo::hide(p);
            }
            continue;
        }
        if cap > 0.0 {
            game::enforce_cap(p, cap);
        }
        if p.is_bot() || !speed::enabled(p, cfg.speedometer_default) {
            continue;
        }
        let Some(r) = speed::sample(p, now, cfg.hop_chain_secs) else { continue };
        let l = by_lang.entry(p.language()).or_insert_with(|| labels(ctx, p));
        speedo::show(p, &r, l, ui::has_kit(ctx, p), now, cfg.center_resend_secs);
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn is_off(ctx: &Ctx) -> bool {
    !modes::is_on(ctx)
}

fn speedometer_available(ctx: &Ctx) -> bool {
    modes::is_on(ctx) || config::get(ctx).speedometer_outside_mode
}

/// Start bunny hop mode for everyone: auto bhop, air strafing, no stamina, speedometer.
#[action(mode, group = "bhop", permission = "bhop.toggle", image = "i-exojump", order = 1, when = "is_off",
         title = "Start bhop", confirm = "Start bunny hop mode for everyone?")]
fn bhop(ctx: &mut Ctx) -> Result<String> {
    if modes::is_on(ctx) {
        return Err(ctx.tr("err_already_active", &[]).into());
    }
    enter(ctx);
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "msg_on", &[("name", &by)]);
    ctx.announce("msg_help", &[]);
    Ok(ctx.tr("msg_on", &[("name", &by)]))
}

/// Leave bunny hop mode and restore the normal server settings.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-exit", order = 2, mode_stop, danger, when = "modes::is_on",
         title = "Exit bhop", confirm = "Turn bunny hop mode off for everyone?")]
fn exitbhop(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(ctx.tr("err_not_active", &[]).into());
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "msg_off", &[("name", &by)]);
    Ok(ctx.tr("msg_off", &[("name", &by)]))
}

/// Turn your speedometer on or off.
#[action(group = "bhop", permission = "bhop.use", image = "i-settings_sliders", order = 3, player_only,
         aliases = "speedo,speedometer", when = "speedometer_available", title = "Speedometer")]
fn speed(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    let p = ctx.caller().player_only();
    if !speedometer_available(ctx) {
        return Err(ctx.tr("err_not_active", &[]).into());
    }
    let cfg = config::get(ctx);
    let on = on.unwrap_or(!speed::enabled(p, cfg.speedometer_default));
    speedo::set_enabled(p, on);
    Ok(ctx.tr(if on { "msg_speedo_on" } else { "msg_speedo_off" }, &[]))
}

/// Forget your best speed, last jump and hop streak.
#[action(group = "bhop", permission = "bhop.use", image = "i-refresh", order = 4, player_only,
         aliases = "sr", when = "speedometer_available", title = "Reset best speed")]
fn speedreset(ctx: &mut Ctx) -> Result<String> {
    let p = ctx.caller().player_only();
    speedo::reset(p);
    Ok(ctx.tr("msg_speedo_reset", &[]))
}

/// Changes one switch of the running mode and tells everyone.
fn switch(ctx: &Ctx, key: &str, on: Option<bool>, get: fn(&Session) -> bool, set: fn(&mut Session, bool)) -> Result<String> {
    modes::require_on(ctx, || ctx.tr("err_not_active", &[]))?;
    let mut s = session(ctx);
    let on = on.unwrap_or(!get(&s));
    set(&mut s, on);
    set_session(ctx, &s);
    let state = ctx.tr(if on { "ui_on" } else { "ui_off" }, &[]);
    let by = ctx.caller().name();
    ctx.announce_with(ctx.caller().player(), |p| {
        let state = ctx.t(Some(p), if on { "ui_on" } else { "ui_off" }, &[]);
        ctx.t(Some(p), key, &[("name", &by), ("state", &state)])
    });
    Ok(ctx.tr(key, &[("name", &by), ("state", &state)]))
}

/// Turn auto bunny hopping (hold jump) on or off for everyone.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-exojump", order = 5, when = "modes::is_on", title = "Auto bhop")]
fn autobhop(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    switch(ctx, "msg_autobhop", on, |s| s.auto_bhop, |s, v| s.auto_bhop = v)
}

/// Turn respawning right after death on or off.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-refresh", order = 6, when = "modes::is_on", title = "Respawn on death")]
fn bhoprespawn(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    switch(ctx, "msg_respawn", on, |s| s.respawn, |s, v| s.respawn = v)
}

/// Turn fall damage off or on again.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-settings", order = 7, when = "modes::is_on", title = "No fall damage")]
fn nofall(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    switch(ctx, "msg_nofall", on, |s| s.no_fall, |s, v| s.no_fall = v)
}

/// Cap everyone's horizontal speed (0 = no cap).
#[action(group = "bhop", permission = "bhop.toggle", image = "i-settings_sliders", order = 8, when = "modes::is_on", title = "Speed cap")]
fn speedcap(ctx: &mut Ctx, #[param(title = "Units per second", presets_from = "crate::ui::cap_presets", min = 0, max = 100000)] cap: u32) -> Result<String> {
    modes::require_on(ctx, || ctx.tr("err_not_active", &[]))?;
    let mut s = session(ctx);
    s.speed_cap = cap as f32;
    set_session(ctx, &s);
    let by = ctx.caller().name();
    let key = if cap == 0 { "msg_cap_off" } else { "msg_cap" };
    let cap = cap.to_string();
    ctx.announce_except(ctx.caller().player(), key, &[("name", &by), ("cap", &cap)]);
    Ok(ctx.tr(key, &[("name", &by), ("cap", &cap)]))
}

/// Open or close the bhop window (speedometer, and the mode's switches for admins).
#[action(group = "bhop", permission = "bhop.use", image = "i-menu", order = 9, player_only, aliases = "bm",
         hidden = "ui,api", title = "Bhop window")]
fn bhopmenu(ctx: &mut Ctx) -> Result<String> {
    let p = modes::player(ctx, || ctx.tr("err_not_active", &[]))?;
    if !ui::has_kit(ctx, p) {
        return Ok(ctx.tr("msg_help", &[]));
    }
    ui::BhopScreen::toggle(ctx, p);
    Ok(String::new())
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn on_jump(ctx: &mut Ctx, ev: events::EventPlayerJump) -> Result<()> {
    let Some(p) = ev.userid() else { return Ok(()) };
    let on = modes::is_on(ctx);
    if !on && !config::get(ctx).speedometer_outside_mode {
        return Ok(());
    }
    if !p.is_bot() {
        if let Some(v) = game::velocity(p) {
            speed::on_jump(p, speed::horizontal(v), ctx.curtime(), config::get(ctx).hop_chain_secs);
        }
    }
    // Cap right after the take-off (a frame later, outside the movement code).
    if on && session(ctx).speed_cap > 0.0 {
        ctx.schedule_in(Duration::from_millis(1), "bhop_cap", &p.slot)?;
    }
    Ok(())
}

#[handler]
fn bhop_cap(ctx: &mut Ctx, slot: i32) {
    let cap = session(ctx).speed_cap;
    if !modes::is_on(ctx) || cap <= 0.0 {
        return;
    }
    game::enforce_cap(Player::from_slot(slot), cap);
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    modes::map_ready(ctx, config::get(ctx).map_start_delay_secs, "bhop_map_check")
}

/// A few seconds into a map: bhop maps start the mode; it goes on over map
/// changes if someone started it, and ends after the bhop maps if it started itself.
#[handler]
fn bhop_map_check(ctx: &mut Ctx) {
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    let by_itself = ctx.kv().get::<bool>(K_BY_ITSELF).unwrap_or(false);
    match modes::on_map(ctx, cfg.is_bhop_map(&map), cfg.auto_start, cfg.keep_on_map_change && !by_itself) {
        OnMap::Nothing => {}
        OnMap::Start => {
            enter(ctx);
            if let Err(e) = ctx.kv().set(K_BY_ITSELF, &true) {
                warn!("bhop mode won't end with the bhop maps: {}", e.message());
            }
            ctx.announce("msg_on_auto", &[("map", &map)]);
        }
        OnMap::Reapply if by_itself || cfg.auto_start || cfg.keep_on_map_change => {
            // Keep the admins' switches of this run.
            let s = session(ctx);
            csrs::cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
            set_session(ctx, &s);
            ctx.announce("msg_still_on", &[]);
        }
        // Started by someone, and it isn't kept across maps.
        OnMap::Reapply => {
            leave(ctx);
        }
        OnMap::Leave => {
            leave(ctx);
            ctx.announce("msg_off_map", &[("map", &map)]);
        }
    }
}

// ---------------------------------------------------------------------------
// Exports (the game-mode convention, see csrs::modes)
// ---------------------------------------------------------------------------

/// `bhop::mode_maps(()) -> Vec<ModeMap>`: the bhop maps on the server.
#[export]
fn mode_maps(ctx: &mut Ctx, _req: ()) -> Result<Vec<modes::ModeMap>> {
    let cfg = config::get(ctx);
    Ok(modes::maps(ctx, |map| cfg.is_bhop_map(map)))
}

/// `bhop::mode_active(()) -> bool`: is bhop mode on?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// `bhop::mode_busy(()) -> bool`: only with `protect_mode` on (free roam
/// loses nothing when it ends).
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx) && config::get(ctx).protect_mode)
}

/// `bhop::mode_stop(reason) -> bool`: another mode is starting; ends bhop
/// mode unless it is protected. True if bhop mode is off afterwards.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(modes::stop(ctx, config::get(ctx).protect_mode, |ctx| _ = leave(ctx), "msg_off_reason", &reason))
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    fn started(t: &TestServer) -> csrs::Player {
        let admin = t.player("Admin");
        t.op(admin);
        assert!(t.action(admin, "bhop", &[]).ok);
        admin
    }

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = csrs::testing::lang::sources(&t);
        // Not "speedo_" alone: the player data key "speedo_shown" starts so too.
        let prefixes = ["msg_", "err_", "ui_", "hub_", "speedo_badge", "speedo_speed", "speedo_jump", "speedo_max", "speedo_hops", "speedo_center"];
        csrs::testing::lang::check(&t, &sources, &prefixes);
    }

    /// Everything the mode turns on (the enter cfg and the switches) is turned off again on exit.
    #[test]
    fn exit_cfg_undoes_the_mode() {
        let exit = csrs::cfgfile::parse(super::DEFAULT_EXIT);
        let all_on = super::Session { auto_bhop: true, respawn: true, no_fall: true, speed_cap: 0.0 };
        for c in all_on.commands() {
            let name = c.split(' ').next().unwrap();
            assert!(exit.iter().any(|l| l.starts_with(&format!("{name} "))), "exit cfg doesn't reset {name}");
        }
        assert_eq!(csrs::cfgfile::not_restored(&[super::DEFAULT_ENTER], super::DEFAULT_EXIT, &["mp_restartgame"]), Vec::<String>::new());
    }

    #[test]
    fn start_and_stop() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert!(!t.action(alice, "bhop", &[]).ok, "needs bhop.toggle");
        let admin = started(&t);
        let cmds = t.server_commands();
        for c in ["sv_enablebunnyhopping 1", "sv_airaccelerate 150", "sv_autobunnyhopping 1", "mp_respawn_on_death_t 1", "sv_falldamage_scale 0"] {
            assert!(cmds.iter().any(|l| l == c), "missing {c} in {cmds:?}");
        }
        assert!(t.printed_to(alice).iter().any(|l| l.contains("Admin started bunny hop mode")));
        assert!(!t.action(admin, "bhop", &[]).ok, "already on");
        let out = t.action(admin, "exitbhop", &[]);
        assert!(out.ok, "{}", out.message);
        assert!(t.server_commands().iter().any(|l| l == "sv_autobunnyhopping 0"));
        assert!(!t.action(admin, "exitbhop", &[]).ok, "already off");
    }

    #[test]
    fn settings_decide_the_switches() {
        let t = TestServer::start();
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "auto_bhop"), "0");
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "respawn_on_death"), "0");
        started(&t);
        let cmds = t.server_commands();
        assert!(cmds.iter().any(|l| l == "sv_autobunnyhopping 0"), "{cmds:?}");
        assert!(cmds.iter().any(|l| l == "mp_respawn_on_death_ct 0"), "{cmds:?}");
    }

    /// Another mode being played (a match) refuses `!bhop`, typed or from the menu.
    #[test]
    fn start_waits_for_a_busy_mode() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        t.op(alice);
        t.mock_export("match", csrs::modes::ACTIVE, |_: ()| true);
        t.mock_export("match", csrs::modes::BUSY, |_: ()| true);
        assert!(!t.action(alice, "bhop", &[]).ok);
        t.chat(alice, "!bhop");
        assert!(!t.run(|ctx| super::mode_active(ctx, ()).unwrap()));
        t.mock_export("match", csrs::modes::ACTIVE, |_: ()| false);
        t.mock_export("match", csrs::modes::BUSY, |_: ()| false);
        started(&t);
        assert!(t.run(|ctx| super::mode_active(ctx, ()).unwrap()));
    }

    #[test]
    fn admin_switches() {
        let t = TestServer::start();
        let admin = t.player("Admin");
        t.op(admin);
        assert!(!t.action(admin, "autobhop", &[]).ok, "only while bhop mode is on");
        t.action(admin, "bhop", &[]);
        let out = t.action(admin, "autobhop", &[]);
        assert!(out.ok && out.message.contains("off"), "{}", out.message);
        assert_eq!(t.server_commands().last().map(String::as_str), Some("sv_falldamage_scale 0"));
        assert!(t.server_commands().iter().rev().take(4).any(|l| l == "sv_autobunnyhopping 0"));
        assert!(t.action(admin, "nofall", &["off"]).ok);
        assert_eq!(t.server_commands().last().map(String::as_str), Some("sv_falldamage_scale 1"));
        assert!(t.action(admin, "speedcap", &["600"]).ok);
        assert_eq!(t.run(|ctx| super::session(ctx).speed_cap), 600.0);
        let bob = t.player("Bob");
        assert!(!t.action(bob, "speedcap", &["0"]).ok, "players can't");
    }

    #[test]
    fn speedometer_toggle() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert!(!t.action(alice, "speed", &[]).ok, "bhop mode is off");
        started(&t);
        let out = t.action(alice, "speed", &[]);
        assert!(out.ok && out.message.contains("off"), "on by default: {}", out.message);
        assert!(t.action(alice, "speed", &[]).message.contains("on"));
        assert!(t.action(alice, "speed", &["off"]).message.contains("off"));
        assert!(t.action(alice, "speedreset", &[]).ok);
        // The update runs without a game (no pawns): nothing breaks.
        t.advance(1.0);
    }

    #[test]
    fn speedometer_outside_mode() {
        let t = TestServer::start();
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "speedometer_outside_mode"), "1");
        t.advance(0.5);
        let alice = t.player("Alice");
        assert!(t.action(alice, "speed", &[]).ok);
    }

    /// The speedometer timer runs at the interval the settings say, and the
    /// one an older build kept (under another key) is stopped on load.
    #[test]
    fn speedometer_timer_follows_the_settings() {
        let t = TestServer::start();
        let kept = || t.run(|ctx| (ctx.kept_timer(super::K_TIMER), ctx.kv().get::<u64>(super::K_TIMER_MS)));
        assert_eq!(kept(), (None, None), "off, and no speedometer outside the mode");
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "speedometer_outside_mode"), "1");
        t.advance(0.5);
        let (first, ms) = kept();
        assert_eq!(ms, Some(100));
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "update_interval_ms"), "200");
        t.advance(0.5);
        let (second, ms) = kept();
        assert!(second.is_some() && second != first);
        assert_eq!(ms, Some(200));
        let old = t.run(|ctx| {
            let id = ctx.schedule_every(std::time::Duration::from_secs(1), "bhop_tick", &()).unwrap();
            ctx.kv().set(super::K_OLD_TIMER, &(id, 100u64)).unwrap();
            super::loaded(ctx);
            ctx.kv().get::<(csrs::TimerId, u64)>(super::K_OLD_TIMER)
        });
        assert_eq!(old, None);
        assert_eq!(kept().0, second, "the current one is kept");
    }

    #[test]
    fn mode_convention() {
        let t = TestServer::start();
        assert!(!t.run(|ctx| super::mode_busy(ctx, ()).unwrap()));
        assert!(t.run(|ctx| super::mode_stop(ctx, "test".into()).unwrap()), "off already");
        let admin = started(&t);
        assert!(!t.run(|ctx| super::mode_busy(ctx, ()).unwrap()), "free roam is never busy by default");
        assert!(t.run(|ctx| super::mode_stop(ctx, "retakes starting".into()).unwrap()));
        assert!(!t.run(|ctx| csrs::modes::is_on(ctx)));
        assert!(t.printed_to(admin).iter().any(|l| l.contains("retakes starting")));
        // Protected: other modes can't replace it.
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "protect_mode"), "1");
        t.action(admin, "bhop", &[]);
        assert!(t.run(|ctx| super::mode_busy(ctx, ()).unwrap()));
        assert!(!t.run(|ctx| super::mode_stop(ctx, "x".into()).unwrap()));
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)));
    }

    #[test]
    fn map_change_reapplies() {
        let t = TestServer::start();
        started(&t);
        let before = t.server_commands().len();
        t.change_map("bhop_arcane");
        t.advance(4.0);
        let after = t.server_commands();
        assert!(after[before..].iter().any(|l| l == "sv_enablebunnyhopping 1"), "{:?}", &after[before..]);
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)));
    }

    /// Bhop maps start the mode, the next other map ends it.
    #[test]
    fn starts_and_ends_with_the_bhop_maps() {
        let t = TestServer::start();
        let on = || t.run(|ctx| csrs::modes::is_on(ctx));
        t.change_map("bhop_arcane");
        t.advance(4.0);
        assert!(on());
        t.change_map("bhop_eazy");
        t.advance(4.0);
        assert!(on());
        t.change_map("de_dust2");
        t.advance(4.0);
        assert!(!on());
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "auto_start"), "0");
        t.change_map("bhop_arcane");
        t.advance(4.0);
        assert!(!on());
    }

    /// One someone started goes on over any map while `keep_on_map_change` is on.
    #[test]
    fn started_by_hand_it_follows_the_setting() {
        let t = TestServer::start();
        started(&t);
        let on = || t.run(|ctx| csrs::modes::is_on(ctx));
        t.change_map("de_dust2");
        t.advance(4.0);
        assert!(on());
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "keep_on_map_change"), "0");
        t.change_map("de_mirage");
        t.advance(4.0);
        assert!(!on());
    }
}
