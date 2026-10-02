//! Who plays, who waits and which side everyone is on, for round-based modes
//! (retakes, executes, hide-and-seek, zombies...).
//!
//! The core is pure and generic over the player key `K` (a slot number, a
//! SteamID64 from [`stable_key`], anything `Clone + PartialEq`), and its
//! state is serde-serializable, so a plugin keeps it in `ctx.kv()` or its
//! store:
//!
//! - [`Roster`]: players playing, the waiting queue (with priority places)
//!   and the players who chose to watch. [`Roster::fill`] seats the queue up
//!   to a maximum, [`Roster::trim`] sends the extras back to it.
//! - [`Ratio`]: how many of `n` players play T and how many CT.
//! - [`rotate`]: next round's [`Teams`] from last round's [`Seat`]s and
//!   winner, with the rules in a [`Rotation`]: the defenders stay while they
//!   win; when the attackers win, their best players (by round score) take the
//!   defenders' places; a long enough defender [`Streak`] scrambles everyone.
//!   Newcomers attack. Retakes (T defends the planted site) and executes (CT
//!   defends) are two configurations of it.
//!
//! The game layer is thin: [`apply`] moves players to their computed side (a
//! switch, no death) and the extras to spectators, and [`choose_team`] is the
//! decision for a `jointeam` listener, which the plugin still declares.
//!
//! ```ignore
//! use csrs::rng::Rng;
//! use csrs::teams::{self, Ratio, Roster, Rotation, Side, Streak};
//!
//! const RULES: Rotation = Rotation::new(Ratio::new(4, 5), Side::T).scramble_after(5);
//!
//! #[event]
//! fn on_round_end(ctx: &mut Ctx, ev: events::EventRoundEnd) {
//!     let winner = Side::from_team_num(ev.winner().clamp(0, 255) as u8);
//!     let mut streak: Streak = ctx.kv().get("streak").unwrap_or_default();
//!     streak.record(winner);
//!     let mut roster: Roster<u64> = ctx.kv().get("roster").unwrap_or_default();
//!     let online: Vec<u64> = ctx.players().map(teams::stable_key).collect();
//!     roster.retain(|k| online.contains(k));
//!     roster.fill(9);
//!     let seats = roster.seats(
//!         |k| ctx.players().find(|p| teams::stable_key(*p) == *k).and_then(teams::side_of),
//!         |k| round_points(ctx, *k),
//!     );
//!     let (next, _change) = teams::rotate(&seats, winner, &mut streak, &RULES, false, &mut Rng::from_time());
//!     teams::apply(ctx, &next, |p| Some(teams::stable_key(p)));
//!     let _ = ctx.kv().set("roster", &roster);
//!     let _ = ctx.kv().set("streak", &streak);
//! }
//!
//! /// Teams are the mode's call: T/CT joins the queue, spectators sits out.
//! #[command_listener("jointeam")]
//! fn jointeam(ctx: &mut Ctx, args: Args) -> HookResult {
//!     let Some(p) = ctx.caller().player() else { return HookResult::Continue };
//!     let mut roster: Roster<u64> = ctx.kv().get("roster").unwrap_or_default();
//!     let choice = teams::choose_team(&mut roster, teams::stable_key(p), teams::requested_team(args.get(0)), false);
//!     let _ = ctx.kv().set("roster", &roster);
//!     choice.hook()
//! }
//! ```

use serde::{Deserialize, Serialize};

use crate::rng::Rng;
use crate::{Ctx, HookResult, Player, Team};

// ---------------------------------------------------------------------------
// Sides and ratios
// ---------------------------------------------------------------------------

/// A playing side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// Terrorists (team 2).
    T,
    /// Counter-terrorists (team 3).
    Ct,
}

impl Side {
    /// Both sides, T first.
    pub const BOTH: [Side; 2] = [Side::T, Side::Ct];

    /// The game's team number (2 = T, 3 = CT).
    pub fn team_num(self) -> u8 {
        match self {
            Side::T => 2,
            Side::Ct => 3,
        }
    }

    /// The side of a team number (2 or 3; anything else is no side).
    pub fn from_team_num(n: u8) -> Option<Side> {
        match n {
            2 => Some(Side::T),
            3 => Some(Side::Ct),
            _ => None,
        }
    }

    /// The SDK's [`Team`] of this side.
    pub fn team(self) -> Team {
        match self {
            Side::T => Team::Terrorist,
            Side::Ct => Team::CounterTerrorist,
        }
    }

    /// The side of a [`Team`] (spectators and none: no side).
    pub fn of(team: Team) -> Option<Side> {
        match team {
            Team::Terrorist => Some(Side::T),
            Team::CounterTerrorist => Some(Side::Ct),
            _ => None,
        }
    }

    /// "t" / "ct" (also accepts "terrorist", "counterterrorist", "2", "3").
    pub fn parse(raw: &str) -> Option<Side> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "t" | "tr" | "terrorist" | "terrorists" | "2" => Some(Side::T),
            "ct" | "counterterrorist" | "counter-terrorist" | "counterterrorists" | "counter-terrorists" | "3" => Some(Side::Ct),
            _ => None,
        }
    }

    /// "t" or "ct".
    pub fn short(self) -> &'static str {
        match self {
            Side::T => "t",
            Side::Ct => "ct",
        }
    }

    /// The opposite side.
    pub fn other(self) -> Side {
        match self {
            Side::T => Side::Ct,
            Side::Ct => Side::T,
        }
    }
}

/// T:CT ratio, as two weights (4:5 = 4 T and 5 CT with 9 players).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratio {
    /// Weight of the terrorists.
    pub t: u32,
    /// Weight of the counter-terrorists.
    pub ct: u32,
}

impl Ratio {
    /// Even teams.
    pub const EVEN: Ratio = Ratio { t: 1, ct: 1 };

    /// A `t:ct` ratio.
    pub const fn new(t: u32, ct: u32) -> Ratio {
        Ratio { t, ct }
    }

    /// From the share of players on T (0.55 = 55 % T), as a `0.0..=1.0`
    /// setting; out of range is clamped, NaN is even teams.
    pub fn from_t_share(share: f32) -> Ratio {
        if !share.is_finite() {
            return Ratio::EVEN;
        }
        let t = (f64::from(share.clamp(0.0, 1.0)) * 1000.0).round() as u32;
        Ratio { t, ct: 1000 - t }
    }

    /// `(t, ct)` players for `n` players: the T count rounded (halves up),
    /// and with two or more players at least one on each side. A lone
    /// player goes where the rounding puts them. Both weights 0 count as T 0.
    pub fn split(self, n: usize) -> (usize, usize) {
        if n == 0 {
            return (0, 0);
        }
        let total = u64::from(self.t) + u64::from(self.ct);
        let raw = if total == 0 { 0 } else { ((2 * n as u64 * u64::from(self.t) + total) / (2 * total)) as usize };
        let t = if n >= 2 { raw.clamp(1, n - 1) } else { raw.min(1) };
        (t, n - t)
    }

    /// Players on `side` for `n` players (see [`Ratio::split`]).
    pub fn count(self, side: Side, n: usize) -> usize {
        let (t, ct) = self.split(n);
        match side {
            Side::T => t,
            Side::Ct => ct,
        }
    }
}

impl Default for Ratio {
    fn default() -> Ratio {
        Ratio::EVEN
    }
}

// ---------------------------------------------------------------------------
// Roster: playing, waiting, watching
// ---------------------------------------------------------------------------

/// One player in the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiter<K> {
    /// The player.
    pub key: K,
    /// Seated before everyone without it (VIPs; players sent back by
    /// [`Roster::trim`] or [`Roster::requeue`]).
    #[serde(default)]
    pub priority: bool,
}

/// Who plays, who waits for a seat, and who chose to watch, each in the
/// order they came.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster<K> {
    /// Playing (either side), in the order they were seated: ties in
    /// [`rotate`] go to whoever came first.
    pub playing: Vec<K>,
    /// The queue, next first.
    pub waiting: Vec<Waiter<K>>,
    /// Chose to spectate: not queued again automatically ([`Roster::knows`]).
    #[serde(default)]
    pub watching: Vec<K>,
}

impl<K> Default for Roster<K> {
    fn default() -> Self {
        Roster { playing: Vec::new(), waiting: Vec::new(), watching: Vec::new() }
    }
}

/// What [`Roster::join`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joined {
    /// Already playing.
    Playing,
    /// In the queue at this place (1 = next).
    Waiting(usize),
}

impl<K: PartialEq + Clone> Roster<K> {
    /// True if `k` plays.
    pub fn is_playing(&self, k: &K) -> bool {
        self.playing.contains(k)
    }

    /// True if `k` chose to watch.
    pub fn is_watching(&self, k: &K) -> bool {
        self.watching.contains(k)
    }

    /// True if `k` plays, waits or watches: players it doesn't know are the
    /// ones to queue automatically.
    pub fn knows(&self, k: &K) -> bool {
        self.is_playing(k) || self.position(k).is_some() || self.is_watching(k)
    }

    /// Place in the queue (1 = next), if waiting.
    pub fn position(&self, k: &K) -> Option<usize> {
        self.waiting.iter().position(|w| &w.key == k).map(|i| i + 1)
    }

    /// Puts `k` in the queue: priority players after the other priority
    /// players, everyone else at the end. Joining again keeps the place;
    /// players already playing stay; a watcher stops watching.
    pub fn join(&mut self, k: K, priority: bool) -> Joined {
        self.watching.retain(|w| w != &k);
        if self.is_playing(&k) {
            return Joined::Playing;
        }
        if let Some(pos) = self.position(&k) {
            return Joined::Waiting(pos);
        }
        let at = if priority { self.priority_count() } else { self.waiting.len() };
        self.waiting.insert(at, Waiter { key: k, priority });
        Joined::Waiting(at + 1)
    }

    /// Puts `k` first in the queue (out of the game if it played): someone
    /// moved out of a full game, or who left their side mid-game.
    pub fn requeue(&mut self, k: K) {
        self.playing.retain(|p| p != &k);
        self.waiting.retain(|w| w.key != k);
        self.watching.retain(|w| w != &k);
        self.waiting.insert(0, Waiter { key: k, priority: true });
    }

    /// Seats `k` right away (out of the queue), e.g. while too few play.
    pub fn seat(&mut self, k: K) {
        self.waiting.retain(|w| w.key != k);
        self.watching.retain(|w| w != &k);
        if !self.is_playing(&k) {
            self.playing.push(k);
        }
    }

    /// Takes `k` out of the game, the queue and the watchers (it left the
    /// server). True if it was anywhere.
    pub fn leave(&mut self, k: &K) -> bool {
        let before = self.playing.len() + self.waiting.len() + self.watching.len();
        self.playing.retain(|p| p != k);
        self.waiting.retain(|w| &w.key != k);
        self.watching.retain(|w| w != k);
        before != self.playing.len() + self.waiting.len() + self.watching.len()
    }

    /// Out of the game and the queue, and remembered as watching (it chose
    /// spectators).
    pub fn sit_out(&mut self, k: K) {
        self.leave(&k);
        self.watching.push(k);
    }

    /// Keeps only the keys for which `keep` is true (e.g. still connected).
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.playing.retain(&mut keep);
        self.waiting.retain(|w| keep(&w.key));
        self.watching.retain(&mut keep);
    }

    /// Seats waiting players, next first, until `max` play (0 = no limit).
    /// Who was seated, in order.
    pub fn fill(&mut self, max: usize) -> Vec<K> {
        let free = if max == 0 { self.waiting.len() } else { max.saturating_sub(self.playing.len()).min(self.waiting.len()) };
        let seated: Vec<K> = self.waiting.drain(..free).map(|w| w.key).collect();
        self.playing.extend(seated.iter().cloned());
        seated
    }

    /// Sends players beyond `max` (the last seated) back to the front of the
    /// queue, ahead of everyone (0 = no limit). Who was sent back.
    pub fn trim(&mut self, max: usize) -> Vec<K> {
        if max == 0 || self.playing.len() <= max {
            return Vec::new();
        }
        let out: Vec<K> = self.playing.split_off(max);
        for (i, k) in out.iter().enumerate() {
            self.waiting.insert(i, Waiter { key: k.clone(), priority: true });
        }
        out
    }

    /// Lets the queue play instead of `candidates` (players who should sit
    /// out, best candidate first: e.g. last round's lowest scorers), so the
    /// same people don't wait every round. As many as are waiting swap: the
    /// waiters are seated, the candidates go to the end of the queue.
    /// Returns `(benched, seated)`.
    pub fn rotate_bench(&mut self, candidates: &[K]) -> (Vec<K>, Vec<K>) {
        let out: Vec<K> = candidates.iter().filter(|k| self.is_playing(k)).take(self.waiting.len()).cloned().collect();
        let seated: Vec<K> = self.waiting.drain(..out.len()).map(|w| w.key).collect();
        self.playing.retain(|p| !out.contains(p));
        self.playing.extend(seated.iter().cloned());
        self.waiting.extend(out.iter().map(|k| Waiter { key: k.clone(), priority: false }));
        (out, seated)
    }

    /// The players as [`rotate`] wants them, in seating order: `side` is
    /// where each is now (`None` = new to the game), `score` what they did
    /// last round.
    pub fn seats(&self, side: impl Fn(&K) -> Option<Side>, score: impl Fn(&K) -> i64) -> Vec<Seat<K>> {
        self.playing.iter().map(|k| Seat { key: k.clone(), side: side(k), score: score(k) }).collect()
    }

    fn priority_count(&self) -> usize {
        self.waiting.iter().take_while(|w| w.priority).count()
    }
}

// ---------------------------------------------------------------------------
// Rotation between rounds
// ---------------------------------------------------------------------------

/// Two teams, each in seating order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Teams<K> {
    /// Terrorists.
    pub t: Vec<K>,
    /// Counter-terrorists.
    pub ct: Vec<K>,
}

impl<K> Default for Teams<K> {
    fn default() -> Self {
        Teams { t: Vec::new(), ct: Vec::new() }
    }
}

impl<K: PartialEq + Clone> Teams<K> {
    /// Players on both sides.
    pub fn len(&self) -> usize {
        self.t.len() + self.ct.len()
    }

    /// Nobody on either side.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The players of one side.
    pub fn of(&self, side: Side) -> &[K] {
        match side {
            Side::T => &self.t,
            Side::Ct => &self.ct,
        }
    }

    /// The side of `k`, if it plays.
    pub fn side_of(&self, k: &K) -> Option<Side> {
        if self.t.contains(k) {
            Some(Side::T)
        } else if self.ct.contains(k) {
            Some(Side::Ct)
        } else {
            None
        }
    }

    /// Everyone, T first.
    pub fn all(&self) -> Vec<K> {
        self.t.iter().chain(self.ct.iter()).cloned().collect()
    }
}

/// A playing player as [`rotate`] sees them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seat<K> {
    /// The player.
    pub key: K,
    /// Their side last round (`None` = new to the game: they attack).
    pub side: Option<Side>,
    /// What they did last round (points, kills...): who moves over.
    pub score: i64,
}

/// The rules of [`rotate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rotation {
    /// Team sizes.
    pub ratio: Ratio,
    /// The side that stays while it wins (T in retakes: they hold the
    /// planted site; CT in executes). The other side attacks; newcomers join it.
    pub defenders: Side,
    /// When the attackers win, their best players take the defenders'
    /// places (and the beaten defenders attack). Off: teams only change for
    /// the sizes.
    pub promote: bool,
    /// Scramble once the defenders have won this many rounds in a row (0 = never).
    pub scramble_after: u32,
}

impl Rotation {
    /// `defenders` at `ratio`, promotion on, never scrambled.
    pub const fn new(ratio: Ratio, defenders: Side) -> Rotation {
        Rotation { ratio, defenders, promote: true, scramble_after: 0 }
    }

    /// The same rules, scrambling after `wins` defender wins in a row (0 = never).
    pub const fn scramble_after(self, wins: u32) -> Rotation {
        Rotation { scramble_after: wins, ..self }
    }

    /// The same rules, with promotion on or off.
    pub const fn promote(self, on: bool) -> Rotation {
        Rotation { promote: on, ..self }
    }

    /// The attacking side.
    pub fn attackers(&self) -> Side {
        self.defenders.other()
    }
}

/// What [`rotate`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    /// The same teams (newcomers and the sizes aside).
    Kept,
    /// The attackers won: their best players defend now.
    Promoted,
    /// Everyone shuffled (a defender streak, or asked for).
    Scrambled,
}

/// Consecutive round wins of one side.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Streak {
    /// The side on a streak (`None` before the first win).
    pub side: Option<Side>,
    /// Its wins in a row.
    pub wins: u32,
}

impl Streak {
    /// Counts a round won by `winner` (`None`: a draw, unchanged). The
    /// current streak's length.
    pub fn record(&mut self, winner: Option<Side>) -> u32 {
        match winner {
            Some(w) if self.side == Some(w) => self.wins += 1,
            Some(w) => *self = Streak { side: Some(w), wins: 1 },
            None => {}
        }
        self.wins
    }

    /// Wins in a row of `side` (0 if the other side is on the streak).
    pub fn of(&self, side: Side) -> u32 {
        if self.side == Some(side) { self.wins } else { 0 }
    }

    /// True when `side` has won `after` rounds in a row (0 = never).
    pub fn reached(&self, side: Side, after: u32) -> bool {
        after > 0 && self.of(side) >= after
    }

    /// Back to no streak.
    pub fn reset(&mut self) {
        *self = Streak::default();
    }
}

/// Next round's teams.
///
/// - `seats`: who plays next round, in seating order ([`Roster::seats`]),
///   with last round's side and score.
/// - `winner`: last round's winner (`None`: a draw, no result, the first round).
/// - `streak`: wins in a row so far ([`Streak::record`] the round first);
///   reset when the teams are scrambled.
/// - `force_scramble`: an admin asked for one.
///
/// Scrambled when forced or when the defenders' streak reached
/// [`Rotation::scramble_after`]. Otherwise the defenders' places (as many as
/// [`Rotation::ratio`] gives them) go to, in order: the winning attackers when
/// [`Rotation::promote`] is on (best score first), else the defenders (best
/// first); then the other side's best; newcomers last. Ties go to whoever was
/// seated first. Everyone else attacks.
pub fn rotate<K: Clone + PartialEq>(seats: &[Seat<K>], winner: Option<Side>, streak: &mut Streak, rules: &Rotation, force_scramble: bool, rng: &mut Rng) -> (Teams<K>, Change) {
    let def = rules.defenders;
    let att = def.other();
    let defense = rules.ratio.count(def, seats.len());
    let mut order: Vec<usize> = (0..seats.len()).collect();
    let change = if force_scramble || streak.reached(def, rules.scramble_after) {
        streak.reset();
        rng.shuffle(&mut order);
        Change::Scrambled
    } else {
        let promoted = rules.promote && winner == Some(att) && seats.iter().any(|s| s.side == Some(att));
        let first = if promoted { att } else { def };
        let group = |s: &Seat<K>| match s.side {
            Some(side) if side == first => 0,
            Some(_) => 1,
            None => 2,
        };
        // Stable sort: seating order breaks ties.
        order.sort_by(|&a, &b| group(&seats[a]).cmp(&group(&seats[b])).then(seats[b].score.cmp(&seats[a].score)));
        if promoted { Change::Promoted } else { Change::Kept }
    };
    let mut on_defense = vec![false; seats.len()];
    for &i in order.iter().take(defense) {
        on_defense[i] = true;
    }
    let mut teams = Teams::default();
    for (s, d) in seats.iter().zip(on_defense) {
        let side = if d { def } else { att };
        match side {
            Side::T => teams.t.push(s.key.clone()),
            Side::Ct => teams.ct.push(s.key.clone()),
        }
    }
    (teams, change)
}

// ---------------------------------------------------------------------------
// Game layer
// ---------------------------------------------------------------------------

/// A stable key for a player: the SteamID64, or `u64::MAX - slot` without
/// one (bots, LAN), so it survives map changes and reconnects.
pub fn stable_key(p: Player) -> u64 {
    match p.steamid() {
        0 => u64::MAX - p.slot as u64,
        s => s,
    }
}

/// The player's side (spectators: none).
pub fn side_of(p: Player) -> Option<Side> {
    Side::of(p.team())
}

/// Moves a player to `side`: a switch (no death) from the other side, a join
/// from spectators. True if they were moved.
pub fn move_to(p: Player, side: Side) -> bool {
    match side_of(p) {
        Some(s) if s == side => false,
        Some(_) => p.switch_team(side.team()),
        None => p.controller().is_some_and(|c| c.change_team(side.team())),
    }
}

/// Moves a player on a side to the spectators (killed if alive, like the
/// game does). True if they were moved.
pub fn to_spectator(p: Player) -> bool {
    side_of(p).is_some() && p.controller().is_some_and(|c| c.change_team(Team::Spectator))
}

/// One player [`apply`] put on a side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move<K> {
    /// The player.
    pub key: K,
    /// Their side before (`None`: spectating).
    pub from: Option<Side>,
    /// Their side now.
    pub to: Side,
}

/// What [`apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied<K> {
    /// Players who changed sides.
    pub moved: Vec<Move<K>>,
    /// Players on a side who don't play and went to spectators.
    pub benched: Vec<K>,
}

impl<K> Default for Applied<K> {
    fn default() -> Self {
        Applied { moved: Vec::new(), benched: Vec::new() }
    }
}

/// Puts every connected player where `teams` says: on their side ([`move_to`]),
/// or to spectators if they are on a side but don't play. `key_of` maps a
/// player to their key; `None` leaves the player alone (bots the mode
/// doesn't count). Call it before the game respawns players (`round_prestart`).
pub fn apply<K: Clone + PartialEq>(ctx: &Ctx, teams: &Teams<K>, key_of: impl Fn(Player) -> Option<K>) -> Applied<K> {
    let mut out = Applied::default();
    for p in ctx.players() {
        let Some(k) = key_of(p) else { continue };
        let from = side_of(p);
        match teams.side_of(&k) {
            Some(to) => {
                if from != Some(to) && move_to(p, to) {
                    out.moved.push(Move { key: k, from, to });
                }
            }
            None => {
                if to_spectator(p) {
                    out.benched.push(k);
                }
            }
        }
    }
    out
}

/// The team asked for by `jointeam <n>` (its first argument): 1 spectators,
/// 2 T, 3 CT; anything else (0, missing) is [`Team::None`], auto-select.
pub fn requested_team(arg: Option<&str>) -> Team {
    Team::from_num(arg.and_then(|a| a.trim().parse::<u8>().ok()).unwrap_or(0))
}

/// What [`choose_team`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamChoice {
    /// Spectators: the player sits out; let the game move them.
    Watch,
    /// Already playing: teams are the mode's call, the choice is refused.
    Locked,
    /// Joined (or already in) the queue at this place; the choice is refused.
    Queued(usize),
}

impl TeamChoice {
    /// The listener's return: [`HookResult::Continue`] for [`TeamChoice::Watch`],
    /// [`HookResult::Handled`] (blocked) otherwise.
    pub fn hook(self) -> HookResult {
        match self {
            TeamChoice::Watch => HookResult::Continue,
            TeamChoice::Locked | TeamChoice::Queued(_) => HookResult::Handled,
        }
    }
}

/// The decision for a `jointeam` listener while the mode runs: choosing
/// spectators sits out ([`Roster::sit_out`]), playing players can't pick a
/// side, anyone else joins the queue ([`Roster::join`], `priority` for VIPs).
/// The plugin seats the queue when it wants (now, or at the next round).
pub fn choose_team<K: PartialEq + Clone>(roster: &mut Roster<K>, key: K, requested: Team, priority: bool) -> TeamChoice {
    if requested == Team::Spectator {
        roster.sit_out(key);
        return TeamChoice::Watch;
    }
    match roster.join(key, priority) {
        Joined::Playing => TeamChoice::Locked,
        Joined::Waiting(pos) => TeamChoice::Queued(pos),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R45: Ratio = Ratio::new(4, 5);
    /// Retakes: T defends the planted site, 4:5, scramble after 3 T wins.
    const RETAKES: Rotation = Rotation::new(R45, Side::T).scramble_after(3);

    /// Executes: CT defends, 55 % T, scramble after 5 CT wins.
    fn executes() -> Rotation {
        Rotation::new(Ratio::from_t_share(0.55), Side::Ct).scramble_after(5)
    }

    fn seat(key: u64, side: Option<Side>, score: i64) -> Seat<u64> {
        Seat { key, side, score }
    }

    fn seats(t: &[u64], ct: &[u64], new: &[u64], score: impl Fn(u64) -> i64) -> Vec<Seat<u64>> {
        let mut v: Vec<Seat<u64>> = Vec::new();
        v.extend(t.iter().map(|k| seat(*k, Some(Side::T), score(*k))));
        v.extend(ct.iter().map(|k| seat(*k, Some(Side::Ct), score(*k))));
        v.extend(new.iter().map(|k| seat(*k, None, score(*k))));
        v
    }

    fn rot(s: &[Seat<u64>], winner: Option<Side>, streak: &mut Streak, rules: &Rotation) -> (Teams<u64>, Change) {
        rotate(s, winner, streak, rules, false, &mut Rng::new(1))
    }

    fn sorted(v: &[u64]) -> Vec<u64> {
        let mut v = v.to_vec();
        v.sort();
        v
    }

    #[test]
    fn ratio_splits() {
        let t: Vec<usize> = (0..=10).map(|n| R45.split(n).0).collect();
        assert_eq!(t, vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 4]);
        assert_eq!(Ratio::new(0, 1).split(2), (1, 1), "always one on each side");
        assert_eq!(Ratio::new(0, 0).split(9), (1, 8));
        let ex = Ratio::from_t_share(0.55);
        assert_eq!([ex.split(0), ex.split(1), ex.split(2), ex.split(5), ex.split(9)], [(0, 0), (1, 0), (1, 1), (3, 2), (5, 4)]);
        assert_eq!(Ratio::from_t_share(0.5).split(10), (5, 5));
        assert_eq!(Ratio::from_t_share(1.0).split(3), (2, 1));
        assert_eq!(Ratio::from_t_share(0.0).split(3), (1, 2));
        assert_eq!(Ratio::from_t_share(f32::NAN).split(4), (2, 2));
        assert_eq!(R45.count(Side::Ct, 9), 5);
    }

    #[test]
    fn queue_order_priority_and_watchers() {
        let mut r: Roster<u64> = Roster::default();
        assert_eq!(r.join(1, false), Joined::Waiting(1));
        assert_eq!(r.join(2, false), Joined::Waiting(2));
        assert_eq!(r.join(3, true), Joined::Waiting(1), "priority goes first");
        assert_eq!(r.join(4, true), Joined::Waiting(2), "after earlier priority players");
        assert_eq!(r.join(1, false), Joined::Waiting(3), "joining twice keeps the place");
        assert_eq!(r.fill(3), vec![3, 4, 1]);
        assert_eq!(r.position(&2), Some(1));
        assert_eq!(r.join(3, false), Joined::Playing);
        assert!(r.leave(&4));
        assert!(!r.leave(&4));
        assert_eq!(r.fill(0), vec![2], "0 = no limit");
        assert_eq!(r.playing, vec![3, 1, 2]);
        assert_eq!(r.trim(2), vec![2]);
        assert_eq!(r.join(9, true), Joined::Waiting(2), "trimmed players stay ahead");
        r.retain(|k| *k != 3);
        assert_eq!(r.playing, vec![1]);
        r.seat(2);
        assert_eq!(r.playing, vec![1, 2]);
        assert_eq!(r.position(&9), Some(1));

        r.sit_out(1);
        assert!(r.is_watching(&1) && !r.is_playing(&1) && r.knows(&1));
        assert!(!r.knows(&7));
        assert_eq!(r.join(1, false), Joined::Waiting(2), "joining stops watching");
        assert!(!r.is_watching(&1));
        r.requeue(2);
        assert_eq!(r.position(&2), Some(1));
        assert!(r.playing.is_empty());
    }

    #[test]
    fn fill_respects_the_max() {
        let mut r: Roster<u64> = Roster::default();
        for k in [10, 11, 12] {
            r.join(k, false);
        }
        r.playing = (0..7).collect();
        assert_eq!(r.fill(9), vec![10, 11]);
        assert_eq!(r.position(&12), Some(1));
        assert!(r.fill(9).is_empty());
        assert!(r.trim(0).is_empty() && r.trim(20).is_empty());
    }

    #[test]
    fn bench_rotation_lets_waiters_play() {
        let mut r: Roster<u64> = Roster { playing: vec![1, 2, 3, 4], ..Roster::default() };
        r.join(5, false);
        // Only one waits: the first candidate who plays sits out.
        let (out, seated) = r.rotate_bench(&[9, 4, 3]);
        assert_eq!((out, seated), (vec![4], vec![5]));
        assert_eq!(r.playing, vec![1, 2, 3, 5]);
        assert_eq!(r.position(&4), Some(1));
        let mut empty: Roster<u64> = Roster { playing: vec![1, 2], ..Roster::default() };
        assert_eq!(empty.rotate_bench(&[1]), (vec![], vec![]), "nobody waits: nobody sits out");
    }

    #[test]
    fn roster_seats_carry_side_and_score() {
        let r: Roster<u64> = Roster { playing: vec![1, 2, 3], ..Roster::default() };
        let s = r.seats(|k| if *k == 3 { None } else { Some(Side::T) }, |k| *k as i64 * 10);
        assert_eq!(s, vec![seat(1, Some(Side::T), 10), seat(2, Some(Side::T), 20), seat(3, None, 30)]);
    }

    #[test]
    fn retakes_ct_win_promotes_best_cts() {
        let score = |k: u64| match k {
            7 => 100,
            9 => 80,
            5 | 6 => 50,
            _ => 0,
        };
        let s = seats(&[1, 2, 3, 4], &[5, 6, 7, 8, 9], &[], score);
        let (n, c) = rot(&s, Some(Side::Ct), &mut Streak::default(), &RETAKES);
        assert_eq!(c, Change::Promoted);
        assert_eq!(n.t, vec![5, 6, 7, 9], "the four best CTs, in seating order");
        assert_eq!(n.ct, vec![1, 2, 3, 4, 8]);
    }

    #[test]
    fn retakes_t_win_keeps_teams_and_newcomers_attack() {
        let s = seats(&[1, 2], &[3, 4], &[5], |_| 0);
        let (n, c) = rot(&s, Some(Side::T), &mut Streak { side: Some(Side::T), wins: 1 }, &RETAKES);
        assert_eq!(c, Change::Kept);
        assert_eq!(n, Teams { t: vec![1, 2], ct: vec![3, 4, 5] });
        // Newcomers that tip the ratio: the best CT (first seated on ties) defends.
        let s = seats(&[1, 2], &[3, 4, 5], &[6, 7], |_| 0);
        let (n, _) = rot(&s, Some(Side::T), &mut Streak::default(), &RETAKES);
        assert_eq!(n.t, vec![1, 2, 3]);
        assert_eq!(n.ct, vec![4, 5, 6, 7]);
    }

    #[test]
    fn too_many_defenders_the_weakest_attack() {
        let s = seats(&[1, 2, 3, 4], &[5], &[], |k| k as i64);
        let (n, c) = rot(&s, None, &mut Streak::default(), &RETAKES);
        assert_eq!(c, Change::Kept);
        assert_eq!(n.t, vec![3, 4]);
        assert_eq!(n.ct, vec![1, 2, 5]);
    }

    #[test]
    fn first_round_from_newcomers() {
        let s = seats(&[], &[], &[1, 2, 3], |_| 0);
        let (n, _) = rot(&s, None, &mut Streak::default(), &RETAKES);
        assert_eq!(n, Teams { t: vec![1], ct: vec![2, 3] });
        let (n, _) = rot(&s, None, &mut Streak::default(), &executes());
        assert_eq!(n, Teams { t: vec![2, 3], ct: vec![1] }, "executes: the first newcomer defends, the rest attack");
        assert_eq!(rot(&[], None, &mut Streak::default(), &RETAKES).0, Teams::default());
    }

    #[test]
    fn executes_t_win_best_ts_defend() {
        // 5 Ts (10..14, score k-10) beat 4 CTs (20..23).
        let s = seats(&[10, 11, 12, 13, 14], &[20, 21, 22, 23], &[], |k| if k < 20 { k as i64 - 10 } else { 3 });
        let (n, c) = rot(&s, Some(Side::T), &mut Streak::default(), &executes());
        assert_eq!(c, Change::Promoted);
        assert_eq!(n.ct, vec![11, 12, 13, 14]);
        assert_eq!(n.t, vec![10, 20, 21, 22, 23]);
        // Promotion off (rotate_on_t_win = false): teams stay.
        let (n, c) = rot(&s, Some(Side::T), &mut Streak::default(), &executes().promote(false));
        assert_eq!(c, Change::Kept);
        assert_eq!(n.ct, vec![20, 21, 22, 23]);
    }

    #[test]
    fn executes_ct_win_teams_stay_and_sizes_rebalance() {
        let s = seats(&[10, 11, 12, 13, 14], &[20, 21, 22, 23], &[], |_| 0);
        let (n, _) = rot(&s, Some(Side::Ct), &mut Streak::default(), &executes());
        assert_eq!(n.ct, vec![20, 21, 22, 23]);
        // 2 CTs, 1 T, 3 newcomers at 50 %: the best T fills the defense.
        let s = vec![seat(1, Some(Side::Ct), 0), seat(2, Some(Side::Ct), 2), seat(3, Some(Side::T), 5), seat(4, None, 0), seat(5, None, 0), seat(6, None, 0)];
        let rules = Rotation::new(Ratio::from_t_share(0.5), Side::Ct);
        let (n, _) = rot(&s, Some(Side::Ct), &mut Streak::default(), &rules);
        assert_eq!(n.ct, vec![1, 2, 3]);
        assert_eq!(n.t, vec![4, 5, 6]);
        // Fewer defenders needed: the weakest CT attacks.
        let s = vec![seat(1, Some(Side::Ct), 0), seat(2, Some(Side::Ct), 3), seat(3, Some(Side::T), 0)];
        let (n, _) = rot(&s, None, &mut Streak::default(), &Rotation::new(Ratio::from_t_share(0.67), Side::Ct));
        assert_eq!(n.ct, vec![2]);
    }

    #[test]
    fn attackers_short_of_defense_seats_keep_the_best_defenders() {
        // CT won 1 v 3 (retakes): the CT and the best old T defend.
        let s = seats(&[1, 2, 3], &[4], &[], |k| if k == 2 { 9 } else { 0 });
        let (n, c) = rot(&s, Some(Side::Ct), &mut Streak::default(), &Rotation::new(Ratio::EVEN, Side::T));
        assert_eq!(c, Change::Promoted);
        assert_eq!(n.t, vec![2, 4]);
    }

    #[test]
    fn defender_streak_scrambles_and_resets() {
        let s = seats(&[1, 2, 3, 4], &[5, 6, 7, 8, 9], &[], |_| 0);
        let mut streak = Streak { side: Some(Side::T), wins: 3 };
        let (n, c) = rotate(&s, Some(Side::T), &mut streak, &RETAKES, false, &mut Rng::new(5));
        assert_eq!(c, Change::Scrambled);
        assert_eq!(streak, Streak::default(), "a scramble resets the streak");
        assert_eq!((n.t.len(), n.ct.len()), (4, 5));
        assert_eq!(sorted(&n.all()), (1..=9).collect::<Vec<_>>());
        let (_, c) = rotate(&s, Some(Side::T), &mut Streak::default(), &RETAKES, true, &mut Rng::new(5));
        assert_eq!(c, Change::Scrambled, "an admin's scramble");
        // The attackers' streak doesn't scramble; 0 = never.
        let (_, c) = rot(&s, Some(Side::Ct), &mut Streak { side: Some(Side::Ct), wins: 9 }, &RETAKES);
        assert_eq!(c, Change::Promoted);
        let (_, c) = rot(&s, Some(Side::T), &mut Streak { side: Some(Side::T), wins: 50 }, &RETAKES.scramble_after(0));
        assert_eq!(c, Change::Kept);
    }

    #[test]
    fn scrambles_differ_by_seed() {
        let s = seats(&(0..5).collect::<Vec<_>>(), &(5..10).collect::<Vec<_>>(), &[], |_| 0);
        let rules = Rotation::new(Ratio::EVEN, Side::Ct);
        let a = rotate(&s, None, &mut Streak::default(), &rules, true, &mut Rng::new(7)).0;
        let b = rotate(&s, None, &mut Streak::default(), &rules, true, &mut Rng::new(8)).0;
        assert_eq!(a.ct.len(), 5);
        assert_ne!(a.ct, b.ct, "different seeds, different teams");
    }

    #[test]
    fn streaks() {
        let mut s = Streak::default();
        assert_eq!(s.record(Some(Side::Ct)), 1);
        assert_eq!(s.record(Some(Side::Ct)), 2);
        assert_eq!(s.record(None), 2, "a draw changes nothing");
        assert!(!s.reached(Side::Ct, 3));
        assert_eq!(s.record(Some(Side::Ct)), 3);
        assert!(s.reached(Side::Ct, 3));
        assert!(!s.reached(Side::T, 3));
        assert!(!s.reached(Side::Ct, 0), "0 = never");
        assert_eq!((s.of(Side::Ct), s.of(Side::T)), (3, 0));
        assert_eq!(s.record(Some(Side::T)), 1);
        s.reset();
        assert_eq!(s, Streak::default());
    }

    #[test]
    fn sides() {
        assert_eq!(Side::parse("CT"), Some(Side::Ct));
        assert_eq!(Side::parse("2"), Some(Side::T));
        assert_eq!(Side::parse("spec"), None);
        assert_eq!(Side::from_team_num(Side::Ct.team_num()), Some(Side::Ct));
        assert_eq!(Side::of(Side::T.team()), Some(Side::T));
        assert_eq!(Side::of(Team::Spectator), None);
        assert_eq!(Side::T.other(), Side::Ct);
    }

    #[test]
    fn jointeam_decisions() {
        assert_eq!(requested_team(Some(" 1")), Team::Spectator);
        assert_eq!(requested_team(Some("3")), Team::CounterTerrorist);
        assert_eq!(requested_team(Some("x")), Team::None);
        assert_eq!(requested_team(None), Team::None);

        let mut r: Roster<u64> = Roster { playing: vec![1], ..Roster::default() };
        assert_eq!(choose_team(&mut r, 1, Team::Terrorist, false), TeamChoice::Locked);
        assert_eq!(choose_team(&mut r, 2, Team::None, false), TeamChoice::Queued(1));
        assert_eq!(choose_team(&mut r, 3, Team::CounterTerrorist, true), TeamChoice::Queued(1), "priority");
        assert_eq!(choose_team(&mut r, 2, Team::Terrorist, false), TeamChoice::Queued(2));
        assert_eq!(choose_team(&mut r, 1, Team::Spectator, false), TeamChoice::Watch);
        assert!(r.is_watching(&1) && !r.is_playing(&1));
        assert_eq!(TeamChoice::Watch.hook(), HookResult::Continue);
        assert_eq!(TeamChoice::Locked.hook(), HookResult::Handled);
        assert_eq!(TeamChoice::Queued(1).hook(), HookResult::Handled);
    }

    #[test]
    fn state_round_trips_through_serde() {
        let mut r: Roster<u64> = Roster::default();
        r.join(1, true);
        r.sit_out(2);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Roster<u64>>(&json).unwrap(), r);
        // A roster saved without watchers (executes' old shape) still loads.
        let old: Roster<i32> = serde_json::from_str(r#"{"playing":[3],"waiting":[{"key":4}]}"#).unwrap();
        assert_eq!(old.position(&4), Some(1));
        let streak = Streak { side: Some(Side::Ct), wins: 2 };
        assert_eq!(serde_json::to_string(&streak).unwrap(), r#"{"side":"ct","wins":2}"#);
    }
}
