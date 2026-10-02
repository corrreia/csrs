//! The timer in play: starting and finishing runs (from the map's buttons and
//! triggers or admin zones), stopping them when something would cheat the
//! clock, records and their announcements, jump stats, noblock.

use csrs::prelude::*;
use csrs::schema::{CCSPlayerPawn, MoveType_t};

use crate::config::{self, Settings};
use crate::player::{self, StartPos};
use crate::timer::jumps::{Jump, JumpKind};
use crate::timer::records::{self, Record};
use crate::timer::run::{Run, RunKind};
use crate::timer::spot::{self, Spot};
use crate::timer::zones::{self, MapZones, ZoneId, ZoneKind};
use crate::timer::{self, format_diff, format_time};
use crate::util::{self, announce, announce_except, course_name, tell};

/// Store key prefixes (`<prefix><map>`).
pub const RECORDS: &str = "records:";
pub const ZONES: &str = "zones:";
/// kv: this map's admin zones (read every tick, so not from the store).
const K_ZONES_CACHE: &str = "zones_cache";

pub fn now(ctx: &Ctx) -> i64 {
    ctx.tick() as i64
}

// ---------------------------------------------------------------------------
// Zones drawn by admins
// ---------------------------------------------------------------------------

pub fn cached_zones(ctx: &Ctx) -> MapZones {
    ctx.kv().get(K_ZONES_CACHE).unwrap_or_default()
}

/// Re-reads this map's zones into the per-tick cache.
pub fn refresh_zones(ctx: &Ctx) {
    let z = zones::load(ctx, ZONES, &ctx.map_name());
    let _ = ctx.kv().set(K_ZONES_CACHE, &z);
}

pub fn save_zones(ctx: &Ctx, z: &MapZones) -> Result<()> {
    zones::save(ctx, ZONES, &ctx.map_name(), z)?;
    ctx.kv().set(K_ZONES_CACHE, z)
}

/// A player stepped into a zone (an admin box or the map's trigger).
pub fn zone_entered(ctx: &Ctx, p: Player, (kind, course): ZoneId) {
    match kind {
        ZoneKind::Start => {
            // Standing in the start zone: the clock waits until they leave.
            if player::run(p).is_some() {
                player::set_run(p, None);
            }
            if let Some(pawn) = spot::live_pawn(p)
                && let Some(s) = spot::spot_of(pawn)
            {
                player::set_start_pos(p, Some(StartPos { course, spot: Spot { vel: Vector::default(), ..s } }));
            }
        }
        ZoneKind::End => finish(ctx, p, course),
    }
}

/// A player left a zone.
pub fn zone_left(ctx: &Ctx, p: Player, (kind, course): ZoneId) {
    if kind == ZoneKind::Start {
        start_timer(ctx, p, course, false);
    }
}

// ---------------------------------------------------------------------------
// Starting, stopping, finishing
// ---------------------------------------------------------------------------

/// Starts (or restarts) the player's run of `course`. `here_is_start`: this
/// spot becomes their `!start` position (a start button; zones set it on entry).
pub fn start_timer(ctx: &Ctx, p: Player, course: u32, here_is_start: bool) -> bool {
    if !util::active(ctx) || p.is_bot() {
        return false;
    }
    let Some(pawn) = spot::live_pawn(p) else { return false };
    if spot::is_noclip(pawn) {
        tell(ctx, p, "msg_no_start_noclip", &[]);
        return false;
    }
    let cfg = config::get(ctx);
    if here_is_start && let Some(s) = spot::spot_of(pawn) {
        player::set_start_pos(p, Some(StartPos { course, spot: Spot { vel: Vector::default(), ..s } }));
    }
    if cfg.clear_checkpoints_on_start {
        player::set_checkpoints(p, &Default::default());
    }
    player::set_pause_spot(p, None);
    player::set_run(p, Some(&Run::start(course, now(ctx))));
    let key = if course == 0 { "msg_timer_started" } else { "msg_timer_started_bonus" };
    tell(ctx, p, key, &[("course", &course_name(ctx, Some(p), course))]);
    true
}

/// Ends the player's run without a time. `why` is told to them (None = silently).
pub fn stop_timer(ctx: &Ctx, p: Player, why: Option<&str>) -> bool {
    if player::run(p).is_none() {
        return false;
    }
    player::set_run(p, None);
    if player::pause_spot(p).is_some() {
        player::set_pause_spot(p, None);
        if let Some(pawn) = spot::live_pawn(p)
            && pawn.move_type() == MoveType_t::MOVETYPE_NONE
        {
            spot::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
        }
    }
    if let Some(key) = why {
        tell(ctx, p, key, &[]);
    }
    true
}

/// The player reached the end of `course`.
pub fn finish(ctx: &Ctx, p: Player, course: u32) {
    let Some(run) = player::run(p) else { return };
    if run.course != course || run.is_paused() || p.is_bot() {
        return;
    }
    let f = run.finish(now(ctx));
    player::set_run(p, None);
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    let mut recs = records::load(ctx, RECORDS, &map);
    let rec = Record { steamid: p.steamid(), name: p.name(), ticks: f.ticks, checkpoints: f.checkpoints, teleports: f.teleports, at: timer::unix_now() };
    let res = recs.submit(course, f.kind, rec, cfg.tp_board_includes_pro, cfg.max_records_per_board);
    if let Err(e) = records::save(ctx, RECORDS, &map, &recs) {
        warn!("kz: couldn't save the records of {map}: {}", e.message());
    }

    let time = format_time(f.ticks);
    let name = p.name();
    let base = [("name", name.clone()), ("time", time.clone()), ("kind", f.kind.label().to_string()), ("tps", f.teleports.to_string()), ("cps", f.checkpoints.to_string())];
    // Everyone reads the course name in their own language.
    for q in ctx.players().filter(|q| !q.is_bot()) {
        let mut a = base.to_vec();
        a.push(("course", course_name(ctx, Some(q), course)));
        let key = if f.kind == RunKind::Pro { "msg_finished_pro" } else { "msg_finished_tp" };
        q.print_chat(ctx.t(Some(q), key, &util::args(&a)));
    }

    let Some(own) = res.own(f.kind) else { return };
    let rank = [("rank", own.rank.to_string()), ("total", own.total.to_string())];
    if own.map_record {
        let prev = own.previous_record.as_ref();
        for q in ctx.players().filter(|q| !q.is_bot()) {
            let mut a = base.to_vec();
            a.push(("course", course_name(ctx, Some(q), course)));
            match prev {
                Some(r) => {
                    a.push(("diff", format_diff(f.ticks - r.ticks)));
                    a.push(("holder", r.name.clone()));
                    q.print_chat(ctx.t(Some(q), "msg_record_beaten", &util::args(&a)));
                }
                None => q.print_chat(ctx.t(Some(q), "msg_record_first", &util::args(&a))),
            }
        }
        if cfg.publish_records {
            publish_record(ctx, &map, course, f.kind, p, f.ticks, f.teleports, prev);
        }
    } else if own.improved {
        let mut a = base.to_vec();
        a.extend(rank.iter().cloned());
        let key = match own.previous {
            Some(prev) => {
                a.push(("diff", format_diff(f.ticks - prev)));
                "msg_pb_improved"
            }
            None => "msg_pb_first",
        };
        if cfg.announce_pbs {
            announce(ctx, key, &util::args(&a));
        } else {
            tell(ctx, p, key, &util::args(&a));
        }
    } else if let Some(prev) = own.previous {
        let mut a = vec![("diff", format_diff(f.ticks - prev)), ("pb", format_time(prev))];
        a.extend(rank.iter().cloned());
        tell(ctx, p, "msg_pb_missed", &util::args(&a));
    }
    // A PRO run can also be the fastest run overall.
    if f.kind == RunKind::Pro
        && let Some(tp) = &res.tp
        && tp.map_record
    {
        // (Not for the very first time on the map: that is the record already announced.)
        if tp.previous_record.is_some() {
            announce(ctx, "msg_record_overall_too", &util::args(&base));
        }
        if cfg.publish_records {
            publish_record(ctx, &map, course, RunKind::Tp, p, f.ticks, f.teleports, tp.previous_record.as_ref());
        }
    }
}

/// `kz.record` for the supervisor's extensions.
#[allow(clippy::too_many_arguments)]
fn publish_record(ctx: &Ctx, map: &str, course: u32, kind: RunKind, p: Player, ticks: i64, teleports: u32, previous: Option<&Record>) {
    let body = serde_json::json!({
        "map": map,
        "course": course,
        "board": kind.key(),
        "steamid": p.steamid().to_string(),
        "name": p.name(),
        "ticks": ticks,
        "seconds": timer::ticks_to_secs(ticks),
        "time": format_time(ticks),
        "teleports": teleports,
        "previous": previous.map(|r| serde_json::json!({
            "steamid": r.steamid.to_string(),
            "name": r.name,
            "ticks": r.ticks,
            "time": format_time(r.ticks),
        })),
    });
    if let Err(e) = ctx.events().publish("record", &body) {
        warn!("kz: couldn't publish the record: {}", e.message());
    }
}

// ---------------------------------------------------------------------------
// Per tick: noclip, zones, jumps (the HUD is drawn from here too)
// ---------------------------------------------------------------------------

/// What one tick found for a player, applied after their tracking is saved.
pub struct TickResult {
    pub entered: Vec<ZoneId>,
    pub left: Vec<ZoneId>,
    pub jump: Option<Jump>,
    pub draw_hud: bool,
}

pub fn tick_player(ctx: &Ctx, p: Player, pawn: CCSPlayerPawn, cfg: &Settings, zones: &MapZones, now: i64) -> TickResult {
    let mut tr = player::tracking(p);
    let mut out = TickResult { entered: Vec::new(), left: Vec::new(), jump: None, draw_hud: false };
    // No flying through a run. Pausing (frozen) is fine.
    if spot::is_noclip(pawn) && player::run(p).is_some() {
        stop_timer(ctx, p, Some("msg_stopped_noclip"));
    }
    if let Some(s) = spot::sample(pawn, now) {
        let params = crate::timer::jumps::Params { min_jump_speed: 100.0, bhop_ticks: cfg.bhop_ticks as i64, offset: cfg.jump_distance_offset };
        out.jump = tr.jumps.sample(s, params);
        if !zones.is_empty() {
            let inside = zones.at(s.pos);
            let ch = zones::changes(&tr.zones, &inside);
            tr.zones = inside;
            out.entered = ch.entered;
            out.left = ch.left;
        }
    }
    tr.hud_wait -= 1;
    if tr.hud_wait <= 0 {
        tr.hud_wait = hud_interval_ticks(cfg);
        out.draw_hud = true;
    }
    player::set_tracking(p, &tr);
    out
}

pub fn hud_interval_ticks(cfg: &Settings) -> i64 {
    timer::secs_to_ticks(cfg.hud_interval_ms.max(15) as f64 / 1000.0).max(1)
}

/// Whether a measured jump is worth telling: flat, not too long in the air, long enough.
pub fn jump_reportable(j: &Jump, cfg: &Settings) -> bool {
    j.height.abs() <= cfg.jump_max_height_diff && timer::ticks_to_secs(j.air_ticks) <= cfg.jump_max_air_secs as f64 && j.distance >= cfg.jump_min_distance
}

pub fn report_jump(ctx: &Ctx, p: Player, j: &Jump, cfg: &Settings) {
    if !cfg.jumpstats || !player::prefs(p).jumpstats || !jump_reportable(j, cfg) {
        return;
    }
    let a = [
        ("name", p.name()),
        ("kind", j.kind.short().to_string()),
        ("distance", format!("{:.1}", j.distance)),
        ("pre", format!("{:.0}", j.pre)),
        ("max", format!("{:.0}", j.max)),
    ];
    if cfg.jump_announce_distance > 0.0 && j.distance >= cfg.jump_announce_distance && j.kind == JumpKind::LongJump {
        announce_except(ctx, Some(p), "jump_announce", &util::args(&a));
    }
    tell(ctx, p, "jump_result", &util::args(&a));
}

// ---------------------------------------------------------------------------
// Noblock
// ---------------------------------------------------------------------------

/// Players walk through each other: the pawn's collision group (saved, to put back).
pub fn apply_noblock(ctx: &Ctx, p: Player) {
    let cfg = config::get(ctx);
    if !cfg.noblock {
        return;
    }
    let Some(pawn) = spot::live_pawn(p) else { return };
    let Some(col) = pawn.collision() else { return };
    let group = cfg.noblock_collision_group.min(u8::MAX as u32) as u8;
    let attr = col.collision_attribute();
    if player::noblock_saved(p).is_none() {
        player::set_noblock_saved(p, Some((col.collision_group(), attr.map(|a| a.collision_group()).unwrap_or(0))));
    }
    col.set_collision_group(group);
    if let Some(a) = attr {
        a.set_collision_group(group);
    }
    pawn.as_entity().collision_rules_changed();
}

/// Puts the pawn's collision group back (KZ mode ending).
pub fn undo_noblock(p: Player) {
    let Some((group, attr_group)) = player::noblock_saved(p) else { return };
    player::set_noblock_saved(p, None);
    let Some(pawn) = spot::live_pawn(p) else { return };
    let Some(col) = pawn.collision() else { return };
    col.set_collision_group(group);
    if let Some(a) = col.collision_attribute() {
        a.set_collision_group(attr_group);
    }
    pawn.as_entity().collision_rules_changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reportable_jumps() {
        let cfg = Settings::default();
        let j = Jump { kind: JumpKind::LongJump, distance: 250.0, pre: 270.0, max: 290.0, height: 0.0, air_ticks: 45 };
        assert!(jump_reportable(&j, &cfg));
        assert!(!jump_reportable(&Jump { distance: 200.0, ..j }, &cfg), "too short");
        assert!(!jump_reportable(&Jump { height: 40.0, ..j }, &cfg), "landed on a block");
        assert!(!jump_reportable(&Jump { air_ticks: 200, ..j }, &cfg), "a drop");
        assert_eq!(hud_interval_ticks(&cfg), 6);
        assert_eq!(hud_interval_ticks(&Settings { hud_interval_ms: 0, ..Settings::default() }), 1);
    }
}
