//! Game access: executing cfg files, reading game rules and team entities,
//! locating the csgo directory, demos and local time.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use csrs::prelude::*;
use csrs::schema::*;

use crate::Config;
use crate::logic;

/// `CCSGameRules::m_gamePhase` values.
const GAMEPHASE_HALFTIME: i32 = 4;
const GAMEPHASE_MATCH_ENDED: i32 = 5;

/// Built-in copies of the shipped cfg files, used if a file was deleted.
fn embedded_cfg(name: &str) -> Option<&'static str> {
    match name {
        "warmup" => Some(include_str!("cfg/warmup.cfg")),
        "knife" => Some(include_str!("cfg/knife.cfg")),
        "live" => Some(include_str!("cfg/live.cfg")),
        "live_wingman" => Some(include_str!("cfg/live_wingman.cfg")),
        _ => None,
    }
}

/// Runs `cfg/<name>.cfg` from the plugin folder line by line (then
/// `cfg/<name>_override.cfg` if it exists). Returns the number of commands sent.
pub fn exec_cfg(ctx: &Ctx, name: &str) -> usize {
    let dir = ctx.plugin_dir().join("cfg");
    let text = match std::fs::read_to_string(dir.join(format!("{name}.cfg"))) {
        Ok(t) => t,
        Err(_) => match embedded_cfg(name) {
            Some(t) => {
                warn!("cfg/{name}.cfg not found in {}, using the built-in copy", dir.display());
                t.to_string()
            }
            None => {
                warn!("cfg/{name}.cfg not found in {}", dir.display());
                return 0;
            }
        },
    };
    let mut commands = logic::cfg_commands(&text);
    if let Ok(extra) = std::fs::read_to_string(dir.join(format!("{name}_override.cfg"))) {
        commands.extend(logic::cfg_commands(&extra));
    }
    for cmd in &commands {
        ctx.server_command(cmd);
    }
    info!("executed cfg/{name}.cfg ({} commands)", commands.len());
    commands.len()
}

/// Numeric value of a convar.
pub fn convar_num(ctx: &Ctx, name: &str) -> Option<f64> {
    ctx.convar(name).and_then(|v| logic::parse_num(&v))
}

pub fn convar_bool(ctx: &Ctx, name: &str) -> bool {
    ctx.convar(name).map(|v| logic::truthy(&v)).unwrap_or(false)
}

/// The game rules object, if a map is running.
pub fn rules(ctx: &Ctx) -> Option<CCSGameRules> {
    let proxy = ctx.entities_by_class("cs_gamerules").into_iter().next()?;
    // SAFETY: "cs_gamerules" entities are CCSGameRulesProxy.
    unsafe { CCSGameRulesProxy::from_entity(proxy) }.game_rules()
}

/// Rounds completed so far on this map (0-based index of the current round).
pub fn rounds_played(ctx: &Ctx) -> u32 {
    rules(ctx).map(|r| r.total_rounds_played().max(0) as u32).unwrap_or(0)
}

pub fn is_halftime(ctx: &Ctx) -> bool {
    rules(ctx).is_some_and(|r| r.game_phase() == GAMEPHASE_HALFTIME)
}

pub fn is_match_over(ctx: &Ctx) -> bool {
    rules(ctx).is_some_and(|r| r.game_phase() == GAMEPHASE_MATCH_ENDED)
}

/// A team's tactical timeout (vote) is running.
pub fn timeout_active(ctx: &Ctx) -> bool {
    rules(ctx).is_some_and(|r| r.terrorist_time_out_active() || r.ct_time_out_active())
}

pub fn in_warmup(ctx: &Ctx) -> bool {
    rules(ctx).is_some_and(|r| r.warmup_period())
}

/// Side swaps before the round with 0-based index `round`, from the running convars.
pub fn swaps(ctx: &Ctx, round: u32) -> u32 {
    let maxrounds = convar_num(ctx, "mp_maxrounds").unwrap_or(24.0).max(0.0) as u32;
    let ot = convar_num(ctx, "mp_overtime_maxrounds").unwrap_or(6.0).max(0.0) as u32;
    let halftime = ctx.convar("mp_halftime").map(|v| logic::truthy(&v)).unwrap_or(true);
    logic::swaps_before_round(round, maxrounds, ot, halftime)
}

/// Score of the team entity playing `side` (2 = T, 3 = CT).
pub fn side_score(ctx: &Ctx, side: u8) -> i32 {
    ctx.entities_by_class("cs_team_manager")
        .into_iter()
        .find(|e| e.team_num() == side)
        // SAFETY: "cs_team_manager" entities are CCSTeam.
        .map(|e| unsafe { CCSTeam::from_entity(e) }.score())
        .unwrap_or(0)
}

/// (alive players, total health) of CT and T, for the knife round.
pub fn alive_stats(ctx: &Ctx) -> ((u32, i32), (u32, i32)) {
    let mut ct = (0u32, 0i32);
    let mut t = (0u32, 0i32);
    for p in ctx.players() {
        let side = p.team() as u8;
        let Some(pawn) = p.pawn() else { continue };
        if !pawn.is_alive() {
            continue;
        }
        let hp = pawn.health().max(0);
        match side {
            logic::TEAM_CT => {
                ct.0 += 1;
                ct.1 += hp;
            }
            logic::TEAM_T => {
                t.0 += 1;
                t.1 += hp;
            }
            _ => {}
        }
    }
    (ct, t)
}

/// A coin flip for knife-round ties.
pub fn coin() -> bool {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos() & 1 == 1).unwrap_or(false)
}

/// Wingman (game_type 0, game_mode 2).
pub fn is_wingman(ctx: &Ctx) -> bool {
    convar_num(ctx, "game_type") == Some(0.0) && convar_num(ctx, "game_mode") == Some(2.0)
}

/// The `game/csgo` directory (where the game writes round backups and demos).
pub fn csgo_dir(ctx: &Ctx) -> Option<PathBuf> {
    ctx.plugin_dir().ancestors().find(|d| d.join("gameinfo.gi").is_file()).map(|d| d.to_path_buf())
}

/// Local ("YYYY-MM-DD", "HH-MM-SS"). The UTC offset comes from `date +%z`
/// (falls back to UTC).
pub fn now() -> (String, String) {
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let offset = std::process::Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| logic::parse_utc_offset(&s))
        .unwrap_or(0);
    logic::date_time_strings(unix, offset)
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
    if !convar_bool(ctx, "tv_enable") {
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
    if !convar_bool(ctx, "tv_enable") {
        return 0;
    }
    convar_num(ctx, "tv_delay").unwrap_or(0.0).max(0.0) as u64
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
