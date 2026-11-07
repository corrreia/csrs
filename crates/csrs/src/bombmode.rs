//! The round flow of the bomb modes (retakes, executes): a few players play
//! and the others wait in a queue ([`Lineup`]), the teams rotate before every
//! round, and every round starts, a moment after the game spawned everyone,
//! with the players put on the round's spots and handed the round's weapons
//! ([`equip`]) and the site shown in the middle of the screen
//! ([`show_badges`]). The two modes are two configurations of it ([`Seating`]:
//! who defends, how many play, who counts), each scoring its players its own
//! way ([`Lineup::add_points`]: what the rotation ranks by).
//!
//! The SDK has no event handlers of its own, so a plugin wires the events and
//! keeps its [`Lineup`] in `ctx.kv()` (it survives hot reloads and map
//! changes):
//!
//! ```ignore
//! use csrs::bombmode::{self, JoinTeam, Lineup};
//!
//! #[event]
//! fn on_round_prestart(ctx: &mut Ctx, _ev: events::EventRoundPrestart) {
//!     let mut l: Lineup = ctx.kv().get("lineup").unwrap_or_default();
//!     let next = l.next_round(ctx, &seating(ctx), &mut Rng::from_time());
//!     // tell next.seated / l.roster.waiting where they are, announce next.change
//!     let _ = ctx.kv().set("lineup", &l);
//! }
//!
//! #[event]
//! fn on_round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) -> Result<()> {
//!     ctx.schedule_in_map(bombmode::setup_delay(cfg.setup_delay_ms), "setup_round", &round_id)?;
//!     Ok(())
//! }
//!
//! #[handler]
//! fn setup_round(ctx: &mut Ctx, round_id: u64) {
//!     let (t, ct) = bombmode::alive_sides(ctx, &lineup.roster);
//!     // spawns::distribute + spawns::teleport each side on the round's spots
//!     bombmode::equip(ctx, &cfg.table(), round_type, &t, &ct, PREFS, false, &mut rng);
//!     bombmode::show_badges(ctx, style, "A", &cfg.site_image, 4, roles, |p, role| (title, line));
//! }
//!
//! #[event]
//! fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
//!     lineup.round_ended(Side::from_team_num(ev.winner().clamp(0, 255) as u8));
//! }
//!
//! /// Teams are the mode's call: T/CT joins the queue, spectators sits out.
//! #[command_listener("jointeam")]
//! fn jointeam(ctx: &mut Ctx, args: Args) -> HookResult {
//!     let Some(p) = ctx.caller().player() else { return HookResult::Continue };
//!     let choice = lineup.join_team(ctx, p, teams::requested_team(args.get(0)), &seating(ctx));
//!     choice.hook()
//! }
//! ```

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::bomb::{self, BadgeStyle, SiteRole};
use crate::rng::Rng;
use crate::side::{Side, Team};
use crate::teams::{self, Change, Move, Roster, Rotation, Streak, Teams, stable_key};
use crate::weapons::alloc::{self, RoundType, Seat, Table};
use crate::weapons::{self, Prefs};
use crate::{Ctx, HookResult, Player};

/// The longest wait between `round_start` and putting the players in place.
pub const MAX_SETUP_DELAY: Duration = Duration::from_secs(5);

/// The wait between `round_start` and the round's setup (the game has
/// spawned everyone by then), from a setting in milliseconds, at most
/// [`MAX_SETUP_DELAY`].
pub fn setup_delay(ms: u64) -> Duration {
    Duration::from_millis(ms).min(MAX_SETUP_DELAY)
}

/// The connected player with this stable key.
#[deprecated(note = "use `csrs::teams::player_by_key`")]
pub fn player(ctx: &crate::Ctx, key: u64) -> Option<crate::Player> {
    crate::teams::player_by_key(ctx, key)
}

/// How a mode seats its players.
#[derive(Debug, Clone, PartialEq)]
pub struct Seating {
    /// Who defends, the T:CT ratio, promotions and scrambles.
    pub rotation: Rotation,
    /// Players in the game at once (0 = no limit); the others wait.
    pub max_players: usize,
    /// Players the lineup doesn't know join the queue by themselves (not only
    /// by picking a side).
    pub auto_queue: bool,
    /// Bots play too.
    pub bots: bool,
    /// Players with this permission get the front of the queue ("" = nobody).
    pub priority: String,
    /// While fewer than this play, a player who picks a side is seated at
    /// once (0 = never: they wait for the next round).
    pub seat_below: usize,
}

impl Seating {
    pub fn new(rotation: Rotation, max_players: usize) -> Seating {
        Seating { rotation, max_players, auto_queue: false, bots: true, priority: String::new(), seat_below: 0 }
    }

    /// Whether the mode counts `p` as a player.
    pub fn counts(&self, p: Player) -> bool {
        p.is_connected() && (self.bots || !p.is_bot())
    }

    fn priority_of(&self, p: Player) -> bool {
        !self.priority.is_empty() && p.has_permission(&self.priority)
    }
}

/// Who plays a bomb mode, who waits, and what decides next round's teams.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lineup {
    /// Who plays (T and CT), who waits and who chose to watch, by [`stable_key`].
    pub roster: Roster<u64>,
    /// Wins in a row (a long enough defender streak scrambles the teams).
    pub streak: Streak,
    /// Last round's winner (decides the rotation at the next round).
    pub last_winner: Option<Side>,
    /// An admin asked for a scramble at the next round.
    pub scramble_next: bool,
    /// This round's points per player: the rotation ranks players by them.
    pub points: BTreeMap<u64, i64>,
}

/// What [`Lineup::next_round`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NextRound {
    pub teams: Teams<u64>,
    pub change: Change,
    /// Seated from the queue for this round, in order.
    pub seated: Vec<u64>,
    /// Sent back to the front of the queue (more players than seats).
    pub benched: Vec<u64>,
    /// Moved to a side.
    pub moved: Vec<Move<u64>>,
}

/// What [`Lineup::join_team`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinTeam {
    /// Spectators: the player sits out; the game moves them.
    Watch,
    /// Already playing: teams are the mode's call, the choice is refused.
    Locked,
    /// In the queue at this place (1 = next); the choice is refused.
    Queued(usize),
    /// Too few play: seated and put on a side now.
    Seated,
}

impl JoinTeam {
    /// The `jointeam` listener's return: the game's own move only for spectators.
    pub fn hook(self) -> HookResult {
        match self {
            JoinTeam::Watch => HookResult::Continue,
            JoinTeam::Locked | JoinTeam::Queued(_) | JoinTeam::Seated => HookResult::Handled,
        }
    }
}

impl Lineup {
    /// The mode starts: the players on a side join the queue first, then
    /// ([`Seating::auto_queue`]) everyone else; the next round seats them.
    pub fn start(ctx: &Ctx, seating: &Seating) -> Lineup {
        let mut l = Lineup::default();
        let players: Vec<Player> = ctx.players().filter(|p| seating.counts(*p)).collect();
        for p in players.iter().filter(|p| p.side().is_some()) {
            l.roster.join(stable_key(*p), seating.priority_of(*p));
        }
        if seating.auto_queue {
            for p in &players {
                l.roster.join(stable_key(*p), seating.priority_of(*p));
            }
        }
        l
    }

    /// A new map: same players, a fresh streak.
    pub fn new_map(&mut self) {
        self.streak.reset();
        self.last_winner = None;
        self.points.clear();
    }

    pub fn add_points(&mut self, key: u64, points: i64) {
        *self.points.entry(key).or_default() += points;
    }

    /// A round was won (`None`: no result): the streak and next round's
    /// rotation follow it. The winner's wins in a row.
    pub fn round_ended(&mut self, winner: Option<Side>) -> u32 {
        self.last_winner = winner;
        self.streak.record(winner)
    }

    /// Next round's teams, for `round_prestart` (before the game respawns
    /// everyone): players who left are dropped, players who left their side
    /// go back to the front of the queue, players the lineup doesn't know
    /// join it (on a side, or everyone with [`Seating::auto_queue`]), extras
    /// go back to the queue and the queue fills the free seats; then the
    /// teams rotate (last round's winner, the streak, a scramble asked for)
    /// and everyone is moved to their side, the others to spectators. This
    /// round's points start from zero.
    pub fn next_round(&mut self, ctx: &Ctx, seating: &Seating, rng: &mut Rng) -> NextRound {
        let present: Vec<(u64, Player)> = ctx.players().filter(|p| seating.counts(*p)).map(|p| (stable_key(p), p)).collect();
        let side_of = |k: &u64| present.iter().find(|(id, _)| id == k).and_then(|(_, p)| p.side());
        self.roster.retain(|k| present.iter().any(|(id, _)| id == k));
        for k in self.roster.playing.clone() {
            if side_of(&k).is_none() {
                self.roster.requeue(k);
            }
        }
        for (k, p) in &present {
            if !self.roster.knows(k) && (p.side().is_some() || seating.auto_queue) {
                self.roster.join(*k, seating.priority_of(*p));
            }
        }
        let benched = self.roster.trim(seating.max_players);
        let seated = self.roster.fill(seating.max_players);
        let points = std::mem::take(&mut self.points);
        let seats = self.roster.seats(|k| if seated.contains(k) { None } else { side_of(k) }, |k| points.get(k).copied().unwrap_or(0));
        let scramble = std::mem::take(&mut self.scramble_next);
        let (teams, change) = teams::rotate(&seats, self.last_winner.take(), &mut self.streak, &seating.rotation, scramble, rng);
        let moved = teams::apply(ctx, &teams, |p| seating.counts(p).then(|| stable_key(p))).moved;
        NextRound { teams, change, seated, benched, moved }
    }

    /// The decision for the mode's `jointeam` listener: spectators sits out,
    /// a playing player can't pick a side, anyone else joins the queue (sent
    /// to the spectators until seated), or is seated at once while fewer than
    /// [`Seating::seat_below`] play.
    pub fn join_team(&mut self, ctx: &Ctx, p: Player, requested: Team, seating: &Seating) -> JoinTeam {
        let key = stable_key(p);
        let priority = seating.priority_of(p);
        match teams::choose_team(&mut self.roster, key, requested, priority) {
            teams::TeamChoice::Watch => JoinTeam::Watch,
            teams::TeamChoice::Locked => JoinTeam::Locked,
            teams::TeamChoice::Queued(_) if self.roster.playing.len() < seating.seat_below => {
                self.roster.seat(key);
                let seats = self.roster.seats(|k| crate::teams::player_by_key(ctx, *k).and_then(|q| q.side()), |_| 0);
                let (teams, _) = teams::rotate(&seats, None, &mut Streak::default(), &seating.rotation, false, &mut Rng::from_time());
                teams::apply(ctx, &teams, |q| seating.counts(q).then(|| stable_key(q)));
                JoinTeam::Seated
            }
            teams::TeamChoice::Queued(pos) => {
                teams::to_spectator(p);
                JoinTeam::Queued(pos)
            }
        }
    }
}

/// The playing roster's live players on each side: (T, CT).
pub fn alive_sides(ctx: &Ctx, roster: &Roster<u64>) -> (Vec<Player>, Vec<Player>) {
    let (mut t, mut ct) = (Vec::new(), Vec::new());
    for p in roster.playing.iter().filter_map(|k| crate::teams::player_by_key(ctx, *k)).filter(|p| p.is_alive()) {
        match p.side() {
            Some(Side::T) => t.push(p),
            Some(Side::Ct) => ct.push(p),
            None => {}
        }
    }
    (t, ct)
}

/// Hands out round type `rt`'s weapons from `table`: what each player chose
/// (`weapons::Prefs` under `prefs`), the sniper rifles to players who want
/// one ([`alloc::allocate`]). `strip`: their weapons are taken away first.
#[allow(clippy::too_many_arguments)]
pub fn equip(ctx: &Ctx, table: &Table, rt: RoundType, t: &[Player], ct: &[Player], prefs: &str, strip: bool, rng: &mut Rng) {
    let players: Vec<(Player, Side)> = t.iter().map(|p| (*p, Side::T)).chain(ct.iter().map(|p| (*p, Side::Ct))).collect();
    let seats: Vec<Seat> = players.iter().map(|(p, side)| Seat { id: stable_key(*p), side: *side, prefs: Prefs::load(ctx, prefs, *p) }).collect();
    for (id, mut l) in alloc::allocate(table, rt, &seats, rng) {
        l.strip |= strip;
        if let Some((p, _)) = players.iter().find(|(p, _)| stable_key(*p) == id) {
            weapons::give(*p, &l);
        }
    }
}

/// The site badge for every human ([`bomb::show_site`]): `role` gives each
/// side's role (`None`: no badge), `text` the title and line a player reads.
#[allow(clippy::too_many_arguments)]
pub fn show_badges(
    ctx: &Ctx,
    style: BadgeStyle,
    site: &str,
    image: &str,
    secs: i32,
    role: impl Fn(Option<Side>) -> Option<SiteRole>,
    text: impl Fn(Player, SiteRole) -> (String, String),
) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        if let Some(r) = role(p.side()) {
            let (title, sub) = text(p, r);
            bomb::show_site(p, style, site, r, &title, &sub, image, secs);
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::teams::Ratio;
    use crate::testing::TestServer;

    fn seating(max: usize) -> Seating {
        Seating { auto_queue: true, ..Seating::new(Rotation::new(Ratio::new(1, 1), Side::T), max) }
    }

    #[test]
    fn the_queue_fills_the_seats() {
        let t = TestServer::start();
        let (a, b, c) = (t.player("A"), t.player("B"), t.player("C"));
        let key = |p: Player| t.run(|_| stable_key(p));
        let mut l = t.run(|ctx| Lineup::start(ctx, &seating(2)));
        assert_eq!(l.roster.waiting.len(), 3, "auto queue: everyone waits for the first round");
        l.add_points(key(a), 5);
        l.scramble_next = true;
        let next = t.run(|ctx| l.next_round(ctx, &seating(2), &mut Rng::new(1)));
        assert_eq!(next.seated, [key(a), key(b)]);
        assert_eq!(next.teams.len(), 2);
        assert_eq!(l.roster.position(&key(c)), Some(1));
        assert!(l.points.is_empty() && !l.scramble_next, "points and the scramble are for one round");
        // A seat less: the last seated goes back to the front of the queue.
        let mut full = Lineup { roster: Roster { playing: vec![key(a), key(b)], ..Roster::default() }, ..Lineup::default() };
        assert_eq!(full.roster.trim(1), [key(b)]);
        assert_eq!(full.roster.position(&key(b)), Some(1));
        t.disconnect(c);
        let next = t.run(|ctx| l.next_round(ctx, &seating(1), &mut Rng::new(1)));
        assert_eq!(next.seated.len(), 1);
        assert!(!l.roster.knows(&key(c)), "players who left are dropped");
    }

    #[test]
    fn picking_a_side_queues_or_seats() {
        let t = TestServer::start();
        let (a, b) = (t.player("A"), t.player("B"));
        let key = |p: Player| t.run(|_| stable_key(p));
        let mut l = Lineup::default();
        let at_once = Seating { seat_below: 1, ..seating(0) };
        assert_eq!(t.run(|ctx| l.join_team(ctx, a, Team::Terrorist, &at_once)), JoinTeam::Seated, "nobody plays yet");
        assert!(l.roster.is_playing(&key(a)));
        assert_eq!(t.run(|ctx| l.join_team(ctx, b, Team::CounterTerrorist, &at_once)), JoinTeam::Queued(1));
        assert_eq!(t.run(|ctx| l.join_team(ctx, a, Team::CounterTerrorist, &at_once)), JoinTeam::Locked);
        assert_eq!(t.run(|ctx| l.join_team(ctx, b, Team::Spectator, &at_once)), JoinTeam::Watch);
        assert!(l.roster.is_watching(&key(b)));
        assert_eq!(JoinTeam::Watch.hook(), HookResult::Continue);
        assert_eq!(JoinTeam::Queued(1).hook(), HookResult::Handled);
    }

    #[test]
    fn rounds_and_maps() {
        let mut l = Lineup::default();
        assert_eq!(l.round_ended(Some(Side::T)), 1);
        assert_eq!(l.round_ended(Some(Side::T)), 2);
        assert_eq!(l.last_winner, Some(Side::T));
        l.add_points(7, 3);
        l.new_map();
        assert_eq!((l.streak.of(Side::T), l.last_winner, l.points.len()), (0, None, 0));
        assert_eq!(setup_delay(100), Duration::from_millis(100));
        assert_eq!(setup_delay(60_000), MAX_SETUP_DELAY);
    }
}
