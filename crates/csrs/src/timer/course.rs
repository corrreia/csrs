//! The current map as a timed mode plays it: its zones ([`MapZones`]), its
//! records ([`Records`]) and the drawn-box tracker ([`BoxTracker`]) in one
//! [`Course`], kept in memory by a [`CourseCache`] (a plugin static) and built
//! again on a map change or when the plugin resets it (zone settings changed,
//! a hot reload). Then the finish every mode has: a run's time on its board,
//! saved when it improved ([`Course::submit`]), the lines about it to everyone
//! or the runner alone ([`announce_or_tell`]) and the `<plugin>.record` event
//! ([`publish_record`]). The texts and the event body are the plugin's.
//!
//! The players' own switch for the mode's HUD (timer and speed) is here too
//! ([`hud_on`], [`set_hud_on`]): one per player and plugin (player data is
//! each plugin's own).
//!
//! ```ignore
//! static COURSE: CourseCache = CourseCache::new();
//!
//! fn course<R>(ctx: &Ctx, f: impl FnOnce(&mut Course) -> R) -> R {
//!     COURSE.with(ctx, |ctx| Course::load(ctx, settings(ctx).patterns(), true), f)
//! }
//!
//! // A finished run:
//! if let Some(sub) = course(ctx, |c| c.submit(ctx, p, &finish, STYLE, keep)) {
//!     course::announce_or_tell(ctx, p, cfg.announce_finishes, |q| finish_line(ctx, q, &sub));
//! }
//! ```

use std::sync::Mutex;

use super::map::{BoxTracker, MapZones};
use super::records::{Records, Submitted, Time};
use super::run::{Finish, ZoneEvent};
use super::zones::{NamePatterns, ZoneFile};
use crate::entity::Vector;
use crate::{Ctx, Player};

/// The event kind of a new map record (`<plugin>.record` for extensions).
pub const RECORD_EVENT: &str = "record";

/// One map's zones, records and drawn-box tracker.
#[derive(Debug, Clone, Default)]
pub struct Course {
    pub zones: MapZones,
    pub records: Records,
    pub tracker: BoxTracker,
}

impl Course {
    /// The current map's course: its zone file (a broken one is logged and
    /// leaves the map without drawn zones), `patterns` for its own triggers
    /// and buttons, `use_entities` the server-wide setting.
    pub fn load(ctx: &Ctx, patterns: NamePatterns, use_entities: bool) -> Course {
        let map = ctx.map_name();
        let zones = MapZones::load(&ctx.files(), &map, patterns, use_entities);
        if let Some(e) = &zones.error {
            crate::warn!("{}: {}: {e}", ctx.key(), ZoneFile::path(&map));
        }
        Course { records: Records::new(&map), zones, tracker: BoxTracker::default() }
    }

    pub fn map(&self) -> &str {
        &self.zones.map
    }

    /// Finds the map's zone entities if not done yet (they must exist: not in
    /// `on_map_start` itself). True if it looked now.
    pub fn ensure_scanned(&mut self, ctx: &Ctx) -> bool {
        if self.zones.scanned {
            return false;
        }
        self.zones.scan(ctx);
        crate::info!("{}: {} zone entities on {} ({} drawn zones)", ctx.key(), self.zones.entities.len(), self.map(), self.zones.boxes.len());
        true
    }

    /// Writes the zone file after an admin's edit (`header`: its leading
    /// comment) and uses the edited zones from now on: everyone's drawn-zone
    /// state starts again.
    pub fn save_zones(&mut self, ctx: &Ctx, header: &str) -> crate::Result<()> {
        self.zones.refresh();
        self.tracker.clear();
        self.zones.save(&ctx.files(), header)
    }

    /// The drawn zones player `slot` entered or left, now at `pos` (`None`:
    /// dead or gone, which leaves them all). Nothing on maps without drawn zones.
    pub fn box_events(&mut self, slot: i32, pos: Option<Vector>) -> Vec<ZoneEvent> {
        if self.zones.boxes.is_empty() {
            self.tracker.forget(slot);
            return Vec::new();
        }
        self.tracker.update(slot, pos, &self.zones.boxes)
    }

    /// `p`'s finished run on the board of its track and `style` (`keep` times
    /// at most), saved when they improved. `None` when the store refused it
    /// (logged).
    pub fn submit(&mut self, ctx: &Ctx, p: Player, f: &Finish, style: &str, keep: usize) -> Option<Submitted> {
        let time = Time::from_finish(f, p.steamid(), &p.name(), crate::time::unix_now());
        match self.records.submit(&ctx.store(), f.track, style, time, keep) {
            Ok(s) => Some(s),
            Err(e) => {
                crate::warn!("{}: saving the times of {} {}: {}", ctx.key(), self.map(), f.track.key(), e.message());
                None
            }
        }
    }
}

/// The current map's [`Course`], loaded when first used and again after a
/// map change or [`CourseCache::reset`].
pub struct CourseCache(Mutex<Option<Course>>);

impl CourseCache {
    pub const fn new() -> CourseCache {
        CourseCache(Mutex::new(None))
    }

    /// Runs `f` on the current map's course, made with `load` when there is
    /// none or the map changed. `f` must not use the cache again (it holds it).
    pub fn with<R>(&self, ctx: &Ctx, load: impl FnOnce(&Ctx) -> Course, f: impl FnOnce(&mut Course) -> R) -> R {
        let mut g = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let map = ctx.map_name();
        if g.as_ref().is_none_or(|c| c.map() != map) {
            *g = Some(load(ctx));
        }
        f(g.as_mut().expect("course loaded above"))
    }

    /// Forgets the course (built again when next used).
    pub fn reset(&self) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

impl Default for CourseCache {
    fn default() -> CourseCache {
        CourseCache::new()
    }
}

/// A line made for each human when `everyone`, else for `p` alone (an empty
/// line isn't sent).
pub fn announce_or_tell(ctx: &Ctx, p: Player, everyone: bool, line: impl Fn(Player) -> String) {
    if everyone {
        ctx.announce_with(None, line);
    } else if p.is_connected() && !p.is_bot() {
        let text = line(p);
        if !text.is_empty() {
            p.print_chat(text);
        }
    }
}

/// Publishes a new record as `<plugin>.record` for the supervisor's
/// extensions (the body is the plugin's); a failure is logged.
pub fn publish_record(ctx: &Ctx, body: &serde_json::Value) {
    if let Err(e) = ctx.events().publish(RECORD_EVENT, body) {
        crate::warn!("{}: publishing the record: {}", ctx.key(), e.message());
    }
}

const K_HUD: &str = "timer_hud";

/// Whether `p` shows the timed mode's HUD (timer, speed): on until they turn it off.
pub fn hud_on(p: Player) -> bool {
    p.data().get::<bool>(K_HUD).unwrap_or(true)
}

/// `p` turns the timed mode's HUD on or off (taking it off the screen is the plugin's).
pub fn set_hud_on(p: Player, on: bool) {
    crate::private::warn_failed("timer hud", p.data().set(K_HUD, &on));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timer::zones::{Aabb, Track, ZoneKind};

    #[test]
    fn box_events_only_with_drawn_zones() {
        let mut c = Course::default();
        let at = Vector::new(5.0, 5.0, 5.0);
        assert!(c.box_events(1, Some(at)).is_empty());
        let start = ZoneKind::Start(Track::Main);
        c.zones.boxes = vec![(start, Aabb::new(Vector::new(0.0, 0.0, 0.0), Vector::new(10.0, 10.0, 10.0)))];
        assert_eq!(c.box_events(1, Some(at)), vec![ZoneEvent::Enter(start)]);
        assert_eq!(c.box_events(1, None), vec![ZoneEvent::Leave(start)], "dying leaves the zone");
        assert!(c.box_events(1, None).is_empty());
    }
}
