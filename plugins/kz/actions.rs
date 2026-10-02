//! Everything players and admins can do in KZ mode, as actions (console
//! `cr_cp`, chat `!cp`, the UI and `POST /api/kz/cp` from one declaration).
//!
//! Names avoid the commands of other bundled plugins (match has `!pause` and
//! `!start`, practice `!noclip`): the first plugin to register a name keeps it.

use csrs::action::{Choice, Link, Row, SteamId, View};
use csrs::prelude::*;
use csrs::schema::MoveType_t;
use csrs::ui::Tone;

use crate::config;
use crate::game;
use crate::player;
use crate::timer::records;
use crate::timer::run::RunKind;
use crate::timer::spot::{self, Spot};
use crate::timer::zones::{ZoneBox, ZoneKind};
use crate::timer::{format_time, ticks_to_secs};
use crate::util::{course_name, kz_player, tr};

fn alive(ctx: &Ctx, p: Player) -> std::result::Result<csrs::schema::CCSPlayerPawn, String> {
    spot::live_pawn(p).ok_or_else(|| tr(ctx, "err_must_be_alive", &[]))
}

fn not_paused(ctx: &Ctx, p: Player) -> std::result::Result<(), String> {
    if player::run(p).is_some_and(|r| r.is_paused()) { Err(tr(ctx, "err_paused", &[])) } else { Ok(()) }
}

/// Teleports to a checkpoint (or the undo spot) and counts it on the run.
fn go_to(p: Player, pawn: csrs::schema::CCSPlayerPawn, to: Spot, remember_undo: bool) {
    if remember_undo {
        let mut c = player::checkpoints(p);
        c.undo = spot::spot_of(pawn).filter(|_| spot::on_ground(pawn));
        player::set_checkpoints(p, &c);
    }
    if spot::is_noclip(pawn) {
        spot::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
    }
    spot::teleport(pawn, &to, false);
    player::reset_jump(p);
    if let Some(mut r) = player::run(p) {
        r.teleport();
        player::set_run(p, Some(&r));
    }
}

// ---------------------------------------------------------------------------
// Checkpoints and teleports
// ---------------------------------------------------------------------------

/// Save a checkpoint where you stand.
#[action(group = "run", permission = "kz.use", image = "i-map_onmap", order = 1, player_only, aliases = "checkpoint", when = "crate::util::active")]
fn cp(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let cfg = config::get(ctx);
    if cfg.checkpoint_on_ground_only && !spot::on_ground(pawn) {
        return Err(tr(ctx, "err_cp_in_air", &[]).into());
    }
    if spot::is_noclip(pawn) {
        return Err(tr(ctx, "err_cp_noclip", &[]).into());
    }
    let s = spot::spot_of(pawn).ok_or_else(|| tr(ctx, "err_must_be_alive", &[]))?;
    let mut c = player::checkpoints(p);
    c.save(Spot { vel: Vector::default(), ..s }, cfg.max_checkpoints);
    player::set_checkpoints(p, &c);
    if let Some(mut r) = player::run(p) {
        r.checkpoint();
        player::set_run(p, Some(&r));
    }
    Ok(tr(ctx, "msg_cp_saved", &[("n", &c.position().0.to_string())]))
}

/// Teleport to your current checkpoint (makes the run a TP run).
#[action(group = "run", permission = "kz.use", image = "i-map_direction_indicator", order = 2, player_only, aliases = "gocheck", when = "crate::util::active")]
fn tp(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let to = player::checkpoints(p).current().ok_or_else(|| tr(ctx, "err_no_cps", &[]))?;
    go_to(p, pawn, to, true);
    Ok(String::new())
}

fn step(ctx: &mut Ctx, forward: bool) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let mut c = player::checkpoints(p);
    let to = if forward { c.next() } else { c.prev() }.ok_or_else(|| tr(ctx, "err_no_cps", &[]))?;
    player::set_checkpoints(p, &c);
    go_to(p, pawn, to, true);
    let (n, total) = c.position();
    Ok(tr(ctx, "msg_cp_at", &[("n", &n.to_string()), ("total", &total.to_string())]))
}

/// Teleport to the checkpoint before the current one.
#[action(group = "run", permission = "kz.use", image = "i-map_direction_indicator", order = 3, player_only, aliases = "prev", when = "crate::util::active")]
fn prevcp(ctx: &mut Ctx) -> Result<String> {
    step(ctx, false)
}

/// Teleport to the checkpoint after the current one.
#[action(group = "run", permission = "kz.use", image = "i-map_direction_indicator", order = 4, player_only, aliases = "next", when = "crate::util::active")]
fn nextcp(ctx: &mut Ctx) -> Result<String> {
    step(ctx, true)
}

/// Go back to where you were before your last teleport.
#[action(group = "run", permission = "kz.use", image = "i-voterestartmatch", order = 5, player_only, aliases = "undotp", when = "crate::util::active")]
fn undo(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let mut c = player::checkpoints(p);
    let to = c.undo.take().ok_or_else(|| tr(ctx, "err_no_undo", &[]))?;
    player::set_checkpoints(p, &c);
    go_to(p, pawn, to, false);
    Ok(String::new())
}

// ---------------------------------------------------------------------------
// The timer
// ---------------------------------------------------------------------------

/// Pause your timer (frozen in place), or resume it.
#[action(group = "run", permission = "kz.use", image = "i-timer", order = 6, player_only, aliases = "resume", when = "crate::util::active")]
fn kzpause(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    let mut run = player::run(p).ok_or_else(|| tr(ctx, "err_no_timer", &[]))?;
    let now = game::now(ctx);
    if run.is_paused() {
        let back = player::pause_spot(p);
        spot::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
        if let Some(s) = back {
            spot::teleport(pawn, &s, true);
        }
        run.resume(now);
        player::set_run(p, Some(&run));
        player::set_pause_spot(p, None);
        player::reset_jump(p);
        return Ok(tr(ctx, "msg_resumed", &[]));
    }
    if !config::get(ctx).pause_in_air && !spot::on_ground(pawn) {
        return Err(tr(ctx, "err_pause_in_air", &[]).into());
    }
    if spot::is_noclip(pawn) {
        return Err(tr(ctx, "err_cp_noclip", &[]).into());
    }
    player::set_pause_spot(p, spot::spot_of(pawn));
    run.pause(now);
    player::set_run(p, Some(&run));
    spot::set_move_type(pawn, MoveType_t::MOVETYPE_NONE);
    pawn.as_entity().teleport(None, None, Some(Vector::default()));
    Ok(tr(ctx, "msg_paused", &[]))
}

/// Back to the start (where you last started), timer off until you start again.
#[action(group = "run", permission = "kz.use", image = "i-voterestartmatch", order = 7, player_only, aliases = "r,restart", close, when = "crate::util::active")]
fn kzstart(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    game::stop_timer(ctx, p, None);
    let course = player::start_pos(p).map(|s| s.course).unwrap_or(0);
    let target = player::start_pos(p).map(|s| s.spot).or_else(|| {
        game::cached_zones(ctx).get((ZoneKind::Start, course)).map(|z| Spot { pos: z.floor_center(), ..Spot::default() })
    });
    match (target, spot::live_pawn(p)) {
        (Some(to), Some(pawn)) => {
            if spot::is_noclip(pawn) || pawn.move_type() == MoveType_t::MOVETYPE_NONE {
                spot::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
            }
            spot::teleport(pawn, &to, false);
            player::reset_jump(p);
        }
        _ => {
            // No start known yet: a fresh spawn.
            let c = p.controller().ok_or_else(|| tr(ctx, "err_only_players", &[]))?;
            if !matches!(p.team(), Team::CounterTerrorist | Team::Terrorist) {
                return Err(tr(ctx, "err_join_team", &[]).into());
            }
            c.respawn();
        }
    }
    Ok(String::new())
}

/// Stop your timer.
#[action(group = "run", permission = "kz.use", image = "i-emptyclock", order = 8, player_only, aliases = "stoptimer", when = "crate::util::active")]
fn kzstop(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    if !game::stop_timer(ctx, p, None) {
        return Err(tr(ctx, "err_no_timer", &[]).into());
    }
    Ok(tr(ctx, "msg_timer_stopped", &[]))
}

/// Fly through walls (toggle). Stops your timer.
#[action(group = "run", permission = "kz.use", image = "i-exojump", order = 9, player_only, aliases = "nc", when = "crate::util::active")]
fn kznc(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    if !config::get(ctx).allow_noclip {
        return Err(tr(ctx, "err_noclip_off", &[]).into());
    }
    let pawn = alive(ctx, p)?;
    let on = !spot::is_noclip(pawn);
    if on {
        game::stop_timer(ctx, p, None);
    }
    spot::set_move_type(pawn, if on { MoveType_t::MOVETYPE_NOCLIP } else { MoveType_t::MOVETYPE_WALK });
    player::reset_jump(p);
    Ok(tr(ctx, if on { "msg_noclip_on" } else { "msg_noclip_off" }, &[]))
}

// ---------------------------------------------------------------------------
// Personal switches
// ---------------------------------------------------------------------------

/// Show or hide your timer and speed display.
#[action(group = "me", permission = "kz.use", image = "i-photo_timer", order = 20, player_only, when = "crate::util::active")]
fn kzhud(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let mut prefs = player::prefs(p);
    prefs.hud = !prefs.hud;
    player::set_prefs(p, prefs);
    if !prefs.hud {
        csrs::ui::clear_status(p);
    }
    Ok(tr(ctx, if prefs.hud { "msg_hud_on" } else { "msg_hud_off" }, &[]))
}

/// Turn your jump stats messages on or off.
#[action(group = "me", permission = "kz.use", image = "i-pet_activity_jump", order = 21, player_only, aliases = "jumpstats", when = "crate::util::active")]
fn ljstats(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let mut prefs = player::prefs(p);
    prefs.jumpstats = !prefs.jumpstats;
    player::set_prefs(p, prefs);
    Ok(tr(ctx, if prefs.jumpstats { "msg_jumpstats_on" } else { "msg_jumpstats_off" }, &[]))
}

// ---------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------

pub fn kind_choices(_ctx: &Ctx) -> Vec<Choice> {
    RunKind::ALL.iter().map(|k| Choice { value: k.key().into(), label: k.label().into(), ..Default::default() }).collect()
}

/// A record's line: "1:02.50 · 3 TPs · 2026-10-02".
fn record_line(ctx: &Ctx, r: &records::Record) -> String {
    let tps = tr(ctx, "ui_tps", &[("n", &r.teleports.to_string())]);
    format!("{} · {tps}", format_time(r.ticks))
}

/// Your personal bests on this map.
#[view(group = "records", permission = "kz.use", image = "i-xp_rank", order = 10, aliases = "pb")]
fn kzpb(ctx: &mut Ctx, #[param(title = "Player", desc = "SteamID or online player (default: you)")] player: Option<SteamId>) -> View {
    let map = ctx.map_name();
    let recs = records::load(ctx, game::RECORDS, &map);
    let steamid = player.map(|s| s.0).or_else(|| ctx.caller().player().map(|p| p.steamid())).unwrap_or(0);
    let mut v = View::new(tr(ctx, "view_pb_title", &[("map", &map)]));
    for course in recs.course_list() {
        for kind in RunKind::ALL {
            let Some(b) = recs.board(course, kind) else { continue };
            let Some((rank, r)) = b.rank_of(steamid) else { continue };
            let title = format!("{} · {}", course_name(ctx, ctx.caller().player(), course), kind.label());
            let rank_s = tr(ctx, "ui_rank", &[("rank", &rank.to_string()), ("total", &b.entries.len().to_string())]);
            v = v.row(
                Row::new(title)
                    .subtitle(record_line(ctx, r))
                    .meta(rank_s)
                    .tone(if rank == 1 { Tone::Good } else { Tone::Info })
                    .field("course", course)
                    .field("board", kind.key())
                    .field("ticks", r.ticks)
                    .field("seconds", ticks_to_secs(r.ticks))
                    .field("rank", rank)
                    .link(Link::new(tr(ctx, "ui_l_top", &[]), "kztop", &[kind.key(), &course.to_string()])),
            );
        }
    }
    v.empty(tr(ctx, "view_pb_none", &[]))
}

/// The fastest times on this map.
#[view(group = "records", permission = "kz.use", image = "i-trophy", order = 11, aliases = "maptop,wr")]
fn kztop(
    ctx: &mut Ctx,
    #[param(title = "Board", default = "pro", choices_from = "crate::actions::kind_choices")] board: String,
    #[param(title = "Course", default = "0", min = 0)] course: u32,
    #[param(title = "Page", default = "1", min = 1)] page: u32,
) -> View {
    let kind = RunKind::parse(&board).unwrap_or(RunKind::Pro);
    let map = ctx.map_name();
    let recs = records::load(ctx, game::RECORDS, &map);
    let per = config::get(ctx).top_rows.clamp(1, 50) as usize;
    let course_s = course_name(ctx, ctx.caller().player(), course);
    let mut v = View::new(tr(ctx, "view_top_title", &[("map", &map), ("course", &course_s), ("kind", kind.label())]));
    let empty = Vec::new();
    let entries = recs.board(course, kind).map(|b| &b.entries).unwrap_or(&empty);
    let (rows, page_i, pages) = csrs::ui::page(entries, page.saturating_sub(1) as usize, per);
    let me = ctx.caller().player().map(|p| p.steamid());
    for (i, r) in rows.iter().enumerate() {
        let rank = page_i * per + i + 1;
        let row = Row::new(format!("#{rank} {}", r.name))
            .subtitle(record_line(ctx, r))
            .tone(if Some(r.steamid) == me { Tone::Good } else if rank == 1 { Tone::Info } else { Tone::Muted })
            .field("rank", rank)
            .field("steamid", r.steamid.to_string())
            .field("ticks", r.ticks)
            .field("seconds", ticks_to_secs(r.ticks))
            .field("teleports", r.teleports);
        v = v.row(row);
    }
    if pages > 1 {
        v = v.text(tr(ctx, "view_page", &[("page", &(page_i + 1).to_string()), ("pages", &pages.to_string())]));
    }
    v.empty(tr(ctx, "view_top_none", &[]))
}

/// Remove a player's times on this map (all courses and boards).
#[action(group = "admin", permission = "kz.records.admin", image = "i-remove", order = 34, danger, confirm = "Remove every time of {player} on this map?")]
fn kzdeltimes(ctx: &mut Ctx, player: SteamId) -> Result<String> {
    let map = ctx.map_name();
    let mut recs = records::load(ctx, game::RECORDS, &map);
    let n = recs.remove_player(player.0);
    if n == 0 {
        return Err(tr(ctx, "err_no_times", &[]).into());
    }
    records::save(ctx, game::RECORDS, &map, &recs)?;
    Ok(tr(ctx, "msg_times_removed", &[("n", &n.to_string()), ("map", &map)]))
}

// ---------------------------------------------------------------------------
// Admin zones (for maps without timer buttons)
// ---------------------------------------------------------------------------

const K_CORNER: &str = "kz_zone_corner";

/// Draw a start or end zone: run it with point 1 standing in one corner, then point 2 in the opposite one.
#[action(group = "admin", permission = "kz.zones", image = "i-map_hostage_zone", order = 30, player_only)]
fn kzzone(
    ctx: &mut Ctx,
    #[param(title = "Zone", choices = "start,end")] zone: String,
    #[param(title = "Corner", choices = "1,2")] point: u32,
    #[param(title = "Course", desc = "0 = main course, 1.. = bonus", default = "0", min = 0)] course: u32,
) -> Result<String> {
    let Some(p) = ctx.caller().player() else { return Err(tr(ctx, "err_only_players", &[]).into()) };
    let kind = ZoneKind::parse(&zone).ok_or_else(|| tr(ctx, "err_zone_kind", &[]))?;
    let pawn = alive(ctx, p)?;
    let here = pawn.as_entity().origin().ok_or_else(|| tr(ctx, "err_must_be_alive", &[]))?;
    if point <= 1 {
        p.data().set(K_CORNER, &Some((kind, course, here)))?;
        return Ok(tr(ctx, "msg_zone_corner", &[("zone", kind.key())]));
    }
    let first: Option<(ZoneKind, u32, Vector)> = p.data().get::<Option<(ZoneKind, u32, Vector)>>(K_CORNER).flatten();
    let Some((_, _, a)) = first.filter(|(k, c, _)| *k == kind && *c == course) else {
        return Err(tr(ctx, "err_zone_corner_first", &[("zone", kind.key())]).into());
    };
    let b = ZoneBox::from_corners(kind, course, a, here, config::get(ctx).zone_min_height);
    let size = b.size();
    if size.x < 8.0 || size.y < 8.0 {
        return Err(tr(ctx, "err_zone_small", &[]).into());
    }
    let mut zones = game::cached_zones(ctx);
    zones.set(b);
    game::save_zones(ctx, &zones)?;
    p.data().set(K_CORNER, &None::<(ZoneKind, u32, Vector)>)?;
    let dims = format!("{:.0} x {:.0} x {:.0}", size.x, size.y, size.z);
    Ok(tr(ctx, "msg_zone_saved", &[("zone", kind.key()), ("course", &course_name(ctx, Some(p), course)), ("size", &dims)]))
}

/// Delete a zone drawn with !kzzone on this map.
#[action(group = "admin", permission = "kz.zones", image = "i-remove", order = 31, danger, confirm = "Delete the {zone} zone?")]
fn kzdelzone(
    ctx: &mut Ctx,
    #[param(title = "Zone", choices = "start,end")] zone: String,
    #[param(title = "Course", default = "0", min = 0)] course: u32,
) -> Result<String> {
    let kind = ZoneKind::parse(&zone).ok_or_else(|| tr(ctx, "err_zone_kind", &[]))?;
    let mut zones = game::cached_zones(ctx);
    if !zones.remove((kind, course)) {
        return Err(tr(ctx, "err_no_zone", &[]).into());
    }
    game::save_zones(ctx, &zones)?;
    Ok(tr(ctx, "msg_zone_deleted", &[("zone", kind.key())]))
}

/// The zones drawn on this map.
#[view(group = "admin", permission = "kz.zones", image = "i-map_hostage_zone", order = 32)]
fn kzzones(ctx: &mut Ctx) -> View {
    let zones = game::cached_zones(ctx);
    let who = ctx.caller().player();
    let mut v = View::new(tr(ctx, "view_zones_title", &[("map", &ctx.map_name())])).text(tr(ctx, "view_zones_intro", &[]));
    for z in &zones.zones {
        let s = z.size();
        let c = z.floor_center();
        v = v.row(
            Row::new(format!("{} · {}", course_name(ctx, who, z.course), z.kind.key()))
                .subtitle(format!("{:.0} x {:.0} x {:.0}", s.x, s.y, s.z))
                .meta(format!("{:.0} {:.0} {:.0}", c.x, c.y, c.z))
                .field("kind", z.kind.key())
                .field("course", z.course)
                .link(Link::new(tr(ctx, "ui_l_delete", &[]), "kzdelzone", &[z.kind.key(), &z.course.to_string()]).danger()),
        );
    }
    v.empty(tr(ctx, "view_zones_none", &[]))
}
