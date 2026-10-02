//! Practice mode for CS2 (a Rust take on MatchZy's practice mode).
//!
//! `!prac` turns the server into a practice server (cfg/prac.cfg: cheats,
//! infinite money/ammo, grenade trajectories, endless round, respawns);
//! `!exitprac` restores it (cfg/prac_exit.cfg). While it's on, players get
//! lineups, throw history, bots, noclip/god, spawns, a stopwatch and team
//! switching.
//!
//! Inter-plugin contract (used by the `match` plugin):
//! - `practice::is_active(()) -> bool`
//! - `practice::stop(reason: String) -> bool` — leaves practice mode, returns
//!   whether it was on.
//! - `is_active` stays true during a `!dryrun` round (practice owns the server).
//! - On `!prac` this plugin calls `match::state(())`; "knife", "side_choice",
//!   "live" and "paused" refuse to start practice. Missing plugin = allowed.

use csrs::action::{Row as ViewRow, View};
use csrs::prelude::*;

mod bots;
mod cfgfile;
mod config;
mod extras;
mod grenade;
mod history;
mod nades;
mod natives;
mod tools;
mod ui;
mod util;

plugin! {
    name: "Practice",
    author: "csrs",
    description: "Practice mode: lineups, throw history, bots, noclip, spawns (MatchZy-style)",
}

permissions! {
    "practice.toggle" => { default: op, description: "Start and stop practice mode (!prac, !exitprac)" },
    "practice.use" => { default: true, description: "Use practice commands while practice mode is on" },
    "practice.nades.admin" => { default: op, description: "Delete lineups saved by other players" },
}

/// Match states in which practice mode can't start. "paused" counts: a paused
/// match is still a match in progress.
/// States of the match plugin in which practice mode can't start: a match is
/// running, or match mode is on and players are readying up ("warmup"; "idle"
/// is match mode off). Practice and matches are separate modes.

const K_HINT_TIMER: &str = "hint_timer";
const K_HINT_N: &str = "hint_n";
const HINTS: &[&str] = &["hint_1", "hint_2", "hint_3", "hint_4", "hint_5", "hint_6"];
const HELP: &[&str] = &["help_1", "help_2", "help_3", "help_4", "help_5", "help_6", "help_7", "help_8"];

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{blue}[Practice]{default}");
    // Creates config.toml on first load.
    let _ = util::config(ctx);
    if util::active(ctx) {
        ui::start(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Really unloaded (not a hot reload): don't leave cheats on behind us. Not
    // at shutdown: the game is being torn down (touching it crashes) and the
    // settings go with the process anyway.
    if !ctx.is_reload() && !ctx.is_shutdown() && util::active(ctx) {
        leave(ctx);
        util::announce(ctx, "practice_off_unload", &[]);
    }
}

// ---------------------------------------------------------------------------
// Entering / leaving
// ---------------------------------------------------------------------------

fn enter(ctx: &Ctx) -> Result<()> {
    ctx.kv().set(util::K_ACTIVE, &true)?;
    ctx.kv().set(util::K_DRYRUN, &false)?;
    let cfg = util::config(ctx);
    cfgfile::exec(ctx, &cfg.enter_cfg, cfgfile::Which::Enter);
    bots::reset(ctx);
    restart_hints(ctx, cfg.hint_interval_secs)?;
    ui::start(ctx);
    Ok(())
}

fn restart_hints(ctx: &Ctx, every_secs: u64) -> Result<()> {
    if let Some(id) = ctx.kv().get::<TimerId>(K_HINT_TIMER) {
        ctx.cancel(id);
        ctx.kv().remove(K_HINT_TIMER);
    }
    if every_secs > 0 {
        let id = ctx.schedule_every(Duration::from_secs(every_secs.max(15)), "practice_hint", &())?;
        ctx.kv().set(K_HINT_TIMER, &id)?;
    }
    Ok(())
}

/// Leaves practice mode. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !util::active(ctx) {
        return false;
    }
    let _ = ctx.kv().set(util::K_ACTIVE, &false);
    let _ = ctx.kv().set(util::K_DRYRUN, &false);
    if let Some(id) = ctx.kv().get::<TimerId>(K_HINT_TIMER) {
        ctx.cancel(id);
        ctx.kv().remove(K_HINT_TIMER);
    }
    ui::stop(ctx);
    bots::kick_all(ctx);
    tools::stop_watches(ctx, None);
    tools::hide_spawns(ctx);
    extras::end_fast_forward(ctx);
    for p in ctx.players() {
        tools::walk(p);
        tools::clear_god(p);
        extras::clear_noflash(p);
    }
    let cfg = util::config(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, cfgfile::Which::Exit);
    true
}

/// The command list, to everyone (when practice starts).
fn print_help(ctx: &Ctx) {
    for key in HELP {
        util::announce(ctx, key, &[]);
    }
}

/// Start practice mode for everyone (cheats, infinite money and ammo, trajectories).
#[action(mode, group = "mode", permission = "practice.toggle", image = "i-training", order = 1,
         title = "Start practice", confirm = "Start practice mode for everyone?")]
fn prac(ctx: &mut Ctx) -> Result<String> {
    if util::active(ctx) && util::dryrun(ctx) {
        // Like MatchZy: !prac during a dry run goes straight back to practice.
        enter(ctx)?;
        util::announce_except(ctx, ctx.caller().player(), "dryrun_over", &[]);
        return Ok(util::tr(ctx, "dryrun_over", &[]));
    }
    if util::active(ctx) {
        return Err(util::tr(ctx, "already_active", &[]).into());
    }
    // Practice replaces another game mode (match mode before the match...),
    // unless that one can't be interrupted (a match being played).
    if let Err(busy) = csrs::modes::take_over(ctx, "practice", "practice starting") {
        return Err(util::tr(ctx, "mode_busy", &[("plugin", &busy)]).into());
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    util::announce_except(ctx, ctx.caller().player(), "practice_on", &[("name", &by)]);
    print_help(ctx);
    Ok(util::tr(ctx, "practice_on", &[("name", &by)]))
}

/// Leave practice mode and restore the normal server settings.
#[action(group = "mode", permission = "practice.toggle", image = "i-exit", order = 2, danger,
         title = "Exit practice", confirm = "Turn practice mode off for everyone?")]
fn exitprac(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(util::tr(ctx, "not_active", &[]).into());
    }
    let by = ctx.caller().name();
    util::announce_except(ctx, ctx.caller().player(), "practice_off", &[("name", &by)]);
    Ok(util::tr(ctx, "practice_off", &[("name", &by)]))
}

/// `{green}Lineups:{default} !savenade ...` -> ("Lineups", "!savenade ...").
pub fn help_row(line: &str) -> (String, String) {
    let plain = colors::strip(line);
    match plain.split_once(':') {
        Some((head, rest)) if !head.contains('!') => (head.trim().to_string(), rest.trim().to_string()),
        _ => (String::new(), plain.trim().to_string()),
    }
}

/// Every practice command, by topic.
#[view(group = "mode", permission = "practice.use", image = "i-info", order = 4, title = "Practice help")]
fn prachelp(ctx: &mut Ctx) -> View {
    let who = ctx.caller().player();
    View::new(ctx.t(who, "help_title", &[])).rows(HELP.iter().map(|key| {
        let (title, sub) = help_row(&ctx.t(who, key, &[]));
        ViewRow::new(title).subtitle(sub)
    }))
}

#[handler]
fn practice_hint(ctx: &mut Ctx) -> Result<()> {
    if !util::active(ctx) {
        if let Some(id) = ctx.kv().get::<TimerId>(K_HINT_TIMER) {
            ctx.cancel(id);
            ctx.kv().remove(K_HINT_TIMER);
        }
        return Ok(());
    }
    if util::dryrun(ctx) {
        return Ok(());
    }
    let n = ctx.kv().incr(K_HINT_N)?;
    util::announce(ctx, HINTS[(n as usize) % HINTS.len()], &[]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Dry run: one real round from random competitive spawns, then practice again
// ---------------------------------------------------------------------------

const K_DRYRUN_START: &str = "dryrun_started_ms";

/// Play one competitive round (no cheats) from random spawns, then return to practice.
#[action(group = "mode", permission = "practice.toggle", image = "i-competitive", order = 3,
         title = "Dry run", confirm = "Play one competitive round now?")]
fn dryrun(ctx: &mut Ctx) -> Result<String> {
    util::require_active(ctx)?;
    if util::dryrun(ctx) {
        return Err(util::tr(ctx, "dryrun_running", &[]).into());
    }
    ctx.kv().set(util::K_DRYRUN, &true)?;
    ctx.kv().set(K_DRYRUN_START, &util::now_ms())?;
    bots::kick_all(ctx);
    tools::hide_spawns(ctx);
    extras::end_fast_forward(ctx);
    let cfg = util::config(ctx);
    cfgfile::exec(ctx, &cfg.exit_cfg, cfgfile::Which::Exit);
    cfgfile::exec(ctx, &cfg.dryrun_cfg, cfgfile::Which::DryRun);
    let by = ctx.caller().name();
    util::announce_except(ctx, ctx.caller().player(), "dryrun_started", &[("name", &by)]);
    Ok(util::tr(ctx, "dryrun_started", &[("name", &by)]))
}

/// A permutation of 0..n (Fisher-Yates with a small xorshift generator).
pub fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x = seed | 1;
    for i in (1..n).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
    v
}

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
    if util::active(ctx) && util::dryrun(ctx) {
        ctx.schedule_in(Duration::from_millis(100), "randomize_spawns", &())?;
    }
    Ok(())
}

/// Puts every player on a random competitive spawn of their team (MatchZy's dry run).
#[handler]
fn randomize_spawns(ctx: &mut Ctx) {
    if !util::dryrun(ctx) {
        return;
    }
    let mut seed = util::now_ms();
    for team in [Team::CounterTerrorist, Team::Terrorist] {
        let spawns = tools::team_spawns(ctx, team);
        let players: Vec<Player> = ctx.players().filter(|p| p.team() == team && p.is_alive()).collect();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        for (p, i) in players.into_iter().zip(shuffled(spawns.len(), seed)) {
            if let Some(pawn) = util::live_pawn(p) {
                util::teleport(pawn, &spawns[i]);
            }
        }
    }
}

#[event]
fn on_round_end(ctx: &mut Ctx, _ev: events::EventRoundEnd) -> Result<()> {
    if !util::active(ctx) || !util::dryrun(ctx) {
        return Ok(());
    }
    // Ignore round ends caused by the restarts the dry run cfg itself does.
    let started = ctx.kv().get::<u64>(K_DRYRUN_START).unwrap_or(0);
    if util::now_ms().saturating_sub(started) < 5000 {
        return Ok(());
    }
    enter(ctx)?;
    util::announce(ctx, "dryrun_over", &[]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Exports (see the module docs)
// ---------------------------------------------------------------------------

/// Game modes (`csrs::modes`): is practice mode on?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(util::active(ctx))
}

/// Game modes (`csrs::modes`): practice can always make way for another mode.
#[export]
fn mode_busy(_ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(false)
}

/// Another game mode is starting: leave practice mode. Always off afterwards.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    stop(ctx, reason)?;
    Ok(true)
}

/// `practice::is_active(()) -> bool`
#[export]
fn is_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(util::active(ctx))
}

/// `practice::stop(reason) -> bool`: leaves practice mode (exit cfg, kicks
/// the bots, clears god/noclip/stopwatches) and tells everyone why. Returns
/// whether practice mode was on.
#[export]
fn stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    let was = leave(ctx);
    if was {
        if reason.trim().is_empty() {
            util::announce(ctx, "practice_off", &[("name", "match")]);
        } else {
            util::announce(ctx, "practice_off_reason", &[("reason", reason.trim())]);
        }
    }
    Ok(was)
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn on_player_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    if !util::active(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    if p.is_bot() {
        bots::bot_spawned(ctx, p)?;
    }
    Ok(())
}

#[on_map_start]
fn map_started(ctx: &mut Ctx) -> Result<()> {
    bots::reset(ctx);
    history::reset_map_state(ctx);
    tools::stop_watches(ctx, None);
    tools::hide_spawns(ctx);
    extras::end_fast_forward(ctx);
    if util::active(ctx) {
        if util::config(ctx).keep_on_map_change {
            // After the map's own configs (gamemode cfg etc.) have run.
            ctx.schedule_in(Duration::from_secs(3), "reapply_practice", &())?;
        } else {
            leave(ctx);
        }
    }
    Ok(())
}

#[handler]
fn reapply_practice(ctx: &mut Ctx) -> Result<()> {
    if util::active(ctx) {
        enter(ctx)?;
        util::announce(ctx, "practice_still_on", &[]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// `key = "value"` pairs of a flat translation file (enough to compare them).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                (k.to_string(), v.to_string())
            })
            .collect()
    }

    fn placeholders(v: &str) -> std::collections::BTreeSet<String> {
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).collect()
    }

    #[test]
    fn shuffles() {
        for seed in [0, 1, 42, u64::MAX] {
            let mut v = super::shuffled(10, seed);
            v.sort();
            assert_eq!(v, (0..10).collect::<Vec<_>>());
        }
        assert!(super::shuffled(0, 5).is_empty());
        assert_ne!(super::shuffled(10, 1), super::shuffled(10, 2));
    }

    #[test]
    fn translations_match() {
        let en = entries(include_str!("lang/en.toml"));
        let pt = entries(include_str!("lang/pt.toml"));
        let keys = |v: &[(String, String)]| v.iter().map(|e| e.0.clone()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(keys(&en), keys(&pt));
        assert_eq!(keys(&en).len(), en.len(), "duplicate keys");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
        for key in super::HELP.iter().chain(super::HINTS) {
            assert!(en.iter().any(|e| e.0 == *key), "missing {key}");
        }
        // Dotted keys must be quoted, or TOML reads them as nested tables.
        for (k, _) in &en {
            assert!(!k.contains('.') || k.starts_with('"'), "unquoted dotted key {k}");
        }
    }

    /// Every action has a translated title and summary (the UI, help and API show them).
    #[test]
    fn actions_translated() {
        let en = entries(include_str!("lang/en.toml"));
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        assert!(names.len() >= 45, "{names:?}");
        for name in names {
            for key in [format!("\"action.{name}\""), format!("\"action.{name}.summary\"")] {
                assert!(en.iter().any(|e| e.0 == key), "missing {key}");
            }
        }
    }

    #[test]
    fn help_rows() {
        assert_eq!(super::help_row("{green}Bots:{default} !bot, !nobots"), ("Bots".to_string(), "!bot, !nobots".to_string()));
        assert_eq!(super::help_row("!a: b").0, "");
    }
}
