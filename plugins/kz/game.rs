//! The timer in play: starting and finishing runs (from the map's buttons and
//! triggers or admin zones), stopping them when something would cheat the
//! clock, records and their announcements, jump stats, noblock.

use csrs::prelude::*;
use csrs::schema::{CCSPlayerPawn, MoveType_t};
use csrs::timer::course::{self, Course, CourseCache};
use csrs::pawns::{self, Spot};
use csrs::timer::jumps::{Jump, JumpKind, Params};
use csrs::timer::records::Submitted;
use csrs::timer::zones::{NamePatterns, Track, ZoneKind};
use csrs::timer::{self, Effect, Finish, Phase, Time, ZoneEvent, format};

use crate::config::{self, Settings};
use crate::player::{self, StartPos};
use crate::util::{self, course_name};

pub fn now(ctx: &Ctx) -> i64 {
    ctx.tick() as i64
}

/// A time as players read it: `12.34`, `1:02.50` (hundredths, truncated).
pub fn time(ms: u64) -> String {
    format::short(ms, 2)
}

/// The board a run goes on: PRO (no teleports) or TP. Its key is the run's
/// style on the `csrs::timer` boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Pro,
    Tp,
}

impl RunKind {
    pub const ALL: [RunKind; 2] = [RunKind::Pro, RunKind::Tp];

    /// The kind of a run with this many teleports.
    pub fn of(teleports: u32) -> RunKind {
        if teleports == 0 { RunKind::Pro } else { RunKind::Tp }
    }

    /// "pro" / "tp" (boards, parameters, API, events).
    pub fn key(self) -> &'static str {
        match self {
            RunKind::Pro => "pro",
            RunKind::Tp => "tp",
        }
    }

    /// "PRO" / "TP" (what players read; the same in every language).
    pub fn label(self) -> &'static str {
        match self {
            RunKind::Pro => "PRO",
            RunKind::Tp => "TP",
        }
    }

    pub fn parse(s: &str) -> Option<RunKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pro" | "p" => Some(RunKind::Pro),
            "tp" | "nub" | "overall" | "t" => Some(RunKind::Tp),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// This map's course: its zones (zones/<map>.toml + the map's buttons and
// triggers), records and drawn-zone tracker
// ---------------------------------------------------------------------------

static COURSE: CourseCache = CourseCache::new();

/// Runs `f` on this map's course (loaded the first time); `f` must not call
/// `course` again.
pub fn course<R>(ctx: &Ctx, f: impl FnOnce(&mut Course) -> R) -> R {
    COURSE.with(ctx, |ctx| Course::load(ctx, NamePatterns::default(), true), f)
}

/// Forgets this map's course: the zone file is read again when next used.
pub fn refresh_zones() {
    COURSE.reset();
}

/// Writes the zone file after an admin edit.
pub fn save_zones(ctx: &Ctx, c: &mut Course) -> Result<()> {
    let header = format!("KZ zones of {} (!kzzone)", c.map());
    c.save_zones(ctx, &header)
}

/// The zone the map entity `name` is (a timer button or trigger).
pub fn entity_kind(ctx: &Ctx, name: &str) -> Option<ZoneKind> {
    course(ctx, |c| c.zones.entity_kind(name))
}

/// Where `!r` puts a player without a start of their own: the file's saved
/// start, else the floor of the drawn start box.
pub fn start_spot(ctx: &Ctx, track: Track) -> Option<(Vector, Option<Vector>)> {
    course(ctx, |c| c.zones.spot(ZoneKind::Start(track)))
}

/// Forgets which drawn zones a player was in (death, teleport, leaving).
pub fn forget_zones(ctx: &Ctx, p: Player) {
    if csrs::modes::is_on(ctx) {
        course(ctx, |c| c.tracker.forget(p.slot));
    }
}

// ---------------------------------------------------------------------------
// Starting, stopping, finishing
// ---------------------------------------------------------------------------

fn here_is_start(p: Player, track: Track) {
    if let Some(s) = pawns::spot(p) {
        player::set_start_pos(p, Some(StartPos { track, spot: Spot { vel: Vector::default(), ..s } }));
    }
}

/// A zone event for a player: a button pressed, a trigger or drawn box
/// entered or left. Starts, restarts and finishes their run.
pub fn zone_event(ctx: &Ctx, p: Player, ev: ZoneEvent) {
    if !csrs::modes::is_on(ctx) || p.is_bot() {
        return;
    }
    let mut run = player::run(p);
    if matches!(ev, ZoneEvent::Press(ZoneKind::Start(_)) | ZoneEvent::Leave(ZoneKind::Start(_))) {
        // Only a live player who walks starts a run (a dying pawn leaves its zones too).
        let Some(pawn) = pawns::live_pawn(p) else { return };
        if pawns::is_noclip(pawn) {
            if run.phase == Phase::InStart || matches!(ev, ZoneEvent::Press(_)) {
                ctx.tell(p, "msg_no_start_noclip", &[]);
            }
            run.reset();
            player::set_run(p, &run);
            return;
        }
    }
    let effect = run.handle(ev, now(ctx));
    player::set_run(p, &run);
    match effect {
        // Standing in the start zone: the clock waits until they leave.
        Some(Effect::EnteredStart { track, .. }) => here_is_start(p, track),
        Some(Effect::Started { track, .. }) => {
            if matches!(ev, ZoneEvent::Press(_)) {
                here_is_start(p, track);
            }
            if config::get(ctx).clear_checkpoints_on_start {
                player::set_checkpoints(p, &Default::default());
            }
            player::set_pause_spot(p, None);
            let key = if track == Track::Main { "msg_timer_started" } else { "msg_timer_started_bonus" };
            ctx.tell(p, key, &[("course", &course_name(ctx, Some(p), track))]);
        }
        Some(Effect::Finished(f)) => finish(ctx, p, &f),
        _ => {}
    }
}

/// Ends the player's run without a time (standing in a start zone stays
/// so: leaving it starts the next run). `why` is told to them (None = silently).
pub fn stop_timer(ctx: &Ctx, p: Player, why: Option<&str>) -> bool {
    let Some(mut run) = player::running(p) else { return false };
    run.reset();
    player::set_run(p, &run);
    if player::pause_spot(p).is_some() {
        player::set_pause_spot(p, None);
        if let Some(pawn) = pawns::live_pawn(p)
            && pawn.move_type() == MoveType_t::MOVETYPE_NONE
        {
            pawns::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
        }
    }
    if let Some(key) = why {
        ctx.tell(p, key, &[]);
    }
    true
}

/// Puts a finished run on its board (a PRO run also on the TP board when that
/// is the overall one). Results: its own board, then the TP board for a PRO run.
fn submit(ctx: &Ctx, f: &Finish, p: Player, kind: RunKind, cfg: &Settings) -> (Option<Submitted>, Option<Submitted>) {
    let max = cfg.max_records_per_board;
    course(ctx, |c| {
        let own = c.submit(ctx, p, f, kind.key(), max);
        let tp = (kind == RunKind::Pro && cfg.tp_board_includes_pro).then(|| c.submit(ctx, p, f, RunKind::Tp.key(), max)).flatten();
        (own, tp)
    })
}

/// The player reached the end of their run's course.
pub fn finish(ctx: &Ctx, p: Player, f: &Finish) {
    let cfg = config::get(ctx);
    let map = ctx.map_name();
    let kind = RunKind::of(f.teleports);
    let (own, tp) = submit(ctx, f, p, kind, &cfg);
    let track = f.track;

    let time_s = time(f.ms);
    let name = p.name();
    let base = [("name", name.clone()), ("time", time_s.clone()), ("kind", kind.label().to_string()), ("tps", f.teleports.to_string()), ("cps", f.saves.to_string())];
    // Everyone reads the course name in their own language.
    let key = if kind == RunKind::Pro { "msg_finished_pro" } else { "msg_finished_tp" };
    ctx.announce_with(None, |q| {
        let mut a = base.to_vec();
        a.push(("course", course_name(ctx, Some(q), track)));
        ctx.t(Some(q), key, &util::args(&a))
    });

    let Some(own) = own else { return };
    let rank = [("rank", own.rank.to_string()), ("total", own.total.to_string())];
    if own.new_record {
        let prev = own.previous_record.as_ref();
        ctx.announce_with(None, |q| {
            let mut a = base.to_vec();
            a.push(("course", course_name(ctx, Some(q), track)));
            match prev {
                Some(r) => {
                    a.push(("diff", format::diff(f.ms, r.ms, 2)));
                    a.push(("holder", r.name.clone()));
                    ctx.t(Some(q), "msg_record_beaten", &util::args(&a))
                }
                None => ctx.t(Some(q), "msg_record_first", &util::args(&a)),
            }
        });
        if cfg.publish_records {
            publish_record(ctx, &map, track, kind, p, f, prev);
        }
    } else if own.improved {
        let mut a = base.to_vec();
        a.extend(rank.iter().cloned());
        let key = match own.previous_pb {
            Some(prev) => {
                a.push(("diff", format::diff(f.ms, prev, 2)));
                "msg_pb_improved"
            }
            None => "msg_pb_first",
        };
        course::announce_or_tell(ctx, p, cfg.announce_pbs, |q| ctx.t(Some(q), key, &util::args(&a)));
    } else if let Some(prev) = own.previous_pb {
        let mut a = vec![("diff", format::diff(f.ms, prev, 2)), ("pb", time(prev))];
        a.extend(rank.iter().cloned());
        ctx.tell(p, "msg_pb_missed", &util::args(&a));
    }
    // A PRO run can also be the fastest run overall.
    if let Some(tp) = &tp
        && tp.new_record
    {
        // (Not for the very first time on the map: that is the record already announced.)
        if tp.previous_record.is_some() {
            ctx.announce("msg_record_overall_too", &util::args(&base));
        }
        if cfg.publish_records {
            publish_record(ctx, &map, track, RunKind::Tp, p, f, tp.previous_record.as_ref());
        }
    }
}

/// `kz.record` for the supervisor's extensions.
fn publish_record(ctx: &Ctx, map: &str, track: Track, kind: RunKind, p: Player, f: &Finish, previous: Option<&Time>) {
    let body = serde_json::json!({
        "map": map,
        "course": track.course(),
        "board": kind.key(),
        "steamid": p.steamid().to_string(),
        "name": p.name(),
        "ms": f.ms,
        "seconds": f.ms as f64 / 1000.0,
        "time": time(f.ms),
        "teleports": f.teleports,
        "previous": previous.map(|r| serde_json::json!({
            "steamid": r.steamid.to_string(),
            "name": r.name,
            "ms": r.ms,
            "time": time(r.ms),
        })),
    });
    course::publish_record(ctx, &body);
}

// ---------------------------------------------------------------------------
// Per tick: noclip, zones, jumps (the HUD is drawn from here too)
// ---------------------------------------------------------------------------

/// What one tick found for a player, applied after their tracking is saved.
pub struct TickResult {
    pub zones: Vec<ZoneEvent>,
    pub jump: Option<Jump>,
    pub draw_hud: bool,
}

pub fn tick_player(ctx: &Ctx, p: Player, pawn: CCSPlayerPawn, cfg: &Settings, now: i64) -> TickResult {
    let mut tr = player::tracking(p);
    let mut out = TickResult { zones: Vec::new(), jump: None, draw_hud: false };
    // No flying through a run. Pausing (frozen) is fine.
    if pawns::is_noclip(pawn) && player::running(p).is_some() {
        stop_timer(ctx, p, Some("msg_stopped_noclip"));
    }
    if let Some(s) = timer::game::sample(pawn, now) {
        let params = Params { min_jump_speed: 100.0, bhop_ticks: cfg.bhop_ticks as i64, offset: cfg.jump_distance_offset };
        out.jump = tr.jumps.sample(s, params);
        out.zones = course(ctx, |c| c.box_events(p.slot, Some(s.pos)));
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
        ctx.announce_except(p, "jump_announce", &util::args(&a));
    }
    ctx.tell(p, "jump_result", &util::args(&a));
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
    let Some(pawn) = pawns::live_pawn(p) else { return };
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
    let Some(pawn) = pawns::live_pawn(p) else { return };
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
    fn run_kinds() {
        assert_eq!(RunKind::of(0), RunKind::Pro);
        assert_eq!(RunKind::of(1), RunKind::Tp);
        assert_eq!(RunKind::parse("TP"), Some(RunKind::Tp));
        assert_eq!(RunKind::parse("pro"), Some(RunKind::Pro));
        assert_eq!(RunKind::parse("x"), None);
    }

    #[test]
    fn reportable_jumps() {
        let cfg = Settings { jump_min_distance: 230.0, jump_max_height_diff: 2.0, jump_max_air_secs: 1.5, hud_interval_ms: 100, ..Settings::default() };
        let j = Jump { kind: JumpKind::LongJump, distance: 250.0, pre: 270.0, max: 290.0, height: 0.0, air_ticks: 45 };
        assert!(jump_reportable(&j, &cfg));
        assert!(!jump_reportable(&Jump { distance: 200.0, ..j }, &cfg), "too short");
        assert!(!jump_reportable(&Jump { height: 40.0, ..j }, &cfg), "landed on a block");
        assert!(!jump_reportable(&Jump { air_ticks: 200, ..j }, &cfg), "a drop");
        assert_eq!(hud_interval_ticks(&cfg), 6);
        assert_eq!(hud_interval_ticks(&Settings { hud_interval_ms: 0, ..cfg }), 1);
    }
}
