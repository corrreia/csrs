//! The speedometer and timer: the UI kit's status strip (speed, timer, stage,
//! best times), or centre text for players without the kit. Redrawn every
//! `hud_interval_ms`; a strip that didn't change isn't sent again.

use std::collections::HashMap;
use std::sync::Mutex;

use csrs::prelude::*;
use csrs::ui::{self, Accent, Status, Tone};

use csrs::timer::{Phase, Track, course, format, game, speed};

use crate::config::{self, Settings};
use crate::runs;
use crate::util::{time3, track_name};
use crate::world;

/// The last strip sent per slot (an unchanged one isn't sent again).
static LAST: Mutex<Option<HashMap<i32, String>>> = Mutex::new(None);

fn last<R>(f: impl FnOnce(&mut HashMap<i32, String>) -> R) -> R {
    f(LAST.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new))
}

/// The lines of one player's HUD (pure: tested).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    pub speed: String,
    pub timer: String,
    pub timer_tone: Option<ToneKind>,
    pub place: String,
    pub best: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToneKind {
    Good,
    Warn,
}

/// What the HUD shows, from already-known values.
pub struct Input<'a> {
    pub speed: f32,
    pub phase: Phase,
    pub elapsed: Option<u64>,
    pub last_time: Option<u64>,
    pub track_label: &'a str,
    pub stage: u32,
    pub stages: u32,
    pub pb: Option<u64>,
    pub wr: Option<u64>,
    pub decimals: u32,
}

/// Text pieces in the player's language, looked up by the caller.
pub struct Words<'a> {
    pub units: &'a str,
    pub in_start: &'a str,
    pub idle: &'a str,
    pub stage: &'a dyn Fn(u32, u32) -> String,
    pub pb: &'a dyn Fn(&str) -> String,
    pub wr: &'a dyn Fn(&str) -> String,
}

pub fn lines(i: &Input, w: &Words) -> Lines {
    let (timer, tone) = match i.phase {
        Phase::Running => (format::time(i.elapsed.unwrap_or(0), i.decimals), None),
        Phase::InStart => (w.in_start.to_string(), Some(ToneKind::Warn)),
        Phase::Finished => (i.last_time.map(time3).unwrap_or_default(), Some(ToneKind::Good)),
        Phase::Idle => (i.last_time.map(time3).unwrap_or_else(|| w.idle.to_string()), None),
    };
    let place = if i.stages > 1 && i.track_label.is_empty() { (w.stage)(i.stage.max(1), i.stages) } else { i.track_label.to_string() };
    let mut best = Vec::new();
    if let Some(pb) = i.pb {
        best.push((w.pb)(&format::time(pb, 2)));
    }
    if let Some(wr) = i.wr {
        best.push((w.wr)(&format::time(wr, 2)));
    }
    Lines { speed: format!("{:.0} {}", i.speed, w.units), timer, timer_tone: tone, place, best: best.join(" · ") }
}

/// One player's HUD now.
fn compute(ctx: &Ctx, cfg: &Settings, p: Player) -> Option<Lines> {
    let speed = speed::horizontal(game::velocity(p)?);
    let run = runs::run_of(p);
    let now = ctx.tick() as i64;
    let (stages, pb, wr) = world::with(ctx, |w| {
        let stages = w.zones.stage_count();
        // Times the run's track has loaded (the first finish or stage loads them; the HUD never reads the store).
        let t = w.records.cached(run.track, world::STYLE);
        (stages, t.and_then(|t| t.pb(p.steamid())).map(|(_, x)| x.ms), t.and_then(|t| t.record()).map(|x| x.ms))
    });
    // The main track shows its stage; a bonus shows its name.
    let label = if run.track == Track::Main && stages > 1 { String::new() } else { track_name(ctx, Some(p), run.track) };
    let tt = |k: &str| ctx.t(Some(p), k, &[]);
    let (units, in_start, idle) = (tt("hud_units"), tt("hud_in_start"), tt("hud_idle"));
    let stage = |n: u32, of: u32| ctx.t(Some(p), "hud_stage", &[("n", &n.to_string()), ("of", &of.to_string())]);
    let pbf = |t: &str| ctx.t(Some(p), "hud_pb", &[("time", t)]);
    let wrf = |t: &str| ctx.t(Some(p), "hud_wr", &[("time", t)]);
    let input = Input { speed, phase: run.phase, elapsed: run.elapsed(now), last_time: run.last_time, track_label: &label, stage: run.stage, stages, pb, wr, decimals: cfg.hud_decimals };
    Some(lines(&input, &Words { units: &units, in_start: &in_start, idle: &idle, stage: &stage, pb: &pbf, wr: &wrf }))
}

fn tone(t: Option<ToneKind>) -> Option<Tone> {
    t.map(|t| match t {
        ToneKind::Good => Tone::Good,
        ToneKind::Warn => Tone::Warn,
    })
}

/// Redraws one player.
pub fn draw(ctx: &Ctx, cfg: &Settings, p: Player) {
    let kit = ui::enabled(p);
    let lines = if course::hud_on(p) { compute(ctx, cfg, p) } else { None };
    let Some(l) = lines else {
        clear(p);
        return;
    };
    if kit && cfg.hud {
        let key = format!("{}|{}|{}|{}", l.speed, l.timer, l.place, l.best);
        let changed = last(|m| m.insert(p.slot, key.clone()).as_ref() != Some(&key));
        if changed {
            Status::new()
                .badge(ctx.t(Some(p), "hud_badge", &[]))
                .accent(Accent::Blue)
                .segment(l.speed, Some(Tone::Info))
                .segment(l.timer, tone(l.timer_tone))
                .segment(l.place, Some(Tone::Muted))
                .segment(l.best, Some(Tone::Muted))
                .show(p);
        }
    } else if !kit && cfg.center_fallback {
        let parts: Vec<&str> = [l.speed.as_str(), l.timer.as_str(), l.place.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
        p.print_center(parts.join("  |  "));
    }
}

/// Takes a player's strip away.
pub fn clear(p: Player) {
    if last(|m| m.remove(&p.slot)).is_some() {
        ui::clear_status(p);
    }
}

/// A player left: forget their last strip.
pub fn forget(p: Player) {
    last(|m| m.remove(&p.slot));
}

/// Takes everyone's strip away (surf mode ending).
pub fn clear_all(ctx: &Ctx) {
    last(|m| m.clear());
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::clear_status(p);
    }
}

#[handler]
fn tick_hud(ctx: &mut Ctx) {
    if !csrs::modes::is_on(ctx) {
        return;
    }
    let cfg = config::get(ctx);
    if !cfg.hud && !cfg.center_fallback {
        return;
    }
    for p in ctx.players().filter(|p| !p.is_bot()) {
        draw(ctx, &cfg, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words_and<R>(f: impl FnOnce(&Words) -> R) -> R {
        let stage = |n: u32, of: u32| format!("Stage {n}/{of}");
        let pb = |t: &str| format!("PB {t}");
        let wr = |t: &str| format!("WR {t}");
        f(&Words { units: "u/s", in_start: "Start", idle: "-", stage: &stage, pb: &pb, wr: &wr })
    }

    fn input(phase: Phase) -> Input<'static> {
        Input { speed: 1234.4, phase, elapsed: Some(12_345), last_time: None, track_label: "", stage: 3, stages: 5, pb: Some(60_000), wr: None, decimals: 2 }
    }

    #[test]
    fn running() {
        let l = words_and(|w| lines(&input(Phase::Running), w));
        assert_eq!(l, Lines { speed: "1234 u/s".into(), timer: "0:12.34".into(), timer_tone: None, place: "Stage 3/5".into(), best: "PB 1:00.00".into() });
    }

    #[test]
    fn other_phases() {
        let l = words_and(|w| lines(&input(Phase::InStart), w));
        assert_eq!((l.timer.as_str(), l.timer_tone), ("Start", Some(ToneKind::Warn)));
        let fin = Input { last_time: Some(61_234), wr: Some(59_000), ..input(Phase::Finished) };
        let l = words_and(|w| lines(&fin, w));
        assert_eq!((l.timer.as_str(), l.best.as_str()), ("1:01.234", "PB 1:00.00 · WR 0:59.00"));
        let idle = Input { pb: None, stages: 1, track_label: "Bonus 1", ..input(Phase::Idle) };
        let l = words_and(|w| lines(&idle, w));
        assert_eq!((l.timer.as_str(), l.place.as_str(), l.best.as_str()), ("-", "Bonus 1", ""));
    }
}
