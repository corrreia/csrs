//! Loading the map again on an empty server (`[server] reload_empty_map`).
//!
//! The game's clock is a 32-bit float that starts at 0 with the map. The longer
//! a map runs, the coarser its steps: 0.5 ms after about an hour, 4 ms after
//! nine, as long as a whole frame on a fast screen. Players who joined a map
//! that had been running for 12 hours saw slow animations, gone once the map
//! was loaded again. An empty server never changes its map by itself.

use std::time::{Duration, Instant};

use csrs_ipc::Phase;
use csrs_util::duration::compact as format_duration;
use csrs_util::time::unix_secs as unix_now;

use super::Sup;
use super::process::Run;
use crate::config::duration;
use crate::{game, info, warn};

/// How long nobody must have been on: somebody who lost the connection comes
/// back to the map as it was (less if `reload_empty_map` is).
const EMPTY_FOR: Duration = Duration::from_secs(5 * 60);

impl Sup {
    /// The game says a map started (the same one again too).
    pub(super) fn map_started(&mut self) {
        if let Some(p) = self.proc() {
            p.game.map_since = unix_now();
        }
    }

    pub(super) fn map_tick(&mut self) {
        let limit = duration(&self.home().cfg.server.reload_empty_map);
        // Whether anybody is on comes over the link; a hold may be a paused match.
        let free = self.link.is_some() && self.holds.is_empty() && self.checks.is_none() && self.reexec_at.is_none();
        let home = self.home().clone();
        let Run::Running(p) = &mut self.run else { return };
        if p.humans > 0 {
            p.empty_since = None;
            return;
        }
        let empty = p.empty_since.get_or_insert_with(Instant::now).elapsed();
        let Some(limit) = limit else { return };
        // While it hibernates the clock stands still.
        if !free || p.stopping.is_some() || p.hung.is_some() || p.phase != Phase::Running || empty < EMPTY_FOR.min(limit) {
            return;
        }
        let since = if p.game.map_since == 0 { p.game.started_unix } else { p.game.map_since };
        let age = Duration::from_secs(unix_now().saturating_sub(since));
        // A Workshop map can't be loaded by its name.
        if age < limit || !game::map_exists(&home, &p.game.map) {
            return;
        }
        // Counted from now, whatever comes of it: not asked for again every tick.
        p.game.map_since = unix_now();
        info!("nobody is on and {} has been running for {}: loading it again (its clock gets too coarse for smooth animations)", p.game.map, format_duration(age));
        if let Err(e) = crate::pty::write_line(&mut p.input, &format!("changelevel {}", p.game.map)) {
            warn!("loading the map again: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::process::{GameInfo, Proc};
    use super::*;
    use std::os::unix::net::UnixStream;

    const HOUR: u64 = 3600;

    /// An empty server on de_dust2, its map 3 hours old, nobody on for 10 minutes.
    fn sup(tag: &str) -> (Sup, UnixStream) {
        let mut sup = Sup::for_tests(tag);
        let maps = sup.home().csgo().join("maps");
        std::fs::create_dir_all(&maps).unwrap();
        std::fs::write(maps.join("de_dust2.vpk"), "").unwrap();
        let input = std::fs::File::create(sup.home().root.join("typed")).unwrap();
        let game = GameInfo { map: "de_dust2".into(), started_unix: unix_now() - 9 * HOUR, map_since: unix_now() - 3 * HOUR, ..Default::default() };
        let mut p = Proc::new(game, input, Instant::now(), None, Phase::Running);
        p.empty_since = Instant::now().checked_sub(Duration::from_secs(600));
        sup.run = Run::Running(Box::new(p));
        let (ours, theirs) = UnixStream::pair().unwrap();
        sup.link = Some((1, ours));
        (sup, theirs)
    }

    fn typed(sup: &mut Sup) -> String {
        sup.map_tick();
        std::fs::read_to_string(sup.home().root.join("typed")).unwrap()
    }

    fn done(sup: Sup) {
        std::fs::remove_dir_all(&sup.home().root).ok();
    }

    #[test]
    fn an_old_map_is_loaded_again_once() {
        let (mut s, _link) = sup("map-old");
        assert_eq!(typed(&mut s).trim(), "changelevel de_dust2");
        assert_eq!(typed(&mut s).lines().count(), 1, "not again until it is old again");
        done(s);
    }

    #[test]
    fn a_supervisor_that_did_not_say_when_the_map_started() {
        let (mut s, _link) = sup("map-unknown");
        s.proc().unwrap().game.map_since = 0;
        assert_eq!(typed(&mut s).trim(), "changelevel de_dust2", "as old as the game");
        done(s);
    }

    #[test]
    fn not_while_somebody_plays_or_just_left() {
        let (mut s, _link) = sup("map-players");
        s.proc().unwrap().humans = 1;
        assert_eq!(typed(&mut s), "");
        s.proc().unwrap().humans = 0;
        assert_eq!(typed(&mut s), "", "they may come back");
        done(s);
    }

    #[test]
    fn not_a_young_map_nor_one_that_is_held_or_can_not_be_loaded() {
        let (mut s, _link) = sup("map-not");
        s.hold("live", "match", "a match is paused", true);
        assert_eq!(typed(&mut s), "", "held");
        s.release("live", "match");
        s.proc().unwrap().phase = Phase::Hibernating;
        assert_eq!(typed(&mut s), "", "the clock stands still");
        s.proc().unwrap().phase = Phase::Running;
        s.proc().unwrap().game.map = "surf_from_the_workshop".into();
        assert_eq!(typed(&mut s), "", "not among the installed maps");
        s.proc().unwrap().game.map = "de_dust2".into();
        s.map_started();
        assert_eq!(typed(&mut s), "", "just started");
        done(s);
    }

    #[test]
    fn it_can_be_turned_off() {
        let (mut s, _link) = sup("map-off");
        let mut home = s.home().clone();
        home.cfg.server.reload_empty_map = String::new();
        s.sh = std::sync::Arc::new(super::super::Shared::for_tests(home));
        assert_eq!(typed(&mut s), "");
        done(s);
    }
}
