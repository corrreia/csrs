//! Deathmatch for CS2: free-for-all or team deathmatch with instant respawns,
//! spawn protection, random spawn points away from enemies (the map's own
//! spawns, or custom ones per map with an in-game editor; the plugin ships
//! spawn points for some maps in `spawns/`), a remembered
//! primary + secondary choice per player, rewards for kills and a session
//! scoreboard with kill streaks. Presets (normal, headshot only, pistols,
//! rifles, random weapons) can rotate on a timer.
//!
//! Developed with inspiration from "Deathmatch" for CS:GO by Maxximou5
//! (<https://github.com/Maxximou5/csgo-deathmatch>, GPL-3.0) and
//! "CS2-Deathmatch" by NockyCZ (<https://github.com/NockyCZ/CS2-Deathmatch>,
//! MIT). No code was copied from either; the bundled spawn points in
//! `spawns/` are converted from CS2-Deathmatch's (see spawns/SOURCES.md).
//!
//! A game mode (`csrs::modes`): `!dm` is its `#[action(mode)]` start and it
//! exports `mode_active`, `mode_busy` and `mode_stop`, so the core asks before
//! replacing another running mode and refuses while one is busy (a match).
//!
//! Weapons, spawn points and cfg files come from the SDK (`csrs::weapons`,
//! `csrs::spawns`, `csrs::cfgfile`); `stats` (session K/D, streaks) is ours.

use csrs::action::{Link, Row as ViewRow, View};
use csrs::cfgfile;
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::schema::{CBaseModelEntity, Color};
use csrs::spawns::{self, PickRule, Spot};
use csrs::weapons::{self, Prefs, Refill};

mod config;
mod editor;
mod rules;
mod stats;
mod ui;

use config::Settings;
use rules::{Mode, Preset};

plugin! {
    name: "Deathmatch",
    author: "csrs",
    description: "Deathmatch: free for all or teams, instant respawns, spawn protection, weapon choice, presets, kill streaks",
}

permissions! {
    "deathmatch.toggle" => { default: op, description: "Start and stop deathmatch, change its mode, preset and rotation, reset the scoreboard" },
    "deathmatch.use" => { default: true, description: "Choose weapons and see the scoreboard while deathmatch is on" },
    "deathmatch.spawns" => { default: op, description: "Edit the custom spawn points of a map" },
}

/// Namespace of the weapon choices in the store.
pub const NS: &str = "dm";

/// Built-in copies of the cfg files, run when an admin deleted one.
mod builtin {
    pub const ENTER: &str = include_str!("cfg/dm.cfg");
    pub const EXIT: &str = include_str!("cfg/dm_exit.cfg");
    pub const FFA: &str = include_str!("cfg/ffa.cfg");
    pub const TEAM: &str = include_str!("cfg/team.cfg");
    pub const NORMAL: &str = include_str!("cfg/presets/normal.cfg");
    pub const HEADSHOT: &str = include_str!("cfg/presets/headshot.cfg");
    pub const PISTOLS: &str = include_str!("cfg/presets/pistols.cfg");
    pub const RIFLES: &str = include_str!("cfg/presets/rifles.cfg");
    pub const RANDOM: &str = include_str!("cfg/presets/random.cfg");
}

const K_ACTIVE: &str = "active";
const K_MODE: &str = "mode";
const K_PRESET: &str = "preset";
const K_STATS: &str = "stats";
const K_TICK: &str = "tick_timer";
const K_TICKS: &str = "ticks";
const K_ROT_MIN: &str = "rotation_minutes";
const K_ROT_AT: &str = "rotation_at";
const K_ROT_WARNED: &str = "rotation_warned";
pub const K_CUSTOM: &str = "custom_spawns";
const K_MAP_SPAWNS: &str = "map_spawns";
const P_LIFE: &str = "dm.life";
const P_PROT: &str = "dm.protected";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Settings, or the defaults if config.toml is broken.
pub fn settings(ctx: &Ctx) -> Settings {
    ctx.config::<Settings>().unwrap_or_else(|e| {
        warn!("deathmatch: bad config, using defaults: {}", e.message());
        Settings::default()
    })
}

pub fn active(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false)
}

pub fn inactive(ctx: &Ctx) -> bool {
    !active(ctx)
}

pub fn mode(ctx: &Ctx) -> Mode {
    ctx.kv().get(K_MODE).unwrap_or_default()
}

pub fn preset(ctx: &Ctx) -> Preset {
    ctx.kv().get(K_PRESET).unwrap_or_default()
}

/// Text in the caller's language.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// A chat line to one human.
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// A chat line to every human but `except`, with arguments made per player
/// (translated names).
pub fn announce_with(ctx: &Ctx, except: Option<Player>, key: &str, args: impl Fn(Player) -> Vec<(&'static str, String)>) {
    for p in ctx.players().filter(|p| !p.is_bot() && Some(*p) != except) {
        let a = args(p);
        let refs: Vec<(&str, &str)> = a.iter().map(|(k, v)| (*k, v.as_str())).collect();
        p.print_chat(ctx.t(Some(p), key, &refs));
    }
}

pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)]) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// A preset's name in `p`'s language.
pub fn preset_name(ctx: &Ctx, p: Option<Player>, preset: Preset) -> String {
    ctx.t(p, &preset.key(), &[])
}

pub fn mode_name(ctx: &Ctx, p: Option<Player>, mode: Mode) -> String {
    ctx.t(p, &mode.key(), &[])
}

/// This plugin's key (its folder name).
pub fn own_key(ctx: &Ctx) -> String {
    ctx.plugin_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "deathmatch".into())
}

fn playing(team: Team) -> bool {
    matches!(team, Team::CounterTerrorist | Team::Terrorist)
}

fn life(p: Player) -> u32 {
    p.data().get::<u32>(P_LIFE).unwrap_or(0)
}

/// Fails with "deathmatch is off" unless it is on.
pub fn require_active(ctx: &Ctx) -> std::result::Result<(), String> {
    if active(ctx) { Ok(()) } else { Err(tr(ctx, "not_active", &[])) }
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{red}[DM]{default}");
    let _ = settings(ctx);
    // The custom spawn cache survives hot reloads: read the files again.
    editor::forget(ctx);
    if active(ctx) {
        start_tick(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded: don't leave the server in deathmatch. Not at shutdown
    // (the game is going away; touching it crashes).
    if !ctx.is_reload() && !ctx.is_shutdown() && active(ctx) {
        leave(ctx);
        announce(ctx, "dm_off_unload", &[]);
    }
}

fn start_tick(ctx: &Ctx) {
    if ctx.kv().get::<TimerId>(K_TICK).is_some() {
        return;
    }
    if let Ok(id) = ctx.schedule_every(Duration::from_secs(1), "dm_tick", &()) {
        let _ = ctx.kv().set(K_TICK, &id);
    }
}

fn stop_tick(ctx: &Ctx) {
    if let Some(id) = ctx.kv().get::<TimerId>(K_TICK) {
        ctx.cancel(id);
        ctx.kv().remove(K_TICK);
    }
}

/// Runs the configs and resets what a fresh deathmatch needs.
fn enter(ctx: &Ctx) -> Result<()> {
    let s = settings(ctx);
    ctx.kv().set(K_ACTIVE, &true)?;
    let mode = Mode::parse(&s.default_mode).unwrap_or_default();
    let preset = Preset::parse(&s.default_preset).unwrap_or_default();
    ctx.kv().set(K_MODE, &mode)?;
    ctx.kv().set(K_PRESET, &preset)?;
    ctx.kv().set(K_ROT_MIN, &s.rotation_minutes)?;
    if s.reset_stats_on_start {
        stats::Session::default().save(ctx, K_STATS);
    }
    apply_all(ctx, &s);
    start_tick(ctx);
    ui::start(ctx);
    Ok(())
}

/// The enter cfg, then the mode's and the preset's, and fresh spawn caches.
fn apply_all(ctx: &Ctx, s: &Settings) {
    cfgfile::exec(ctx, &s.enter_cfg, builtin::ENTER);
    apply_mode(ctx, s, mode(ctx));
    apply_preset_cfg(ctx, s, preset(ctx));
    reset_rotation(ctx);
    ctx.kv().remove(K_MAP_SPAWNS);
    editor::cache_custom(ctx);
}

fn apply_mode(ctx: &Ctx, s: &Settings, m: Mode) {
    match m {
        Mode::Ffa => cfgfile::exec(ctx, &s.ffa_cfg, builtin::FFA),
        Mode::Team => cfgfile::exec(ctx, &s.team_cfg, builtin::TEAM),
    };
}

fn apply_preset_cfg(ctx: &Ctx, s: &Settings, p: Preset) {
    let builtin = match p {
        Preset::Normal => builtin::NORMAL,
        Preset::Headshot => builtin::HEADSHOT,
        Preset::Pistols => builtin::PISTOLS,
        Preset::Rifles => builtin::RIFLES,
        Preset::Random => builtin::RANDOM,
    };
    let path = format!("{}/{}.cfg", s.preset_cfg_dir.trim_end_matches('/'), p.name());
    cfgfile::exec(ctx, &path, builtin);
}

fn reset_rotation(ctx: &Ctx) {
    let mins = ctx.kv().get::<u32>(K_ROT_MIN).unwrap_or(0);
    // Game time: map changes restart the clock (and run apply_all again).
    let at = if mins > 0 { ctx.curtime() + mins as f32 * 60.0 } else { 0.0 };
    let _ = ctx.kv().set(K_ROT_AT, &at);
    let _ = ctx.kv().set(K_ROT_WARNED, &false);
}

/// Seconds until the next preset and the rotation's length (None without rotation).
pub fn rotation_left(ctx: &Ctx) -> Option<(u64, u64)> {
    let mins = ctx.kv().get::<u32>(K_ROT_MIN).unwrap_or(0);
    let at = ctx.kv().get::<f32>(K_ROT_AT).unwrap_or(0.0);
    (mins > 0 && at > 0.0).then(|| ((at - ctx.curtime()).max(0.0).ceil() as u64, mins as u64 * 60))
}

/// The preset after the current one in the rotation.
pub fn upcoming(ctx: &Ctx) -> Preset {
    rules::next_preset(&rules::parse_rotation(&settings(ctx).rotation), preset(ctx))
}

/// Leaves deathmatch. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !active(ctx) {
        return false;
    }
    let _ = ctx.kv().set(K_ACTIVE, &false);
    stop_tick(ctx);
    editor::MARKERS.hide(ctx);
    for p in ctx.players() {
        end_protection(ctx, p);
    }
    ui::stop(ctx);
    let s = settings(ctx);
    cfgfile::exec(ctx, &s.exit_cfg, builtin::EXIT);
    true
}

/// Switches the preset: its cfg, the rotation clock, everyone re-armed.
fn set_preset(ctx: &Ctx, p: Preset) {
    let s = settings(ctx);
    let _ = ctx.kv().set(K_PRESET, &p);
    apply_preset_cfg(ctx, &s, p);
    reset_rotation(ctx);
    announce_with(ctx, None, "preset_now", |q| vec![("preset", preset_name(ctx, Some(q), p))]);
    if s.rearm_on_preset_change {
        for q in ctx.players().filter(|q| q.is_alive() && playing(q.team())) {
            equip(ctx, q, &s);
        }
    }
    ui::render_all(ctx);
}

// ---------------------------------------------------------------------------
// Actions: the mode
// ---------------------------------------------------------------------------

/// Start deathmatch for everyone: respawns, weapon choice, no rounds. The
/// core asks before stopping another running mode and refuses during a match.
#[action(mode, group = "dm", permission = "deathmatch.toggle", image = "i-deathmatch", order = 1, title = "Start deathmatch", confirm = "Start deathmatch for everyone?", when = "crate::inactive")]
fn dm(ctx: &mut Ctx) -> Result<String> {
    if active(ctx) {
        return Err(tr(ctx, "already_active", &[]).into());
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    announce_with(ctx, ctx.caller().player(), "dm_on", |p| vec![("name", by.clone()), ("mode", mode_name(ctx, Some(p), mode(ctx))), ("preset", preset_name(ctx, Some(p), preset(ctx)))]);
    let me = ctx.caller().player();
    Ok(ctx.t(me, "dm_on", &[("name", &by), ("mode", &mode_name(ctx, me, mode(ctx))), ("preset", &preset_name(ctx, me, preset(ctx)))]))
}

/// End deathmatch and restore the normal server settings.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-exit", order = 2, danger, title = "Stop deathmatch", confirm = "Turn deathmatch off for everyone?", when = "crate::active")]
fn dmstop(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(tr(ctx, "not_active", &[]).into());
    }
    let by = ctx.caller().name();
    announce_with(ctx, ctx.caller().player(), "dm_off", |_| vec![("name", by.clone())]);
    Ok(tr(ctx, "dm_off", &[("name", &by)]))
}

/// Free for all (everyone is an enemy) or team deathmatch.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-settings", order = 3, title = "Mode", when = "crate::active")]
fn dmmode(ctx: &mut Ctx, #[param(title = "Mode", choices = "ffa,team")] mode: String) -> Result<String> {
    require_active(ctx)?;
    let m = Mode::parse(&mode).ok_or_else(|| tr(ctx, "mode_unknown", &[("mode", &mode)]))?;
    ctx.kv().set(K_MODE, &m)?;
    apply_mode(ctx, &settings(ctx), m);
    announce_with(ctx, ctx.caller().player(), "mode_now", |p| vec![("mode", mode_name(ctx, Some(p), m))]);
    ui::render_all(ctx);
    Ok(tr(ctx, "mode_now", &[("mode", &mode_name(ctx, ctx.caller().player(), m))]))
}

/// Switch the weapon preset now: normal, headshots only, pistols, rifles or random weapons.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-kill_headshot", order = 4, title = "Preset", when = "crate::active")]
fn dmpreset(ctx: &mut Ctx, #[param(title = "Preset", choices = "normal,headshot,pistols,rifles,random")] preset: String) -> Result<String> {
    require_active(ctx)?;
    let p = Preset::parse(&preset).ok_or_else(|| tr(ctx, "preset_unknown", &[("preset", &preset)]))?;
    set_preset(ctx, p);
    Ok(tr(ctx, "preset_now", &[("preset", &preset_name(ctx, ctx.caller().player(), p))]))
}

/// Go to the next preset of the rotation now.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-refresh", order = 5, title = "Next preset", when = "crate::active")]
fn dmnext(ctx: &mut Ctx) -> Result<String> {
    require_active(ctx)?;
    let p = upcoming(ctx);
    set_preset(ctx, p);
    Ok(tr(ctx, "preset_now", &[("preset", &preset_name(ctx, ctx.caller().player(), p))]))
}

/// Change presets every N minutes (0 = no rotation) until deathmatch ends.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-random", order = 6, title = "Rotation", when = "crate::active")]
fn dmrotation(ctx: &mut Ctx, #[param(title = "Minutes (0 = off)", presets = "0,5,10,15,30", min = 0, max = 600)] minutes: u32) -> Result<String> {
    require_active(ctx)?;
    ctx.kv().set(K_ROT_MIN, &minutes)?;
    reset_rotation(ctx);
    ui::render_all(ctx);
    if minutes == 0 {
        return Ok(tr(ctx, "rotation_off", &[]));
    }
    Ok(tr(ctx, "rotation_on", &[("minutes", &minutes.to_string())]))
}

/// Reset the session scoreboard.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-remove", order = 7, title = "Reset scoreboard", confirm = "Reset everyone's deathmatch stats?", danger, when = "crate::active")]
fn dmreset(ctx: &mut Ctx) -> Result<String> {
    stats::Session::default().save(ctx, K_STATS);
    ui::render_all(ctx);
    let by = ctx.caller().name();
    announce_with(ctx, ctx.caller().player(), "stats_reset", |_| vec![("name", by.clone())]);
    Ok(tr(ctx, "stats_reset", &[("name", &by)]))
}

/// Choose your primary and secondary weapon.
#[action(group = "player", permission = "deathmatch.use", image = "i-crosshair", order = 10, player_only, title = "Weapons", aliases = "weapons,dmguns,dmweapons", when = "crate::active")]
fn guns(ctx: &mut Ctx) -> Result<String> {
    let p = ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))?;
    require_active(ctx)?;
    ui::open_weapons(ctx, p);
    Ok(String::new())
}

/// This session's scoreboard: kills, deaths, headshots and best streaks.
#[view(group = "player", permission = "deathmatch.use", image = "i-stats", order = 11, title = "Scoreboard")]
fn dmstats(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    let session = stats::Session::load(ctx, K_STATS);
    let rows = session.top(usize::MAX).into_iter().enumerate().map(|(i, (_, s))| {
        ViewRow::new(format!("{}. {}", i + 1, s.name)).subtitle(ctx.t(
            who,
            "stats_row",
            &[("kills", &s.kills.to_string()), ("deaths", &s.deaths.to_string()), ("kd", &s.kd()), ("hs", &s.hs_percent().to_string()), ("best", &s.best_streak.to_string())],
        ))
    });
    View::new(ctx.t(who, "stats_title", &[])).rows(rows).empty(ctx.t(who, "stats_empty", &[]))
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

/// `mode_active(()) -> bool`: is deathmatch on?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(active(ctx))
}

/// `mode_busy(()) -> bool`: true only while running with `busy_while_running`.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(active(ctx) && settings(ctx).busy_while_running)
}

/// `mode_stop(reason) -> bool`: another mode is starting. Ends deathmatch;
/// true (it is off now).
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(stop_for(ctx, &reason))
}

/// Ends deathmatch for another mode, telling everyone why. True: it is off.
fn stop_for(ctx: &Ctx, reason: &str) -> bool {
    if leave(ctx) {
        announce(ctx, "dm_off_reason", &[("reason", reason.trim())]);
    }
    true
}

// ---------------------------------------------------------------------------
// The clock: rotation and the info panel
// ---------------------------------------------------------------------------

#[handler]
fn dm_tick(ctx: &mut Ctx) -> Result<()> {
    if !active(ctx) {
        stop_tick(ctx);
        return Ok(());
    }
    let s = settings(ctx);
    let n = ctx.kv().incr(K_TICKS)?;
    if let Some((left, _)) = rotation_left(ctx) {
        if left == 0 {
            set_preset(ctx, upcoming(ctx));
        } else if s.rotation_warning_secs > 0 && left <= s.rotation_warning_secs as u64 && !ctx.kv().get::<bool>(K_ROT_WARNED).unwrap_or(false) {
            ctx.kv().set(K_ROT_WARNED, &true)?;
            let next = upcoming(ctx);
            announce_with(ctx, None, "rotation_warning", |p| vec![("preset", preset_name(ctx, Some(p), next)), ("secs", left.to_string())]);
        }
    }
    if n as u64 % s.info_refresh_secs.max(1) as u64 == 0 {
        ui::render_all(ctx);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Spawning
// ---------------------------------------------------------------------------

/// The map's spawn entities, read once per map.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MapSpawns {
    map: String,
    dm: Vec<Spot>,
    ct: Vec<Spot>,
    t: Vec<Spot>,
}

fn map_spawns(ctx: &Ctx) -> MapSpawns {
    let map = ctx.map_name();
    if let Some(m) = ctx.kv().get::<MapSpawns>(K_MAP_SPAWNS).filter(|m| m.map == map && !(m.dm.is_empty() && m.ct.is_empty() && m.t.is_empty())) {
        return m;
    }
    let m = MapSpawns { map, dm: spawns::dm_spawns(ctx, false), ct: spawns::team_spawns(ctx, Team::CounterTerrorist, false), t: spawns::team_spawns(ctx, Team::Terrorist, false) };
    let _ = ctx.kv().set(K_MAP_SPAWNS, &m);
    m
}

/// Where someone of `team` may spawn, by `spawn_source`.
fn candidates(ctx: &Ctx, s: &Settings, team: Team) -> Vec<Spot> {
    let mut custom = editor::custom(ctx);
    // Custom spots can have a team (the bundled ones do): in team mode with
    // own spawns, a player gets their team's (and the "any" ones), if there are some.
    if mode(ctx) == Mode::Team && s.team_mode_own_spawns {
        let own: Vec<Spot> = custom.iter().filter(|c| c.fits(team)).cloned().collect();
        if !own.is_empty() {
            custom = own;
        }
    }
    let teams = |m: &MapSpawns| -> Vec<Spot> {
        if mode(ctx) == Mode::Team && s.team_mode_own_spawns {
            if team == Team::CounterTerrorist { m.ct.clone() } else { m.t.clone() }
        } else {
            m.ct.iter().chain(m.t.iter()).cloned().collect()
        }
    };
    match s.spawn_source.trim().to_ascii_lowercase().as_str() {
        "custom" if !custom.is_empty() => custom,
        "deathmatch" | "dm" => {
            let m = map_spawns(ctx);
            if m.dm.is_empty() { teams(&m) } else { m.dm }
        }
        "team" => teams(&map_spawns(ctx)),
        _ if !custom.is_empty() => custom,
        _ => {
            let m = map_spawns(ctx);
            if m.dm.is_empty() { teams(&m) } else { m.dm }
        }
    }
}

fn is_enemy(ctx: &Ctx, a: Player, b: Player) -> bool {
    a != b && (mode(ctx) == Mode::Ffa || a.team() != b.team())
}

/// Moves a player who just spawned to a random spot away from enemies.
fn place(ctx: &Ctx, s: &Settings, p: Player) {
    let spots = candidates(ctx, s, p.team());
    if spots.is_empty() {
        return;
    }
    let mut enemies = Vec::new();
    let mut everyone = Vec::new();
    for q in ctx.players().filter(|q| *q != p && q.is_alive() && playing(q.team())) {
        let Some(pos) = q.pawn().and_then(|pw| pw.origin()) else { continue };
        everyone.push(pos);
        if is_enemy(ctx, p, q) {
            enemies.push(pos);
        }
    }
    let rule = PickRule { min_enemy_distance: s.spawn_min_enemy_distance, min_player_distance: s.spawn_min_player_distance, max_attempts: s.spawn_max_attempts };
    let los = s.spawn_line_of_sight;
    let seen = |e: Vector, spot: Vector| los && spawns::line_of_sight(e, spot);
    if let Some(i) = spawns::pick(&spots, &enemies, &everyone, &rule, seen, &mut Rng::from_time()) {
        spawns::teleport(p, &spots[i]);
    }
}

/// Gives a living player this spawn's weapons.
pub fn equip(ctx: &Ctx, p: Player, s: &Settings) {
    let random = p.is_bot() && s.bots_random_weapons;
    let prefs = if p.is_bot() { rules::first_choice(s, preset(ctx)) } else { Prefs::load(ctx, NS, p) };
    let l = rules::loadout_for(s, preset(ctx), &prefs, random, p.team(), &mut Rng::from_time());
    weapons::give(p, &l);
}

#[event]
fn on_player_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    if !active(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    if !playing(p.team()) {
        return Ok(());
    }
    let n = life(p) + 1;
    p.data().set(P_LIFE, &n)?;
    let s = settings(ctx);
    ctx.schedule_in(Duration::from_millis(s.spawn_setup_delay_ms), "dm_setup", &(p.slot, n))?;
    Ok(())
}

/// Shortly after the game spawned someone: spot, health, weapons, protection.
#[handler]
fn dm_setup(ctx: &mut Ctx, data: (i32, u32)) -> Result<()> {
    let (slot, n) = data;
    let p = Player::from_slot(slot);
    if !active(ctx) || !p.is_connected() || life(p) != n || !p.is_alive() {
        return Ok(());
    }
    let s = settings(ctx);
    if s.random_spawns {
        place(ctx, &s, p);
    }
    weapons::set_health(p, s.start_hp);
    equip(ctx, p, &s);
    if s.protection_secs > 0.0 {
        p.data().set(P_PROT, &n)?;
        tint(p, s.tint());
        ctx.schedule_in(Duration::from_secs_f32(s.protection_secs), "dm_unprotect", &(slot, n))?;
    }
    if !p.is_bot() && preset(ctx).choice() {
        let prefs = Prefs::load(ctx, NS, p);
        if (!prefs.chosen() && s.weapon_window_on_first_spawn) || (prefs.chosen() && !prefs.auto) {
            ui::open_weapons(ctx, p);
        }
    }
    Ok(())
}

fn tint(p: Player, rgb: Option<(u8, u8, u8)>) {
    let Some((r, g, b)) = rgb else { return };
    if let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) {
        let m = unsafe { CBaseModelEntity::from_entity(pawn.0) };
        m.set_render(Color::rgba(r, g, b, 255));
    }
}

pub fn protected(p: Player) -> bool {
    p.data().get::<u32>(P_PROT).unwrap_or(0) != 0
}

/// Ends spawn protection (and its tint) if it is on.
fn end_protection(ctx: &Ctx, p: Player) {
    if !protected(p) {
        return;
    }
    let _ = p.data().set(P_PROT, &0u32);
    if settings(ctx).tint().is_some() {
        tint(p, Some((255, 255, 255)));
    }
}

#[handler]
fn dm_unprotect(ctx: &mut Ctx, data: (i32, u32)) {
    let p = Player::from_slot(data.0);
    if p.data().get::<u32>(P_PROT) == Some(data.1) {
        end_protection(ctx, p);
    }
}

#[on_take_damage]
fn on_damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
    if !active(ctx) || dmg.victim.classname() != "player" {
        return HookResult::Continue;
    }
    let victim = dmg.victim_player();
    if victim.is_some_and(protected) {
        return HookResult::Handled;
    }
    if let Some(a) = dmg.attacker_player()
        && Some(a) != victim
        && protected(a)
        && settings(ctx).protection_cancel_on_attack
    {
        end_protection(ctx, a);
    }
    HookResult::Continue
}

#[event]
fn on_weapon_fire(ctx: &mut Ctx, ev: events::EventWeaponFire) {
    if !active(ctx) {
        return;
    }
    if let Some(p) = ev.userid()
        && protected(p)
        && settings(ctx).protection_cancel_on_attack
    {
        end_protection(ctx, p);
    }
}

// ---------------------------------------------------------------------------
// Deaths: stats, streaks, rewards, respawns
// ---------------------------------------------------------------------------

#[event]
fn on_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) -> Result<()> {
    if !active(ctx) {
        return Ok(());
    }
    let s = settings(ctx);
    let victim = ev.userid();
    let attacker = ev.attacker();
    let headshot = ev.headshot();
    let mut session = stats::Session::load(ctx, K_STATS);
    let ended = victim.map(|v| session.death(stats::key(v), &v.name())).unwrap_or(0);
    let killer = attacker.filter(|a| victim.is_some_and(|v| is_enemy(ctx, *a, v)));
    if let Some(a) = killer {
        let streak = session.kill(stats::key(a), &a.name(), headshot);
        if stats::milestone(streak, &s.streak_announce, s.streak_repeat_every) {
            announce(ctx, "streak", &[("name", &a.name()), ("count", &streak.to_string())]);
        }
        reward(ctx, &s, a, headshot);
    }
    if let Some(v) = victim
        && s.streak_end_announce_min > 0
        && ended >= s.streak_end_announce_min
    {
        match killer {
            Some(a) => announce(ctx, "streak_ended", &[("victim", &v.name()), ("count", &ended.to_string()), ("attacker", &a.name())]),
            None => announce(ctx, "streak_ended_self", &[("victim", &v.name()), ("count", &ended.to_string())]),
        }
    }
    session.save(ctx, K_STATS);
    if let Some(v) = victim {
        let _ = v.data().set(P_PROT, &0u32);
        ctx.schedule_in(Duration::from_secs_f32(s.respawn_delay_secs.max(0.0)), "dm_respawn", &(v.slot, life(v)))?;
        ui::render(ctx, v);
    }
    if let Some(a) = killer {
        ui::render(ctx, a);
    }
    Ok(())
}

/// Health, armour and ammo for a kill.
fn reward(ctx: &Ctx, s: &Settings, a: Player, headshot: bool) {
    let _ = ctx;
    let Some(pawn) = a.pawn().filter(|pw| pw.is_alive()) else { return };
    let (hp, armor) = rules::kill_reward(s, pawn.health(), pawn.armor(), headshot);
    if hp != pawn.health() {
        weapons::set_health(a, hp);
    }
    if armor != pawn.armor() {
        pawn.set_armor(armor);
    }
    if rules::refills(s, headshot) {
        let which = if s.refill_all_weapons { Refill::All } else { Refill::Active };
        weapons::refill(a, which, s.refill_clip_on_kill, s.refill_reserve_on_kill);
    }
}

#[handler]
fn dm_respawn(ctx: &mut Ctx, data: (i32, u32)) {
    let p = Player::from_slot(data.0);
    if !active(ctx) || !p.is_connected() || life(p) != data.1 || p.is_alive() || !playing(p.team()) {
        return;
    }
    if let Some(c) = p.controller() {
        c.respawn();
    }
}

/// Someone joined a team: in the game soon, not at the next round.
#[event]
fn on_player_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) -> Result<()> {
    if !active(ctx) || ev.disconnect() || !matches!(ev.team(), 2 | 3) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    let delay = settings(ctx).respawn_delay_secs.max(0.5);
    ctx.schedule_in(Duration::from_secs_f32(delay), "dm_respawn", &(p.slot, life(p)))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Map changes
// ---------------------------------------------------------------------------

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    ctx.kv().remove(K_MAP_SPAWNS);
    ctx.kv().remove(editor::MARKERS.key);
    ctx.kv().remove(K_CUSTOM);
    if active(ctx) {
        if settings(ctx).keep_on_map_change {
            // After the map's own configs have run.
            ctx.schedule_in(Duration::from_secs(3), "dm_reapply", &())?;
        } else {
            leave(ctx);
        }
    }
    Ok(())
}

#[handler]
fn dm_reapply(ctx: &mut Ctx) {
    if active(ctx) {
        apply_all(ctx, &settings(ctx));
        start_tick(ctx);
        ui::start(ctx);
        announce(ctx, "dm_still_on", &[]);
    }
}

/// A view row linking to an action (used by the spawn list).
pub fn link_row(title: String, subtitle: String, links: Vec<Link>) -> ViewRow {
    links.into_iter().fold(ViewRow::new(title).subtitle(subtitle), |r, l| r.link(l))
}

#[cfg(test)]
mod tests;
