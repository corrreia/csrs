//! Practice mode for CS2 (a Rust take on MatchZy's practice mode).
//!
//! `!prac` turns the server into a practice server (cfg/prac.cfg: cheats,
//! infinite money/ammo, grenade trajectories, endless round, respawns);
//! `!exitprac` restores it (cfg/prac_exit.cfg). While it's on, players get
//! lineups, throw history, bots, noclip/god, spawns, a stopwatch and team
//! switching.
//!
//! A game mode (`csrs::modes`): `!prac` is its `#[action(mode)]` start, so
//! the core asks before replacing another running mode and refuses while one
//! is busy (a match being played); it exports `mode_active`, `mode_busy`
//! (never: practice always makes way) and `mode_stop`. `is_active(()) -> bool`
//! is `mode_active` under its older name (ranks' default `pause_while`). Both
//! stay true during a `!dryrun` round (practice owns the server).

use csrs::action::{Row as ViewRow, View};
use csrs::modes::{self, MapStart};
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::spawns;

mod bots;
mod config;
mod extras;
mod history;
mod nades;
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

/// Built-in copies of the cfg files, run when an admin deleted one.
const DEFAULT_ENTER: &str = include_str!("cfg/prac.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/prac_exit.cfg");
const DEFAULT_DRYRUN: &str = include_str!("cfg/dryrun.cfg");

const K_HINT_TIMER: &str = "hints_timer";
const K_HINT_N: &str = "hints_shown";
const HINTS: &[&str] = &["hint_1", "hint_2", "hint_3", "hint_4", "hint_5", "hint_6"];
const HELP: &[&str] = &["help_1", "help_2", "help_3", "help_4", "help_5", "help_6", "help_7", "help_8"];

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{blue}[Practice]{default}");
    // Creates config.toml on first load.
    let _ = util::config(ctx);
    if modes::is_on(ctx) {
        ui::start(ctx);
    }
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    // Don't leave cheats on behind us.
    if modes::unloading_while_on(ctx) {
        leave(ctx);
        ctx.announce("practice_off_unload", &[]);
    }
}

// ---------------------------------------------------------------------------
// Entering / leaving
// ---------------------------------------------------------------------------

fn enter(ctx: &Ctx) -> Result<()> {
    modes::set_on(ctx, true)?;
    ctx.kv().set(util::K_DRYRUN, &false)?;
    let cfg = util::config(ctx);
    csrs::cfgfile::exec(ctx, &cfg.enter_cfg, DEFAULT_ENTER);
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
        let id = ctx.schedule_every(Duration::from_secs(every_secs.max(15)), "show_hint", &())?;
        ctx.kv().set(K_HINT_TIMER, &id)?;
    }
    Ok(())
}

/// Leaves practice mode. Returns whether it was on.
fn leave(ctx: &Ctx) -> bool {
    if !modes::is_on(ctx) {
        return false;
    }
    if let Err(e) = modes::set_on(ctx, false) {
        error!("practice still reads as on: {}", e.message());
    }
    ctx.kv().remove(util::K_DRYRUN);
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
    csrs::cfgfile::exec(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    true
}

/// The command list, to everyone (when practice starts).
fn print_help(ctx: &Ctx) {
    for key in HELP {
        ctx.announce(key, &[]);
    }
}

/// Start practice mode for everyone (cheats, infinite money and ammo, trajectories).
#[action(mode, group = "mode", permission = "practice.toggle", image = "i-training", order = 1,
         title = "Start practice", confirm = "Start practice mode for everyone?")]
fn prac(ctx: &mut Ctx) -> Result<String> {
    if modes::is_on(ctx) && util::dryrun(ctx) {
        // Like MatchZy: !prac during a dry run goes straight back to practice.
        enter(ctx)?;
        ctx.announce_except(ctx.caller().player(), "dryrun_over", &[]);
        return Ok(ctx.tr("dryrun_over", &[]));
    }
    if modes::is_on(ctx) {
        return Err(ctx.tr("already_active", &[]).into());
    }
    enter(ctx)?;
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "practice_on", &[("name", &by)]);
    print_help(ctx);
    Ok(ctx.tr("practice_on", &[("name", &by)]))
}

/// Leave practice mode and restore the normal server settings.
#[action(group = "mode", permission = "practice.toggle", image = "i-exit", order = 2, danger,
         title = "Exit practice", confirm = "Turn practice mode off for everyone?")]
fn exitprac(ctx: &mut Ctx) -> Result<String> {
    if !leave(ctx) {
        return Err(ctx.tr("not_active", &[]).into());
    }
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "practice_off", &[("name", &by)]);
    Ok(ctx.tr("practice_off", &[("name", &by)]))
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
fn show_hint(ctx: &mut Ctx) -> Result<()> {
    if !modes::is_on(ctx) {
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
    ctx.announce(HINTS[(n as usize) % HINTS.len()], &[]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Dry run: one real round from random competitive spawns, then practice again
// ---------------------------------------------------------------------------

/// Game time (`ctx.curtime()`) the dry run started at.
const K_DRYRUN_START: &str = "dry_run_started";
/// Game seconds after a dry run starts in which a round end is the restart
/// of its own cfg files (`mp_restartgame`), not the round played.
const DRYRUN_RESTART_SECS: f32 = 5.0;

/// Play one competitive round (no cheats) from random spawns, then return to practice.
#[action(group = "mode", permission = "practice.toggle", image = "i-competitive", order = 3,
         title = "Dry run", confirm = "Play one competitive round now?")]
fn dryrun(ctx: &mut Ctx) -> Result<String> {
    util::require_active(ctx)?;
    if util::dryrun(ctx) {
        return Err(ctx.tr("dryrun_running", &[]).into());
    }
    ctx.kv().set(util::K_DRYRUN, &true)?;
    ctx.kv().set(K_DRYRUN_START, &ctx.curtime())?;
    bots::kick_all(ctx);
    tools::hide_spawns(ctx);
    extras::end_fast_forward(ctx);
    let cfg = util::config(ctx);
    csrs::cfgfile::exec(ctx, &cfg.exit_cfg, DEFAULT_EXIT);
    csrs::cfgfile::exec(ctx, &cfg.dryrun_cfg, DEFAULT_DRYRUN);
    let by = ctx.caller().name();
    ctx.announce_except(ctx.caller().player(), "dryrun_started", &[("name", &by)]);
    Ok(ctx.tr("dryrun_started", &[("name", &by)]))
}

#[event]
fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
    if modes::is_on(ctx) && util::dryrun(ctx) {
        ctx.schedule_in(csrs::respawn::SETTLE, "randomize_spawns", &())?;
    }
    Ok(())
}

/// Puts every player on a random competitive spawn of their team (MatchZy's dry run).
#[handler]
fn randomize_spawns(ctx: &mut Ctx) {
    if !util::dryrun(ctx) {
        return;
    }
    let mut rng = Rng::from_time();
    for team in [Team::CounterTerrorist, Team::Terrorist] {
        let spots = spawns::competitive_spawns(ctx, team);
        let players: Vec<Player> = ctx.players().filter(|p| p.team() == team && p.is_alive()).collect();
        if spots.is_empty() {
            continue;
        }
        let picks = spawns::assign(players.len(), spots.len(), &mut rng);
        for (p, i) in players.into_iter().zip(picks) {
            spawns::teleport(p, &spots[i]);
        }
    }
}

#[event]
fn on_round_end(ctx: &mut Ctx, _ev: events::EventRoundEnd) -> Result<()> {
    if !modes::is_on(ctx) || !util::dryrun(ctx) {
        return Ok(());
    }
    let since = ctx.curtime() - ctx.kv().get::<f32>(K_DRYRUN_START).unwrap_or(f32::MIN);
    if (0.0..DRYRUN_RESTART_SECS).contains(&since) {
        return Ok(());
    }
    enter(ctx)?;
    ctx.announce("dryrun_over", &[]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Exports (see the module docs)
// ---------------------------------------------------------------------------

/// Game modes (`csrs::modes`): is practice mode on?
#[export]
fn mode_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

/// Game modes (`csrs::modes`): practice can always make way for another mode.
#[export]
fn mode_busy(_ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(false)
}

/// Another game mode is starting: leave practice mode (exit cfg, the bots
/// kicked, god / noclip / stopwatches off) and tell everyone why. Always off afterwards.
#[export]
fn mode_stop(ctx: &mut Ctx, reason: String) -> Result<bool> {
    Ok(modes::stop(
        ctx,
        false,
        |ctx| {
            leave(ctx);
        },
        "practice_off_reason",
        &reason,
    ))
}

/// `practice::is_active(()) -> bool`: `mode_active` under its older name.
#[export]
fn is_active(ctx: &mut Ctx, _req: ()) -> Result<bool> {
    Ok(modes::is_on(ctx))
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn on_player_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    if !modes::is_on(ctx) {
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
    if modes::map_started(ctx, util::config(ctx).keep_on_map_change, "reapply_practice")? == MapStart::Leave {
        leave(ctx);
    }
    Ok(())
}

#[handler]
fn reapply_practice(ctx: &mut Ctx) -> Result<()> {
    if modes::reapplying(ctx) {
        enter(ctx)?;
        ctx.announce("practice_still_on", &[]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use csrs::cfgfile::parse;
    use csrs::testing::TestServer;

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = [
            include_str!("plugin.rs"), include_str!("bots.rs"), include_str!("extras.rs"), include_str!("history.rs"), include_str!("nades.rs"), include_str!("tools.rs"),
            include_str!("ui.rs"), include_str!("util.rs"),
        ];
        // Not `bot_`: the console's bot commands start with it too.
        let prefixes = [
            "ui_", "nade_", "nades_", "help_", "kind_", "hint_", "practice_", "team_", "timer_", "spawn_", "spawns_", "rethrow_", "pos_", "ff_", "dryrun_", "throw_", "throwindex_",
            "not_", "noflash_", "noclip_", "no_", "god_", "delay_", "only_", "must_", "already_", "lastindex", "importnade_", "fas_", "detonate_", "convar_", "clear_", "break_", "bots_",
            "blinded", "back_",
        ];
        csrs::testing::lang::check(&t, &sources, &prefixes);
        let missing = csrs::testing::lang::Lang::of(&t).missing(super::HELP.iter().chain(super::HINTS).copied());
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn builtin_cfgs_parse() {
        let enter = parse(super::DEFAULT_ENTER);
        assert!(enter.iter().any(|l| l.starts_with("sv_cheats")));
        let exit = parse(super::DEFAULT_EXIT);
        assert_eq!(exit.iter().filter(|l| l.starts_with("sv_cheats")).count(), 1);
        // Cheat-protected convars must be reset before cheats are turned off.
        let cheats_off = exit.iter().position(|l| l.starts_with("sv_cheats")).unwrap();
        let buddha = exit.iter().position(|l| l.starts_with("buddha ")).unwrap();
        assert!(buddha < cheats_off);
        let dry = parse(super::DEFAULT_DRYRUN);
        assert!(dry.iter().any(|l| l == "mp_restartgame 1"));
    }

    /// Whatever the enter file sets, the exit file sets back (`buddha_reset_hp`
    /// only matters while `buddha` is on).
    #[test]
    fn exit_cfg_undoes_the_enter_cfg() {
        let left = csrs::cfgfile::not_restored(&[super::DEFAULT_ENTER], super::DEFAULT_EXIT, &["mp_restartgame", "buddha_reset_hp"]);
        assert!(left.is_empty(), "prac_exit.cfg doesn't restore {left:?}");
    }

    /// The round end of the dry run's own restart doesn't end it; the round played does.
    #[test]
    fn a_dry_run_is_one_round() {
        let t = TestServer::start();
        assert!(t.console_action("prac", &[]).ok);
        assert!(t.console_action("dryrun", &[]).ok);
        t.advance(1.0);
        t.event("round_end", &[]);
        assert!(t.run(|ctx| crate::util::dryrun(ctx)), "the restart's round end");
        t.advance(super::DRYRUN_RESTART_SECS + 30.0);
        t.event("round_end", &[]);
        assert!(!t.run(|ctx| crate::util::dryrun(ctx)), "the round played");
        assert!(t.run(|ctx| csrs::modes::is_on(ctx)), "back to practice");
    }

    #[test]
    fn help_rows() {
        assert_eq!(super::help_row("{green}Bots:{default} !bot, !nobots"), ("Bots".to_string(), "!bot, !nobots".to_string()));
        assert_eq!(super::help_row("!a: b").0, "");
    }
}
