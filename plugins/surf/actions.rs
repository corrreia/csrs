//! What players do while surfing: back to the start, bonuses and stages,
//! their best times, the map's top times, checkpoints, the speedometer.
//! The names are the ones players know (`!r`, `!top`): kz and bhop have some
//! of them too, and the core gives them to whichever mode is running.

use csrs::action::{Link, Row, SteamId, View};
use csrs::prelude::*;

use csrs::timer::{Board, Track, ZoneKind, format, game, records};

use crate::config;
use crate::hud;
use crate::runs;
use crate::util::{self, time3, track_name, tr};
use crate::world;

/// The player running a movement action while surf mode is on.
fn surfer(ctx: &Ctx) -> std::result::Result<Player, String> {
    let p = util::player(ctx)?;
    if !world::active() {
        return Err(tr(ctx, "err_not_active", &[]));
    }
    Ok(p)
}

/// For `when`: checkpoints are switched on.
pub fn checkpoints_on(ctx: &Ctx) -> bool {
    config::get(ctx).checkpoints
}

/// Go back to the start of the map and reset your timer.
#[action(image = "i-voterestartmatch", group = "play", permission = "surf.use", player_only, close, order = 1, aliases = "r", title = "Restart")]
fn restart(ctx: &mut Ctx) -> std::result::Result<String, String> {
    let p = surfer(ctx)?;
    runs::send_to(ctx, p, ZoneKind::Start(Track::Main))?;
    Ok(String::new())
}

/// Go to the start of a bonus.
#[action(image = "i-map_direction_indicator", group = "play", permission = "surf.use", player_only, close, order = 2, aliases = "b", title = "Bonus")]
fn bonus(ctx: &mut Ctx, #[param(default = "1", min = 1, max = 99)] number: u32) -> std::result::Result<String, String> {
    let p = surfer(ctx)?;
    runs::send_to(ctx, p, ZoneKind::Start(Track::Bonus(number)))?;
    Ok(String::new())
}

/// Go to the start of a stage to practise it (stops your timer).
#[action(image = "i-map_direction_indicator", group = "play", permission = "surf.use", player_only, close, order = 3, aliases = "s", title = "Stage")]
fn stage(ctx: &mut Ctx, #[param(min = 1, max = 99)] number: u32) -> std::result::Result<String, String> {
    let p = surfer(ctx)?;
    let kind = if number <= 1 { ZoneKind::Start(Track::Main) } else { ZoneKind::Stage(number) };
    runs::send_to(ctx, p, kind)?;
    if number > 1 {
        return Ok(tr(ctx, "ok_stage_practice", &[("stage", &number.to_string())]));
    }
    Ok(String::new())
}

/// Times of a track, loaded on demand (outside the HUD).
fn times(ctx: &Ctx, track: Track) -> Board {
    world::with(ctx, |w| w.times(ctx, track).clone())
}

/// The tracks worth listing on this map: main, the bonuses it has, and any with times.
fn tracks(ctx: &Ctx) -> Vec<Track> {
    let mut v = vec![Track::Main];
    let (map, bonuses) = world::with(ctx, |w| {
        w.ensure_scanned(ctx);
        (w.map.clone(), w.zones.bonuses())
    });
    v.extend(bonuses.into_iter().map(Track::Bonus));
    v.extend(records::boards(&ctx.store(), &map).into_iter().map(|b| b.track));
    v.sort();
    v.dedup();
    v
}

/// The fastest times on this map.
#[view(image = "i-trophy", group = "play", permission = "surf.use", order = 4, aliases = "maptop", title = "Top times")]
fn top(ctx: &mut Ctx, #[param(presets = "main,b1,b2")] track: Option<String>) -> std::result::Result<View, String> {
    let track = util::parse_track(ctx, track.as_deref())?;
    let who = ctx.caller().player();
    let n = config::get(ctx).top_size.max(1) as usize;
    let tt = times(ctx, track);
    let map = ctx.map_name();
    let title = ctx.t(who, "top_title", &[("map", &map), ("track", &track_name(ctx, who, track))]);
    let best = tt.record().map(|r| r.ms);
    let me = who.map(|p| p.steamid());
    let mut view = View::new(title).empty(ctx.t(who, "top_empty", &[]));
    for (i, t) in tt.top(n).iter().enumerate() {
        let gap = match best {
            Some(b) if i > 0 => format::diff(t.ms, b, 3),
            _ => String::new(),
        };
        let row = Row::new(format!("#{} {}", i + 1, t.name)).subtitle(time3(t.ms)).meta(gap);
        view = view.row(if Some(t.steamid) == me { row.tone(csrs::ui::Tone::Good) } else { row });
    }
    if let Some(p) = who
        && let Some((rank, t)) = tt.pb(p.steamid()).filter(|(r, _)| *r > n)
    {
        view = view.row(Row::new(format!("#{rank} {}", t.name)).subtitle(time3(t.ms)).tone(csrs::ui::Tone::Good));
    }
    let others: Vec<Track> = tracks(ctx).into_iter().filter(|t| *t != track).collect();
    for t in others {
        view = view.row(Row::new(track_name(ctx, who, t)).open(Link::new(ctx.t(who, "top_open", &[]), "top", &[&t.key()])));
    }
    Ok(view.text(ctx.t(who, "top_text", &[("completions", &tt.completions.to_string()), ("players", &tt.times.len().to_string())])))
}

/// Your best times on this map (or another player's).
#[view(image = "i-xp_rank", group = "play", permission = "surf.use", order = 5, title = "Personal best")]
fn pb(ctx: &mut Ctx, player: Option<SteamId>) -> std::result::Result<View, String> {
    let who = ctx.caller().player();
    let steamid = match (player, who) {
        (Some(s), _) => s.0,
        (None, Some(p)) => p.steamid(),
        (None, None) => return Err(tr(ctx, "err_only_players", &[])),
    };
    let mut view = View::new(ctx.t(who, "pb_title", &[("map", &ctx.map_name())])).empty(ctx.t(who, "pb_empty", &[]));
    for track in tracks(ctx) {
        let tt = times(ctx, track);
        let Some((rank, t)) = tt.pb(steamid) else { continue };
        let vs = tt.record().filter(|r| r.steamid != steamid).map(|r| ctx.t(who, "pb_vs_wr", &[("diff", &format::diff(t.ms, r.ms, 3))])).unwrap_or_default();
        view = view.row(
            Row::new(track_name(ctx, who, track))
                .subtitle(format!("{} · #{rank}/{}", time3(t.ms), tt.times.len()))
                .meta(vs),
        );
        if track == Track::Main && t.stages.len() > 1 {
            for (i, ms) in t.stages.iter().enumerate() {
                let stage = i as u32 + 1;
                let rec = tt.stage_record(stage).map(|r| ctx.t(who, "pb_stage_record", &[("time", &time3(r.ms)), ("holder", &r.name)])).unwrap_or_default();
                view = view.row(Row::new(ctx.t(who, "pb_stage", &[("stage", &stage.to_string())])).subtitle(time3(*ms)).meta(rec));
            }
        }
    }
    Ok(view)
}

/// The map record.
#[action(image = "i-trophy", group = "play", permission = "surf.use", order = 6, aliases = "sr", title = "Map record")]
fn wr(ctx: &mut Ctx, #[param(presets = "main,b1,b2")] track: Option<String>) -> std::result::Result<String, String> {
    let track = util::parse_track(ctx, track.as_deref())?;
    let who = ctx.caller().player();
    let tt = times(ctx, track);
    let name = track_name(ctx, who, track);
    Ok(match tt.record() {
        Some(r) => tr(ctx, "ok_wr", &[("track", &name), ("time", &time3(r.ms)), ("holder", &r.name), ("players", &tt.times.len().to_string())]),
        None => tr(ctx, "ok_no_wr", &[("track", &name)]),
    })
}

/// Turn your speedometer and timer strip on or off.
#[action(image = "i-timer", group = "play", permission = "surf.use", player_only, order = 9, title = "Speedometer")]
fn speedometer(ctx: &mut Ctx) -> std::result::Result<String, String> {
    let p = util::player(ctx)?;
    let hidden = !p.data().get::<bool>(hud::K_HIDDEN).unwrap_or(false);
    p.data().set(hud::K_HIDDEN, &hidden).map_err(|e| e.message().to_string())?;
    if hidden {
        hud::clear(ctx, p);
    }
    Ok(tr(ctx, if hidden { "ok_hud_off" } else { "ok_hud_on" }, &[]))
}

// ---------------------------------------------------------------------------
// Checkpoints (off by default)
// ---------------------------------------------------------------------------

const K_CPS: &str = "checkpoints";
/// Checkpoints kept per player.
const MAX_CPS: usize = 32;

/// Save your position (and speed) as a checkpoint.
#[action(image = "i-map_onmap", group = "play", permission = "surf.use", player_only, order = 7, aliases = "saveloc", when = "crate::actions::checkpoints_on", title = "Save checkpoint")]
fn cp(ctx: &mut Ctx) -> std::result::Result<String, String> {
    let p = surfer(ctx)?;
    if !config::get(ctx).checkpoints {
        return Err(tr(ctx, "err_cps_off", &[]));
    }
    let spot = game::spot(p).ok_or_else(|| tr(ctx, "err_dead", &[]))?;
    let mut cps: Vec<game::Spot> = p.data().get(K_CPS).unwrap_or_default();
    cps.push(spot);
    if cps.len() > MAX_CPS {
        cps.remove(0);
    }
    p.data().set(K_CPS, &cps).map_err(|e| e.message().to_string())?;
    Ok(tr(ctx, "ok_cp_saved", &[("n", &cps.len().to_string())]))
}

/// Go back to your last checkpoint.
#[action(image = "i-map_direction_indicator", group = "play", permission = "surf.use", player_only, close, order = 8, aliases = "tp", when = "crate::actions::checkpoints_on", title = "Load checkpoint")]
fn tele(ctx: &mut Ctx) -> std::result::Result<String, String> {
    let p = surfer(ctx)?;
    let cfg = config::get(ctx);
    if !cfg.checkpoints {
        return Err(tr(ctx, "err_cps_off", &[]));
    }
    let cps: Vec<game::Spot> = p.data().get(K_CPS).unwrap_or_default();
    let Some(cp) = cps.last() else { return Err(tr(ctx, "err_no_cp", &[])) };
    let was_running = runs::run_of(p).is_running();
    if !game::live_pawn(p).is_some_and(|pawn| game::teleport_to(pawn, cp, true)) {
        return Err(tr(ctx, "err_dead", &[]));
    }
    if cfg.checkpoints_stop_timer {
        runs::reset(p);
        if was_running {
            return Ok(tr(ctx, "ok_cp_timer_stopped", &[]));
        }
    }
    Ok(String::new())
}
