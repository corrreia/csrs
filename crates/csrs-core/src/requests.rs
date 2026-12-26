//! What players ask for (csrs commands, chat-menu picks, UI clicks, values
//! typed for a form), limited so that nobody can slow the server down for
//! everyone:
//!
//! - each player may ask `player_requests` times a second (`player_burst` at
//!   once); past that a request is skipped and they are told;
//! - a frame starts requests until they took `player_frame_ms`; the others
//!   wait for the next frames, one per player in turn.
//!
//! They run at the start of a frame, never inside the game's processing of
//! the player's messages (see `state::later`). What plugins and the console
//! ask for isn't limited.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::state::{Config, MAX_PLAYERS, with_core};

type Work = Box<dyn FnOnce() + Send>;

/// A player who keeps going too fast is told this often.
const TELL_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
struct Limits {
    /// Requests a second; 0: no limit.
    rate: f64,
    burst: f64,
}

impl Limits {
    fn of(c: &Config) -> Limits {
        Limits { rate: c.player_requests.max(0.0), burst: f64::from(c.player_burst.max(1)) }
    }
}

#[derive(Default)]
struct Player {
    waiting: VecDeque<Work>,
    /// Requests used up of the burst, as of `at`: they come back at `rate`.
    used: f64,
    at: Option<Instant>,
    told: Option<Instant>,
}

#[derive(Debug, PartialEq)]
enum Asked {
    Queued,
    Skipped { tell: bool },
}

#[derive(Default)]
struct Requests {
    players: Vec<Player>,
    /// Whose turn it is.
    turn: usize,
}

impl Requests {
    fn ask(&mut self, slot: usize, now: Instant, limits: Limits, work: Work) -> Asked {
        if self.players.len() <= slot {
            self.players.resize_with(slot + 1, Player::default);
        }
        let p = &mut self.players[slot];
        if limits.rate > 0.0 {
            let passed = p.at.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64());
            p.used = (p.used - passed * limits.rate).max(0.0);
            p.at = Some(now);
            // `waiting`: a server that can't keep up doesn't pile them up.
            if p.used + 1.0 > limits.burst || p.waiting.len() as f64 >= limits.burst {
                let tell = p.told.is_none_or(|t| now.saturating_duration_since(t) >= TELL_EVERY);
                if tell {
                    p.told = Some(now);
                }
                return Asked::Skipped { tell };
            }
            p.used += 1.0;
        }
        p.waiting.push_back(work);
        Asked::Queued
    }

    fn waiting(&self) -> usize {
        self.players.iter().map(|p| p.waiting.len()).sum()
    }

    /// The next request: one per player in turn, each player's in order.
    fn next(&mut self) -> Option<Work> {
        let n = self.players.len();
        let slot = (0..n).map(|i| (self.turn + i) % n).find(|s| !self.players[*s].waiting.is_empty())?;
        self.turn = slot + 1;
        self.players[slot].waiting.pop_front()
    }

    fn forget(&mut self, slot: usize) {
        if let Some(p) = self.players.get_mut(slot) {
            *p = Player::default();
        }
    }
}

static REQUESTS: Mutex<Requests> = Mutex::new(Requests { players: Vec::new(), turn: 0 });

fn with_requests<R>(f: impl FnOnce(&mut Requests) -> R) -> R {
    f(&mut REQUESTS.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Runs `work`, asked for by the player in `slot`, in one of the next frames
/// (unless they ask too fast). Not from inside `with_core`.
pub fn ask(slot: i32, work: impl FnOnce() + Send + 'static) {
    if queue(slot, work) == (Asked::Skipped { tell: true }) {
        crate::state::later(move || {
            crate::log::warn(&format!("the player in slot {slot} asks for too much at once: some requests are skipped (player_requests in core.toml)"));
            crate::link::chat_notice(slot, &crate::lang::of(slot).t("too_fast"));
        });
    }
}

fn queue(slot: i32, work: impl FnOnce() + Send + 'static) -> Asked {
    let Some(s) = usize::try_from(slot).ok().filter(|s| *s < MAX_PLAYERS) else {
        crate::state::later(work);
        return Asked::Queued;
    };
    let limits = with_core(|c| Limits::of(&c.config)).unwrap_or_else(|| Limits::of(&Config::default()));
    with_requests(|r| r.ask(s, Instant::now(), limits, Box::new(work)))
}

/// The player left: whoever takes the slot next doesn't get their requests.
pub fn forget(slot: i32) {
    if let Ok(s) = usize::try_from(slot) {
        with_requests(|r| r.forget(s));
    }
}

/// Runs what players asked for, within this frame's share (once per frame).
pub fn run() {
    let mut left = with_requests(|r| r.waiting());
    if left == 0 {
        return;
    }
    let share = with_core(|c| c.config.player_frame_ms).unwrap_or_default();
    let started = Instant::now();
    // At least one a frame, however slow; none that these ask for in turn.
    while left > 0 {
        let Some(work) = with_requests(Requests::next) else { return };
        work();
        left -= 1;
        if share > 0.0 && started.elapsed().as_secs_f64() * 1000.0 >= share {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const LIMITS: Limits = Limits { rate: 10.0, burst: 3.0 };

    fn note(log: &Arc<Mutex<Vec<&'static str>>>, what: &'static str) -> Work {
        let log = log.clone();
        Box::new(move || log.lock().unwrap().push(what))
    }

    fn nothing() -> Work {
        Box::new(|| {})
    }

    #[test]
    fn too_fast_is_skipped_and_told_now_and_then() {
        let mut r = Requests::default();
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        for _ in 0..3 {
            assert_eq!(r.ask(4, t, LIMITS, nothing()), Asked::Queued);
        }
        assert_eq!(r.ask(4, t, LIMITS, nothing()), Asked::Skipped { tell: true });
        assert_eq!(r.ask(4, t, LIMITS, nothing()), Asked::Skipped { tell: false });
        assert_eq!(r.ask(5, t, LIMITS, nothing()), Asked::Queued, "another player isn't held back");
        while r.next().is_some() {}
        // One more every 100 ms at 10 a second.
        assert_eq!(r.ask(4, ms(50), LIMITS, nothing()), Asked::Skipped { tell: false });
        assert_eq!(r.ask(4, ms(110), LIMITS, nothing()), Asked::Queued);
        assert_eq!(r.ask(4, ms(110), LIMITS, nothing()), Asked::Skipped { tell: false });
        // The whole burst comes back, and no more than it.
        for _ in 0..2 {
            assert_eq!(r.ask(4, ms(60_000), LIMITS, nothing()), Asked::Queued);
        }
        assert_eq!(r.waiting(), 3);
        assert_eq!(r.ask(4, ms(60_000), LIMITS, nothing()), Asked::Skipped { tell: true }, "3 wait already");
    }

    #[test]
    fn no_limit() {
        let mut r = Requests::default();
        for _ in 0..500 {
            assert_eq!(r.ask(0, Instant::now(), Limits { rate: 0.0, burst: 1.0 }, nothing()), Asked::Queued);
        }
    }

    #[test]
    fn players_take_turns() {
        let mut r = Requests::default();
        let log = Arc::new(Mutex::new(Vec::new()));
        let t = Instant::now();
        for (slot, what) in [(1, "a1"), (1, "a2"), (1, "a3"), (7, "b1"), (7, "b2"), (9, "c1")] {
            r.ask(slot, t, LIMITS, note(&log, what));
        }
        while let Some(w) = r.next() {
            w();
        }
        assert_eq!(*log.lock().unwrap(), ["a1", "b1", "c1", "a2", "b2", "a3"]);
    }

    #[test]
    fn a_player_who_left_leaves_nothing() {
        let mut r = Requests::default();
        let t = Instant::now();
        for _ in 0..4 {
            r.ask(2, t, LIMITS, nothing());
        }
        r.forget(2);
        r.forget(60);
        assert!(r.next().is_none());
        assert_eq!(r.ask(2, t, LIMITS, nothing()), Asked::Queued, "the next one starts afresh");
    }

    /// Through the real queue: a frame stops at its share, the rest waits.
    #[test]
    fn a_frame_stops_at_its_share() {
        let mut core = crate::state::Core::for_tests();
        core.config.player_frame_ms = 5.0;
        crate::state::with_test_core(core, || {
            let log = Arc::new(Mutex::new(Vec::new()));
            for (slot, what) in [(1, "slow"), (2, "x"), (3, "y")] {
                let w = note(&log, what);
                queue(slot, move || {
                    w();
                    if what == "slow" {
                        std::thread::sleep(Duration::from_millis(6));
                    }
                });
            }
            run();
            assert_eq!(*log.lock().unwrap(), ["slow"]);
            // The next frame has a share of its own (a busy machine may split it further).
            for _ in 0..2 {
                run();
            }
            assert_eq!(*log.lock().unwrap(), ["slow", "x", "y"]);
        });
    }
}
