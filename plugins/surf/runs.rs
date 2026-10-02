//! Players' runs: zone events from trigger outputs and drawn boxes go through
//! each player's [`Run`], and what comes out becomes splits, finishes,
//! records, chat lines and the `surf.record` event.

use csrs::prelude::*;

use csrs::timer::{self, Effect, Finish, Run, StageBest, Submitted, Time, Track, ZoneEvent, ZoneKind, game};

use crate::config::{self, Settings};
use crate::util::{self, colored_diff, time3, track_name};
use crate::world::{self, STYLE};

const K_RUN: &str = "run";

pub fn run_of(p: Player) -> Run {
    p.data().get(K_RUN).unwrap_or_default()
}

pub fn save_run(p: Player, r: &Run) {
    let _ = p.data().set(K_RUN, r);
}

/// Stops a player's timer.
pub fn reset(p: Player) {
    let mut r = run_of(p);
    if r != Run::default() {
        r.reset();
        save_run(p, &r);
    }
}

/// Stops everyone's timer (mode start/end, map change).
pub fn reset_all(ctx: &Ctx) {
    for p in ctx.players() {
        save_run(p, &Run::default());
    }
    world::with(ctx, |w| w.tracker.clear());
}

/// The server tick, as the runs count it.
pub fn now(ctx: &Ctx) -> i64 {
    ctx.tick() as i64
}

/// One zone event for one player.
pub fn zone_event(ctx: &Ctx, p: Player, ev: ZoneEvent) {
    if !world::active() || p.is_bot() || !p.is_connected() {
        return;
    }
    let mut r = run_of(p);
    let Some(effect) = r.handle(ev, now(ctx)) else { return };
    save_run(p, &r);
    on_effect(ctx, p, &r, effect);
}

/// Puts a player in the state "standing in the start of `track`" (after a
/// teleport there: the trigger may not fire again if they were already in it).
pub fn place_in_start(ctx: &Ctx, p: Player, track: Track) {
    let mut r = run_of(p);
    r.handle(ZoneEvent::Enter(ZoneKind::Start(track)), now(ctx));
    save_run(p, &r);
}

fn on_effect(ctx: &Ctx, p: Player, r: &Run, effect: Effect) {
    let cfg = config::get(ctx);
    match effect {
        Effect::EnteredStart { track, .. } => {
            // The HUD shows this track's best times from now on (it never reads the store itself).
            world::with(ctx, |w| {
                w.times(ctx, track);
            });
        }
        Effect::Started { .. } => {
            game::enforce_cap(p, cfg.start_speed_cap);
        }
        Effect::Stage { stage, at, prev_stage, segment } => {
            if stage == prev_stage + 1 {
                stage_time(ctx, &cfg, p, prev_stage, segment);
            }
            let (pb, wr) = world::with(ctx, |w| {
                let t = w.times(ctx, Track::Main);
                (t.pb(p.steamid()).and_then(|(_, x)| x.stage_split(stage)), t.record().and_then(|x| x.stage_split(stage)))
            });
            let vs = versus(ctx, p, at, pb, wr);
            util::tell(ctx, p, "run_stage", &[("stage", &stage.to_string()), ("time", &time3(at)), ("vs", &vs)]);
        }
        Effect::Checkpoint { number, at } => {
            let (pb, wr) = world::with(ctx, |w| {
                let t = w.times(ctx, r.track);
                (t.pb(p.steamid()).and_then(|(_, x)| x.split(number)), t.record().and_then(|x| x.split(number)))
            });
            let vs = versus(ctx, p, at, pb, wr);
            util::tell(ctx, p, "run_checkpoint", &[("n", &number.to_string()), ("time", &time3(at)), ("vs", &vs)]);
        }
        Effect::Finished(f) => {
            // The last stage of a staged course is a stage time too.
            if f.track == Track::Main && r.stage > 1 && f.stages.len() as u32 == r.stage {
                stage_time(ctx, &cfg, p, r.stage, *f.stages.last().unwrap_or(&0));
            }
            finish(ctx, &cfg, p, &f);
        }
    }
}

/// "· PB -0.120 · WR +1.300" (empty without either).
fn versus(ctx: &Ctx, p: Player, at: u64, pb: Option<u64>, wr: Option<u64>) -> String {
    let mut parts = Vec::new();
    if let Some(pb) = pb {
        parts.push(ctx.t(Some(p), "run_vs_pb", &[("diff", &colored_diff(at, pb))]));
    }
    if let Some(wr) = wr {
        parts.push(ctx.t(Some(p), "run_vs_wr", &[("diff", &colored_diff(at, wr))]));
    }
    parts.join(" · ")
}

/// A finished stage: maybe a stage record.
fn stage_time(ctx: &Ctx, cfg: &Settings, p: Player, stage: u32, ms: u64) {
    let name = p.name();
    let best = StageBest { steamid: p.steamid(), name: name.clone(), ms };
    let beaten = world::with(ctx, |w| w.records.submit_stage(&ctx.store(), Track::Main, STYLE, stage, best));
    let previous = match beaten {
        Ok(Some(previous)) => previous,
        Ok(None) => return,
        Err(e) => return warn!("surf: saving a stage record: {}", e.message()),
    };
    let stage_s = stage.to_string();
    let line = |q: Player| {
        let beat = match &previous {
            Some(b) => ctx.t(Some(q), "rec_stage_beat", &[("diff", &colored_diff(ms, b.ms)), ("holder", &b.name)]),
            None => String::new(),
        };
        ctx.t(Some(q), "rec_stage", &[("name", &name), ("stage", &stage_s), ("time", &time3(ms)), ("beat", &beat)])
    };
    if cfg.announce_records {
        util::announce_with(ctx, None, line);
    } else {
        p.print_chat(line(p));
    }
}

/// A finished run: the player's time goes in the table; chat, records, event.
fn finish(ctx: &Ctx, cfg: &Settings, p: Player, f: &Finish) {
    let (track, time) = (f.track, f.ms);
    if time < cfg.min_run_ms {
        util::tell(ctx, p, "run_too_fast", &[("time", &time3(time))]);
        return;
    }
    let name = p.name();
    let entry = Time::from_finish(f, p.steamid(), &name, timer::unix_now());
    let keep = cfg.keep_times as usize;
    let sub = world::with(ctx, |w| {
        let s = w.times(ctx, track).submit(entry, keep);
        // Only an improved time changes what is saved (the count is kept in memory until then).
        if s.improved {
            w.save_times(ctx, track);
        }
        s
    });
    announce_finish(ctx, cfg, p, &name, track, time, &sub);
    if sub.new_record {
        announce_record(ctx, cfg, p, &name, track, time, &sub);
    }
}

/// The finish line: to everyone (`announce_finishes`) or just the player.
pub fn finish_line(ctx: &Ctx, q: Player, name: &str, track: Track, time: u64, sub: &Submitted) -> String {
    let extra = match sub.previous_pb {
        None => ctx.t(Some(q), "run_first", &[]),
        Some(pb) if sub.improved => ctx.t(Some(q), "run_new_pb", &[("diff", &colored_diff(time, pb))]),
        Some(pb) => ctx.t(Some(q), "run_slower", &[("pb", &time3(pb)), ("diff", &colored_diff(time, pb))]),
    };
    ctx.t(
        Some(q),
        "run_finished",
        &[("name", name), ("track", &track_name(ctx, Some(q), track)), ("time", &time3(time)), ("rank", &sub.rank.to_string()), ("total", &sub.total.max(sub.rank).to_string()), ("extra", &extra)],
    )
}

fn announce_finish(ctx: &Ctx, cfg: &Settings, p: Player, name: &str, track: Track, time: u64, sub: &Submitted) {
    if cfg.announce_finishes {
        util::announce_with(ctx, None, |q| finish_line(ctx, q, name, track, time, sub));
    } else {
        p.print_chat(finish_line(ctx, p, name, track, time, sub));
    }
}

/// The record line for one reader.
pub fn record_line(ctx: &Ctx, q: Player, name: &str, track: Track, time: u64, sub: &Submitted) -> String {
    let beat = match &sub.previous_record {
        Some(r) if r.steamid != 0 => ctx.t(Some(q), "rec_map_beat", &[("diff", &colored_diff(time, r.ms)), ("holder", &r.name)]),
        _ => ctx.t(Some(q), "rec_map_first", &[]),
    };
    ctx.t(Some(q), "rec_map", &[("name", name), ("track", &track_name(ctx, Some(q), track)), ("time", &time3(time)), ("beat", &beat)])
}

fn announce_record(ctx: &Ctx, cfg: &Settings, p: Player, name: &str, track: Track, time: u64, sub: &Submitted) {
    if cfg.announce_records {
        util::announce_with(ctx, None, |q| record_line(ctx, q, name, track, time, sub));
    } else {
        p.print_chat(record_line(ctx, p, name, track, time, sub));
    }
    if cfg.publish_records {
        let body = record_event(&ctx.map_name(), track, p.steamid(), name, time, sub);
        if let Err(e) = ctx.events().publish("record", &body) {
            warn!("surf: publishing the record: {}", e.message());
        }
    }
}

/// The body of `surf.record`.
pub fn record_event(map: &str, track: Track, steamid: u64, name: &str, time: u64, sub: &Submitted) -> serde_json::Value {
    let prev = sub.previous_record.as_ref();
    serde_json::json!({
        "map": map,
        "track": track.key(),
        "steamid": steamid.to_string(),
        "name": name,
        "time_ms": time,
        "time": time3(time),
        "previous_ms": prev.map(|r| r.ms),
        "previous_steamid": prev.map(|r| r.steamid.to_string()),
        "previous_name": prev.map(|r| r.name.clone()),
    })
}

// ---------------------------------------------------------------------------
// Where the events come from
// ---------------------------------------------------------------------------

/// A zone trigger was touched (`enter`) or left.
fn trigger(ctx: &Ctx, out: &Output, enter: bool) -> HookResult {
    if !world::active() {
        return HookResult::Continue;
    }
    if let Some((p, kind)) = world::with(ctx, |w| game::output_zone(out, |n| w.zones.entity_kind(n))) {
        zone_event(ctx, p, if enter { ZoneEvent::Enter(kind) } else { ZoneEvent::Leave(kind) });
    }
    HookResult::Continue
}

#[entity_output("trigger_multiple", "OnStartTouch")]
fn trigger_touched(ctx: &mut Ctx, out: Output) -> HookResult {
    trigger(ctx, &out, true)
}

#[entity_output("trigger_multiple", "OnEndTouch")]
fn trigger_left(ctx: &mut Ctx, out: Output) -> HookResult {
    trigger(ctx, &out, false)
}

/// Drawn zones: player positions against the boxes (only maps that have some).
#[handler]
fn tick_zones(ctx: &mut Ctx) {
    if !world::active() {
        return;
    }
    let players: Vec<Player> = ctx.players().filter(|p| !p.is_bot()).collect();
    let events: Vec<(Player, Vec<ZoneEvent>)> = world::with(ctx, |w| {
        if w.zones.boxes.is_empty() {
            return Vec::new();
        }
        players.iter().map(|p| (*p, w.tracker.update(p.slot, game::position(*p), &w.zones.boxes))).filter(|(_, e)| !e.is_empty()).collect()
    });
    for (p, evs) in events {
        for ev in evs {
            zone_event(ctx, p, ev);
        }
    }
}

#[event]
fn run_player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    if let Some(p) = ev.userid() {
        reset(p);
        world::with(ctx, |w| w.tracker.forget(p.slot));
    }
}

#[event]
fn run_player_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) {
    if let Some(p) = ev.userid() {
        reset(p);
        world::with(ctx, |w| w.tracker.forget(p.slot));
    }
}

#[on_player_disconnect]
fn run_player_left(ctx: &mut Ctx, p: Player) {
    world::with(ctx, |w| {
        w.tracker.forget(p.slot);
        w.hud_last.remove(&p.slot);
    });
}

// ---------------------------------------------------------------------------
// Teleports
// ---------------------------------------------------------------------------

/// Sends a player to a zone (start of a track, a stage). Starts put them in
/// the start state; anything else stops the timer.
pub fn send_to(ctx: &Ctx, p: Player, kind: ZoneKind) -> std::result::Result<(), String> {
    if game::live_pawn(p).is_none() {
        return Err(util::tr(ctx, "err_dead", &[]));
    }
    let spot = world::with(ctx, |w| {
        w.ensure_scanned(ctx);
        w.zones.spot(kind)
    });
    let Some((pos, ang)) = spot else {
        // No zone known: the map's spawn is where surf maps start.
        if kind == ZoneKind::Start(Track::Main)
            && let Some(c) = p.controller()
            && c.respawn()
        {
            reset(p);
            return Ok(());
        }
        return Err(util::tr(ctx, "err_no_zone", &[]));
    };
    if !game::teleport(p, pos, ang) {
        return Err(util::tr(ctx, "err_dead", &[]));
    }
    world::with(ctx, |w| w.tracker.forget(p.slot));
    match kind {
        ZoneKind::Start(track) => place_in_start(ctx, p, track),
        _ => reset(p),
    }
    Ok(())
}
