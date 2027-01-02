//! A vote on screen, the same in every plugin: a UI kit `Prompt` for players
//! with the kit (live counts and percentages, their choice lit, a countdown),
//! a chat menu for the others, the votes of the humans still connected counted,
//! and a winner picked. `!1`..`!5` (and the bindable `cr_1`..`cr_5`) vote for
//! everyone.
//!
//! A vote never takes the mouse from someone who is alive: the game gives a
//! player a cursor or lets them play, not both. They see the options without a
//! cursor and vote with the numbers; the dead, the spectators and whoever asks
//! for the vote ([`Ballot::ask_again`]) can click ([`Ballot::cursor`]).
//!
//! The plugin keeps the [`Ballot`] in its own state (`ctx.kv()`, so a vote
//! survives hot reloads) next to what the vote is about, and owns two
//! handlers: a click (`#[handler] fn x(ctx, option: usize)`, named in the
//! [`Card`]) and the once-a-second tick named in [`Ballot::open`] (map-scoped:
//! a map change ends it, so drop the vote in `#[on_map_start]`). Texts are the
//! plugin's: it describes the vote to each player as a [`Card`].
//!
//! The lifecycle around it is the same for every vote: [`announce_open`]
//! (each player's chat lines, then the card), a tick that ends the vote when
//! [`Ballot::over`] (time up, or everyone voted), [`close_and_count`] and
//! [`announce_result`] (a chat line and a banner).
//!
//! ```ignore
//! #[handler]
//! fn my_vote_tick(ctx: &mut Ctx) {
//!     let Some(v) = my_vote(ctx) else { return };
//!     if v.ballot.over(ctx, settings(ctx).vote_min_secs, false) {
//!         finish(ctx, v);
//!     } else {
//!         vote::refresh(ctx, &v.ballot, |p| card(ctx, p, &v));
//!     }
//! }
//! ```
//!
//! The map vote players see on a server is the rtv plugin's (other plugins ask
//! it through its `start_map_vote` export); this layer is how it draws and
//! counts, for rtv and for votes of other plugins.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::menu::{Menu, MenuStyle};
use crate::rng::Rng;
use crate::ui::{self, Accent, Overlay, Prompt, Tone};
use crate::{Ctx, Player, TimerId};

/// Most options a vote shows (what the prompt has room for).
pub const MAX_OPTIONS: usize = csrs_abi::ui::PROMPT_OPTIONS;

/// The overlay a vote with a board of its own is drawn in ([`Card::board`]).
pub const BOARD: &str = "vote";

/// Votes per option (`choices` = the option each voter picked; out of range is ignored).
pub fn tally(options: usize, choices: impl IntoIterator<Item = usize>) -> Vec<usize> {
    let mut counts = vec![0; options];
    for c in choices {
        if let Some(n) = counts.get_mut(c) {
            *n += 1;
        }
    }
    counts
}

/// Share of the votes, 0..=100.
pub fn percent(count: usize, total: usize) -> f32 {
    if total == 0 { 0.0 } else { count as f32 * 100.0 / total as f32 }
}

/// How a tie is broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tie {
    /// A second vote between the tied options; tied again = random.
    #[default]
    Runoff,
    /// A random one of the tied options.
    Random,
    /// The earliest tied option.
    First,
}

impl Tie {
    /// `random`, `first`, anything else = runoff.
    pub fn parse(s: &str) -> Tie {
        match s.trim().to_ascii_lowercase().as_str() {
            "random" => Tie::Random,
            "first" => Tie::First,
            _ => Tie::Runoff,
        }
    }
}

/// What the counts decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    NoVotes,
    Winner(usize),
    /// A tie broken at random.
    RandomTie(usize),
    /// A second vote between these options.
    Runoff(Vec<usize>),
}

/// The option with the most votes; ties follow `tie` (a runoff only when
/// `runoff_allowed`, else at random).
pub fn decide(counts: &[usize], tie: Tie, runoff_allowed: bool, rng: &mut Rng) -> Decision {
    let best = counts.iter().copied().max().unwrap_or(0);
    if best == 0 {
        return Decision::NoVotes;
    }
    let tied: Vec<usize> = counts.iter().enumerate().filter(|(_, c)| **c == best).map(|(i, _)| i).collect();
    if tied.len() == 1 {
        return Decision::Winner(tied[0]);
    }
    match tie {
        Tie::First => Decision::Winner(tied[0]),
        Tie::Runoff if runoff_allowed => Decision::Runoff(tied),
        Tie::Random | Tie::Runoff => Decision::RandomTie(tied[rng.below(tied.len())]),
    }
}

/// The humans on the server (the voters).
fn humans(ctx: &Ctx) -> impl Iterator<Item = Player> + use<> {
    ctx.players().filter(|p| !p.is_bot())
}

/// The votes of a running vote and its clock (game time, `ctx.curtime()`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ballot {
    /// How many options.
    pub options: usize,
    /// Slot -> option index.
    pub votes: BTreeMap<i32, usize>,
    /// Game time when it opened and when it closes.
    pub started: f32,
    pub ends: f32,
    /// The once-a-second tick.
    pub timer: Option<TimerId>,
    /// Voters looking at the options again ([`Ballot::ask_again`]).
    pub asking: BTreeSet<i32>,
}

impl Ballot {
    /// Opens a vote of `options` for `secs` seconds and starts the plugin's
    /// `#[handler] fn <tick>(ctx)`, once a second until [`Ballot::close`] or
    /// the map ends.
    pub fn open(ctx: &Ctx, options: usize, secs: u32, tick: &str) -> Ballot {
        let timer = ctx
            .schedule_every_map(Duration::from_secs(1), tick, &())
            .inspect_err(|e| crate::warn!("vote tick '{tick}': {}", e.message()))
            .ok();
        let started = ctx.curtime();
        Ballot { options, votes: BTreeMap::new(), started, ends: started + secs as f32, timer, asking: BTreeSet::new() }
    }

    /// Votes per option among `connected` slots.
    pub fn counts_among(&self, connected: &[i32]) -> Vec<usize> {
        tally(self.options, self.votes.iter().filter(|(slot, _)| connected.contains(slot)).map(|(_, c)| *c))
    }

    /// Votes per option of the humans still connected.
    pub fn counts(&self, ctx: &Ctx) -> Vec<usize> {
        self.counts_among(&humans(ctx).map(|p| p.slot).collect::<Vec<_>>())
    }

    pub fn secs_left(&self, ctx: &Ctx) -> u32 {
        (self.ends - ctx.curtime()).max(0.0).ceil() as u32
    }

    /// The vote's time is over.
    pub fn time_up(&self, ctx: &Ctx) -> bool {
        ctx.curtime() >= self.ends
    }

    /// Every human connected has voted, and the vote has been open `min_secs`.
    pub fn everyone_voted(&self, ctx: &Ctx, min_secs: u32) -> bool {
        ctx.curtime() >= self.started + min_secs as f32 && humans(ctx).all(|p| self.votes.contains_key(&p.slot))
    }

    /// The vote is over: its time is up, or (unless `full_time`) every human
    /// connected voted and it has been open `min_secs` (3 at least, its whole
    /// length at most), so a quick vote still lets late voters see it.
    pub fn over(&self, ctx: &Ctx, min_secs: u32, full_time: bool) -> bool {
        let length = (self.ends - self.started).max(0.0) as u32;
        let min_secs = if length < 3 { length } else { min_secs.clamp(3, length) };
        self.time_up(ctx) || (!full_time && self.everyone_voted(ctx, min_secs))
    }

    /// `p` votes for option `idx` (0-based); false (nothing counted) for a bot
    /// or an option that doesn't exist.
    pub fn cast(&mut self, p: Player, idx: usize) -> bool {
        if p.is_bot() || idx >= self.options {
            return false;
        }
        self.votes.insert(p.slot, idx);
        self.asking.remove(&p.slot);
        true
    }

    /// `p` wants to change their vote: they get the options and a cursor until
    /// they pick again. Their vote counts meanwhile. Before [`Card::reopen`]
    /// (save the ballot after).
    pub fn ask_again(&mut self, p: Player) {
        self.asking.insert(p.slot);
    }

    /// `p` has the options to pick from in front of them: they haven't voted,
    /// or asked for them again.
    pub fn picking(&self, p: Player) -> bool {
        self.asking.contains(&p.slot) || !self.votes.contains_key(&p.slot)
    }

    /// `p` is done looking at the options they asked for ([`Ballot::ask_again`])
    /// without picking one: their mouse is free again, and their vote stays.
    pub fn put_away(&mut self, p: Player) {
        self.asking.remove(&p.slot);
    }

    /// `p` picks with a cursor: they asked for the options, or haven't voted
    /// and aren't alive. Someone playing keeps their mouse.
    pub fn cursor(&self, p: Player) -> bool {
        self.asking.contains(&p.slot) || (self.picking(p) && !p.is_alive())
    }

    /// The option `p` voted for.
    pub fn choice(&self, p: Player) -> Option<usize> {
        self.votes.get(&p.slot).copied()
    }

    /// Stops the tick and takes the vote off every screen.
    pub fn close(&self, ctx: &Ctx) {
        if let Some(t) = self.timer {
            ctx.cancel(t);
        }
        for p in humans(ctx) {
            ui::close_prompt(p);
            ui::close_overlay_named(p, BOARD);
        }
    }
}

/// A plugin's own drawing of a vote ([`Card::board`]).
#[derive(Debug, Clone)]
struct Board {
    open: Overlay,
    playing: Overlay,
    voted: Overlay,
}

/// A vote as one player sees it: the plugin's texts in their language.
#[derive(Debug, Clone, Default)]
pub struct Card {
    click: String,
    title: String,
    question: String,
    options: Vec<(String, Option<(String, Option<Tone>)>)>,
    footer: String,
    footer_playing: String,
    footer_voted: String,
    board: Option<Board>,
}

impl Card {
    /// `click` = the plugin's `#[handler] fn x(ctx, option: usize)`; `title`
    /// heads the chat menu and is the prompt's question unless
    /// [`Card::question`] says otherwise.
    pub fn new(click: &str, title: impl Into<String>) -> Card {
        let title = title.into();
        Card { click: click.into(), question: title.clone(), title, ..Default::default() }
    }

    /// The prompt's question (a countdown in it: [`Ballot::secs_left`]).
    pub fn question(mut self, q: impl Into<String>) -> Card {
        self.question = q.into();
        self
    }

    /// The next option's label (numbered when shown).
    pub fn option(mut self, label: impl Into<String>) -> Card {
        self.options.push((label.into(), None));
        self
    }

    /// A picture and tone for the last option's prompt tile (yes / no).
    pub fn styled(mut self, image: String, tone: Option<Tone>) -> Card {
        if let Some(last) = self.options.last_mut() {
            last.1 = Some((image, tone));
        }
        self
    }

    /// The prompt's footer before and after the player voted.
    pub fn footer(mut self, open: impl Into<String>, voted: impl Into<String>) -> Card {
        self.footer = open.into();
        self.footer_voted = voted.into();
        self
    }

    /// The prompt's footer for someone who is alive: they have no cursor, so it
    /// says to type `!1`..`!5` (without one: [`Card::footer`]'s).
    pub fn footer_playing(mut self, how: impl Into<String>) -> Card {
        self.footer_playing = how.into();
        self
    }

    /// The plugin's own drawing instead of the prompt: `open` while the player
    /// picks with a cursor (its blocks run `ui::act(click, &option)`),
    /// `playing` while they are alive and haven't voted (no cursor: keep it
    /// small, with the options' numbers), `voted` after. All are
    /// `Overlay::named(vote::BOARD)`.
    pub fn board(mut self, open: Overlay, playing: Overlay, voted: Overlay) -> Card {
        self.board = Some(Board { open, playing, voted });
        self
    }

    /// Shows the vote to `p` and lets them vote with `!1`..`!5`: on their
    /// screen, or as a chat menu without the kit.
    pub fn show(&self, ctx: &Ctx, p: Player, b: &Ballot) {
        self.numbers(ctx, p, b, if ui::enabled(p) { MenuStyle::Console } else { MenuStyle::Chat });
        self.redraw(ctx, p, b);
    }

    /// Shows the vote again to `p` so they can change their vote, with a cursor
    /// (after [`Ballot::ask_again`]).
    pub fn reopen(&self, ctx: &Ctx, p: Player, b: &Ballot) {
        self.show(ctx, p, b);
    }

    /// Draws the vote again on `p`'s screen (nothing without the kit).
    pub fn redraw(&self, ctx: &Ctx, p: Player, b: &Ballot) {
        if !ui::enabled(p) {
            return;
        }
        let Some(board) = &self.board else {
            // The plugin may stop drawing a board while the vote runs, and the other way round.
            ui::close_overlay_named(p, BOARD);
            return self.prompt(ctx, p, b);
        };
        ui::close_prompt(p);
        let o = match (b.cursor(p), b.picking(p)) {
            (true, _) => board.open.clone().clickable(),
            (false, true) => board.playing.clone(),
            (false, false) => board.voted.clone(),
        };
        o.secs(b.secs_left(ctx) as f32 + 1.0).show(p);
    }

    fn prompt(&self, ctx: &Ctx, p: Player, b: &Ballot) {
        let mine = b.choice(p);
        let counts = b.counts(ctx);
        let total: usize = counts.iter().sum();
        let left = b.secs_left(ctx);
        let mut pr = Prompt::new(&self.question).accent(Accent::Gold).secs(left as f32 + 1.0);
        for (i, ((label, style), count)) in self.options.iter().zip(&counts).enumerate() {
            pr = pr.option_with(format!("{}. {label}", i + 1), count.to_string(), percent(*count, total), mine == Some(i), ui::act(&self.click, &i));
            if let Some((image, tone)) = style {
                pr = pr.styled(image.clone(), *tone);
            }
        }
        pr = match (b.cursor(p), b.picking(p)) {
            (true, _) => pr.footer(&self.footer),
            (false, true) if self.footer_playing.is_empty() => pr.footer(&self.footer).no_cursor(),
            (false, true) => pr.footer(&self.footer_playing).no_cursor(),
            (false, false) => pr.footer(&self.footer_voted).no_cursor(),
        };
        pr.show(p);
    }

    /// The menu behind `!1`..`!5`. It goes to the console for who has the
    /// options on screen, or in their chat, already.
    fn numbers(&self, ctx: &Ctx, p: Player, b: &Ballot, style: MenuStyle) {
        let mut m = Menu::new(&self.title).style(style).timeout(b.secs_left(ctx) as f32);
        for (i, (label, _)) in self.options.iter().enumerate() {
            match m.item(label, &self.click, &i) {
                Ok(next) => m = next,
                Err(e) => {
                    crate::warn!("vote menu: {}", e.message());
                    return;
                }
            }
        }
        if let Err(e) = m.show(p) {
            crate::warn!("vote menu: {}", e.message());
        }
    }
}

/// Draws the prompt again (live counts, countdown) for every human with the
/// kit; `card` describes the vote to each.
pub fn refresh(ctx: &Ctx, b: &Ballot, card: impl Fn(Player) -> Card) {
    for p in humans(ctx).filter(|p| ui::enabled(*p)) {
        card(p).redraw(ctx, p, b);
    }
}

/// `p` voted (after [`Ballot::cast`], while the vote goes on): draws it again
/// for everyone, and `!1`..`!5` still change `p`'s vote.
pub fn voted(ctx: &Ctx, b: &Ballot, p: Player, card: impl Fn(Player) -> Card) {
    card(p).numbers(ctx, p, b, MenuStyle::Console); // the pick closed it
    refresh(ctx, b, card);
}

/// Opens a vote for every human: `tell(p)` sends them the plugin's chat lines
/// about it (who started it, the numbered options), then they get its card.
pub fn announce_open(ctx: &Ctx, b: &Ballot, tell: impl Fn(Player), card: impl Fn(Player) -> Card) {
    for p in humans(ctx) {
        tell(p);
        card(p).show(ctx, p, b);
    }
}

/// How an ended vote counted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    /// Votes per option (humans still connected).
    pub counts: Vec<usize>,
    pub total: usize,
    pub decision: Decision,
}

impl Tally {
    /// The winning option (won, or a tie broken at random).
    pub fn winner(&self) -> Option<usize> {
        match self.decision {
            Decision::Winner(i) | Decision::RandomTie(i) => Some(i),
            Decision::NoVotes | Decision::Runoff(_) => None,
        }
    }
    /// The winner's votes (0 without one).
    pub fn votes(&self) -> usize {
        self.winner().map_or(0, |i| self.counts[i])
    }
}

/// Ends a vote: takes it off every screen ([`Ballot::close`]), counts it and
/// decides ([`decide`]).
pub fn close_and_count(ctx: &Ctx, b: &Ballot, tie: Tie, runoff_allowed: bool) -> Tally {
    b.close(ctx);
    let counts = b.counts(ctx);
    let total = counts.iter().sum();
    let decision = decide(&counts, tie, runoff_allowed, &mut Rng::from_time());
    Tally { counts, total, decision }
}

/// A vote's result for one player: the chat line, and the banner's title and
/// subtitle for players with the kit.
pub struct ResultLines {
    pub chat: String,
    pub banner: String,
    pub banner_sub: String,
}

/// Shows a vote's result to every human ([`ResultLines`] in their language),
/// the banner for `hold_secs`.
pub fn announce_result(ctx: &Ctx, hold_secs: u32, lines: impl Fn(Player) -> ResultLines) {
    for p in humans(ctx) {
        let l = lines(p);
        p.print_chat(&l.chat);
        if ui::enabled(p) {
            crate::ui::Banner::new(l.banner).subtitle(l.banner_sub).accent(Accent::Gold).secs(hold_secs as f32).show(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ties_and_winners() {
        let mut rng = Rng::new(1);
        assert_eq!(decide(&[0, 0, 0], Tie::Runoff, true, &mut rng), Decision::NoVotes);
        assert_eq!(decide(&[], Tie::Runoff, true, &mut rng), Decision::NoVotes);
        assert_eq!(decide(&[1, 3, 2], Tie::Runoff, true, &mut rng), Decision::Winner(1));
        assert_eq!(decide(&[2, 0, 2], Tie::First, true, &mut rng), Decision::Winner(0));
        assert_eq!(decide(&[2, 0, 2], Tie::Runoff, true, &mut rng), Decision::Runoff(vec![0, 2]));
        // A runoff that ties again, and a random tie, pick among the tied only, each sometimes.
        let mut seen = std::collections::BTreeSet::new();
        for seed in 0..50 {
            for tie in [Tie::Runoff, Tie::Random] {
                match decide(&[2, 0, 2], tie, tie != Tie::Runoff, &mut Rng::new(seed)) {
                    Decision::RandomTie(i) => seen.insert(i),
                    d => panic!("{d:?}"),
                };
            }
        }
        assert_eq!(seen, [0, 2].into());
        assert_eq!(Tie::parse("RANDOM"), Tie::Random);
        assert_eq!(Tie::parse("bogus"), Tie::Runoff);
    }

    #[test]
    fn a_voter_can_look_again() {
        let p = Player::from_slot(1);
        let mut b = Ballot { options: 2, ..Default::default() };
        assert!(b.picking(p));
        b.votes.insert(1, 0);
        assert!(!b.picking(p));
        b.ask_again(p);
        assert!(b.picking(p) && b.choice(p) == Some(0), "the vote counts meanwhile");
    }

    #[test]
    fn counts_skip_disconnected() {
        let mut b = Ballot { options: 3, ..Default::default() };
        b.votes.insert(1, 0);
        b.votes.insert(2, 1);
        b.votes.insert(3, 1);
        b.votes.insert(9, 0);
        b.votes.insert(4, 7);
        assert_eq!(b.counts_among(&[1, 2, 3, 4]), vec![1, 2, 0]);
        assert_eq!(b.counts_among(&[1, 9]), vec![2, 0, 0]);
        assert_eq!(tally(3, [0, 2, 2, 1, 2, 7]), vec![1, 1, 3]);
        assert_eq!(percent(1, 4), 25.0);
        assert_eq!(percent(0, 0), 0.0);
    }
}

#[cfg(all(test, feature = "testing"))]
mod ballot_tests {
    use super::*;
    use crate::testing::TestServer;

    /// A vote is over when its time is up, or once everyone voted and it was
    /// open its minimum time (unless it runs its full time).
    #[test]
    fn votes_end_when_everyone_voted() {
        let t = TestServer::start();
        let (a, b) = (t.player("A"), t.player("B"));
        let now = t.run(|ctx| ctx.curtime());
        let mut ballot = Ballot { options: 2, started: now, ends: now + 20.0, ..Default::default() };
        ballot.cast(a, 0);
        assert!(!t.run(|ctx| ballot.over(ctx, 5, false)), "B hasn't voted");
        ballot.cast(b, 1);
        assert!(!t.run(|ctx| ballot.over(ctx, 5, false)), "not open 5 s yet");
        t.advance(5.1);
        assert!(t.run(|ctx| ballot.over(ctx, 5, false)));
        assert!(!t.run(|ctx| ballot.over(ctx, 5, true)), "full time");
        t.advance(15.0);
        assert!(t.run(|ctx| ballot.over(ctx, 5, true)));
    }
}
