//! What the plugin knows about the current map, kept in memory: its zones
//! (file + triggers), the times of the tracks played so far, the drawn-zone
//! tracker and the last HUD line per player. A cache: rebuilt after a hot
//! reload or a map change from the zone file and the store.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use csrs::prelude::*;

use crate::config::{self, Settings};
use crate::timer::records::{self, TrackTimes};
use crate::timer::zones::{NamePatterns, Track};
use crate::timer::{BoxTracker, MapZones};

pub struct World {
    pub map: String,
    pub zones: MapZones,
    pub patterns: NamePatterns,
    times: HashMap<Track, TrackTimes>,
    pub tracker: BoxTracker,
    /// Last status line sent per slot (unchanged lines aren't sent again).
    pub hud_last: HashMap<i32, String>,
}

static WORLD: Mutex<Option<World>> = Mutex::new(None);

/// Whether surf mode is on (mirrors the kv flag, for hooks that run often).
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub const K_ACTIVE: &str = "active";

pub fn set_active(ctx: &Ctx, on: bool) {
    ACTIVE.store(on, Ordering::Relaxed);
    let _ = ctx.kv().set(K_ACTIVE, &on);
}

/// After a (re)load: the flag from the kv store.
pub fn sync_active(ctx: &Ctx) {
    ACTIVE.store(ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false), Ordering::Relaxed);
}

impl World {
    fn load(ctx: &Ctx, cfg: &Settings) -> World {
        let map = ctx.map_name();
        let zones = MapZones::load(&ctx.files(), &map, cfg.use_map_triggers);
        if let Some(e) = &zones.error {
            warn!("surf: zones/{map}.toml: {e}");
        }
        World { map, zones, patterns: cfg.patterns(), times: HashMap::new(), tracker: BoxTracker::default(), hud_last: HashMap::new() }
    }

    /// A track's times (read from the store the first time).
    pub fn times(&mut self, ctx: &Ctx, track: Track) -> &mut TrackTimes {
        let map = self.map.clone();
        self.times.entry(track).or_insert_with(|| records::load(&ctx.store(), &map, track))
    }

    /// Already-loaded times only (the HUD and the menu don't read the store).
    pub fn cached_times(&self, track: Track) -> Option<&TrackTimes> {
        self.times.get(&track)
    }

    /// Writes a track's times back.
    pub fn save_times(&mut self, ctx: &Ctx, track: Track) {
        let map = self.map.clone();
        if let Some(t) = self.times.get(&track) {
            if let Err(e) = records::save(&ctx.store(), &map, track, t) {
                warn!("surf: saving times of {map} {}: {}", track.key(), e.message());
            }
            if !t.times.is_empty() {
                let _ = records::add_track(&ctx.store(), &map, track);
            }
        }
    }

    /// Finds the map's trigger zones if not done yet (the map's entities must exist).
    pub fn ensure_scanned(&mut self, ctx: &Ctx) {
        if !self.zones.scanned {
            self.zones.scan(ctx, &self.patterns);
            info!("surf: {} zone triggers on {} ({} drawn zones)", self.zones.triggers.len(), self.map, self.zones.boxes.len());
        }
    }
}

/// Runs `f` with the current map's world (loaded or reloaded as needed).
/// `f` must not call `with` again.
pub fn with<R>(ctx: &Ctx, f: impl FnOnce(&mut World) -> R) -> R {
    let mut g = WORLD.lock().unwrap_or_else(|p| p.into_inner());
    let map = ctx.map_name();
    if g.as_ref().is_none_or(|w| w.map != map) {
        *g = Some(World::load(ctx, &config::get(ctx)));
    }
    f(g.as_mut().expect("world loaded"))
}

/// Forgets everything (map change, settings that change zones).
pub fn reset() {
    *WORLD.lock().unwrap_or_else(|p| p.into_inner()) = None;
}
