//! The server's map vote: a vote between up to five options, drawn and
//! counted by `csrs::vote`, with runoffs, and the result handed to whoever
//! asked.
//!
//! It knows nothing about the rest of the rtv plugin: callers describe the vote
//! with a [`Request`] (options with labels and pictures, length, tie rule) and
//! name where the [`VoteResult`] goes (a local `#[handler]` or another plugin's
//! `#[export]`). Other plugins use it through the exports at the bottom
//! (`start_vote`, `vote_state`, `cancel_vote`), so there is one map vote on the
//! server, drawn the same way, whoever started it.
//!
//! State lives in the memory store (survives hot reloads); a map change drops
//! a running vote.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::ui;
use crate::{board, keys};
use csrs::vote::{Ballot, Card, Decision, ResultLines, Tie};

const K_VOTE: &str = "vote.current";
const K_RUNOFF: &str = "vote.runoff";
const K_RESULT: &str = "vote.result";
pub use csrs::vote::MAX_OPTIONS;
/// The handler a click on an option runs.
pub const CLICK: &str = "on_vote_click";
/// Option id for "don't change" / "keep the current map" (label translated).
pub const KEEP: &str = "@keep";
/// Option id for "extend the current map" (label translated).
pub const EXTEND: &str = "@extend";
/// The permission a player needs to vote (clicks and the chat menu).
pub const PERMISSION: &str = "rtv.vote";

/// One choice of a vote.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoteOption {
    /// What the result reports: a map id, `@keep`, `@extend`, anything.
    pub id: String,
    /// Shown to players (empty: translated for `@keep` / `@extend`, else the id).
    pub label: String,
    /// A UI kit picture (`m-de_mirage`, `i-...`), for lists of the options.
    pub image: String,
}

impl VoteOption {
    pub fn new(id: impl Into<String>, label: impl Into<String>, image: impl Into<String>) -> VoteOption {
        VoteOption { id: id.into(), label: label.into(), image: image.into() }
    }
}

/// Where the result goes when the vote ends.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notify {
    /// A `#[handler]` of this plugin (gets a [`VoteResult`]).
    pub handler: String,
    /// Another plugin's `#[export]` (`plugin` + `export`; gets a [`VoteResult`]).
    pub plugin: String,
    pub export: String,
}

/// A vote to start.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    /// The caller's own label for the vote, given back in the result.
    pub tag: String,
    /// The question, as written (used when `title_key` is empty).
    pub title: String,
    /// The question as a key of this plugin's lang files (translated per player).
    pub title_key: String,
    /// 2 to 5 options (duplicates dropped, extra ones left out).
    pub options: Vec<VoteOption>,
    /// Length in seconds (0 = 20; 5 to 120).
    pub secs: u32,
    /// "runoff" (default), "random" or "first".
    pub tie: String,
    /// Keep the vote open until the timer ends even when everyone has voted.
    pub full_time: bool,
    /// Who started it (shown in the announcement; empty = nobody named).
    pub by: String,
    pub notify: Notify,
}

/// A running vote.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vote {
    pub req: Request,
    pub ballot: Ballot,
    /// This is the runoff of a tie (a second tie is broken at random).
    pub runoff: bool,
    /// Slot -> the option their Inspect key is on (`keys.rs`).
    pub lit: BTreeMap<i32, usize>,
}

/// How a vote ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoteResult {
    pub tag: String,
    /// "won", "tie_random" (a tie broken at random), "no_votes", "cancelled".
    pub outcome: String,
    /// The winning option's id (`None` for no votes / cancelled).
    pub winner: Option<String>,
    /// The winning option's label (as given, untranslated).
    pub label: String,
    pub votes: usize,
    pub total: usize,
    /// (option id, votes), in option order.
    pub counts: Vec<(String, usize)>,
}

/// What a closed ballot still waits for: its runoff, or its result being acted on.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Waiting {
    timer: u64,
    tag: String,
    notify: Notify,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Delivery {
    notify: Notify,
    result: VoteResult,
}

/// What `vote_state` reports.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoteState {
    pub tag: String,
    pub title: String,
    pub options: Vec<VoteOption>,
    pub counts: Vec<usize>,
    pub secs_left: u32,
    pub runoff: bool,
}

// ---------------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------------

/// Options without duplicates (same id) or empty ids, at most `MAX_OPTIONS`.
pub fn clean_options(options: &[VoteOption]) -> Vec<VoteOption> {
    let mut out: Vec<VoteOption> = Vec::new();
    for o in options {
        if !o.id.is_empty() && !out.iter().any(|x| x.id.eq_ignore_ascii_case(&o.id)) {
            out.push(o.clone());
        }
    }
    out.truncate(MAX_OPTIONS);
    out
}

// ---------------------------------------------------------------------------
// Running a vote
// ---------------------------------------------------------------------------

pub fn active(ctx: &Ctx) -> Option<Vote> {
    ctx.kv().get::<Vote>(K_VOTE).filter(|v| !v.req.options.is_empty())
}

fn transitioning(ctx: &Ctx) -> bool {
    ctx.kv().get::<Waiting>(K_RUNOFF).is_some() || ctx.kv().get::<Waiting>(K_RESULT).is_some()
}

pub fn running(ctx: &Ctx) -> bool {
    active(ctx).is_some() || transitioning(ctx)
}

pub fn save(ctx: &Ctx, v: &Vote) {
    if let Err(e) = ctx.kv().set(K_VOTE, v) {
        warn!("saving the vote: {}", e.message());
    }
}

/// The vote ended: time up, or everyone voted (unless it runs its full time).
fn over(ctx: &Ctx, v: &Vote) -> bool {
    v.ballot.over(ctx, crate::cfg(ctx).vote_min_secs, v.req.full_time)
}

/// The question for one reader.
pub fn title(ctx: &Ctx, reader: Option<Player>, req: &Request) -> String {
    if !req.title_key.is_empty() {
        ctx.t(reader, &req.title_key, &[])
    } else if !req.title.trim().is_empty() {
        req.title.clone()
    } else {
        ctx.t(reader, "vote_title", &[])
    }
}

/// An option's label for one reader.
pub fn label(ctx: &Ctx, reader: Option<Player>, o: &VoteOption) -> String {
    if !o.label.trim().is_empty() {
        return o.label.clone();
    }
    match o.id.as_str() {
        KEEP => ctx.t(reader, "vote_opt_keep", &[]),
        EXTEND => ctx.t(reader, "vote_opt_extend", &[]),
        id => id.to_string(),
    }
}

/// Whether a vote is drawn as the departures board. A vote of another plugin
/// may not be about maps.
pub fn on_board(ctx: &Ctx, v: &Vote) -> bool {
    v.req.options.iter().any(|o| ui::Image::is_map(&o.image)) && crate::cfg(ctx).vote_board
}

/// The vote as `p` sees it.
pub fn card(ctx: &Ctx, p: Player, v: &Vote) -> Card {
    let q = title(ctx, Some(p), &v.req);
    let question = ctx.t(Some(p), "ui_vote_question", &[("title", &q), ("secs", &v.ballot.secs_left(ctx).to_string())]);
    let n = v.req.options.len().to_string();
    let card = Card::new(CLICK, q.clone()).question(question).footer(ctx.t(Some(p), "ui_vote_footer", &[("n", &n)]), ctx.t(Some(p), "ui_vote_footer_voted", &[("n", &n)])).footer_playing(ctx.t(Some(p), "ui_vote_footer_playing", &[("n", &n)]));
    let card = v.req.options.iter().fold(card, |c, o| c.option(label(ctx, Some(p), o)));
    if on_board(ctx, v) { card.board(board::departures(ctx, p, v, &q), board::gate_card(ctx, p, v, &q), board::boarding_pass(ctx, p, v)) } else { card }
}

/// Starts a vote. Fails if one is running or there are fewer than two options.
pub fn start(ctx: &Ctx, req: Request) -> Result<(), String> {
    if running(ctx) {
        return Err(ctx.tr("vote_running", &[]));
    }
    let mut req = req;
    req.options = clean_options(&req.options);
    if req.options.len() < 2 {
        return Err(ctx.tr("vote_few_options", &[]));
    }
    begin(ctx, req, false);
    Ok(())
}

fn begin(ctx: &Ctx, req: Request, runoff: bool) {
    ctx.kv().remove(K_RUNOFF);
    let secs = if req.secs == 0 { 20 } else { req.secs.clamp(5, 120) };
    let ballot = Ballot::open(ctx, req.options.len(), secs, "on_vote_tick");
    let v = Vote { req, ballot, runoff, ..Default::default() };
    save(ctx, &v);
    keys::watch(true);
    info!("vote '{}' started: {:?}", v.req.tag, v.req.options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>());
    let key = match (runoff, v.req.by.is_empty()) {
        (true, _) => "vote_started_runoff",
        (false, true) => "vote_started",
        (false, false) => "vote_started_by",
    };
    let tell = |p: Player| {
        let list: Vec<String> = v.req.options.iter().enumerate().map(|(i, o)| format!("{}. {}", i + 1, label(ctx, Some(p), o))).collect();
        ctx.tell(p, key, &[("title", &title(ctx, Some(p), &v.req)), ("secs", &secs.to_string()), ("by", &v.req.by), ("n", &v.req.options.len().to_string())]);
        ctx.tell(p, "vote_options", &[("list", &list.join("  "))]);
    };
    csrs::vote::announce_open(ctx, &v.ballot, tell, |p| card(ctx, p, &v));
}

/// Shows the running vote again to one player (so they can change their vote).
pub fn reopen(ctx: &Ctx, p: Player) -> Result<(), String> {
    let Some(mut v) = active(ctx) else { return Err(ctx.t(Some(p), "vote_none", &[])) };
    v.ballot.ask_again(p);
    save(ctx, &v);
    card(ctx, p, &v).reopen(ctx, p, &v.ballot);
    Ok(())
}

/// A player votes for option `idx` (0-based). Returns the confirmation.
pub fn cast(ctx: &Ctx, p: Player, idx: usize) -> Result<String, String> {
    let Some(mut v) = active(ctx) else { return Err(ctx.t(Some(p), "vote_none", &[])) };
    let Some(opt) = v.req.options.get(idx).cloned() else {
        return Err(ctx.t(Some(p), "vote_bad_option", &[("n", &v.req.options.len().to_string())]));
    };
    if !v.ballot.cast(p, idx) {
        return Err(ctx.t(Some(p), "vote_none", &[]));
    }
    v.lit.remove(&p.slot);
    save(ctx, &v);
    if over(ctx, &v) {
        finish(ctx, v);
    } else {
        csrs::vote::voted(ctx, &v.ballot, p, |q| card(ctx, q, &v));
    }
    Ok(ctx.t(Some(p), "vote_cast", &[("option", &label(ctx, Some(p), &opt))]))
}

#[handler]
fn on_vote_click(ctx: &mut Ctx, idx: usize) {
    if let Some(p) = ctx.caller().player() {
        pick(ctx, p, idx);
    }
}

/// The board's way back to the game, for someone alive: the vote goes on, and
/// so does the small card.
#[handler]
fn on_vote_leave(ctx: &mut Ctx) {
    let (Some(p), Some(mut v)) = (ctx.caller().player(), active(ctx)) else { return };
    v.ballot.put_away(p);
    save(ctx, &v);
    card(ctx, p, &v).redraw(ctx, p, &v.ballot);
}

/// Someone who dies can use the mouse, and someone who spawns needs it back:
/// their vote changes at once, not at the next tick.
#[event]
fn vote_spawned(ctx: &mut Ctx, ev: events::EventPlayerSpawn) {
    follow(ctx, ev.userid(), true);
}

#[event]
fn vote_died(ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    follow(ctx, ev.userid(), false);
}

fn follow(ctx: &Ctx, p: Option<Player>, spawned: bool) {
    let Some(p) = p.filter(|p| !p.is_bot()) else { return };
    let Some(mut v) = active(ctx) else { return };
    // A board they asked for while dead would keep the mouse of who now plays.
    if spawned && v.ballot.asking.contains(&p.slot) {
        v.ballot.put_away(p);
        save(ctx, &v);
    }
    card(ctx, p, &v).redraw(ctx, p, &v.ballot);
}

/// Someone who joins while a vote runs gets it too, `!1`..`!5` included.
#[on_player_authorized]
fn vote_joined(ctx: &mut Ctx, p: Player) {
    if let Some(v) = active(ctx).filter(|_| !p.is_bot()) {
        card(ctx, p, &v).show(ctx, p, &v.ballot);
    }
}

/// `p` picks option `idx` with a click, a number or their Inspect key.
pub fn pick(ctx: &Ctx, p: Player, idx: usize) {
    if !p.has_permission(PERMISSION) {
        ctx.tell(p, "vote_no_permission", &[]);
        return;
    }
    match cast(ctx, p, idx) {
        Ok(m) if !ui::enabled(p) => p.print_chat(m),
        Err(e) => p.print_chat(e),
        _ => {}
    }
}

#[handler]
fn on_vote_tick(ctx: &mut Ctx) {
    let Some(v) = active(ctx) else { return };
    if over(ctx, &v) {
        finish(ctx, v);
        return;
    }
    csrs::vote::refresh(ctx, &v.ballot, |p| card(ctx, p, &v));
}

fn clear(ctx: &Ctx, v: &Vote) {
    keys::watch(false);
    v.ballot.close(ctx);
    ctx.kv().remove(K_VOTE);
}

fn finish(ctx: &Ctx, v: Vote) {
    keys::watch(false);
    ctx.kv().remove(K_VOTE);
    let tally = csrs::vote::close_and_count(ctx, &v.ballot, Tie::parse(&v.req.tie), !v.runoff);
    let (counts, total) = (&tally.counts, tally.total);
    info!("vote '{}' over: {:?} (counts {counts:?})", v.req.tag, tally.decision);
    let (outcome, idx) = match &tally.decision {
        Decision::Runoff(tied) => {
            let mut req = v.req.clone();
            req.options = tied.iter().map(|i| v.req.options[*i].clone()).collect();
            let pause = crate::cfg(ctx).runoff_pause_secs.clamp(3, 30);
            csrs::vote::announce_result(ctx, pause, |p| {
                let list = req.options.iter().map(|o| label(ctx, Some(p), o)).collect::<Vec<_>>().join(", ");
                let args = [("list", list.as_str()), ("secs", &pause.to_string())];
                ResultLines { chat: ctx.t(Some(p), "vote_tie_runoff", &args), banner: ctx.t(Some(p), "ui_vote_tie", &[]), banner_sub: ctx.t(Some(p), "ui_vote_runoff_in", &args) }
            });
            match ctx.schedule_in_map(Duration::from_secs(u64::from(pause)), "begin_vote_runoff", &req) {
                Ok(timer) => {
                    let pending = Waiting { timer: timer.0, tag: req.tag.clone(), notify: req.notify.clone() };
                    if let Err(e) = ctx.kv().set(K_RUNOFF, &pending) {
                        warn!("saving the runoff: {}", e.message());
                    }
                }
                Err(_) => begin(ctx, req, true),
            }
            return;
        }
        Decision::NoVotes => ("no_votes", None),
        Decision::Winner(i) => ("won", Some(*i)),
        Decision::RandomTie(i) => ("tie_random", Some(*i)),
    };
    let won = idx.map(|i| v.req.options[i].clone());
    let votes = tally.votes();
    let hold = crate::cfg(ctx).result_hold_secs.clamp(3, 30);
    let key = match outcome {
        "won" => "vote_won",
        "tie_random" => "vote_won_tie",
        _ => "vote_no_votes",
    };
    csrs::vote::announce_result(ctx, hold, |p| {
        let name = won.as_ref().map(|o| label(ctx, Some(p), o)).unwrap_or_default();
        let args = [("option", name.as_str()), ("votes", &votes.to_string()), ("total", &total.to_string())];
        let banner = if won.is_some() { name.clone() } else { ctx.t(Some(p), "ui_vote_no_votes", &[]) };
        ResultLines { chat: ctx.t(Some(p), key, &args), banner, banner_sub: ctx.t(Some(p), "ui_vote_count", &args) }
    });
    let result = VoteResult {
        tag: v.req.tag.clone(),
        outcome: outcome.into(),
        winner: won.as_ref().map(|o| o.id.clone()),
        label: won.map(|o| o.label).unwrap_or_default(),
        votes,
        total,
        counts: v.req.options.iter().zip(counts).map(|(o, c)| (o.id.clone(), *c)).collect(),
    };
    let job = Delivery { notify: v.req.notify.clone(), result };
    match ctx.schedule_in_map(Duration::from_secs(u64::from(hold)), "deliver_vote_result", &job) {
        Ok(timer) => {
            let waiting = Waiting { timer: timer.0, tag: job.result.tag.clone(), notify: job.notify.clone() };
            if let Err(e) = ctx.kv().set(K_RESULT, &waiting) {
                warn!("saving the vote result: {}", e.message());
            }
        }
        Err(_) => deliver(ctx, &job.notify, &job.result),
    }
}

#[handler]
fn begin_vote_runoff(ctx: &mut Ctx, req: Request) {
    begin(ctx, req, true);
}

#[handler]
fn deliver_vote_result(ctx: &mut Ctx, job: Delivery) {
    ctx.kv().remove(K_RESULT);
    deliver(ctx, &job.notify, &job.result);
}

fn deliver(ctx: &Ctx, n: &Notify, result: &VoteResult) {
    if !n.handler.is_empty()
        && let Err(e) = ctx.post(&n.handler, result)
    {
        warn!("vote result to {}: {}", n.handler, e.message());
    }
    // Whatever the export returns is fine; a plugin that went away isn't.
    if !n.plugin.is_empty()
        && !n.export.is_empty()
        && let Err(e) = ctx.call::<VoteResult, bool>(&n.plugin, &n.export, result)
    {
        warn!("vote result to {}.{}: {}", n.plugin, n.export, e.message());
    }
}

/// Stops the running vote (with `tag`, only a vote with that tag), also while its
/// result is on screen and nothing was done with it yet. The caller
/// is told with outcome "cancelled". Returns whether a vote was stopped.
pub fn cancel(ctx: &Ctx, tag: Option<&str>) -> bool {
    if let Some(v) = active(ctx) {
        if tag.is_some_and(|t| !t.is_empty() && t != v.req.tag) {
            return false;
        }
        clear(ctx, &v);
        let result = VoteResult { tag: v.req.tag.clone(), outcome: "cancelled".into(), ..Default::default() };
        deliver(ctx, &v.req.notify, &result);
        return true;
    }
    let Some((key, pending)) = [K_RUNOFF, K_RESULT].into_iter().find_map(|k| Some((k, ctx.kv().get::<Waiting>(k)?))) else { return false };
    if tag.is_some_and(|t| !t.is_empty() && t != pending.tag) {
        return false;
    }
    ctx.cancel(TimerId(pending.timer));
    ctx.kv().remove(key);
    let result = VoteResult { tag: pending.tag, outcome: "cancelled".into(), ..Default::default() };
    deliver(ctx, &pending.notify, &result);
    true
}

/// The running vote, for other plugins and views.
pub fn state(ctx: &Ctx, reader: Option<Player>) -> Option<VoteState> {
    let v = active(ctx)?;
    Some(VoteState {
        tag: v.req.tag.clone(),
        title: title(ctx, reader, &v.req),
        options: v.req.options.iter().map(|o| VoteOption { label: label(ctx, reader, o), ..o.clone() }).collect(),
        counts: v.ballot.counts(ctx),
        secs_left: v.ballot.secs_left(ctx),
        runoff: v.runoff,
    })
}

/// Whether `p` has voted in the running vote.
pub fn has_voted(ctx: &Ctx, p: Player) -> bool {
    active(ctx).is_some_and(|v| v.ballot.choice(p).is_some())
}

#[on_map_start]
fn vote_engine_map_start(ctx: &mut Ctx) {
    keys::watch(false);
    // Map-scoped timers are gone with the old map; so is the vote or transition.
    ctx.kv().remove(K_VOTE);
    ctx.kv().remove(K_RUNOFF);
    ctx.kv().remove(K_RESULT);
}

// ---------------------------------------------------------------------------
// Exports: the shared vote for other plugins
// ---------------------------------------------------------------------------

/// Starts a vote (`Request`; `notify.plugin` + `notify.export` get the
/// `VoteResult`). `Ok(false)` with a reason in the log if it can't start
/// (another vote is running, fewer than two options).
#[export]
fn start_vote(ctx: &mut Ctx, req: Request) -> Result<bool> {
    match start(ctx, req) {
        Ok(()) => Ok(true),
        Err(e) => {
            info!("start_vote refused: {e}");
            Ok(false)
        }
    }
}

/// The running vote (`None` without one).
#[export]
fn vote_state(ctx: &mut Ctx, _req: ()) -> Result<Option<VoteState>> {
    Ok(state(ctx, None))
}

/// Stops the running vote if its tag is `tag` ("" = any). Returns whether it did.
#[export]
fn cancel_vote(ctx: &mut Ctx, tag: String) -> Result<bool> {
    Ok(cancel(ctx, Some(&tag)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_cleaned() {
        let o = |id: &str| VoteOption::new(id, "", "");
        let got = clean_options(&[o("a"), o("A"), o(""), o("b"), o("c"), o("d"), o("e"), o("f")]);
        assert_eq!(got.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d", "e"]);
    }
}
