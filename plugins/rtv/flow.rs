//! Rock the vote, nominations, the end-of-map vote and map changes: the
//! per-map state and what happens when a vote ends.
//!
//! The state is in the memory store (survives hot reloads) and starts over on
//! every map; the maps played recently are in the disk store.

use std::collections::BTreeSet;

use csrs::prelude::*;

use csrs::maps::{self, Map, Played};
use csrs::gamerules;
use csrs::modes;
use csrs::rng::Rng;
use crate::vote::{self, Notify, Request, VoteOption, VoteResult};
use crate::{Settings, cfg, logic};

const K_STATE: &str = "state";
/// The map we are loading (to remember a Workshop map by its id).
const K_CHANGING_TO: &str = "changing_to";
pub const TAG_RTV: &str = "rtv";
pub const TAG_END: &str = "end";
/// The tag of a vote another plugin started without naming its own.
pub const TAG_EXT: &str = "ext";
/// The `#[handler]` the vote engine reports to.
const RESULT_HANDLER: &str = "handle_vote_result";

/// A player's nomination.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Nomination {
    pub slot: i32,
    pub name: String,
    pub id: String,
    pub title: String,
}

/// The map that loads next.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Next {
    pub id: String,
    pub title: String,
}

/// What happened on this map so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapState {
    /// Game time the map started.
    pub started: f32,
    /// Rounds that ended (used when the game rules can't be read).
    pub rounds: u32,
    /// Slots of the players who rocked the vote.
    pub rtv: BTreeSet<i32>,
    pub noms: Vec<Nomination>,
    pub next: Option<Next>,
    pub end_vote_done: bool,
    pub extends: u32,
    /// Game time an rtv vote kept the map.
    pub rtv_failed_at: Option<f32>,
    /// An rtv vote picked the next map: no more !rtv.
    pub rtv_done: bool,
    /// Load this map when the round ends.
    pub pending: Option<String>,
    /// `pending` comes from another plugin's or an admin's vote: a match doesn't drop it.
    pub pending_ext: bool,
    /// A map change is on its way.
    pub changing: bool,
    pub clock: Option<TimerId>,
    /// An external map vote: what to do with its winner ("now", "round_end", "map_end", "").
    pub ext_then: String,
    /// The match is over (scoreboard): a map chosen now loads at once.
    pub match_over: bool,
}

pub fn state(ctx: &Ctx) -> MapState {
    ctx.kv().get(K_STATE).unwrap_or_default()
}

pub fn save(ctx: &Ctx, st: &MapState) {
    if let Err(e) = ctx.kv().set(K_STATE, st) {
        warn!("saving the map state: {}", e.message());
    }
}

fn edit<R>(ctx: &Ctx, f: impl FnOnce(&mut MapState) -> R) -> R {
    let mut st = state(ctx);
    let r = f(&mut st);
    save(ctx, &st);
    r
}

/// The players who vote and nominate (bots don't).
pub fn humans(ctx: &Ctx) -> Vec<Player> {
    ctx.players().filter(|p| !p.is_bot()).collect()
}

/// A refusal: a translation key and its arguments.
pub type Refusal = (&'static str, Vec<(&'static str, String)>);

pub fn text(ctx: &Ctx, reader: Option<Player>, r: &Refusal) -> String {
    let args: Vec<(&str, &str)> = r.1.iter().map(|(k, v)| (*k, v.as_str())).collect();
    ctx.t(reader, r.0, &args)
}

// ---------------------------------------------------------------------------
// The game
// ---------------------------------------------------------------------------

/// The match plugin's `state` export while a match runs, ready-up included
/// (match mode picks its own maps). Not `modes::busy`: match isn't busy
/// during its ready-up, and other busy modes don't pick maps.
const MATCH_RUNNING: [&str; 5] = ["warmup", "knife", "side_choice", "live", "paused"];

/// True while the match plugin runs a match.
pub fn match_running(ctx: &Ctx) -> bool {
    match_state(ctx).is_some_and(|s| MATCH_RUNNING.contains(&s.as_str()))
}

fn match_state(ctx: &Ctx) -> Option<String> {
    ctx.call::<(), String>("match", "state", &()).ok()
}

/// A match has the map (and `pause_during_match` leaves it to it): what was
/// voted before it started doesn't load.
fn match_keeps_map(ctx: &Ctx, cfg: &Settings) -> bool {
    cfg.pause_during_match && match_running(ctx)
}

/// Forgets the map an earlier vote chose, for a match that started since.
fn drop_change(ctx: &Ctx) {
    edit(ctx, |st| {
        st.pending = None;
        st.next = None;
        st.rtv.clear();
        st.rtv_done = false;
    });
    ctx.announce("change_dropped", &[]);
}

/// Why the plugin is idle right now (a translation key), if it is.
pub fn blocked(ctx: &Ctx, cfg: &Settings) -> Option<&'static str> {
    if !cfg.enabled {
        Some("err_disabled")
    } else if match_keeps_map(ctx, cfg) {
        Some("err_match")
    } else {
        None
    }
}


/// The higher of the two teams' scores.
fn best_score(ctx: &Ctx) -> u32 {
    csrs::side::Side::BOTH.map(|side| csrs::side::score(ctx, side).max(0) as u32).into_iter().max().unwrap_or(0)
}

/// Time and rounds left on the map.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    pub time_left: Option<f32>,
    pub rounds_left: Option<u32>,
    pub warmup: bool,
}

/// Reads the clock: `mp_timelimit` counts from the game rules' game start
/// (after warmup; the map start without game rules), `mp_maxrounds` from the
/// rounds played (and `mp_match_can_clinch`).
pub fn clock(ctx: &Ctx, st: &MapState) -> Clock {
    let r = gamerules::game_rules(ctx);
    let start = r.as_ref().map(|r| r.game_start_time()).filter(|t| *t > 0.0).unwrap_or(st.started);
    let elapsed = (ctx.curtime() - start).max(0.0);
    let played = r.as_ref().map(|r| r.total_rounds_played().max(0) as u32).unwrap_or(st.rounds);
    let clinch = ctx.convar_as::<f32>("mp_match_can_clinch").is_none_or(|v| v != 0.0);
    Clock {
        time_left: logic::time_left(ctx.convar_as::<f32>("mp_timelimit").unwrap_or(0.0), elapsed),
        rounds_left: logic::rounds_left(ctx.convar_as::<f32>("mp_maxrounds").unwrap_or(0.0) as i32, played, clinch, best_score(ctx)),
        warmup: r.is_some_and(|r| r.warmup_period()),
    }
}

// ---------------------------------------------------------------------------
// Rock the vote
// ---------------------------------------------------------------------------

/// Who rocked the vote among the players connected (`leaving` = about to leave).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtvCount {
    pub have: usize,
    pub need: usize,
    pub humans: usize,
}

pub fn rtv_count(ctx: &Ctx, cfg: &Settings, st: &MapState, leaving: Option<i32>) -> RtvCount {
    let slots: Vec<i32> = humans(ctx).iter().map(|p| p.slot).filter(|s| Some(*s) != leaving).collect();
    let have = st.rtv.iter().filter(|s| slots.contains(s)).count();
    RtvCount { have, need: logic::rtv_needed(slots.len(), cfg.ratio), humans: slots.len() }
}

/// Why nobody can rock the vote right now (not about one player).
pub fn rtv_closed(ctx: &Ctx, cfg: &Settings, st: &MapState, leaving: Option<i32>) -> Option<Refusal> {
    if let Some(k) = blocked(ctx, cfg) {
        return Some((k, vec![]));
    }
    if !cfg.rock_the_vote {
        return Some(("err_rtv_off", vec![]));
    }
    if st.changing || st.pending.is_some() {
        return Some(("err_changing", vec![]));
    }
    if vote::running(ctx) {
        return Some(("err_vote_running", vec![]));
    }
    if st.rtv_done {
        return Some(("err_rtv_done", vec![]));
    }
    let c = rtv_count(ctx, cfg, st, leaving);
    if c.humans < cfg.min_players as usize {
        return Some(("err_rtv_players", vec![("n", cfg.min_players.to_string())]));
    }
    let now = ctx.curtime();
    let wait = cfg.delay_secs as f32 - (now - st.started);
    if wait > 0.0 {
        return Some(("err_rtv_early", vec![("time", logic::fmt_clock(wait))]));
    }
    if let Some(at) = st.rtv_failed_at {
        let wait = cfg.retry_secs as f32 - (now - at);
        if wait > 0.0 {
            return Some(("err_rtv_retry", vec![("time", logic::fmt_clock(wait))]));
        }
    }
    None
}

/// Why `p` can't rock the vote right now.
pub fn rtv_refusal(ctx: &Ctx, cfg: &Settings, st: &MapState, p: Player) -> Option<Refusal> {
    if let Some(r) = rtv_closed(ctx, cfg, st, None) {
        return Some(r);
    }
    if st.rtv.contains(&p.slot) {
        let c = rtv_count(ctx, cfg, st, None);
        return Some(("err_rtv_already", vec![("have", c.have.to_string()), ("need", c.need.to_string())]));
    }
    None
}

/// `p` rocks the vote.
pub fn rtv(ctx: &Ctx, p: Player) -> Result<String, String> {
    let cfg = cfg(ctx);
    let mut st = state(ctx);
    if let Some(r) = rtv_refusal(ctx, &cfg, &st, p) {
        return Err(text(ctx, Some(p), &r));
    }
    st.rtv.insert(p.slot);
    save(ctx, &st);
    let c = rtv_count(ctx, &cfg, &st, None);
    let (have, need) = (c.have.to_string(), c.need.to_string());
    ctx.announce_except(p, "rtv_added", &[("name", &p.name()), ("have", &have), ("need", &need)]);
    let msg = ctx.t(Some(p), "ok_rtv", &[("have", &have), ("need", &need)]);
    check_rtv(ctx, None);
    Ok(msg)
}

/// Starts the vote (or the change) once enough players rocked it.
pub fn check_rtv(ctx: &Ctx, leaving: Option<i32>) {
    let cfg = cfg(ctx);
    let mut st = state(ctx);
    if st.rtv.is_empty() || rtv_closed(ctx, &cfg, &st, leaving).is_some() {
        return;
    }
    let c = rtv_count(ctx, &cfg, &st, leaving);
    if c.have == 0 || c.have < c.need {
        return;
    }
    ctx.announce("rtv_passed", &[("have", &c.have.to_string()), ("need", &c.need.to_string())]);
    if let Some(next) = st.next.clone() {
        // The end-of-map vote already picked the next map: go there.
        st.rtv_done = true;
        save(ctx, &st);
        apply_change(ctx, &cfg, &next.id, &cfg.change_on);
        return;
    }
    if let Err(e) = start_rtv_vote(ctx, "") {
        ctx.announce("err_vote_failed", &[("reason", &e)]);
        edit(ctx, |st| st.rtv.clear());
    }
}

/// The map options of a vote: nominations first, then random maps of the pool
/// that weren't played recently. While a game mode with maps of its own runs
/// (surf, retakes), the random ones are maps it can be played on: the pool's,
/// then others on the server.
pub fn map_options(ctx: &Ctx, cfg: &Settings, st: &MapState, slots: usize) -> Vec<VoteOption> {
    let recent = maps::recent(ctx);
    let current = ctx.map_name();
    let n = cfg.recent_maps as usize;
    let mode_maps = modes::running_maps(ctx);
    let for_mode = |id: &str| mode_maps.is_empty() || mode_maps.iter().any(|m| m.is(id));
    let known: Vec<Map> = pool(cfg).into_iter().filter(|m| for_mode(&m.id)).collect();
    let others: Vec<Map> = mode_maps.iter().map(|m| Map { name: m.name.clone(), ..Map::new(&m.id) }.with_title(&m.title)).filter(|m| !known.iter().any(|k| k.is(&m.id)) && !cfg.map_list_hide.iter().any(|h| csrs::glob::matches(h, &m.name))).collect();
    let ids = |maps: &[Map]| maps.iter().map(|m| m.id.clone()).collect::<Vec<String>>();
    let mut rng = Rng::from_time();
    let mut pick = |recent_too: bool| {
        let left_out = |id: &str| {
            let m = known.iter().chain(&others).find(|m| m.id == id);
            m.is_some_and(|m| if recent_too { m.is(&current) } else { maps::played_recently(&recent, &current, n, m) })
        };
        let nominated: Vec<String> = st.noms.iter().map(|n| n.id.clone()).collect();
        let from_pool = logic::vote_maps(&nominated, &ids(&known), left_out, slots, &mut rng);
        logic::vote_maps(&from_pool, &ids(&others), left_out, slots, &mut rng)
    };
    let mut chosen = pick(false);
    // A mode with few maps: rather one played lately than no vote.
    if chosen.is_empty() && !mode_maps.is_empty() {
        chosen = pick(true);
    }
    chosen
        .into_iter()
        .map(|id| {
            let title = st.noms.iter().find(|n| n.id == id).map(|n| n.title.clone()).or_else(|| others.iter().find(|m| m.id == id).map(|m| m.title.clone())).unwrap_or_else(|| map_title(ctx, cfg, None, &id));
            VoteOption::new(id.clone(), title, Map::new(&id).image())
        })
        .collect()
}

fn notify() -> Notify {
    Notify { handler: RESULT_HANDLER.into(), ..Default::default() }
}

/// Starts the rock-the-vote vote (`by` = an admin forcing it, or "").
pub fn start_rtv_vote(ctx: &Ctx, by: &str) -> Result<(), String> {
    let cfg = cfg(ctx);
    let st = state(ctx);
    let mut options = map_options(ctx, &cfg, &st, logic::map_slots(cfg.vote_maps, cfg.keep_option));
    if options.is_empty() {
        return Err(ctx.t(ctx.caller().player(), "err_no_maps", &[]));
    }
    // One map alone is a yes/no question.
    if cfg.keep_option || options.len() == 1 {
        options.push(VoteOption::new(vote::KEEP, "", "i-cancel"));
    }
    vote::start(ctx, Request { tag: TAG_RTV.into(), title_key: "vote_title_rtv".into(), options, secs: cfg.vote_secs, tie: cfg.tie.clone(), by: by.into(), notify: notify(), ..Default::default() })
}

/// Starts the end-of-map vote.
pub fn start_end_vote(ctx: &Ctx) -> Result<(), String> {
    let cfg = cfg(ctx);
    let st = state(ctx);
    let extend = cfg.extend_option && st.extends < cfg.max_extends;
    let mut options = map_options(ctx, &cfg, &st, logic::map_slots(cfg.vote_maps, extend));
    if options.is_empty() {
        return Err(ctx.t(None, "err_no_maps", &[]));
    }
    if options.len() == 1 && !extend {
        // Nothing to choose.
        set_next(ctx, &options[0].id, &options[0].label);
        return Ok(());
    }
    if extend {
        options.push(VoteOption::new(vote::EXTEND, "", "i-clock"));
    }
    vote::start(ctx, Request { tag: TAG_END.into(), title_key: "vote_title_end".into(), options, secs: cfg.vote_secs, tie: cfg.tie.clone(), notify: notify(), ..Default::default() })
}

/// Starts the end-of-map vote when the map is about to end.
pub fn check_end_vote(ctx: &Ctx) {
    let cfg = cfg(ctx);
    let st = state(ctx);
    if !cfg.end_vote || st.end_vote_done || st.next.is_some() || st.changing || st.pending.is_some() || vote::running(ctx) || blocked(ctx, &cfg).is_some() || humans(ctx).is_empty() {
        return;
    }
    let c = clock(ctx, &st);
    if c.warmup || !logic::end_vote_due(c.time_left, c.rounds_left, cfg.end_vote_secs_left, cfg.end_vote_rounds_left) {
        return;
    }
    edit(ctx, |st| st.end_vote_done = true);
    if let Err(e) = start_end_vote(ctx) {
        info!("end-of-map vote: {e}");
    }
}

fn set_next(ctx: &Ctx, id: &str, title: &str) {
    let over = edit(ctx, |st| {
        st.next = Some(Next { id: id.into(), title: title.into() });
        st.match_over && !st.changing
    });
    ctx.announce("next_set", &[("map", title)]);
    if over {
        // The result has already had its hold; still give players a real map-change countdown.
        let cfg = cfg(ctx);
        schedule_change(ctx, &cfg, id, cfg.change_delay_secs.clamp(5, 30));
    }
}

/// Adds time or rounds to the map.
pub fn extend(ctx: &Ctx, cfg: &Settings) {
    let limit = ctx.convar_as::<f32>("mp_timelimit").unwrap_or(0.0);
    let rounds = ctx.convar_as::<f32>("mp_maxrounds").unwrap_or(0.0);
    if limit > 0.0 && cfg.extend_minutes > 0 {
        ctx.set_convar("mp_timelimit", limit + cfg.extend_minutes as f32);
        ctx.announce("extended_time", &[("minutes", &cfg.extend_minutes.to_string())]);
    }
    if rounds > 0.0 && cfg.extend_rounds > 0 {
        ctx.set_convar("mp_maxrounds", rounds as i64 + cfg.extend_rounds as i64);
        ctx.announce("extended_rounds", &[("rounds", &cfg.extend_rounds.to_string())]);
    }
    edit(ctx, |st| {
        st.extends += 1;
        st.end_vote_done = false;
    });
}

/// Loads `id` now or after the round, as `mode` says ("now" / "round_end";
/// during warmup, and in a mode whose round never ends, always now).
pub fn apply_change(ctx: &Ctx, cfg: &Settings, id: &str, mode: &str) {
    if mode.eq_ignore_ascii_case("now") || gamerules::in_warmup(ctx) || gamerules::endless_round(ctx) {
        change_now(ctx, cfg, id);
        return;
    }
    edit(ctx, |st| {
        st.pending = Some(id.to_string());
        st.pending_ext = false;
    });
    let title = next_title(ctx, cfg, id);
    ctx.announce("change_after_round", &[("map", &title)]);
}

fn next_title(ctx: &Ctx, cfg: &Settings, id: &str) -> String {
    state(ctx).next.filter(|n| n.id == id).map(|n| n.title).unwrap_or_else(|| map_title(ctx, cfg, None, id))
}

/// Announces and loads `id` after `change_delay_secs` (or `delay`).
pub fn change_now(ctx: &Ctx, cfg: &Settings, id: &str) {
    schedule_change(ctx, cfg, id, cfg.change_delay_secs);
}

fn schedule_change(ctx: &Ctx, cfg: &Settings, id: &str, delay: u32) {
    let delay = delay.clamp(5, 120);
    if maps::change_command(id).is_none() {
        warn!("not a map: {id}");
        return;
    }
    let title = next_title(ctx, cfg, id);
    edit(ctx, |st| {
        st.changing = true;
        st.pending = None;
    });
    if let Err(e) = ctx.kv().set(K_CHANGING_TO, &id.to_string()) {
        warn!("remembering the map we change to: {}", e.message());
    }
    info!("changing map to {id} in {delay}s");
    if let Err(e) = maps::announce_change(ctx, id, delay, |_| title.clone(), "do_changelevel") {
        warn!("map change timer: {}", e.message());
    }
}

#[handler]
fn do_changelevel(ctx: &mut Ctx, id: String) {
    maps::change_to(ctx, &id);
}

/// The vote engine's report.
#[handler]
fn handle_vote_result(ctx: &mut Ctx, r: VoteResult) {
    let cfg = cfg(ctx);
    let map = r.winner.clone().filter(|w| w != vote::KEEP && w != vote::EXTEND);
    // Another plugin's or an admin's vote is theirs to stop; rtv's own ones end here.
    if [TAG_RTV, TAG_END].contains(&r.tag.as_str()) && r.outcome != "cancelled" && match_keeps_map(ctx, &cfg) {
        drop_change(ctx);
        return;
    }
    match r.tag.as_str() {
        TAG_RTV => {
            if r.outcome == "cancelled" {
                edit(ctx, |st| st.rtv.clear());
                return;
            }
            match map {
                Some(id) => {
                    edit(ctx, |st| {
                        st.rtv_done = true;
                        st.next = Some(Next { id: id.clone(), title: r.label.clone() });
                    });
                    apply_change(ctx, &cfg, &id, &cfg.change_on);
                }
                None => {
                    edit(ctx, |st| {
                        st.rtv.clear();
                        st.rtv_failed_at = Some(ctx.curtime());
                    });
                    ctx.announce("rtv_failed", &[]);
                }
            }
        }
        TAG_END => {
            if r.outcome == "cancelled" {
                return;
            }
            if r.winner.as_deref() == Some(vote::EXTEND) {
                extend(ctx, &cfg);
                return;
            }
            let id = map.or_else(|| {
                // Nobody voted: one of the maps on offer.
                let ids: Vec<&String> = r.counts.iter().map(|(id, _)| id).filter(|id| *id != vote::KEEP && *id != vote::EXTEND).collect();
                Rng::from_time().pick(&ids).map(|id| (*id).clone())
            });
            if let Some(id) = id {
                let title = map_title(ctx, &cfg, None, &id);
                let title = if r.winner.as_deref() == Some(id.as_str()) && !r.label.is_empty() { r.label.clone() } else { title };
                set_next(ctx, &id, &title);
            }
        }
        // Another plugin's vote (`start_map_vote`), with its own tag or TAG_EXT.
        _ => {
            let then = state(ctx).ext_then;
            let Some(id) = map else { return };
            match then.as_str() {
                "now" => {
                    edit(ctx, |st| st.next = Some(Next { id: id.clone(), title: r.label.clone() }));
                    change_now(ctx, &cfg, &id);
                }
                "round_end" => {
                    edit(ctx, |st| st.next = Some(Next { id: id.clone(), title: r.label.clone() }));
                    apply_change(ctx, &cfg, &id, "round_end");
                    edit(ctx, |st| st.pending_ext = st.pending.is_some());
                }
                "map_end" => set_next(ctx, &id, &r.label),
                _ => {}
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Nominations
// ---------------------------------------------------------------------------

/// Why nobody can nominate right now.
pub fn nominate_closed(ctx: &Ctx, cfg: &Settings, st: &MapState) -> Option<&'static str> {
    if let Some(k) = blocked(ctx, cfg) {
        return Some(k);
    }
    if !cfg.nominate {
        return Some("err_nominate_off");
    }
    if vote::running(ctx) {
        return Some("err_vote_running");
    }
    if st.next.is_some() || st.changing || st.pending.is_some() {
        return Some("err_next_decided");
    }
    None
}

/// The pool setting as maps (no disk access).
pub fn pool(cfg: &Settings) -> Vec<Map> {
    maps::pool(&cfg.maps)
}

/// The title of a map id: the pool's, else made from the id.
pub fn map_title(ctx: &Ctx, cfg: &Settings, reader: Option<Player>, id: &str) -> String {
    maps::label(ctx, reader, &pool(cfg).into_iter().find(|m| m.is(id)).unwrap_or_else(|| Map::new(id)))
}

/// The maps that can be nominated (`nominate_from`), the pool first: reads
/// folders for "all". The running mode's own maps come before the others.
pub fn candidates(ctx: &Ctx, cfg: &Settings) -> Vec<Map> {
    let mode_maps = modes::running_maps(ctx);
    let mut list = if cfg.nominate_from.eq_ignore_ascii_case("pool") { pool(cfg) } else { maps::pool_first(&cfg.maps, maps::installed(ctx, &cfg.map_list_hide)) };
    if !mode_maps.is_empty() {
        list.sort_by_key(|m| !mode_maps.iter().any(|k| k.is(&m.id)));
    }
    list.into_iter()
        .map(|m| {
            let title = maps::label(ctx, None, &m);
            m.with_title(&title)
        })
        .collect()
}

/// Most nominations (one vote's map options).
pub fn max_nominations(cfg: &Settings) -> usize {
    logic::map_slots(cfg.vote_maps, cfg.keep_option || cfg.extend_option)
}

/// Whether a map can't be nominated because it was played recently (or is on now).
pub fn is_recent(ctx: &Ctx, cfg: &Settings, m: &Map) -> bool {
    maps::played_recently(&maps::recent(ctx), &ctx.map_name(), cfg.recent_maps as usize, m)
}

/// `p` nominates the map they typed (one nomination per player: a new one replaces theirs).
pub fn nominate(ctx: &Ctx, p: Player, typed: &str) -> Result<String, String> {
    let cfg = cfg(ctx);
    let mut st = state(ctx);
    if let Some(k) = nominate_closed(ctx, &cfg, &st) {
        return Err(ctx.t(Some(p), k, &[]));
    }
    let list = candidates(ctx, &cfg);
    let Some(m) = maps::find_in(&list, typed).cloned() else {
        return Err(ctx.t(Some(p), "err_unknown_map", &[("map", typed.trim())]));
    };
    if is_recent(ctx, &cfg, &m) {
        return Err(ctx.t(Some(p), "err_recent", &[("map", &m.title)]));
    }
    if let Some(n) = st.noms.iter().find(|n| n.id.eq_ignore_ascii_case(&m.id)) {
        return Err(if n.slot == p.slot { ctx.t(Some(p), "err_nominated_already", &[("map", &m.title)]) } else { ctx.t(Some(p), "err_taken", &[("map", &m.title), ("name", &n.name)]) });
    }
    let mine = st.noms.iter().position(|n| n.slot == p.slot);
    if mine.is_none() && st.noms.len() >= max_nominations(&cfg) {
        return Err(ctx.t(Some(p), "err_noms_full", &[("n", &st.noms.len().to_string())]));
    }
    let nom = Nomination { slot: p.slot, name: p.name(), id: m.id.clone(), title: m.title.clone() };
    let key = match mine {
        Some(i) => {
            st.noms[i] = nom;
            "nomination_changed"
        }
        None => {
            st.noms.push(nom);
            "nominated"
        }
    };
    save(ctx, &st);
    ctx.announce_except(p, key, &[("name", &p.name()), ("map", &m.title)]);
    Ok(ctx.t(Some(p), "ok_nominated", &[("map", &m.title)]))
}

// ---------------------------------------------------------------------------
// The map's life
// ---------------------------------------------------------------------------

/// The 5-second check for the end-of-map vote (map-scoped).
pub fn start_clock(ctx: &Ctx) {
    let id = ctx.schedule_every_map(Duration::from_secs(5), "clock_tick", &()).ok();
    if let Some(old) = edit(ctx, |st| std::mem::replace(&mut st.clock, id)) {
        ctx.cancel(old);
    }
}

#[handler]
fn clock_tick(ctx: &mut Ctx) {
    check_end_vote(ctx);
    check_endless(ctx);
}

/// In a mode whose round never ends (deathmatch, surf) no round end or
/// scoreboard comes to load the chosen map: a change that waits for the round
/// (chosen before the mode started) is due now, the next map when the time is up.
fn check_endless(ctx: &Ctx) {
    let cfg = cfg(ctx);
    let st = state(ctx);
    if st.changing || st.match_over || !gamerules::endless_round(ctx) || blocked(ctx, &cfg).is_some() {
        return;
    }
    let time_is_up = || {
        let c = clock(ctx, &st);
        !c.warmup && c.time_left == Some(0.0)
    };
    let due = st.pending.clone().or_else(|| st.next.clone().filter(|_| time_is_up()).map(|n| n.id));
    if let Some(id) = due {
        change_now(ctx, &cfg, &id);
    }
}

/// A new map: remember it, start over.
pub fn map_started(ctx: &Ctx) {
    let cfg = cfg(ctx);
    let to: Option<String> = ctx.kv().get(K_CHANGING_TO);
    ctx.kv().remove(K_CHANGING_TO);
    let current = maps::current(ctx);
    let mut played = Played::of(&current);
    // A Workshop map the game folder doesn't describe: the id we loaded.
    if let Some(id) = to.filter(|t| !current.workshop && maps::is_workshop(t)) {
        played.id = id;
    }
    maps::remember(ctx, played, cfg.recent_maps as usize + 1);
    // A clock started by a load just before this (first load) is replaced.
    if let Some(old) = state(ctx).clock {
        ctx.cancel(old);
    }
    save(ctx, &MapState { started: ctx.curtime(), ..Default::default() });
    start_clock(ctx);
}

/// The plugin was loaded mid-map (not a hot reload): start this map's state.
pub fn loaded_mid_map(ctx: &Ctx) {
    let cfg = cfg(ctx);
    let current = maps::current(ctx);
    if !current.name.is_empty() && maps::recent(ctx).last().is_none_or(|r| !r.is_map(&current)) {
        maps::remember(ctx, Played::of(&current), cfg.recent_maps as usize + 1);
    }
    if ctx.kv().get::<MapState>(K_STATE).is_none() {
        save(ctx, &MapState { started: ctx.curtime(), ..Default::default() });
    }
    if state(ctx).clock.is_none() {
        start_clock(ctx);
    }
}

pub fn round_started(ctx: &Ctx) {
    check_end_vote(ctx);
}

pub fn round_ended(ctx: &Ctx) {
    let cfg = cfg(ctx);
    let pending = edit(ctx, |st| {
        st.rounds += 1;
        st.pending.clone().map(|id| (id, st.pending_ext))
    });
    let Some((id, theirs)) = pending else { return };
    if !theirs && match_keeps_map(ctx, &cfg) {
        drop_change(ctx);
    } else {
        change_now(ctx, &cfg, &id);
    }
}

/// The match is over (scoreboard): load the voted map before the game loads its own.
pub fn match_ended(ctx: &Ctx) {
    let cfg = cfg(ctx);
    let st = edit(ctx, |st| {
        st.match_over = true;
        st.clone()
    });
    // A match that just ended ("ended") still has the map: a series goes on to its own.
    let match_over = cfg.pause_during_match && match_state(ctx).is_some_and(|s| s == "ended");
    if st.changing || match_over || blocked(ctx, &cfg).is_some() {
        return;
    }
    let Some(next) = st.next.clone().map(|n| n.id).or(st.pending.clone()) else { return };
    let delay = if cfg.end_change_secs > 0 { cfg.end_change_secs } else { (ctx.convar_as::<f32>("mp_match_restart_delay").unwrap_or(15.0) - 1.0).max(1.0) as u32 };
    schedule_change(ctx, &cfg, &next, delay);
}

/// A player left: their rtv and nomination go; the rest may now be enough.
pub fn player_left(ctx: &Ctx, p: Player) {
    edit(ctx, |st| {
        st.noms.retain(|n| n.slot != p.slot);
        st.rtv.remove(&p.slot);
    });
    check_rtv(ctx, Some(p.slot));
}

// ---------------------------------------------------------------------------
// Export: a map vote for other plugins
// ---------------------------------------------------------------------------

/// A map vote another plugin asks for (`start_map_vote`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MapVoteRequest {
    /// Map ids (names or Workshop ids); empty = nominations + random maps of the pool.
    pub maps: Vec<String>,
    /// The question ("" = "Vote for the next map").
    pub title: String,
    /// Add a "don't change" option.
    pub keep: bool,
    /// Vote length in seconds (0 = the vote_secs setting).
    pub secs: u32,
    /// What rtv does with the winner: "now", "round_end", "map_end" (load it when
    /// the match ends) or "" (nothing: the caller acts on the result).
    pub then: String,
    /// Your export that gets the `VoteResult`.
    pub notify_plugin: String,
    pub notify_export: String,
    /// Your label for the vote: given back in the `VoteResult`, and what
    /// `cancel_vote` takes to stop this vote and no other ("" = "ext").
    pub tag: String,
}

/// The tag of a vote another plugin asked for: its own, unless it is empty or
/// one rtv uses for its own votes.
pub fn ext_tag(asked: &str) -> String {
    let t = asked.trim();
    if t.is_empty() || t == TAG_RTV || t == TAG_END { TAG_EXT.into() } else { t.into() }
}

pub fn start_map_vote(ctx: &Ctx, req: MapVoteRequest) -> Result<(), String> {
    let cfg = cfg(ctx);
    let st = state(ctx);
    let mut options: Vec<VoteOption> = if req.maps.is_empty() {
        map_options(ctx, &cfg, &st, logic::map_slots(cfg.vote_maps, req.keep))
    } else {
        req.maps
            .iter()
            .filter(|m| maps::valid_name(m))
            .take(logic::map_slots(vote::MAX_OPTIONS as u32, req.keep))
            .map(|id| VoteOption::new(id.clone(), map_title(ctx, &cfg, None, id), Map::new(id).image()))
            .collect()
    };
    if req.keep || options.len() == 1 {
        options.push(VoteOption::new(vote::KEEP, "", "i-cancel"));
    }
    let secs = if req.secs == 0 { cfg.vote_secs } else { req.secs };
    let notify = Notify { handler: RESULT_HANDLER.into(), plugin: req.notify_plugin.clone(), export: req.notify_export.clone() };
    let title_key = if req.title.is_empty() { "vote_title" } else { "" };
    let before = edit(ctx, |st| std::mem::replace(&mut st.ext_then, req.then.to_ascii_lowercase()));
    vote::start(ctx, Request { tag: ext_tag(&req.tag), title: req.title.clone(), title_key: title_key.into(), options, secs, tie: cfg.tie.clone(), notify, ..Default::default() }).inspect_err(|_| {
        edit(ctx, |st| st.ext_then = before);
    })
}
