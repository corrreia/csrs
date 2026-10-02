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
//! Game modes: the start tile is in the shared "Game mode" folder, and
//! starting replaces any idle mode (`csrs::modes::take_over`), never a match
//! in progress. Exports `mode_busy`, `mode_stop` and `is_active`.
//!
//! Auto bhop is server-wide: CS2 reads `sv_autobunnyhopping` in the shared
//! movement code (server and client prediction) and has no per-player switch.
//!
//! Developed with inspiration from cs2kz-metamod (KZGlobalTeam), SharpTimer
//! (DEAFPS), MovementUnlocker (Source2ZE) and MatchZy (shobhit-pathak); see
//! README.md, "Inspired by / credits". No code was copied from them.

use csrs::prelude::*;
use std::collections::HashMap;

mod cfgfile;
mod config;
mod speedo;
mod ui;

plugin! {
    name: "Bhop",
    author: "csrs",
    description: "Bunny hop mode: auto bhop, speedometer, speed cap, respawn, no fall damage",
}

permissions! {
    "bhop.toggle" => { default: op, description: "Start and stop bhop mode and change its settings (!bhop, !exitbhop, !speedcap...)" },
    "bhop.use" => { default: true, description: "Use the speedometer and the bhop window (!speed, !speedreset, !bhopmenu)" },
}

/// Built-in copies of the cfg files, used if they were deleted.
const DEFAULT_ENTER: &str = include_str!("cfg/bhop.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/bhop_exit.cfg");

/// States of the match plugin in which bhop mode can't start (a match is being played).
const MATCH_IN_PROGRESS: &[&str] = &["knife", "side_choice", "live", "paused"];

const K_ACTIVE: &str = "active";
const K_SESSION: &str = "session";
/// (timer id, interval in ms) of the speedometer update.
const K_TIMER: &str = "tick_timer";
const K_REAPPLY: &str = "reapply_timer";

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

pub fn active(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false)
}

pub fn session(ctx: &Ctx) -> Session {
    ctx.kv().get(K_SESSION).unwrap_or_else(|| Session::from_settings(&config::get(ctx)))
}

fn set_session(ctx: &Ctx, s: &Session) {
    let _ = ctx.kv().set(K_SESSION, s);
    for c in s.commands() {
        ctx.server_command(c);
    }
    ui::redraw_all(ctx);
}

/// The match plugin's state when a match is being played (missing plugin = none).
pub fn match_in_progress(ctx: &Ctx) -> Option<String> {
    let state: Result<String> = ctx.call("match", "state", &());
    state.ok().filter(|s| MATCH_IN_PROGRESS.contains(&s.as_str()))
}

/// This plugin's key (its folder name in plugins/).
fn my_key(ctx: &Ctx) -> String {
    ctx.plugin_dir().file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()).unwrap_or("bhop").to_string()
}

/// A plugin's display name, by key.
fn plugin_name(ctx: &Ctx, key: &str) -> String {
    ctx.plugins().into_iter().find(|p| p.key == key).map(|p| p.name).filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
}

/// Text in the language of whoever runs the current action.
fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Every human gets `key` in their own language, except `except`.
fn announce_except(ctx: &Ctx, except: Option<Player>, key: &str, args: &[(&str, &str)]) {
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != except) {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{lime}[Bhop]{default}");
    // Creates config.toml on first load.
    let _ = config::get(ctx);
    ensure_timer(ctx);
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload, not the server going away): restore the server.
    if !ctx.is_reload() && !ctx.is_shutdown() && leave(ctx) {
        announce_except(ctx, None, "msg_off_unload", &[]);
    }
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, _changed: Vec<String>) {
    ensure_timer(ctx);
}

fn enter(ctx: &Ctx) {
    let cfg = config::get(ctx);
    let s = Session::from_settings(&cfg);
    let _ = ctx.kv().set(K_ACTIVE, &true);
    cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
    set_session(ctx, &s);
    ensure_timer(ctx);
}

/// Leaves bhop mode (exit cfg). Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !active(ctx) {
        return false;
    }
    let _ = ctx.kv().set(K_ACTIVE, &false);
    ctx.kv().remove(K_SESSION);
    if let Some(id) = ctx.kv().get::<TimerId>(K_REAPPLY) {
        ctx.cancel(id);
        ctx.kv().remove(K_REAPPLY);
    }
    let cfg = config::get(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    ui::close_all(ctx);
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
    let want = (active(ctx) || cfg.speedometer_outside_mode).then(|| cfg.update_interval_ms.max(50));
    let have: Option<(TimerId, u64)> = ctx.kv().get(K_TIMER);
    if have.map(|h| h.1) == want {
        return;
    }
    if let Some((id, _)) = have {
        ctx.cancel(id);
        ctx.kv().remove(K_TIMER);
    }
    if let Some(ms) = want
        && let Ok(id) = ctx.schedule_every(Duration::from_millis(ms), "bhop_tick", &())
    {
        let _ = ctx.kv().set(K_TIMER, &(id, ms));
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
    let on = active(ctx);
    if !on && !cfg.speedometer_outside_mode {
        ensure_timer(ctx);
        return;
    }
    let cap = if on { session(ctx).speed_cap } else { 0.0 };
    let now = ctx.curtime();
    // Translations once per language per update.
    let mut by_lang: HashMap<String, speedo::Labels> = HashMap::new();
    for p in ctx.players() {
        let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else {
            if !p.is_bot() {
                speedo::hide(p);
            }
            continue;
        };
        if cap > 0.0 {
            speedo::enforce_cap(&pawn, cap);
        }
        if p.is_bot() || !speedo::enabled(p, cfg.speedometer_default) {
            continue;
        }
        let Some(r) = speedo::sample(p, now, cfg.hop_chain_secs) else { continue };
        let l = by_lang.entry(p.language()).or_insert_with(|| labels(ctx, p));
        speedo::show(p, &r, l, ui::has_kit(ctx, p), now, cfg.center_resend_secs);
    }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn is_on(ctx: &Ctx) -> bool {
    active(ctx)
}

fn is_off(ctx: &Ctx) -> bool {
    !active(ctx)
}

fn speedometer_available(ctx: &Ctx) -> bool {
    active(ctx) || config::get(ctx).speedometer_outside_mode
}

fn require_active(ctx: &Ctx) -> Result<()> {
    if active(ctx) { Ok(()) } else { Err(tr(ctx, "err_not_active", &[]).into()) }
}

/// Start bunny hop mode for everyone: auto bhop, air strafing, no stamina, speedometer.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-exojump", order = 1, when = "is_off",
         title = "Start bhop", confirm = "Start bunny hop mode for everyone?")]
fn bhop(ctx: &mut Ctx) -> Result<String> {
    if active(ctx) {
        return Err(tr(ctx, "err_already_active", &[]).into());
    }
    if let Some(state) = match_in_progress(ctx) {
        return Err(tr(ctx, "err_match_in_progress", &[("state", &state)]).into());
    }
    let me = my_key(ctx);
    if let Err(busy) = csrs::modes::take_over(ctx, &me, "bhop starting") {
        return Err(tr(ctx, "err_mode_busy", &[("mode", &plugin_name(ctx, &busy))]).into());
    }
    enter(ctx);
    let by = ctx.caller().name();
    announce_except(ctx, ctx.caller().player(), "msg_on", &[("name", &by)]);
    announce_except(ctx, None, "msg_help", &[]);
    Ok(tr(ctx, "msg_on", &[("name", &by)]))
}

/// Leave bunny hop mode and restore the normal server settings.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-exit", order = 2, danger, when = "is_on",
         title = "Exit bhop", confirm = "Turn bunny hop mode off for everyone?")]
fn exitbhop(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(tr(ctx, "err_not_active", &[]).into());
    }
    let by = ctx.caller().name();
    announce_except(ctx, ctx.caller().player(), "msg_off", &[("name", &by)]);
    Ok(tr(ctx, "msg_off", &[("name", &by)]))
}

/// Turn your speedometer on or off.
#[action(group = "bhop", permission = "bhop.use", image = "i-settings_sliders", order = 3, player_only,
         aliases = "speedo,speedometer", when = "speedometer_available", title = "Speedometer")]
fn speed(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "err_only_players", &[]).into()) };
    if !speedometer_available(ctx) {
        return Err(tr(ctx, "err_not_active", &[]).into());
    }
    let cfg = config::get(ctx);
    let on = on.unwrap_or(!speedo::enabled(p, cfg.speedometer_default));
    speedo::set_enabled(p, on);
    Ok(tr(ctx, if on { "msg_speedo_on" } else { "msg_speedo_off" }, &[]))
}

/// Forget your best speed, last jump and hop streak.
#[action(group = "bhop", permission = "bhop.use", image = "i-refresh", order = 4, player_only,
         aliases = "sr", when = "speedometer_available", title = "Reset best speed")]
fn speedreset(ctx: &mut Ctx) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "err_only_players", &[]).into()) };
    speedo::reset(p);
    Ok(tr(ctx, "msg_speedo_reset", &[]))
}

/// Changes one switch of the running mode and tells everyone.
fn switch(ctx: &Ctx, key: &str, on: Option<bool>, get: fn(&Session) -> bool, set: fn(&mut Session, bool)) -> Result<String> {
    require_active(ctx)?;
    let mut s = session(ctx);
    let on = on.unwrap_or(!get(&s));
    set(&mut s, on);
    set_session(ctx, &s);
    let state = tr(ctx, if on { "ui_on" } else { "ui_off" }, &[]);
    let by = ctx.caller().name();
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != ctx.caller().player()) {
        let state = ctx.t(Some(p), if on { "ui_on" } else { "ui_off" }, &[]);
        p.print_chat(ctx.t(Some(p), key, &[("name", &by), ("state", &state)]));
    }
    Ok(tr(ctx, key, &[("name", &by), ("state", &state)]))
}

/// Turn auto bunny hopping (hold jump) on or off for everyone.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-exojump", order = 5, when = "is_on", title = "Auto bhop")]
fn autobhop(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    switch(ctx, "msg_autobhop", on, |s| s.auto_bhop, |s, v| s.auto_bhop = v)
}

/// Turn respawning right after death on or off.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-refresh", order = 6, when = "is_on", title = "Respawn on death")]
fn bhoprespawn(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    switch(ctx, "msg_respawn", on, |s| s.respawn, |s, v| s.respawn = v)
}

/// Turn fall damage off or on again.
#[action(group = "bhop", permission = "bhop.toggle", image = "i-settings", order = 7, when = "is_on", title = "No fall damage")]
fn nofall(ctx: &mut Ctx, #[param(title = "On")] on: Option<bool>) -> Result<String> {
    switch(ctx, "msg_nofall", on, |s| s.no_fall, |s, v| s.no_fall = v)
}

/// Cap everyone's horizontal speed (0 = no cap).
#[action(group = "bhop", permission = "bhop.toggle", image = "i-settings_sliders", order = 8, when = "is_on", title = "Speed cap")]
fn speedcap(ctx: &mut Ctx, #[param(title = "Units per second", presets = "0,400,600,1000", min = 0, max = 100000)] cap: u32) -> Result<String> {
    require_active(ctx)?;
    let mut s = session(ctx);
    s.speed_cap = cap as f32;
    set_session(ctx, &s);
    let by = ctx.caller().name();
    let key = if cap == 0 { "msg_cap_off" } else { "msg_cap" };
    let cap = cap.to_string();
    announce_except(ctx, ctx.caller().player(), key, &[("name", &by), ("cap", &cap)]);
    Ok(tr(ctx, key, &[("name", &by), ("cap", &cap)]))
}

/// Open or close the bhop window (speedometer, and the mode's switches for admins).
#[action(group = "bhop", permission = "bhop.use", image = "i-menu", order = 9, player_only, aliases = "bm",
         hidden = "ui,api", title = "Bhop window")]
fn bhopmenu(ctx: &mut Ctx) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "err_only_players", &[]).into()) };
    require_active(ctx)?;
    if !ui::has_kit(ctx, p) {
        return Ok(tr(ctx, "msg_help", &[]));
    }
    ui::open(ctx, p);
    Ok(String::new())
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn on_jump(ctx: &mut Ctx, ev: events::EventPlayerJump) -> Result<()> {
    let Some(p) = ev.userid() else { return Ok(()) };
    let on = active(ctx);
    if !on && !config::get(ctx).speedometer_outside_mode {
        return Ok(());
    }
    if !p.is_bot() {
        if let Some(v) = p.pawn().and_then(|pw| pw.velocity()) {
            speedo::on_jump(p, speedo::horizontal(v), ctx.curtime(), config::get(ctx).hop_chain_secs);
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
    if !active(ctx) || cap <= 0.0 {
        return;
    }
    if let Some(pawn) = Player::from_slot(slot).pawn().filter(|pw| pw.is_alive()) {
        speedo::enforce_cap(&pawn, cap);
    }
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    if !active(ctx) {
        return Ok(());
    }
    if config::get(ctx).keep_on_map_change {
        // After the map's own configs (gamemode cfg etc.) have run.
        let id = ctx.schedule_in(Duration::from_secs(3), "bhop_reapply", &())?;
        ctx.kv().set(K_REAPPLY, &id)?;
    } else {
        leave(ctx);
    }
    Ok(())
}

#[handler]
fn bhop_reapply(ctx: &mut Ctx) {
    ctx.kv().remove(K_REAPPLY);
    if active(ctx) {
        // Keep the admins' switches of this run.
        let s = session(ctx);
        let cfg = config::get(ctx);
        cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
        set_session(ctx, &s);
        announce_except(ctx, None, "msg_still_on", &[]);
    }
}

// ---------------------------------------------------------------------------
// Exports (the game-mode convention, see csrs::modes)
// ---------------------------------------------------------------------------

/// `bhop::mode_busy(()) -> bool`: only with `protect_mode` on (free roam
/// loses nothing when it ends).
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(active(ctx) && config::get(ctx).protect_mode)
}

/// `bhop::mode_stop(reason) -> bool`: another mode is starting; ends bhop
/// mode unless it is protected. True if bhop mode is off afterwards.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    if !active(ctx) {
        return Ok(true);
    }
    if config::get(ctx).protect_mode {
        return Ok(false);
    }
    leave(ctx);
    let reason = reason.trim();
    if reason.is_empty() {
        announce_except(ctx, None, "msg_off_other", &[]);
    } else {
        announce_except(ctx, None, "msg_off_reason", &[("reason", reason)]);
    }
    Ok(true)
}

/// `bhop::is_active(()) -> bool`
#[export]
fn is_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(active(ctx))
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;
    use std::collections::BTreeSet;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");
    const SOURCES: [&str; 4] = [include_str!("plugin.rs"), include_str!("ui.rs"), include_str!("speedo.rs"), include_str!("config.rs")];

    /// `key = "value"` lines (keys may be quoted: `"action.bhop" = ...`).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                if k.contains('.') {
                    assert!(k.starts_with('"') && k.ends_with('"'), "dotted keys must be quoted: {l}");
                }
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn keys(text: &str) -> BTreeSet<String> {
        entries(text).into_iter().map(|e| e.0).collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 12] = ["default", "white", "red", "green", "blue", "gold", "olive", "lime", "grey", "lightred", "lightblue", "yellow"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    fn started(t: &TestServer) -> csrs::Player {
        let admin = t.player("Admin");
        t.op(admin);
        assert!(t.action(admin, "bhop", &[]).ok);
        admin
    }

    #[test]
    fn translations_match() {
        let (en, pt) = (entries(EN), entries(PT));
        assert_eq!(keys(EN), keys(PT));
        assert_eq!(keys(EN).len(), en.len(), "duplicate keys (en)");
        assert_eq!(keys(PT).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
    }

    /// Every message key the code uses exists in English.
    #[test]
    fn keys_used_exist() {
        let en = keys(EN);
        let prefixes = ["msg_", "err_", "ui_", "hub_", "speedo_"];
        // Literals that look like keys but aren't (player data keys).
        let not_keys = ["speedo_on", "speedo_stats", "speedo_shown"];
        let mut missing = BTreeSet::new();
        for src in SOURCES {
            for lit in src.split('"').skip(1).step_by(2) {
                let looks_like_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if looks_like_key && !en.contains(lit) && !not_keys.contains(&lit) {
                    missing.insert(lit.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// Every action has a translated title, summary, confirmation, parameters and group.
    #[test]
    fn actions_translated() {
        let (en, pt) = (keys(EN), keys(PT));
        let src = include_str!("plugin.rs");
        let mut n = 0;
        for part in src.split("\n#[action(").skip(1) {
            let attr = &part[..part.find(")]\n").unwrap()];
            let sig = &part[part.find("\nfn ").unwrap() + 4..];
            let name = &sig[..sig.find('(').unwrap()];
            let mut want = vec![format!("action.{name}"), format!("action.{name}.summary")];
            if attr.contains("confirm =") {
                want.push(format!("action.{name}.confirm"));
            }
            if let Some(g) = attr.split("group = \"").nth(1).and_then(|r| r.split('"').next()) {
                want.push(format!("group.{g}"));
            }
            let params = &sig[sig.find('(').unwrap() + 1..sig.find(") ->").unwrap()];
            // Parameters: split at top-level commas (not inside `#[param(...)]`), after `ctx`.
            let (mut depth, mut quoted, mut cur, mut list) = (0i32, false, String::new(), Vec::new());
            for c in params.chars() {
                match c {
                    '"' => quoted = !quoted,
                    '(' | '[' | '<' if !quoted => depth += 1,
                    ')' | ']' | '>' if !quoted => depth -= 1,
                    ',' if !quoted && depth == 0 => {
                        list.push(std::mem::take(&mut cur));
                        continue;
                    }
                    _ => {}
                }
                cur.push(c);
            }
            list.push(cur);
            for p in list.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).skip(1) {
                let p = p.rsplit(']').next().unwrap().trim();
                want.push(format!("action.{name}.{}", p.split(':').next().unwrap().trim()));
            }
            for k in want {
                assert!(en.contains(&k) && pt.contains(&k), "missing translation {k}");
            }
            n += 1;
        }
        assert_eq!(n, csrs::__private::ACTIONS.len(), "every action found in the source");
    }

    #[test]
    fn builtin_cfgs_parse() {
        let enter = super::cfgfile::parse(super::DEFAULT_ENTER);
        assert!(enter.iter().any(|l| l == "sv_enablebunnyhopping 1"));
        assert!(enter.iter().any(|l| l == "sv_staminajumpcost 0"));
        let exit = super::cfgfile::parse(super::DEFAULT_EXIT);
        // Everything the mode turns on is turned off again on exit.
        let all_on = super::Session { auto_bhop: true, respawn: true, no_fall: true, speed_cap: 0.0 };
        for c in all_on.commands() {
            let name = c.split(' ').next().unwrap();
            assert!(exit.iter().any(|l| l.starts_with(&format!("{name} "))), "exit cfg doesn't reset {name}");
        }
        for l in &enter {
            let name = l.split(' ').next().unwrap();
            if !["mp_warmup_end", "mp_restartgame"].contains(&name) {
                assert!(exit.iter().any(|e| e.split(' ').next() == Some(name)), "exit cfg doesn't reset {name}");
            }
        }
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
        t.set_convar("crs_bhop_auto_bhop", "0");
        t.set_convar("crs_bhop_respawn_on_death", "0");
        started(&t);
        let cmds = t.server_commands();
        assert!(cmds.iter().any(|l| l == "sv_autobunnyhopping 0"), "{cmds:?}");
        assert!(cmds.iter().any(|l| l == "mp_respawn_on_death_ct 0"), "{cmds:?}");
    }

    #[test]
    fn no_bhop_during_a_match() {
        let t = TestServer::start();
        t.mock_export("match", "state", |_: ()| "live".to_string());
        let admin = t.player("Admin");
        t.op(admin);
        let out = t.action(admin, "bhop", &[]);
        assert!(!out.ok && out.message.contains("live"), "{}", out.message);
        t.mock_export("match", "state", |_: ()| "warmup".to_string());
        assert!(t.action(admin, "bhop", &[]).ok);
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
        t.set_convar("crs_bhop_speedometer_outside_mode", "1");
        t.advance(0.5);
        let alice = t.player("Alice");
        assert!(t.action(alice, "speed", &[]).ok);
    }

    #[test]
    fn mode_convention() {
        let t = TestServer::start();
        assert!(!t.run(|ctx| super::mode_busy(ctx, ()).unwrap()));
        assert!(t.run(|ctx| super::mode_stop(ctx, "test".into()).unwrap()), "off already");
        let admin = started(&t);
        assert!(!t.run(|ctx| super::mode_busy(ctx, ()).unwrap()), "free roam is never busy by default");
        assert!(t.run(|ctx| super::mode_stop(ctx, "retakes starting".into()).unwrap()));
        assert!(!t.run(|ctx| super::active(ctx)));
        assert!(t.printed_to(admin).iter().any(|l| l.contains("retakes starting")));
        // Protected: other modes can't replace it.
        t.set_convar("crs_bhop_protect_mode", "1");
        t.action(admin, "bhop", &[]);
        assert!(t.run(|ctx| super::mode_busy(ctx, ()).unwrap()));
        assert!(!t.run(|ctx| super::mode_stop(ctx, "x".into()).unwrap()));
        assert!(t.run(|ctx| super::active(ctx)));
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
        assert!(t.run(|ctx| super::active(ctx)));
    }
}
