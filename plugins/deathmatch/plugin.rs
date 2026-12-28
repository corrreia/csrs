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
//! Weapons, spawn points, respawns and spawn protection, session stats and
//! cfg files come from the SDK (`csrs::weapons`, `csrs::spawns`,
//! `csrs::respawn`, `csrs::stats`, `csrs::cfgfile`).

use csrs::action::{Row as ViewRow, View};
use csrs::cfgfile;
use csrs::modes::{self, MapStart};
use csrs::prelude::*;
use csrs::respawn;
use csrs::rng::Rng;
use csrs::schema::{CBaseModelEntity, Color};
use csrs::spawns::{self, PickRule, Spot};
use csrs::stats::{self, Session};
use csrs::teams::stable_key;
use csrs::ui::{Column, Line, Table};
use csrs::weapons::{self, Prefs, Refill};

mod config;
mod editor;
mod rules;
mod ui;

use config::Settings;
use rules::{Mode, Preset};

plugin! {
    name: "Deathmatch",
    author: "csrs",
    description: "Deathmatch: free for all or teams, instant respawns, spawn protection, weapon choice, presets, kill streaks",
    chat_prefix: "{red}[DM]{default}",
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

const K_MODE: &str = "mode";
const K_PRESET: &str = "preset";
const K_STATS: &str = "stats";
const K_TICK: &str = "tick_timer";
const K_TICKS: &str = "ticks";
const K_ROT_MIN: &str = "rot_minutes";
const K_ROT_AT: &str = "rot_at";
const K_ROT_WARNED: &str = "rot_warned";
const K_MAP_SPAWNS: &str = "map_spawns";
/// Player data: counts the player's spawns, so timers of an earlier life do nothing.
const P_LIFE: &str = "dm.life";

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub fn settings(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}

pub fn inactive(ctx: &Ctx) -> bool {
    !modes::is_on(ctx)
}

pub fn mode(ctx: &Ctx) -> Mode {
    ctx.kv().get(K_MODE).unwrap_or_default()
}

pub fn preset(ctx: &Ctx) -> Preset {
    ctx.kv().get(K_PRESET).unwrap_or_default()
}

/// A preset's name in `p`'s language.
pub fn preset_name(ctx: &Ctx, p: Option<Player>, preset: Preset) -> String {
    ctx.t(p, &preset.key(), &[])
}

pub fn mode_name(ctx: &Ctx, p: Option<Player>, mode: Mode) -> String {
    ctx.t(p, &mode.key(), &[])
}

fn life(p: Player) -> u32 {
    p.data().get::<u32>(P_LIFE).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

#[on_load]
fn loaded(ctx: &mut Ctx) {
    // The custom spawn cache survives hot reloads: read the files again.
    editor::forget(ctx);
    if modes::is_on(ctx) {
        start_tick(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    if modes::unloading_while_on(ctx) {
        leave(ctx);
        ctx.announce("dm_off_unload", &[]);
    }
}

fn start_tick(ctx: &Ctx) {
    if let Err(e) = ctx.ensure_timer(K_TICK, || ctx.schedule_every(Duration::from_secs(1), "clock_tick", &())) {
        warn!("deathmatch: no clock (rotation, HUD): {}", e.message());
    }
}

fn stop_tick(ctx: &Ctx) {
    ctx.cancel_kept_timer(K_TICK);
}

/// Runs the configs and resets what a fresh deathmatch needs.
fn enter(ctx: &Ctx) -> Result<()> {
    let s = settings(ctx);
    modes::turn_on(ctx);
    let mode = Mode::parse(&s.default_mode).unwrap_or_default();
    let preset = Preset::parse(&s.default_preset).unwrap_or_default();
    ctx.kv().set(K_MODE, &mode)?;
    ctx.kv().set(K_PRESET, &preset)?;
    ctx.kv().set(K_ROT_MIN, &s.rotation_minutes)?;
    if s.reset_stats_on_start {
        Session::default().save(ctx, K_STATS);
    }
    cfgfile::remember(ctx, &s.exit_cfg, builtin::EXIT);
    apply_all(ctx, &s);
    start_tick(ctx);
    ui::render_all(ctx);
    Ok(())
}

/// The enter cfg, then the mode's and the preset's, and fresh spawn caches.
fn apply_all(ctx: &Ctx, s: &Settings) {
    cfgfile::exec(ctx, &s.enter_cfg, builtin::ENTER);
    apply_mode(ctx, s, mode(ctx));
    apply_preset_cfg(ctx, s, preset(ctx));
    reset_rotation(ctx);
    ctx.kv().remove(K_MAP_SPAWNS);
    editor::reload(ctx);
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
    if !modes::turn_off(ctx) {
        return false;
    }
    stop_tick(ctx);
    editor::MARKERS.hide(ctx);
    for p in ctx.players() {
        end_protection(ctx, p);
    }
    ui::stop(ctx);
    let s = settings(ctx);
    cfgfile::leave(ctx, &s.exit_cfg, builtin::EXIT);
    true
}

/// Switches the preset: its cfg, the rotation clock, everyone re-armed.
fn set_preset(ctx: &Ctx, p: Preset) {
    let s = settings(ctx);
    let _ = ctx.kv().set(K_PRESET, &p);
    apply_preset_cfg(ctx, &s, p);
    reset_rotation(ctx);
    ctx.announce_with(None, |q| ctx.t(Some(q), "preset_now", &[("preset", &preset_name(ctx, Some(q), p))]));
    if s.rearm_on_preset_change {
        for q in ctx.players().filter(|q| q.is_alive() && q.team().is_playing()) {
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
    if modes::is_on(ctx) {
        return Err(ctx.tr("already_active", &[]).into());
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    let line = |p: Option<Player>| ctx.t(p, "dm_on", &[("name", &by), ("mode", &mode_name(ctx, p, mode(ctx))), ("preset", &preset_name(ctx, p, preset(ctx)))]);
    ctx.announce_with(ctx.caller().player(), |p| line(Some(p)));
    Ok(line(ctx.caller().player()))
}

/// End deathmatch and restore the normal server settings.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-exit", order = 2, mode_stop, danger, title = "Stop deathmatch", confirm = "Turn deathmatch off for everyone?", when = "csrs::modes::is_on")]
fn dmstop(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(ctx.tr("not_active", &[]).into());
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "dm_off", &[("name", &by)]);
    Ok(ctx.tr("dm_off", &[("name", &by)]))
}

/// Free for all (everyone is an enemy) or team deathmatch.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-settings", order = 3, title = "Mode", when = "csrs::modes::is_on")]
fn dmmode(ctx: &mut Ctx, #[param(title = "Mode", choices = "ffa,team")] mode: String) -> Result<String> {
    modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    let m = Mode::parse(&mode).ok_or_else(|| ctx.tr("mode_unknown", &[("mode", &mode)]))?;
    ctx.kv().set(K_MODE, &m)?;
    apply_mode(ctx, &settings(ctx), m);
    let line = |p: Option<Player>| ctx.t(p, "mode_now", &[("mode", &mode_name(ctx, p, m))]);
    ctx.announce_with(ctx.caller().player(), |p| line(Some(p)));
    ui::render_all(ctx);
    Ok(line(ctx.caller().player()))
}

/// Switch the weapon preset now: normal, headshots only, pistols, rifles or random weapons.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-kill_headshot", order = 4, title = "Preset", when = "csrs::modes::is_on")]
fn dmpreset(ctx: &mut Ctx, #[param(title = "Preset", choices = "normal,headshot,pistols,rifles,random")] preset: String) -> Result<String> {
    modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    let p = Preset::parse(&preset).ok_or_else(|| ctx.tr("preset_unknown", &[("preset", &preset)]))?;
    set_preset(ctx, p);
    Ok(ctx.tr("preset_now", &[("preset", &preset_name(ctx, ctx.caller().player(), p))]))
}

/// Go to the next preset of the rotation now.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-refresh", order = 5, title = "Next preset", when = "csrs::modes::is_on")]
fn dmnext(ctx: &mut Ctx) -> Result<String> {
    modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    let p = upcoming(ctx);
    set_preset(ctx, p);
    Ok(ctx.tr("preset_now", &[("preset", &preset_name(ctx, ctx.caller().player(), p))]))
}

/// Change presets every N minutes (0 = no rotation) until deathmatch ends.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-random", order = 6, title = "Rotation", when = "csrs::modes::is_on")]
fn dmrotation(ctx: &mut Ctx, #[param(title = "Minutes (0 = off)", presets = "0,5,10,15,30", min = 0, max = 600)] minutes: u32) -> Result<String> {
    modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    ctx.kv().set(K_ROT_MIN, &minutes)?;
    reset_rotation(ctx);
    ui::render_all(ctx);
    if minutes == 0 {
        return Ok(ctx.tr("rotation_off", &[]));
    }
    Ok(ctx.tr("rotation_on", &[("minutes", &minutes.to_string())]))
}

/// Reset the session scoreboard.
#[action(group = "dm", permission = "deathmatch.toggle", image = "i-remove", order = 7, title = "Reset scoreboard", confirm = "Reset everyone's deathmatch stats?", danger, when = "csrs::modes::is_on")]
fn dmreset(ctx: &mut Ctx) -> Result<String> {
    Session::default().save(ctx, K_STATS);
    ui::render_all(ctx);
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "stats_reset", &[("name", &by)]);
    Ok(ctx.tr("stats_reset", &[("name", &by)]))
}

/// Choose your primary and secondary weapon.
#[action(group = "player", permission = "deathmatch.use", image = "i-crosshair", order = 10, player_only, title = "Weapons", aliases = "weapons,dmguns,dmweapons", when = "csrs::modes::is_on")]
fn guns(ctx: &mut Ctx) -> Result<String> {
    let p = ctx.caller().player_only();
    modes::require_on(ctx, || ctx.tr("not_active", &[]))?;
    ui::open_weapons(ctx, p);
    Ok(String::new())
}

/// This session's scoreboard: kills, deaths, headshots and best streaks.
#[view(group = "player", permission = "deathmatch.use", image = "i-stats", order = 11, title = "Scoreboard")]
fn dmstats(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    let session = Session::load(ctx, K_STATS);
    let col = |key: &str| ctx.t(who, key, &[]);
    let table = Table::new([
        Column::place(),
        Column::text(col("stats_player")),
        Column::number(format!("{} / {}", col("stats_kills"), col("stats_deaths"))).width("w-1/5"),
        Column::number(col("stats_kd")),
        Column::number(col("stats_hs")),
        Column::number(col("stats_best")).width("w-1/6"),
    ])
    .lines(session.top(usize::MAX).into_iter().enumerate().map(|(i, (key, s))| {
        Line::new([s.name.clone(), format!("{} / {}", s.kills, s.deaths), s.kd(), format!("{}%", s.hs_percent()), s.best_streak.to_string()]).place(i + 1).me(who.is_some_and(|p| stable_key(p) == key))
    }));
    let rows = session.top(usize::MAX).into_iter().enumerate().map(|(i, (_, s))| {
        ViewRow::new(format!("{}. {}", i + 1, s.name)).subtitle(ctx.t(
            who,
            "stats_row",
            &[("kills", &s.kills.to_string()), ("deaths", &s.deaths.to_string()), ("kd", &s.kd()), ("hs", &s.hs_percent().to_string()), ("best", &s.best_streak.to_string())],
        ))
    });
    View::new(ctx.t(who, "stats_title", &[])).rows(rows).empty(ctx.t(who, "stats_empty", &[])).table(table)
}

// ---------------------------------------------------------------------------
// Exports
// ---------------------------------------------------------------------------

/// `mode_active(()) -> bool`: is deathmatch on?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// `mode_busy(()) -> bool`: true only while running with `busy_while_running`.
#[export]
fn mode_busy(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(busy(ctx))
}

fn busy(ctx: &Ctx) -> bool {
    modes::is_on(ctx) && settings(ctx).busy_while_running
}

/// `mode_stop(reason) -> bool`: another mode is starting. Ends deathmatch
/// unless it is busy; true if it is off now.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(modes::stop(
        ctx,
        busy(ctx),
        |ctx| {
            leave(ctx);
        },
        "dm_off_reason",
        &reason,
    ))
}

// ---------------------------------------------------------------------------
// The clock: rotation and the info panel
// ---------------------------------------------------------------------------

#[handler]
fn clock_tick(ctx: &mut Ctx) -> Result<()> {
    if !modes::is_on(ctx) {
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
            let secs = left.to_string();
            ctx.announce_with(None, |p| ctx.t(Some(p), "rotation_warning", &[("preset", &preset_name(ctx, Some(p), next)), ("secs", &secs)]));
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

impl MapSpawns {
    /// Both teams' spawns.
    fn any_team(&self) -> Vec<Spot> {
        self.ct.iter().chain(&self.t).cloned().collect()
    }

    /// The deathmatch spawns, else both teams'.
    fn dm_or_teams(&self) -> Vec<Spot> {
        if self.dm.is_empty() { self.any_team() } else { self.dm.clone() }
    }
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
            m.any_team()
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
    for q in ctx.players().filter(|q| *q != p && q.is_alive() && q.team().is_playing()) {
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
    if !modes::is_on(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    if !p.team().is_playing() {
        return Ok(());
    }
    let n = life(p) + 1;
    p.data().set(P_LIFE, &n)?;
    let s = settings(ctx);
    ctx.schedule_in(Duration::from_millis(s.spawn_setup_delay_ms), "set_up_spawned", &(p.slot, n))?;
    Ok(())
}

/// Shortly after the game spawned someone: spot, health, weapons, protection.
#[handler]
fn set_up_spawned(ctx: &mut Ctx, data: (i32, u32)) -> Result<()> {
    let (slot, n) = data;
    let p = Player::from_slot(slot);
    if !modes::is_on(ctx) || !p.is_connected() || life(p) != n || !p.is_alive() {
        return Ok(());
    }
    let s = settings(ctx);
    if s.random_spawns {
        place(ctx, &s, p);
    }
    weapons::set_health(p, s.start_hp);
    equip(ctx, p, &s);
    if s.protection_secs > 0.0 {
        respawn::protect(ctx, p, s.protection_secs);
        tint(p, s.tint());
        ctx.schedule_in(csrs::time::delay(s.protection_secs, 0.0), "protection_over", &(slot, n))?;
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
    if let Some(m) = p.pawn().filter(|pw| pw.is_alive()).and_then(|pw| pw.0.cast::<CBaseModelEntity>()) {
        m.set_render(Color::rgba(r, g, b, 255));
    }
}

/// Ends spawn protection and its tint.
fn end_protection(ctx: &Ctx, p: Player) {
    respawn::unprotect(p);
    if settings(ctx).tint().is_some() {
        tint(p, Some((255, 255, 255)));
    }
}

/// The protection of life `n` ran out (unless it ended already).
#[handler]
fn protection_over(ctx: &mut Ctx, data: (i32, u32)) {
    let p = Player::from_slot(data.0);
    if p.is_connected() && life(p) == data.1 {
        end_protection(ctx, p);
    }
}

#[on_take_damage]
fn on_damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
    if !modes::is_on(ctx) {
        return HookResult::Continue;
    }
    let Some(victim) = dmg.victim_player() else { return HookResult::Continue };
    if respawn::protected(ctx, victim) {
        return HookResult::Handled;
    }
    if let Some(a) = dmg.attacker_player()
        && a != victim
        && respawn::protected(ctx, a)
        && settings(ctx).protection_cancel_on_attack
    {
        end_protection(ctx, a);
    }
    HookResult::Continue
}

#[event]
fn on_weapon_fire(ctx: &mut Ctx, ev: events::EventWeaponFire) {
    if !modes::is_on(ctx) {
        return;
    }
    if let Some(p) = ev.userid()
        && respawn::protected(ctx, p)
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
    if !modes::is_on(ctx) {
        return Ok(());
    }
    let s = settings(ctx);
    let victim = ev.userid();
    let attacker = ev.attacker();
    let headshot = ev.headshot();
    let mut session = Session::load(ctx, K_STATS);
    let ended = victim.map(|v| session.death(stable_key(v), &v.name())).unwrap_or(0);
    let killer = attacker.filter(|a| victim.is_some_and(|v| is_enemy(ctx, *a, v)));
    if let Some(a) = killer {
        let streak = session.kill(stable_key(a), &a.name(), headshot);
        if stats::milestone(streak, &s.streak_announce, s.streak_repeat_every) {
            ctx.announce("streak", &[("name", &a.name()), ("count", &streak.to_string())]);
        }
        reward(&s, a, headshot);
    }
    if let Some(v) = victim
        && s.streak_end_announce_min > 0
        && ended >= s.streak_end_announce_min
    {
        match killer {
            Some(a) => ctx.announce("streak_ended", &[("victim", &v.name()), ("count", &ended.to_string()), ("attacker", &a.name())]),
            None => ctx.announce("streak_ended_self", &[("victim", &v.name()), ("count", &ended.to_string())]),
        }
    }
    session.save(ctx, K_STATS);
    if let Some(v) = victim {
        respawn::unprotect(v);
        ctx.schedule_in(csrs::time::delay(s.respawn_delay_secs, 0.0), "bring_back", &(v.slot, life(v)))?;
        ui::render(ctx, v);
    }
    if let Some(a) = killer {
        ui::render(ctx, a);
    }
    Ok(())
}

/// Health, armour and ammo for a kill.
fn reward(s: &Settings, a: Player, headshot: bool) {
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

/// Respawns a player who is still dead in the life they died in.
#[handler]
fn bring_back(ctx: &mut Ctx, data: (i32, u32)) {
    let p = Player::from_slot(data.0);
    if modes::is_on(ctx) && p.is_connected() && life(p) == data.1 {
        respawn::respawn(p);
    }
}

/// Someone joined a team: in the game soon, not at the next round.
#[event]
fn on_player_team(ctx: &mut Ctx, ev: events::EventPlayerTeam) -> Result<()> {
    if !modes::is_on(ctx) || ev.disconnect() || !Team::from_num(ev.team() as u8).is_playing() {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    let delay = csrs::time::delay(settings(ctx).respawn_delay_secs, 0.5);
    ctx.schedule_in(delay, "bring_back", &(p.slot, life(p)))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Map changes
// ---------------------------------------------------------------------------

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    ctx.kv().remove(K_MAP_SPAWNS);
    editor::map_changed(ctx);
    if modes::map_started(ctx, settings(ctx).keep_on_map_change, "reapply")? == MapStart::Leave {
        leave(ctx);
    }
    Ok(())
}

#[handler]
fn reapply(ctx: &mut Ctx) {
    if modes::reapplying(ctx) {
        apply_all(ctx, &settings(ctx));
        start_tick(ctx);
        ui::render_all(ctx);
        ctx.announce("dm_still_on", &[]);
    }
}

#[cfg(test)]
mod tests;
