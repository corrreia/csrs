//! The map-vote engine: start a vote between up to five options, show it to
//! everyone (a UI kit `Prompt` with live counts and percentages, a chat menu
//! `!1`..`!5` for players without the kit), count the votes of the players
//! still connected, break ties, and hand the result to whoever asked.
//!
//! It knows nothing about the rest of the rtv plugin: callers describe the vote
//! with a [`Request`] (options with labels and pictures, length, tie rule) and
//! name where the [`VoteResult`] goes (a local `#[handler]` or another plugin's
//! `#[export]`). Other plugins use it through the exports at the bottom
//! (`start_vote`, `vote_state`, `cancel_vote`), so there is one map vote on the
//! server, drawn the same way, whoever started it.
//!
//! State lives in the memory store (survives hot reloads); the once-a-second
//! timer is map-scoped, and a map change drops a running vote. Time is game
//! time (`ctx.curtime()`), so it follows the server and the fake test server.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner, Prompt, act};

const K_VOTE: &str = "vote.current";
const K_RUNOFF: &str = "vote.runoff";
const K_RESULT: &str = "vote.result";
/// Most options a vote can have (the prompt shows 5).
pub const MAX_OPTIONS: usize = 5;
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
    pub fn parse(s: &str) -> Tie {
        match s.trim().to_ascii_lowercase().as_str() {
            "random" => Tie::Random,
            "first" => Tie::First,
            _ => Tie::Runoff,
        }
    }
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
    /// Slot -> option index.
    pub votes: BTreeMap<i32, usize>,
    /// Game time (`curtime`) when it started and when it ends.
    pub started: f32,
    pub ends: f32,
    pub timer: Option<TimerId>,
    /// This is the runoff of a tie (a second tie is broken at random).
    pub runoff: bool,
}

impl Vote {
    /// Counts from players still connected.
    pub fn counts(&self, connected: &[i32]) -> Vec<usize> {
        tally(self.req.options.len(), self.votes.iter().filter(|(slot, _)| connected.contains(slot)).map(|(_, c)| *c))
    }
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct PendingRunoff {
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

/// Votes per option (`choices` = the option each voter picked).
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
/// `runoff_allowed`, else at random). `seed` picks the random one.
pub fn decide(counts: &[usize], tie: Tie, runoff_allowed: bool, seed: u64) -> Decision {
    let best = counts.iter().copied().max().unwrap_or(0);
    if best == 0 {
        return Decision::NoVotes;
    }
    let tied: Vec<usize> = counts.iter().enumerate().filter(|(_, c)| **c == best).map(|(i, _)| i).collect();
    if tied.len() == 1 {
        return Decision::Winner(tied[0]);
    }
    let random = || Decision::RandomTie(tied[(seed % tied.len() as u64) as usize]);
    match tie {
        Tie::First => Decision::Winner(tied[0]),
        Tie::Random => random(),
        Tie::Runoff if runoff_allowed => Decision::Runoff(tied.clone()),
        Tie::Runoff => random(),
    }
}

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

/// A pseudo-random number (time based; good enough for ties and shuffles).
pub fn seed(ctx: &Ctx) -> u64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    splitmix(nanos ^ (ctx.curtime().to_bits() as u64) << 17)
}

/// One step of splitmix64 (spreads a seed over all bits).
pub fn splitmix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

// ---------------------------------------------------------------------------
// Running a vote
// ---------------------------------------------------------------------------

pub fn active(ctx: &Ctx) -> Option<Vote> {
    ctx.kv().get::<Vote>(K_VOTE).filter(|v| !v.req.options.is_empty())
}

fn transitioning(ctx: &Ctx) -> bool {
    ctx.kv().get::<PendingRunoff>(K_RUNOFF).is_some() || ctx.kv().get::<bool>(K_RESULT) == Some(true)
}

pub fn running(ctx: &Ctx) -> bool {
    active(ctx).is_some() || transitioning(ctx)
}

fn save(ctx: &Ctx, v: &Vote) {
    let _ = ctx.kv().set(K_VOTE, v);
}

fn humans(ctx: &Ctx) -> Vec<Player> {
    ctx.players().filter(|p| !p.is_bot()).collect()
}

fn connected_slots(ctx: &Ctx) -> Vec<i32> {
    humans(ctx).iter().map(|p| p.slot).collect()
}

pub fn secs_left(ctx: &Ctx, v: &Vote) -> u32 {
    (v.ends - ctx.curtime()).max(0.0).ceil() as u32
}

fn min_open_secs(ctx: &Ctx, v: &Vote) -> u32 {
    let duration = (v.ends - v.started).max(0.0) as u32;
    if duration < 3 { duration } else { crate::cfg(ctx).vote_min_secs.clamp(3, duration) }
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

/// Starts a vote. Fails if one is running or there are fewer than two options.
pub fn start(ctx: &Ctx, req: Request) -> Result<(), String> {
    if running(ctx) {
        return Err(ctx.t(ctx.caller().player(), "vote_running", &[]));
    }
    let mut req = req;
    req.options = clean_options(&req.options);
    if req.options.len() < 2 {
        return Err(ctx.t(ctx.caller().player(), "vote_few_options", &[]));
    }
    begin(ctx, req, false);
    Ok(())
}

fn begin(ctx: &Ctx, req: Request, runoff: bool) {
    ctx.kv().remove(K_RUNOFF);
    let secs = if req.secs == 0 { 20 } else { req.secs.clamp(5, 120) };
    let timer = ctx.schedule_every_map(Duration::from_secs(1), "on_vote_tick", &()).ok();
    let started = ctx.curtime();
    let v = Vote { req, votes: BTreeMap::new(), started, ends: started + secs as f32, timer, runoff };
    save(ctx, &v);
    info!("vote '{}' started: {:?}", v.req.tag, v.req.options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>());
    for p in humans(ctx) {
        let list: Vec<String> = v.req.options.iter().enumerate().map(|(i, o)| format!("{}. {}", i + 1, label(ctx, Some(p), o))).collect();
        let q = title(ctx, Some(p), &v.req);
        let key = match (runoff, v.req.by.is_empty()) {
            (true, _) => "vote_started_runoff",
            (false, true) => "vote_started",
            (false, false) => "vote_started_by",
        };
        p.print_chat(ctx.t(Some(p), key, &[("title", &q), ("secs", &secs.to_string()), ("by", &v.req.by)]));
        p.print_chat(ctx.t(Some(p), "vote_options", &[("list", &list.join("  "))]));
        show(ctx, p, &v);
    }
}

/// Shows the vote to one player: the prompt, or the chat menu without the kit.
fn show(ctx: &Ctx, p: Player, v: &Vote) {
    if ui::enabled(p) {
        prompt(ctx, p, v);
    } else {
        menu(ctx, p, v);
    }
}

/// Shows the running vote again to one player (so they can change their vote).
pub fn reopen(ctx: &Ctx, p: Player) -> Result<(), String> {
    let Some(v) = active(ctx) else { return Err(ctx.t(Some(p), "vote_none", &[])) };
    if ui::enabled(p) {
        let mut v2 = v.clone();
        v2.votes.remove(&p.slot);
        prompt(ctx, p, &v2);
    } else {
        menu(ctx, p, &v);
    }
    Ok(())
}

/// A player votes for option `idx` (0-based). Returns the confirmation.
pub fn cast(ctx: &Ctx, p: Player, idx: usize) -> Result<String, String> {
    let Some(mut v) = active(ctx) else { return Err(ctx.t(Some(p), "vote_none", &[])) };
    if p.is_bot() {
        return Err(ctx.t(Some(p), "vote_none", &[]));
    }
    let Some(opt) = v.req.options.get(idx).cloned() else {
        return Err(ctx.t(Some(p), "vote_bad_option", &[("n", &v.req.options.len().to_string())]));
    };
    v.votes.insert(p.slot, idx);
    save(ctx, &v);
    let connected = connected_slots(ctx);
    let min_secs = min_open_secs(ctx, &v);
    if !v.req.full_time && ctx.curtime() >= v.started + min_secs as f32 && connected.iter().all(|s| v.votes.contains_key(s)) {
        finish(ctx, v);
    } else {
        for q in humans(ctx).into_iter().filter(|q| ui::enabled(*q)) {
            prompt(ctx, q, &v);
        }
    }
    Ok(ctx.t(Some(p), "vote_cast", &[("option", &label(ctx, Some(p), &opt))]))
}

#[handler]
fn on_vote_click(ctx: &mut Ctx, idx: usize) {
    let Some(p) = ctx.caller().player() else { return };
    if !p.has_permission(PERMISSION) {
        p.print_chat(ctx.t(Some(p), "vote_no_permission", &[]));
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
    let connected = connected_slots(ctx);
    let min_secs = min_open_secs(ctx, &v);
    if ctx.curtime() >= v.ends
        || (!v.req.full_time && ctx.curtime() >= v.started + min_secs as f32 && connected.iter().all(|s| v.votes.contains_key(s)))
    {
        finish(ctx, v);
        return;
    }
    for p in humans(ctx).into_iter().filter(|p| ui::enabled(*p)) {
        prompt(ctx, p, &v);
    }
}

fn clear(ctx: &Ctx, v: &Vote) {
    if let Some(t) = v.timer {
        ctx.cancel(t);
    }
    ctx.kv().remove(K_VOTE);
    for p in humans(ctx) {
        ui::close_prompt(p);
    }
}

fn finish(ctx: &Ctx, v: Vote) {
    clear(ctx, &v);
    let counts = v.counts(&connected_slots(ctx));
    let total: usize = counts.iter().sum();
    let decision = decide(&counts, Tie::parse(&v.req.tie), !v.runoff, seed(ctx));
    info!("vote '{}' over: {decision:?} (counts {counts:?})", v.req.tag);
    let (outcome, idx) = match decision {
        Decision::Runoff(tied) => {
            let mut req = v.req.clone();
            req.options = tied.iter().map(|i| v.req.options[*i].clone()).collect();
            let pause = crate::cfg(ctx).runoff_pause_secs.clamp(3, 30);
            for p in humans(ctx) {
                let list: Vec<String> = req.options.iter().map(|o| label(ctx, Some(p), o)).collect();
                p.print_chat(ctx.t(Some(p), "vote_tie_runoff", &[("list", &list.join(", ")), ("secs", &pause.to_string())]));
                if ui::enabled(p) {
                    Banner::new(ctx.t(Some(p), "ui_vote_tie", &[]))
                        .subtitle(ctx.t(Some(p), "ui_vote_runoff_in", &[("list", &list.join(", ")), ("secs", &pause.to_string())]))
                        .accent(Accent::Gold)
                        .secs(pause as f32)
                        .show(p);
                }
            }
            match ctx.schedule_in_map(Duration::from_secs(u64::from(pause)), "begin_vote_runoff", &req) {
                Ok(timer) => {
                    let pending = PendingRunoff { timer: timer.0, tag: req.tag.clone(), notify: req.notify.clone() };
                    let _ = ctx.kv().set(K_RUNOFF, &pending);
                }
                Err(_) => begin(ctx, req, true),
            }
            return;
        }
        Decision::NoVotes => ("no_votes", None),
        Decision::Winner(i) => ("won", Some(i)),
        Decision::RandomTie(i) => ("tie_random", Some(i)),
    };
    let won = idx.map(|i| v.req.options[i].clone());
    let votes = idx.map(|i| counts[i]).unwrap_or(0);
    for p in humans(ctx) {
        let name = won.as_ref().map(|o| label(ctx, Some(p), o)).unwrap_or_default();
        let args = [("option", name.as_str()), ("votes", &votes.to_string()), ("total", &total.to_string())];
        let key = match outcome {
            "won" => "vote_won",
            "tie_random" => "vote_won_tie",
            _ => "vote_no_votes",
        };
        p.print_chat(ctx.t(Some(p), key, &args));
        if ui::enabled(p) {
            let banner = if won.is_some() { name.clone() } else { ctx.t(Some(p), "ui_vote_no_votes", &[]) };
            let hold = crate::cfg(ctx).result_hold_secs.clamp(3, 30);
            Banner::new(banner).subtitle(ctx.t(Some(p), "ui_vote_count", &args)).accent(Accent::Gold).secs(hold as f32).show(p);
        }
    }
    let result = VoteResult {
        tag: v.req.tag.clone(),
        outcome: outcome.into(),
        winner: won.as_ref().map(|o| o.id.clone()),
        label: won.map(|o| o.label).unwrap_or_default(),
        votes,
        total,
        counts: v.req.options.iter().zip(&counts).map(|(o, c)| (o.id.clone(), *c)).collect(),
    };
    let hold = crate::cfg(ctx).result_hold_secs.clamp(3, 30);
    let job = Delivery { notify: v.req.notify.clone(), result };
    match ctx.schedule_in_map(Duration::from_secs(u64::from(hold)), "deliver_vote_result", &job) {
        Ok(_) => {
            let _ = ctx.kv().set(K_RESULT, &true);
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
    if !n.plugin.is_empty() && !n.export.is_empty() {
        // The reply is not used; whatever the export returns is fine.
        let _ = ctx.call::<VoteResult, bool>(&n.plugin, &n.export, result);
    }
}

/// Stops the running vote (with `tag`, only a vote with that tag). The caller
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
    let Some(pending) = ctx.kv().get::<PendingRunoff>(K_RUNOFF) else { return false };
    if tag.is_some_and(|t| !t.is_empty() && t != pending.tag) {
        return false;
    }
    ctx.cancel(TimerId(pending.timer));
    ctx.kv().remove(K_RUNOFF);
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
        counts: v.counts(&connected_slots(ctx)),
        secs_left: secs_left(ctx, &v),
        runoff: v.runoff,
    })
}

/// Whether `p` has voted in the running vote.
pub fn has_voted(ctx: &Ctx, p: Player) -> bool {
    active(ctx).is_some_and(|v| v.votes.contains_key(&p.slot))
}

/// The vote card for one player: live counts, their choice lit, a countdown
/// (cursor until they vote).
fn prompt(ctx: &Ctx, p: Player, v: &Vote) {
    let counts = v.counts(&connected_slots(ctx));
    let total: usize = counts.iter().sum();
    let mine = v.votes.get(&p.slot).copied();
    let left = secs_left(ctx, v);
    let q = ctx.t(Some(p), "ui_vote_question", &[("title", &title(ctx, Some(p), &v.req)), ("secs", &left.to_string())]);
    let mut pr = Prompt::new(q).accent(Accent::Gold).secs(left as f32 + 1.0);
    for (i, (o, count)) in v.req.options.iter().zip(&counts).enumerate() {
        pr = pr.option_with(format!("{}. {}", i + 1, label(ctx, Some(p), o)), count.to_string(), percent(*count, total), mine == Some(i), act("on_vote_click", &i));
    }
    pr = match mine {
        Some(_) => pr.footer(ctx.t(Some(p), "ui_vote_footer_voted", &[])).no_cursor(),
        None => pr.footer(ctx.t(Some(p), "ui_vote_footer", &[])),
    };
    pr.show(p);
}

/// The vote as a chat menu (players without the UI kit).
fn menu(ctx: &Ctx, p: Player, v: &Vote) {
    let mut m = Menu::new(title(ctx, Some(p), &v.req)).timeout(secs_left(ctx, v) as f32);
    for (i, o) in v.req.options.iter().enumerate() {
        match m.item(label(ctx, Some(p), o), "on_vote_click", &i) {
            Ok(next) => m = next,
            Err(_) => return,
        }
    }
    let _ = m.show(p);
}

#[on_map_start]
fn vote_engine_map_start(ctx: &mut Ctx) {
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
    fn ties_and_winners() {
        assert_eq!(decide(&[0, 0, 0], Tie::Runoff, true, 1), Decision::NoVotes);
        assert_eq!(decide(&[], Tie::Runoff, true, 1), Decision::NoVotes);
        assert_eq!(decide(&[1, 3, 2], Tie::Runoff, true, 1), Decision::Winner(1));
        assert_eq!(decide(&[2, 0, 2], Tie::First, true, 1), Decision::Winner(0));
        assert_eq!(decide(&[2, 0, 2], Tie::Runoff, true, 1), Decision::Runoff(vec![0, 2]));
        // A runoff that ties again is broken at random among the tied.
        assert_eq!(decide(&[2, 0, 2], Tie::Runoff, false, 0), Decision::RandomTie(0));
        assert_eq!(decide(&[2, 0, 2], Tie::Runoff, false, 1), Decision::RandomTie(2));
        assert_eq!(decide(&[1, 1, 1], Tie::Random, true, 5), Decision::RandomTie(2));
        assert_eq!(Tie::parse("RANDOM"), Tie::Random);
        assert_eq!(Tie::parse("bogus"), Tie::Runoff);
    }

    #[test]
    fn options_are_cleaned() {
        let o = |id: &str| VoteOption::new(id, "", "");
        let got = clean_options(&[o("a"), o("A"), o(""), o("b"), o("c"), o("d"), o("e"), o("f")]);
        assert_eq!(got.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn counts_skip_disconnected() {
        let mut v = Vote { req: Request { options: vec![VoteOption::default(); 3], ..Default::default() }, ..Default::default() };
        v.votes.insert(1, 0);
        v.votes.insert(2, 1);
        v.votes.insert(3, 1);
        v.votes.insert(9, 0);
        assert_eq!(v.counts(&[1, 2, 3]), vec![1, 2, 0]);
        assert_eq!(v.counts(&[1, 9]), vec![2, 0, 0]);
        assert_eq!(percent(1, 4), 25.0);
        assert_eq!(percent(0, 0), 0.0);
    }
}
