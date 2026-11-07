//! Game access: the match's cfg files, the game rules and team entities, the
//! csgo directory, demos and local time.

use std::path::PathBuf;

use csrs::gamerules::{self, phase};
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::schema::*;
use csrs::Side;

use crate::Config;
use crate::logic;

/// Runs `cfg/<name>.cfg` (`warmup`, `knife`, `live`, `live_wingman`) from the
/// plugin folder, the built-in copy if it was deleted, then the admins'
/// `cfg/<name>_override.cfg` (`csrs::cfgfile`).
pub fn exec_cfg(ctx: &Ctx, name: &str) -> usize {
    let builtin = match name {
        "warmup" => include_str!("cfg/warmup.cfg"),
        "knife" => include_str!("cfg/knife.cfg"),
        "live" => include_str!("cfg/live.cfg"),
        "live_wingman" => include_str!("cfg/live_wingman.cfg"),
        _ => "",
    };
    csrs::cfgfile::exec(ctx, &format!("cfg/{name}.cfg"), builtin)
}

/// Runs the live cfg: `live_wingman` on wingman, `live` otherwise.
pub fn exec_live_cfg(ctx: &Ctx) -> usize {
    exec_cfg(ctx, if is_wingman(ctx) { "live_wingman" } else { "live" })
}

/// A convar that is on ("1", "true"...).
pub fn convar_on(ctx: &Ctx, name: &str) -> bool {
    ctx.convar_as::<f64>(name).map(|n| n != 0.0).or_else(|| ctx.convar_as::<bool>(name)).unwrap_or(false)
}

/// Rounds completed so far on this map (0-based index of the current round).
pub fn rounds_played(ctx: &Ctx) -> u32 {
    gamerules::game_rules(ctx).map(|r| r.total_rounds_played().max(0) as u32).unwrap_or(0)
}

pub fn is_halftime(ctx: &Ctx) -> bool {
    gamerules::game_rules(ctx).is_some_and(|r| r.game_phase() == phase::HALFTIME)
}

pub fn is_match_over(ctx: &Ctx) -> bool {
    gamerules::game_rules(ctx).is_some_and(|r| r.game_phase() == phase::MATCH_ENDED)
}

/// A team's tactical timeout (vote) is running.
pub fn timeout_active(ctx: &Ctx) -> bool {
    gamerules::game_rules(ctx).is_some_and(|r| r.terrorist_time_out_active() || r.ct_time_out_active())
}

/// Side swaps before the round with 0-based index `round`, from the running convars.
pub fn swaps(ctx: &Ctx, round: u32) -> u32 {
    let maxrounds = ctx.convar_as::<f64>("mp_maxrounds").unwrap_or(24.0).max(0.0) as u32;
    let ot = ctx.convar_as::<f64>("mp_overtime_maxrounds").unwrap_or(6.0).max(0.0) as u32;
    let halftime = ctx.convar("mp_halftime").is_none() || convar_on(ctx, "mp_halftime");
    logic::swaps_before_round(round, maxrounds, ot, halftime)
}

/// Score of the team entity playing `side`.
pub fn side_score(ctx: &Ctx, side: Side) -> i32 {
    ctx.entities_by_class("cs_team_manager")
        .into_iter()
        .find(|e| e.team_num() == side.team_num())
        // SAFETY: "cs_team_manager" entities are CCSTeam.
        .map(|e| unsafe { CCSTeam::from_entity(e) }.score())
        .unwrap_or(0)
}

/// (alive players, total health) of CT and T, for the knife round.
pub fn alive_stats(ctx: &Ctx) -> ((u32, i32), (u32, i32)) {
    let mut ct = (0u32, 0i32);
    let mut t = (0u32, 0i32);
    for p in ctx.players() {
        let Some(pawn) = p.pawn().filter(|pw| pw.is_alive()) else { continue };
        let tally = match p.side() {
            Some(Side::Ct) => &mut ct,
            Some(Side::T) => &mut t,
            None => continue,
        };
        tally.0 += 1;
        tally.1 += pawn.health().max(0);
    }
    (ct, t)
}

/// A coin flip for knife-round ties.
pub fn coin() -> bool {
    Rng::from_time().chance(50)
}

/// Wingman (game_type 0, game_mode 2).
pub fn is_wingman(ctx: &Ctx) -> bool {
    ctx.convar_as::<f64>("game_type") == Some(0.0) && ctx.convar_as::<f64>("game_mode") == Some(2.0)
}

/// The `game/csgo` directory (where the game writes round backups and demos).
pub fn csgo_dir(ctx: &Ctx) -> Option<PathBuf> {
    Some(ctx.game_dir()).filter(|d| d.join("gameinfo.gi").is_file())
}

/// Local ("YYYY-MM-DD", "HH-MM-SS"): match ids and file names.
pub fn now() -> (String, String) {
    let t = csrs::time::now();
    (t.date(), t.time().replace(':', "-"))
}

/// Sets the names shown on the scoreboard (`mp_teamname_1` = CT, `_2` = T).
pub fn set_team_names(ctx: &Ctx, ct_name: &str, t_name: &str) {
    ctx.server_command(format!("mp_teamname_1 \"{ct_name}\""));
    ctx.server_command(format!("mp_teamname_2 \"{t_name}\""));
}

/// Starts GOTV recording if enabled; returns the demo path (relative to csgo/).
pub fn start_demo(ctx: &Ctx, cfg: &Config, id: &str, map: &str, team1: &str, team2: &str) -> Option<String> {
    if !cfg.demo_enabled {
        return None;
    }
    if !convar_on(ctx, "tv_enable") {
        warn!("tv_enable is 0: not recording a demo (set tv_enable 1 before the map loads)");
        return None;
    }
    let (date, time) = now();
    let file = logic::demo_file_name(&cfg.demo_name, &date, &time, map, team1, team2, id);
    let dir: Vec<String> = cfg.demo_dir.split('/').map(logic::file_safe).filter(|p| !p.is_empty() && p != "." && p != "..").collect();
    let dir = dir.join("/");
    let path = if dir.is_empty() { file } else { format!("{dir}/{file}") };
    if !dir.is_empty()
        && let Some(csgo) = csgo_dir(ctx)
        && let Err(e) = std::fs::create_dir_all(csgo.join(&dir))
    {
        warn!("could not create demo directory {dir}: {e}");
    }
    ctx.server_command(format!("tv_record \"{path}\""));
    info!("recording demo {path}");
    Some(path)
}

/// GOTV broadcast delay in seconds (0 if GOTV is off).
pub fn tv_delay(ctx: &Ctx) -> u64 {
    if !convar_on(ctx, "tv_enable") {
        return 0;
    }
    ctx.convar_as::<f64>("tv_delay").unwrap_or(0.0).max(0.0) as u64
}

/// Round numbers of the backup files of this match found in csgo/, sorted.
/// `None` if the csgo directory could not be found.
pub fn list_backups(ctx: &Ctx, prefix: &str) -> Option<Vec<u32>> {
    let dir = csgo_dir(ctx)?;
    let mut rounds: Vec<u32> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| logic::parse_backup_round(prefix, n)))
        .collect();
    rounds.sort_unstable();
    rounds.dedup();
    Some(rounds)
}
