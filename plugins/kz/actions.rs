//! Everything players and admins can do in KZ mode, as actions (console
//! `cr_cp`, chat `!cp`, the UI and `POST /api/kz/cp` from one declaration).
//!
//! The names are the ones KZ players know (`!cp`, `!pause`, `!r`, `!nc`,
//! `!top`): other mode plugins may have them too, and the running mode gets them.

use csrs::action::{Choice, Link, Row, SteamId, View};
use csrs::prelude::*;
use csrs::schema::MoveType_t;
use csrs::pawns::{self, Spot};
use csrs::timer::records::{self, Time};
use csrs::timer::{Aabb, Track, ZoneKind, course, format};
use csrs::ui::{Column, Line, Table, Tone, run_action};

use crate::config;
use crate::game::{self, RunKind, time};
use crate::player;
use crate::util::{course_name, kz_player};

fn alive(ctx: &Ctx, p: Player) -> std::result::Result<csrs::schema::CCSPlayerPawn, String> {
    pawns::live_pawn(p).ok_or_else(|| ctx.tr("err_must_be_alive", &[]))
}

fn not_paused(ctx: &Ctx, p: Player) -> std::result::Result<(), String> {
    if player::run(p).is_paused() { Err(ctx.tr("err_paused", &[])) } else { Ok(()) }
}

/// Teleports to a checkpoint (or the undo spot) and counts it on the run (a
/// pending start is cancelled: see `Run::teleport`).
fn go_to(p: Player, pawn: csrs::schema::CCSPlayerPawn, to: Spot, remember_undo: bool) {
    if remember_undo {
        let mut c = player::checkpoints(p);
        c.undo = pawns::spot_of(pawn).filter(|_| pawns::on_ground(pawn));
        player::set_checkpoints(p, &c);
    }
    if pawns::is_noclip(pawn) {
        pawns::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
    }
    pawns::teleport_to(pawn, &to, false);
    player::reset_jump(p);
    let mut r = player::run(p);
    let before = r.clone();
    r.teleport();
    if r != before {
        player::set_run(p, &r);
    }
}

// ---------------------------------------------------------------------------
// Checkpoints and teleports
// ---------------------------------------------------------------------------

/// Save a checkpoint where you stand.
#[action(group = "run", permission = "kz.use", image = "i-map_onmap", order = 1, player_only, aliases = "checkpoint", when = "csrs::modes::is_on")]
fn cp(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let cfg = config::get(ctx);
    if cfg.checkpoint_on_ground_only && !pawns::on_ground(pawn) {
        return Err(ctx.tr("err_cp_in_air", &[]).into());
    }
    if pawns::is_noclip(pawn) {
        return Err(ctx.tr("err_cp_noclip", &[]).into());
    }
    let s = pawns::spot_of(pawn).ok_or_else(|| ctx.tr("err_must_be_alive", &[]))?;
    let mut c = player::checkpoints(p);
    c.save(Spot { vel: Vector::default(), ..s }, cfg.max_checkpoints);
    player::set_checkpoints(p, &c);
    if let Some(mut r) = player::running(p) {
        r.save_checkpoint();
        player::set_run(p, &r);
    }
    Ok(ctx.tr("msg_cp_saved", &[("n", &c.position().0.to_string())]))
}

/// Teleport to your current checkpoint (makes the run a TP run).
#[action(group = "run", permission = "kz.use", image = "i-map_direction_indicator", order = 2, player_only, close, aliases = "gocheck", when = "csrs::modes::is_on")]
fn tp(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let to = player::checkpoints(p).current().ok_or_else(|| ctx.tr("err_no_cps", &[]))?;
    go_to(p, pawn, to, true);
    Ok(String::new())
}

fn step(ctx: &mut Ctx, forward: bool) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let mut c = player::checkpoints(p);
    let to = if forward { c.next() } else { c.prev() }.ok_or_else(|| ctx.tr("err_no_cps", &[]))?;
    player::set_checkpoints(p, &c);
    go_to(p, pawn, to, true);
    let (n, total) = c.position();
    Ok(ctx.tr("msg_cp_at", &[("n", &n.to_string()), ("total", &total.to_string())]))
}

/// Teleport to the checkpoint before the current one.
#[action(group = "run", permission = "kz.use", image = "i-map_direction_indicator", order = 3, player_only, close, aliases = "prevcp", when = "csrs::modes::is_on")]
fn prev(ctx: &mut Ctx) -> Result<String> {
    step(ctx, false)
}

/// Teleport to the checkpoint after the current one.
#[action(group = "run", permission = "kz.use", image = "i-map_direction_indicator", order = 4, player_only, close, aliases = "nextcp", when = "csrs::modes::is_on")]
fn next(ctx: &mut Ctx) -> Result<String> {
    step(ctx, true)
}

/// Go back to where you were before your last teleport.
#[action(group = "run", permission = "kz.use", image = "i-voterestartmatch", order = 5, player_only, close, aliases = "undotp", when = "csrs::modes::is_on")]
fn undo(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    not_paused(ctx, p)?;
    let mut c = player::checkpoints(p);
    let to = c.undo.take().ok_or_else(|| ctx.tr("err_no_undo", &[]))?;
    player::set_checkpoints(p, &c);
    go_to(p, pawn, to, false);
    Ok(String::new())
}

// ---------------------------------------------------------------------------
// The timer
// ---------------------------------------------------------------------------

/// Pause your timer (frozen in place), or resume it.
#[action(group = "run", permission = "kz.use", image = "i-timer", order = 6, player_only, aliases = "resume", when = "csrs::modes::is_on")]
fn pause(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let pawn = alive(ctx, p)?;
    let mut run = player::running(p).ok_or_else(|| ctx.tr("err_no_timer", &[]))?;
    let now = game::now(ctx);
    if run.is_paused() {
        let back = player::pause_spot(p);
        pawns::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
        if let Some(s) = back {
            pawns::teleport_to(pawn, &s, true);
        }
        run.resume(now);
        player::set_run(p, &run);
        player::set_pause_spot(p, None);
        player::reset_jump(p);
        return Ok(ctx.tr("msg_resumed", &[]));
    }
    if !config::get(ctx).pause_in_air && !pawns::on_ground(pawn) {
        return Err(ctx.tr("err_pause_in_air", &[]).into());
    }
    if pawns::is_noclip(pawn) {
        return Err(ctx.tr("err_cp_noclip", &[]).into());
    }
    player::set_pause_spot(p, pawns::spot_of(pawn));
    run.pause(now);
    player::set_run(p, &run);
    pawns::set_move_type(pawn, MoveType_t::MOVETYPE_NONE);
    pawn.as_entity().teleport(None, None, Some(Vector::default()));
    Ok(ctx.tr("msg_paused", &[]))
}

/// Back to the start (where you last started), timer off until you start again.
#[action(group = "run", permission = "kz.use", image = "i-voterestartmatch", order = 7, player_only, aliases = "start", close, when = "csrs::modes::is_on")]
fn r(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    game::stop_timer(ctx, p, None);
    let mine = player::start_pos(p);
    let target = mine.map(|s| (s.spot.pos, Some(s.spot.ang))).or_else(|| game::start_spot(ctx, mine.map(|s| s.track).unwrap_or_default()));
    match (target, pawns::live_pawn(p)) {
        (Some((pos, ang)), Some(pawn)) => {
            if pawns::is_noclip(pawn) || pawn.move_type() == MoveType_t::MOVETYPE_NONE {
                pawns::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
            }
            pawns::teleport(p, pos, ang);
            player::reset_jump(p);
        }
        _ => {
            // No start known yet: a fresh spawn.
            let c = p.controller().ok_or_else(|| ctx.tr("err_only_players", &[]))?;
            if !matches!(p.team(), Team::CounterTerrorist | Team::Terrorist) {
                return Err(ctx.tr("err_join_team", &[]).into());
            }
            c.respawn();
        }
    }
    Ok(String::new())
}

/// Stop your timer.
#[action(group = "run", permission = "kz.use", image = "i-emptyclock", order = 8, player_only, aliases = "stoptimer", when = "csrs::modes::is_on")]
fn stop(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    if !game::stop_timer(ctx, p, None) {
        return Err(ctx.tr("err_no_timer", &[]).into());
    }
    Ok(ctx.tr("msg_timer_stopped", &[]))
}

/// Fly through walls (toggle). Stops your timer.
#[action(group = "run", permission = "kz.use", image = "i-exojump", order = 9, player_only, close, aliases = "noclip", when = "csrs::modes::is_on")]
fn nc(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    if !config::get(ctx).allow_noclip {
        return Err(ctx.tr("err_noclip_off", &[]).into());
    }
    let pawn = alive(ctx, p)?;
    let on = !pawns::is_noclip(pawn);
    if on {
        game::stop_timer(ctx, p, None);
    }
    pawns::set_move_type(pawn, if on { MoveType_t::MOVETYPE_NOCLIP } else { MoveType_t::MOVETYPE_WALK });
    player::reset_jump(p);
    Ok(ctx.tr(if on { "msg_noclip_on" } else { "msg_noclip_off" }, &[]))
}

// ---------------------------------------------------------------------------
// Personal switches
// ---------------------------------------------------------------------------

/// Show or hide your timer and speed display.
#[action(group = "me", permission = "kz.use", image = "i-photo_timer", order = 20, player_only, when = "csrs::modes::is_on")]
fn kzhud(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let on = !course::hud_on(p);
    course::set_hud_on(p, on);
    if !on {
        csrs::ui::clear_status(p);
    }
    Ok(ctx.tr(if on { "msg_hud_on" } else { "msg_hud_off" }, &[]))
}

/// Turn your jump stats messages on or off.
#[action(group = "me", permission = "kz.use", image = "i-pet_activity_jump", order = 21, player_only, aliases = "jumpstats", when = "csrs::modes::is_on")]
fn ljstats(ctx: &mut Ctx) -> Result<String> {
    let p = kz_player(ctx)?;
    let mut prefs = player::prefs(p);
    prefs.jumpstats = !prefs.jumpstats;
    player::set_prefs(p, prefs);
    Ok(ctx.tr(if prefs.jumpstats { "msg_jumpstats_on" } else { "msg_jumpstats_off" }, &[]))
}

// ---------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------

pub fn kind_choices(_ctx: &Ctx) -> Vec<Choice> {
    RunKind::ALL.iter().map(|k| Choice { value: k.key().into(), label: k.label().into(), ..Default::default() }).collect()
}

/// A time's line: "1:02.50 · 3 TPs".
fn record_line(ctx: &Ctx, r: &Time) -> String {
    let tps = ctx.tr("ui_tps", &[("n", &r.teleports.to_string())]);
    format!("{} · {tps}", time(r.ms))
}

/// How far a time is behind the record ("" for the record itself).
fn gap(ms: u64, record: u64) -> String {
    if ms > record { format::diff(ms, record, 2) } else { String::new() }
}

/// Your personal bests on this map.
#[view(group = "records", permission = "kz.use", image = "i-xp_rank", order = 10, aliases = "kzpb")]
fn pb(ctx: &mut Ctx, #[param(title = "Player", desc = "SteamID or online player (default: you)")] player: Option<SteamId>) -> View {
    let map = ctx.map_name();
    let store = ctx.store();
    let steamid = player.map(|s| s.0).or_else(|| ctx.caller().player().map(|p| p.steamid())).unwrap_or(0);
    let mut v = View::new(ctx.tr("view_pb_title", &[("map", &map)]));
    let mut lines = Vec::new();
    for id in records::boards(&store, &map) {
        let Some(kind) = RunKind::parse(&id.style) else { continue };
        let (rank, total, best, r) = match game::course(ctx, |w| {
            let b = w.records.board(&store, id.track, &id.style);
            b.pb(steamid).map(|(rank, r)| (rank, b.times.len(), b.times[0].ms, r.clone()))
        }) {
            Some(x) => x,
            None => continue,
        };
        let title = format!("{} · {}", course_name(ctx, ctx.caller().player(), id.track), kind.label());
        lines.push(
            Line::new([title.clone(), time(r.ms), r.teleports.to_string(), format!("#{rank}/{total}"), gap(r.ms, best)])
                .on_click(run_action("top", &[kind.key(), &id.track.course().to_string()])),
        );
        let rank_s = ctx.tr("ui_rank", &[("rank", &rank.to_string()), ("total", &total.to_string())]);
        v = v.row(
            Row::new(title)
                .subtitle(record_line(ctx, &r))
                .meta(rank_s)
                .tone(if rank == 1 { Tone::Good } else { Tone::Info })
                .field("course", id.track.course())
                .field("board", kind.key())
                .field("ms", r.ms)
                .field("rank", rank)
                .link(Link::new(ctx.tr("ui_l_top", &[]), "top", &[kind.key(), &id.track.course().to_string()])),
        );
    }
    let wide = |key: &str| Column::number(ctx.tr(key, &[])).width("w-1/6");
    let columns = [Column::text(ctx.tr("view_col_course", &[])), wide("view_col_time"), Column::number(ctx.tr("view_col_tps", &[])), Column::number(ctx.tr("view_col_place", &[])), wide("view_col_gap")];
    v.empty(ctx.tr("view_pb_none", &[])).table(Table::new(columns).lines(lines))
}

/// The fastest times on this map.
#[view(group = "records", permission = "kz.use", image = "i-trophy", order = 11, aliases = "wr,maptop,kztop")]
fn top(
    ctx: &mut Ctx,
    #[param(title = "Board", default = "pro", choices_from = "crate::actions::kind_choices")] board: String,
    #[param(title = "Course", default = "0", min = 0)] course: u32,
    #[param(title = "Page", default = "1", min = 1)] page: u32,
) -> View {
    let kind = RunKind::parse(&board).unwrap_or(RunKind::Pro);
    let track = Track::from_course(course);
    let map = ctx.map_name();
    let store = ctx.store();
    // What the switches choose from: the courses with times (and this one), PRO and TP.
    let mut courses: Vec<Track> = records::boards(&store, &map).into_iter().map(|b| b.track).chain([track]).collect();
    courses.sort();
    courses.dedup();
    let mut per = config::get(ctx).top_rows.clamp(1, 50) as usize;
    if csrs::action::surface() == "ui" {
        // A page of the list is a page of the window: room for the switches.
        let switches = 1 + if courses.len() > 1 { courses.len().div_ceil(csrs::ui::BLOCK_COLS) } else { 0 };
        per = per.min(Table::LINES.saturating_sub(switches).max(1));
    }
    let course_s = course_name(ctx, ctx.caller().player(), track);
    let mut v = View::new(ctx.tr("view_top_title", &[("map", &map), ("course", &course_s), ("kind", kind.label())]));
    let times = game::course(ctx, |w| w.records.board(&store, track, kind.key()).times.clone());
    let (rows, page_i, pages) = csrs::ui::page(&times, page.saturating_sub(1) as usize, per);
    let me = ctx.caller().player().map(|p| p.steamid());
    let best = times.first().map_or(0, |r| r.ms);
    let mut lines = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let rank = page_i * per + i + 1;
        let mut cells = vec![r.name.clone(), time(r.ms), gap(r.ms, best)];
        if kind == RunKind::Tp {
            cells.push(r.teleports.to_string());
        }
        lines.push(Line::new(cells).place(rank).me(Some(r.steamid) == me));
        let row = Row::new(format!("#{rank} {}", r.name))
            .subtitle(record_line(ctx, r))
            .tone(if Some(r.steamid) == me { Tone::Good } else if rank == 1 { Tone::Info } else { Tone::Muted })
            .field("rank", rank)
            .field("steamid", r.steamid.to_string())
            .field("ms", r.ms)
            .field("teleports", r.teleports);
        v = v.row(row);
    }
    if pages > 1 {
        // The window has arrows instead.
        if csrs::action::surface() != "ui" {
            v = v.text(ctx.tr("view_page", &[("page", &(page_i + 1).to_string()), ("pages", &pages.to_string())]));
        }
    }
    let wide = |key: &str| Column::number(ctx.tr(key, &[])).width("w-1/5");
    let mut columns = vec![Column::place(), Column::text(ctx.tr("view_col_player", &[])), wide("view_col_time"), wide("view_col_gap")];
    if kind == RunKind::Tp {
        columns.push(Column::number(ctx.tr("view_col_tps", &[])));
    }
    let course = track.course().to_string();
    v.empty(ctx.tr("view_top_none", &[]))
        .chips(courses.iter().map(|c| (course_name(ctx, ctx.caller().player(), *c), *c == track, run_action("top", &[kind.key(), &c.course().to_string()]))))
        .chips(RunKind::ALL.into_iter().map(|k| (k.label().to_string(), k == kind, run_action("top", &[k.key(), &course]))))
        .table(Table::new(columns).lines(lines))
        .paged(page_i + 1, pages, |n| Link::new("", "top", &[kind.key(), &course, &n.to_string()]))
}

/// Remove a player's times on this map (all courses and boards).
#[action(group = "admin", permission = "kz.records.admin", image = "i-remove", order = 34, danger, confirm = "Remove every time of {player} on this map?")]
fn kzdeltimes(ctx: &mut Ctx, player: SteamId) -> Result<String> {
    let store = ctx.store();
    let n = game::course(ctx, |w| w.records.remove_player(&store, player.0))?;
    if n == 0 {
        return Err(ctx.tr("err_no_times", &[]).into());
    }
    Ok(ctx.tr("msg_times_removed", &[("n", &n.to_string()), ("map", &ctx.map_name())]))
}

// ---------------------------------------------------------------------------
// Admin zones (for maps without timer buttons), in zones/<map>.toml
// ---------------------------------------------------------------------------

const K_CORNER: &str = "kz_zone_corner";

/// The zone a `zone` + `course` parameter pair names (`start` / `end`, 0 = main).
fn zone_kind(ctx: &Ctx, zone: &str, course: u32) -> std::result::Result<ZoneKind, String> {
    ZoneKind::from_parts(zone, course).filter(|k| k.track().is_some()).ok_or_else(|| ctx.tr("err_zone_kind", &[]))
}

/// `start` / `end` and the course of a drawn zone (other kinds: the file's own name).
fn zone_key(kind: ZoneKind) -> (&'static str, u32) {
    match kind {
        ZoneKind::Start(t) => ("start", t.course()),
        ZoneKind::End(t) => ("end", t.course()),
        other => other.parts(),
    }
}

/// Draw a start or end zone: run it with point 1 standing in one corner, then point 2 in the opposite one.
#[action(group = "admin", permission = "kz.zones", image = "i-map_hostage_zone", order = 30, player_only)]
fn kzzone(
    ctx: &mut Ctx,
    #[param(title = "Zone", choices = "start,end")] zone: String,
    #[param(title = "Corner", choices = "1,2")] point: u32,
    #[param(title = "Course", desc = "0 = main course, 1.. = bonus", default = "0", min = 0)] course: u32,
) -> Result<String> {
    let p = ctx.caller().player_only();
    let kind = zone_kind(ctx, &zone, course)?;
    let key = zone_key(kind).0;
    let here = pawns::position(p).ok_or_else(|| ctx.tr("err_must_be_alive", &[]))?;
    if point <= 1 {
        p.data().set(K_CORNER, &Some((kind, here)))?;
        return Ok(ctx.tr("msg_zone_corner", &[("zone", key)]));
    }
    let first = p.data().get::<Option<(ZoneKind, Vector)>>(K_CORNER).flatten();
    let Some((_, a)) = first.filter(|(k, _)| *k == kind) else {
        return Err(ctx.tr("err_zone_corner_first", &[("zone", key)]).into());
    };
    let b = Aabb::from_corners(a, here, config::get(ctx).zone_min_height);
    let [x, y, z] = b.size();
    if x < 8 || y < 8 {
        return Err(ctx.tr("err_zone_small", &[]).into());
    }
    game::course(ctx, |w| {
        w.zones.file.set_box(kind, b);
        game::save_zones(ctx, w)
    })?;
    p.data().set(K_CORNER, &None::<(ZoneKind, Vector)>)?;
    let dims = format!("{x} x {y} x {z}");
    Ok(ctx.tr("msg_zone_saved", &[("zone", key), ("course", &course_name(ctx, Some(p), Track::from_course(course))), ("size", &dims)]))
}

/// Delete a zone drawn with !kzzone on this map.
#[action(group = "admin", permission = "kz.zones", image = "i-remove", order = 31, danger, confirm = "Delete the {zone} zone?")]
fn kzdelzone(
    ctx: &mut Ctx,
    #[param(title = "Zone", choices = "start,end")] zone: String,
    #[param(title = "Course", default = "0", min = 0)] course: u32,
) -> Result<String> {
    let kind = ZoneKind::from_parts(&zone, course).ok_or_else(|| ctx.tr("err_zone_kind", &[]))?;
    let removed = game::course(ctx, |w| -> Result<bool> {
        if !w.zones.file.remove_box(kind) {
            return Ok(false);
        }
        game::save_zones(ctx, w)?;
        Ok(true)
    })?;
    if !removed {
        return Err(ctx.tr("err_no_zone", &[]).into());
    }
    Ok(ctx.tr("msg_zone_deleted", &[("zone", zone_key(kind).0)]))
}

/// The zones drawn on this map.
#[view(group = "admin", permission = "kz.zones", image = "i-map_hostage_zone", order = 32)]
fn kzzones(ctx: &mut Ctx) -> View {
    let boxes = game::course(ctx, |w| w.zones.boxes.clone());
    let who = ctx.caller().player();
    let mut v = View::new(ctx.tr("view_zones_title", &[("map", &ctx.map_name())])).text(ctx.tr("view_zones_intro", &[]));
    for (kind, b) in boxes {
        let (key, course) = zone_key(kind);
        let [x, y, z] = b.size();
        let c = b.floor_center();
        v = v.row(
            Row::new(format!("{} · {key}", course_name(ctx, who, Track::from_course(course))))
                .subtitle(format!("{x} x {y} x {z}"))
                .meta(format!("{:.0} {:.0} {:.0}", c.x, c.y, c.z))
                .field("kind", key)
                .field("course", course)
                .link(Link::new(ctx.tr("ui_l_delete", &[]), "kzdelzone", &[key, &course.to_string()]).danger()),
        );
    }
    v.empty(ctx.tr("view_zones_none", &[]))
}
