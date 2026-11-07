//! The current map's course (its zones, records and drawn-zone tracker:
//! `csrs::timer::course`), kept in memory and built again after a hot reload,
//! a map change or a change of the zone settings.

use csrs::prelude::*;
use csrs::timer::{Board, Course, CourseCache, Track};

use crate::config;

/// Surf has no styles: its boards are `times/<map>/<track>`.
pub const STYLE: &str = "";

static COURSE: CourseCache = CourseCache::new();

/// Whether surf mode is on.
pub fn active(ctx: &Ctx) -> bool {
    csrs::modes::is_on(ctx)
}

/// Runs `f` with the current map's course (loaded as needed); `f` must not
/// call `with` again.
pub fn with<R>(ctx: &Ctx, f: impl FnOnce(&mut Course) -> R) -> R {
    COURSE.with(
        ctx,
        |ctx| {
            let cfg = config::get(ctx);
            Course::load(ctx, cfg.patterns(), cfg.use_map_triggers)
        },
        f,
    )
}

/// A track's board (read from the store the first time).
pub fn times<'a>(ctx: &Ctx, c: &'a mut Course, track: Track) -> &'a mut Board {
    c.records.board(&ctx.store(), track, STYLE)
}

/// Forgets the course (map change, settings that change zones).
pub fn reset() {
    COURSE.reset();
}
