//! What players see: the timer/speed display (the UI kit's status strip, or
//! centre text), the KZ window (checkpoints, timer, personal bests, records)
//! and the `!menu` tiles.
//!
//! The window's buttons run the plugin's actions in place (the same code as
//! `!cp`, with the same checks), then redraw.

use csrs::action::Outcome;
use csrs::prelude::*;
use csrs::schema::CCSPlayerPawn;
use csrs::ui::{self, Accent, Cell, MenuEntry, Position, Row, Status, Toast, Tone, Window, act};

use crate::config::{self, HudStyle, Settings};
use crate::game;
use crate::player;
use crate::timer::jumps::horizontal_speed;
use crate::timer::records;
use crate::timer::run::RunKind;
use crate::timer::spot;
use crate::timer::format_time;
use crate::util::{self, course_name};

fn t(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(Some(p), key, args)
}

/// An action's title in the player's language (`action.<name>` in lang/).
fn title(ctx: &Ctx, p: Player, name: &str) -> String {
    t(ctx, p, &format!("action.{name}"), &[])
}

// ---------------------------------------------------------------------------
// Timer and speed display
// ---------------------------------------------------------------------------

/// The pieces of the display (pure, for tests): time (or None without a run),
/// whether paused, speed, checkpoint and teleport counts.
#[derive(Debug, Clone, PartialEq)]
pub struct HudLine {
    pub time: Option<String>,
    pub kind: Option<RunKind>,
    pub paused: bool,
    pub speed: u32,
    pub cps: u32,
    pub tps: u32,
}

pub fn hud_line(run: Option<&crate::timer::run::Run>, now: i64, speed: f32) -> HudLine {
    HudLine {
        time: run.map(|r| format_time(r.elapsed(now))),
        kind: run.map(|r| r.kind()),
        paused: run.is_some_and(|r| r.is_paused()),
        speed: speed.max(0.0).round() as u32,
        cps: run.map(|r| r.checkpoints).unwrap_or(0),
        tps: run.map(|r| r.teleports).unwrap_or(0),
    }
}

/// Draws `viewer`'s display about `subject` (themselves, or who they spectate).
pub fn draw_hud(ctx: &Ctx, viewer: Player, subject: Player, pawn: Option<CCSPlayerPawn>, cfg: &Settings, now: i64) {
    if viewer.is_bot() || !player::prefs(viewer).hud {
        return;
    }
    let style = match cfg.hud_style() {
        HudStyle::Off => return,
        HudStyle::Auto if cfg.ui_enabled && ui::enabled(viewer) => HudStyle::Status,
        HudStyle::Auto => HudStyle::Center,
        s => s,
    };
    let speed = pawn.and_then(|pw| pw.as_entity().velocity()).map(horizontal_speed).unwrap_or(0.0);
    let run = player::run(subject);
    let line = hud_line(run.as_ref(), now, speed);
    let speed_s = t(ctx, viewer, "hud_speed", &[("speed", &line.speed.to_string())]);
    let counts = t(ctx, viewer, "hud_counts", &[("cps", &line.cps.to_string()), ("tps", &line.tps.to_string())]);
    let time = match (&line.time, line.paused) {
        (Some(tm), true) => t(ctx, viewer, "hud_paused", &[("time", tm)]),
        (Some(tm), false) => tm.clone(),
        (None, _) => t(ctx, viewer, "hud_no_timer", &[]),
    };
    let watching = (subject != viewer).then(|| t(ctx, viewer, "hud_watching", &[("name", &subject.name())]));
    match style {
        HudStyle::Status => {
            let badge = line.kind.map(|k| k.label().to_string()).unwrap_or_else(|| "KZ".into());
            let tone = match (line.kind, line.paused) {
                (_, true) => Tone::Warn,
                (Some(RunKind::Pro), _) => Tone::Good,
                (Some(RunKind::Tp), _) => Tone::Info,
                (None, _) => Tone::Muted,
            };
            let mut s = Status::new().accent(Accent::Green).badge(badge).segment(time, Some(tone)).segment(speed_s, None);
            if line.time.is_some() {
                s = s.segment(counts, Some(Tone::Muted));
            }
            if let Some(w) = watching {
                s = s.hint(w);
            }
            s.show(viewer);
        }
        _ => {
            let mut parts = vec![time, speed_s];
            if line.time.is_some() {
                parts.push(counts);
            }
            if let Some(w) = watching {
                parts.push(w);
            }
            viewer.print_center(parts.join("  |  "));
        }
    }
}

/// Hides everyone's display and window (KZ mode ending).
pub fn clear_all(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::clear_status(p);
        if p.data().get::<bool>(player::K_WINDOW).unwrap_or(false) {
            let _ = p.data().set(player::K_WINDOW, &false);
            ui::close(p);
        }
    }
}

// ---------------------------------------------------------------------------
// The KZ window
// ---------------------------------------------------------------------------

const CHECKPOINTS: [&str; 5] = ["cp", "tp", "prevcp", "nextcp", "undo"];
const TIMER: [&str; 4] = ["kzpause", "kzstart", "kzstop", "kznc"];
const MINE: [&str; 2] = ["kzhud", "ljstats"];
/// Actions after which the window closes so the player can move.
const CLOSING: [&str; 6] = ["tp", "prevcp", "nextcp", "undo", "kzstart", "kznc"];

/// What a click does (the payload of `kz_ui`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiAct {
    Run(String),
    Closed,
}

fn click(a: UiAct) -> ui::Action {
    act("kz_ui", &a)
}

fn cells(ctx: &Ctx, p: Player, keys: &[&str], active: impl Fn(&str) -> bool) -> Vec<Cell> {
    keys.iter().map(|k| Cell::new(title(ctx, p, k)).active(active(k)).on_click(click(UiAct::Run(k.to_string())))).collect()
}

fn window(ctx: &Ctx, p: Player) -> Window {
    let map = ctx.map_name();
    let run = player::run(p);
    let course = run.as_ref().map(|r| r.course).or_else(|| player::start_pos(p).map(|s| s.course)).unwrap_or(0);
    let course_s = course_name(ctx, Some(p), course);
    let status = match &run {
        Some(r) => t(ctx, p, "ui_running", &[("time", &format_time(r.elapsed(game::now(ctx)))), ("kind", r.kind().label())]),
        None => t(ctx, p, "ui_not_running", &[]),
    };
    let prefs = player::prefs(p);
    let paused = run.as_ref().is_some_and(|r| r.is_paused());
    let noclip = spot::live_pawn(p).is_some_and(spot::is_noclip);
    let (n, total) = player::checkpoints(p).position();
    let mut w = Window::new(t(ctx, p, "ui_title", &[]))
        .subtitle(format!("{map} · {course_s} · {status}"))
        .accent(Accent::Green)
        .position(Position::Right)
        .on_close(click(UiAct::Closed))
        .grid(t(ctx, p, "ui_checkpoints", &[("n", &n.to_string()), ("total", &total.to_string())]), cells(ctx, p, &CHECKPOINTS, |_| false))
        .grid(t(ctx, p, "ui_timer", &[]), cells(ctx, p, &TIMER, |k| (k == "kzpause" && paused) || (k == "kznc" && noclip)))
        .grid(t(ctx, p, "ui_mine", &[]), cells(ctx, p, &MINE, |k| if k == "kzhud" { prefs.hud } else { prefs.jumpstats }));
    // Personal bests and records of this course (one store read, on clicks only).
    let recs = records::load(ctx, game::RECORDS, &map);
    for kind in RunKind::ALL {
        let board = recs.board(course, kind);
        let wr = board.and_then(|b| b.best());
        let mine = board.and_then(|b| b.rank_of(p.steamid()));
        let sub = match wr {
            Some(r) => t(ctx, p, "ui_record_by", &[("time", &format_time(r.ticks)), ("name", &r.name)]),
            None => t(ctx, p, "ui_no_record", &[]),
        };
        let meta = match mine {
            Some((rank, r)) => t(ctx, p, "ui_your_pb", &[("time", &format_time(r.ticks)), ("rank", &rank.to_string())]),
            None => t(ctx, p, "ui_no_pb", &[]),
        };
        let row = Row::new(kind.label())
            .subtitle(sub)
            .meta(meta)
            .tone(if mine.is_some_and(|(r, _)| r == 1) { Tone::Good } else { Tone::Info })
            .button(t(ctx, p, "ui_l_top", &[]), ui::run_action("kztop", &[kind.key(), &course.to_string()]));
        w = w.row(row);
    }
    w.grid("", [Cell::new(title(ctx, p, "kzpb")).on_click(ui::run_action("kzpb", &[]))]).footer(t(ctx, p, "ui_footer", &[]))
}

/// Opens (or redraws) the KZ window.
pub fn open(ctx: &Ctx, p: Player) {
    let _ = p.data().set(player::K_WINDOW, &true);
    window(ctx, p).show(p);
}

/// Open or close the KZ window: checkpoints, timer, personal bests and records.
#[action(group = "mode", permission = "kz.use", image = "i-menu", order = 3, player_only, aliases = "kzm", hidden = "ui,api")]
fn kzmenu(ctx: &mut Ctx) -> Result<String> {
    let p = util::kz_player(ctx)?;
    if !config::get(ctx).ui_enabled || !ui::enabled(p) {
        return Err(util::tr(ctx, "err_no_ui", &[]).into());
    }
    if p.data().get::<bool>(player::K_WINDOW).unwrap_or(false) && ui::is_open(p) {
        let _ = p.data().set(player::K_WINDOW, &false);
        ui::close(p);
    } else {
        open(ctx, p);
    }
    Ok(String::new())
}

/// The hub tile while KZ mode is on.
#[handler]
fn kz_window(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    if util::active(ctx) {
        open(ctx, p);
    }
}

#[handler]
fn kz_ui(ctx: &mut Ctx, a: UiAct) -> Result<()> {
    let Some(p) = ctx.caller().player() else { return Ok(()) };
    if !util::active(ctx) {
        let _ = p.data().set(player::K_WINDOW, &false);
        ui::close(p);
        return Ok(());
    }
    match a {
        UiAct::Closed => {
            let _ = p.data().set(player::K_WINDOW, &false);
        }
        UiAct::Run(name) => {
            // Same parsing, permission node and function as every other surface.
            let out: Outcome = csrs::action::run_action(ctx, &name, &[]);
            if !out.message().is_empty() {
                let tone = if out.is_ok() { Tone::Good } else { Tone::Bad };
                Toast::new(title(ctx, p, &name)).text(colors::strip(out.message())).tone(tone).show(p);
            }
            if out.is_ok() && CLOSING.contains(&name.as_str()) {
                let _ = p.data().set(player::K_WINDOW, &false);
                ui::close(p);
            } else if util::active(ctx) {
                open(ctx, p);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// !menu
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let name = t(ctx, p, "hub_kz", &[]);
    if !util::active(ctx) {
        // A game mode, for whoever may start it; not while a match is played.
        let state: Result<String> = ctx.call("match", "state", &());
        if state.as_deref().is_ok_and(|s| crate::MATCH_IN_PROGRESS.contains(&s)) {
            return Vec::new();
        }
        let climb_map = config::get(ctx).is_climb_map(&ctx.map_name());
        return vec![MenuEntry::action(name, "kz").id("kz").subtitle(t(ctx, p, "hub_kz_off", &[])).icon("exojump").mode().highlight(climb_map).order(20)];
    }
    let mut v = Vec::new();
    if config::get(ctx).ui_enabled {
        v.push(MenuEntry::new(name, act("kz_window", &())).id("kz").subtitle(t(ctx, p, "hub_kz_on", &[])).icon("exojump").permission("kz.use").highlight(true).order(20));
    }
    v.push(MenuEntry::group(t(ctx, p, "hub_kz_admin", &[]), "admin").id("kz_admin").section("admin").icon("map_hostage_zone"));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timer::run::Run;

    #[test]
    fn hud_lines() {
        let l = hud_line(None, 100, 250.4);
        assert_eq!(l, HudLine { time: None, kind: None, paused: false, speed: 250, cps: 0, tps: 0 });
        let mut r = Run::start(0, 0);
        r.checkpoint();
        r.teleport();
        let l = hud_line(Some(&r), 64 * 61, 0.0);
        assert_eq!(l.time.as_deref(), Some("1:01.00"));
        assert_eq!(l.kind, Some(RunKind::Tp));
        assert_eq!((l.cps, l.tps), (1, 1));
        r.pause(64);
        assert!(hud_line(Some(&r), 1000, 0.0).paused);
    }

    #[test]
    fn payloads_round_trip() {
        for a in [UiAct::Run("cp".into()), UiAct::Closed] {
            let bytes = rmp_serde::to_vec(&a).unwrap();
            assert_eq!(rmp_serde::from_slice::<UiAct>(&bytes).unwrap(), a);
        }
    }

    /// Every button of the window runs an action that exists.
    #[test]
    fn window_buttons_are_actions() {
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        for a in CHECKPOINTS.iter().chain(&TIMER).chain(&MINE).chain(&CLOSING).chain(&["kzpb", "kztop", "kz", "kzoff"]) {
            assert!(names.contains(a), "no action {a}");
        }
    }
}
