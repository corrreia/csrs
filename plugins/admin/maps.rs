//! Map changes and map votes.
//!
//! A vote is drawn and counted by `csrs::vote` (a prompt with live counts, a chat
//! menu without the UI kit) and `!vote <n>` works for everyone. State lives in the
//! memory store, so it survives hot reloads. The option with the most votes wins
//! (ties: the earlier option); no votes, or "keep the current map" winning,
//! changes nothing.
//!
//! When the rtv plugin is loaded, `!mapvote` asks it for the vote instead
//! (`start_map_vote`), so the server only ever shows one map vote; the vote
//! here is the fallback without rtv.

use csrs::maps::{self, Map};
use csrs::prelude::*;
use csrs::ui::{self, Image, Tone};
use csrs::vote::{Ballot, Card, MAX_OPTIONS, ResultLines, Tie};

use crate::actions::{Done, need, s, tell_all, tr};
use crate::config;
use crate::store::LogEntry;

const K_VOTE: &str = "vote";
/// The plugin that runs the server's map votes when it is loaded.
const RTV: &str = "rtv";
/// This plugin's tag on the votes rtv runs for it: `cancel_vote` with it
/// stops only those.
const RTV_TAG: &str = "admin";

/// rtv's `start_map_vote` request (`MapVoteRequest` in `plugins/rtv/flow.rs`;
/// the fields left out default there).
#[derive(Serialize)]
#[cfg_attr(test, derive(Deserialize, Debug))]
struct RtvMapVote {
    /// Map ids; empty = rtv's nominations and random maps of its pool.
    maps: Vec<String>,
    keep: bool,
    secs: u32,
    /// "now": rtv changes to the winner at once.
    then: String,
    tag: String,
}

/// The configured pool (entries with invalid names are skipped).
pub fn pool(ctx: &Ctx) -> Vec<Map> {
    maps::pool(&config::get(ctx).maps)
}

/// Display name of a map id (pool title, then derived from the name); "" = keep the current map.
pub fn title(ctx: &Ctx, reader: Option<Player>, id: &str) -> String {
    if id.is_empty() {
        return ctx.t(reader, "vote_keep", &[]);
    }
    maps::label(ctx, reader, &pool(ctx).into_iter().find(|m| m.is(id)).unwrap_or_else(|| Map::new(id)))
}

/// Every map on the server: the pool first (in its order), then the other
/// installed maps, then the downloaded Workshop maps. Reads two folders.
pub fn installed(ctx: &Ctx) -> Vec<Map> {
    let cfg = config::get(ctx);
    maps::pool_first(&cfg.maps, maps::installed(ctx, &cfg.map_list_hide))
}

/// A typed map name resolved against the pool, then every map on the server
/// (or a Workshop id or link).
pub fn resolve(ctx: &Ctx, typed: &str) -> Result<String, String> {
    maps::find_with(ctx, &pool(ctx), typed).map(|m| m.id).ok_or_else(|| tr(ctx, "unknown_map", &[("map", s(typed.trim()))]))
}

/// Announces and changes the map after `map_change_delay_secs`.
fn schedule_change(ctx: &Ctx, id: &str) -> Result<(), String> {
    if maps::change_command(id).is_none() {
        return Err(tr(ctx, "unknown_map", &[("map", s(id))]));
    }
    let delay = config::get(ctx).map_change_delay_secs.clamp(5, 120);
    maps::announce_change(ctx, id, delay, |p| title(ctx, Some(p), id), "admin_changelevel").map_err(|e| e.message().to_string())
}

/// The menu's "Map" tile: every map on the server as pictures (the current one
/// lit), after a first tile for loading one from the Workshop. A click runs the
/// `map` / `workshop` actions (their permission and confirmation).
#[handler]
fn admin_map_grid(ctx: &mut Ctx, page: usize) {
    use csrs::ui::{self, Tile, Width, Window};
    let Some(p) = ctx.caller().player() else { return };
    let current = ctx.map_name();
    let maps = installed(ctx);
    let mut tiles = vec![Tile::new(ctx.t(Some(p), "ui_map_workshop", &[])).subtitle(ctx.t(Some(p), "ui_map_workshop_sub", &[])).icon("steam_logo_white").on_click(ui::run_action("workshop", &[]))];
    for m in &maps {
        let mut tile = m.tile(&maps::label(ctx, Some(p), m));
        if m.is(&current) {
            tile = tile.active(true).subtitle(ctx.t(Some(p), "ui_map_grid_now", &[]));
        } else {
            if m.workshop {
                tile = tile.subtitle(ctx.t(Some(p), "ui_map_grid_workshop", &[]));
            }
            tile = tile.on_click(ui::run_action("map", &[&m.id]));
        }
        tiles.push(tile);
    }
    let (shown, page, pages) = ui::page(&tiles, page, ui::TILES);
    let mut w = Window::new(ctx.t(Some(p), "ui_map_grid", &[]))
        .subtitle(ctx.t(Some(p), "ui_map_grid_sub", &[("map", &maps.iter().find(|m| m.is(&current)).map(|m| maps::label(ctx, Some(p), m)).unwrap_or_else(|| title(ctx, Some(p), &current))), ("n", &maps.len().to_string())]))
        .width(Width::Large);
    for t in shown {
        w = w.tile(t.clone());
    }
    w.paged(page, pages, |n| ui::act("admin_map_grid", &n)).footer(ctx.t(Some(p), "ui_map_grid_footer", &[])).show(p);
}

#[handler]
fn admin_changelevel(ctx: &mut Ctx, id: String) {
    maps::change_to(ctx, &id);
}

/// Changes the map now (after the short announcement).
pub fn change(ctx: &Ctx, id: &str) -> Done {
    let id = resolve(ctx, id)?;
    cancel_quietly(ctx);
    schedule_change(ctx, &id)?;
    LogEntry::new(ctx, "map").extra(&id).write(ctx);
    Ok(tr(ctx, "ok_map", &[("map", s(title(ctx, ctx.caller().player(), &id)))]))
}

// ---------------------------------------------------------------------------
// Votes
// ---------------------------------------------------------------------------

/// A map vote this plugin runs itself (without rtv).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vote {
    /// Map ids; "" = keep the current map.
    pub options: Vec<String>,
    pub by: String,
    pub ballot: Ballot,
}

/// The options of a vote for `maps`: one map = yes/no ("" = no), several = the maps
/// (deduplicated, at most 5, or 4 plus "keep the current map").
pub fn options(maps: &[String], keep: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in maps {
        if !m.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(m)) {
            out.push(m.clone());
        }
    }
    if out.len() <= 1 {
        out.push(String::new());
        return out;
    }
    let cap = if keep { MAX_OPTIONS - 1 } else { MAX_OPTIONS };
    out.truncate(cap);
    if keep {
        out.push(String::new());
    }
    out
}

pub fn active(ctx: &Ctx) -> Option<Vote> {
    ctx.kv().get::<Vote>(K_VOTE).filter(|v| !v.options.is_empty())
}

fn save(ctx: &Ctx, v: &Vote) {
    if let Err(e) = ctx.kv().set(K_VOTE, v) {
        warn!("saving the map vote: {}", e.message());
    }
}

/// Starts a vote between `maps` (typed names; one map = yes/no).
pub fn start(ctx: &Ctx, maps: &[String]) -> Done {
    if active(ctx).is_some() {
        return Err(tr(ctx, "vote_running", &[]));
    }
    let mut ids = Vec::new();
    for m in maps {
        ids.push(resolve(ctx, m)?);
    }
    let cfg = config::get(ctx);
    let secs = cfg.vote_secs.clamp(5, 120);
    // rtv runs the server's map votes when it is loaded, so only one is ever on
    // screen; this plugin's own vote is the fallback without it.
    if rtv_loaded(ctx) {
        let req = RtvMapVote { maps: ids.clone(), keep: cfg.vote_keep_option, secs, then: "now".into(), tag: RTV_TAG.into() };
        return match ctx.call::<_, bool>(RTV, "start_map_vote", &req) {
            Ok(true) => {
                LogEntry::new(ctx, "mapvote").extra(ids.join(", ")).write(ctx);
                Ok(tr(ctx, "ok_vote_started", &[]))
            }
            Ok(false) => Err(tr(ctx, "vote_running", &[])),
            Err(e) => {
                warn!("rtv refused the map vote: {}", e.message());
                Err(tr(ctx, "failed", &[]))
            }
        };
    }
    if ids.is_empty() {
        // No maps given: the pool without the current map.
        let current = ctx.map_name();
        ids = pool(ctx).into_iter().filter(|m| !m.is(&current)).map(|m| m.id).collect();
        if ids.is_empty() {
            return Err(tr(ctx, "vote_no_maps", &[]));
        }
    }
    let opts = options(&ids, cfg.vote_keep_option);
    let v = Vote { ballot: Ballot::open(ctx, opts.len(), secs, "admin_vote_tick"), options: opts, by: ctx.caller().name() };
    save(ctx, &v);
    LogEntry::new(ctx, "mapvote").extra(v.options.iter().filter(|o| !o.is_empty()).cloned().collect::<Vec<_>>().join(", ")).write(ctx);
    let tell = |p: Player| {
        let list: Vec<String> = v.options.iter().enumerate().map(|(i, o)| format!("{}. {}", i + 1, title(ctx, Some(p), o))).collect();
        ctx.tell(p, "vote_started", &[("admin", &v.by), ("secs", &secs.to_string())]);
        ctx.tell(p, "vote_options", &[("list", &list.join("  "))]);
    };
    csrs::vote::announce_open(ctx, &v.ballot, tell, |p| card(ctx, p, &v));
    Ok(tr(ctx, "ok_vote_started", &[]))
}

/// Shows the running vote again to one player (hub tile, `!vote` without a number).
pub fn reopen(ctx: &Ctx, p: Player) -> Done {
    let Some(mut v) = active(ctx) else { return Err(tr(ctx, "no_vote", &[])) };
    v.ballot.ask_again(p);
    save(ctx, &v);
    card(ctx, p, &v).reopen(ctx, p, &v.ballot);
    Ok(String::new())
}

/// A player votes for option `idx` (0-based).
pub fn cast(ctx: &Ctx, p: Player, idx: usize) -> Done {
    need(ctx, "admin.vote")?;
    let Some(mut v) = active(ctx) else { return Err(tr(ctx, "no_vote", &[])) };
    let Some(opt) = v.options.get(idx).cloned() else {
        return Err(tr(ctx, "vote_bad_option", &[("n", s(v.options.len().to_string()))]));
    };
    if !v.ballot.cast(p, idx) {
        return Err(tr(ctx, "failed", &[]));
    }
    save(ctx, &v);
    let done = tr(ctx, "ok_voted", &[("map", s(title(ctx, Some(p), &opt)))]);
    if over(ctx, &v) {
        finish(ctx, v);
    } else {
        csrs::vote::voted(ctx, &v.ballot, p, |q| card(ctx, q, &v));
    }
    Ok(done)
}

#[handler]
fn admin_vote(ctx: &mut Ctx, idx: usize) {
    let Some(p) = ctx.caller().player() else { return };
    match cast(ctx, p, idx) {
        Ok(m) if !ui::enabled(p) => p.print_chat(m),
        Err(e) => p.print_chat(e),
        _ => {}
    }
}

/// The vote ended: time up, or everyone voted.
fn over(ctx: &Ctx, v: &Vote) -> bool {
    v.ballot.over(ctx, config::get(ctx).vote_min_secs, false)
}

/// Someone who joins while a vote runs gets it too, `!1`..`!5` included.
#[on_player_authorized]
fn admin_vote_joined(ctx: &mut Ctx, p: Player) {
    if let Some(v) = active(ctx).filter(|_| !p.is_bot()) {
        card(ctx, p, &v).show(ctx, p, &v.ballot);
    }
}

#[handler]
fn admin_vote_tick(ctx: &mut Ctx) {
    let Some(v) = active(ctx) else { return };
    if over(ctx, &v) {
        finish(ctx, v);
    } else {
        csrs::vote::refresh(ctx, &v.ballot, |p| card(ctx, p, &v));
    }
}

fn clear(ctx: &Ctx, v: &Vote) {
    v.ballot.close(ctx);
    ctx.kv().remove(K_VOTE);
}

fn finish(ctx: &Ctx, v: Vote) {
    ctx.kv().remove(K_VOTE);
    let tally = csrs::vote::close_and_count(ctx, &v.ballot, Tie::First, false);
    let map = tally.winner().map(|i| v.options[i].clone());
    let (key, change) = match &map {
        None => ("vote_no_votes", None),
        Some(m) if m.is_empty() => ("vote_kept", None),
        Some(m) if m.eq_ignore_ascii_case(&ctx.map_name()) => ("vote_kept", None),
        Some(m) => ("vote_won", Some(m.clone())),
    };
    let (votes, total) = (tally.votes().to_string(), tally.total.to_string());
    let hold = config::get(ctx).vote_result_hold_secs.clamp(3, 30);
    csrs::vote::announce_result(ctx, hold, |p| {
        let name = map.as_deref().map(|m| title(ctx, Some(p), m)).unwrap_or_default();
        let args = [("map", name.as_str()), ("votes", &votes), ("total", &total)];
        ResultLines { chat: ctx.t(Some(p), key, &args), banner: ctx.t(Some(p), &format!("ui_{key}"), &args), banner_sub: ctx.t(Some(p), "ui_vote_count", &args) }
    });
    info!("map vote over: {map:?} (counts {:?})", tally.counts);
    if let Some(m) = change
        && let Err(e) = ctx.schedule_in_map(Duration::from_secs(u64::from(hold)), "admin_change_after_vote", &m)
    {
        warn!("map vote: the change to {m} couldn't be scheduled: {}", e.message());
    }
}

#[handler]
fn admin_change_after_vote(ctx: &mut Ctx, map: String) {
    if let Err(e) = schedule_change(ctx, &map) {
        warn!("map vote change: {e}");
    }
}

/// The rtv plugin is loaded: it runs the server's map votes.
fn rtv_loaded(ctx: &Ctx) -> bool {
    ctx.plugins().iter().any(|p| p.key == RTV && crate::server::is_loaded(p))
}

/// Stops the map vote rtv runs for this plugin (and no other); whether there was one.
fn cancel_rtv(ctx: &Ctx) -> bool {
    if !rtv_loaded(ctx) {
        return false;
    }
    ctx.call::<_, bool>(RTV, "cancel_vote", &RTV_TAG.to_string()).unwrap_or_else(|e| {
        warn!("rtv's cancel_vote: {}", e.message());
        false
    })
}

fn cancel_quietly(ctx: &Ctx) {
    match active(ctx) {
        Some(v) => clear(ctx, &v),
        None => {
            cancel_rtv(ctx);
        }
    }
}

/// Stops the running vote (this plugin's, or the one rtv runs for it).
pub fn cancel(ctx: &Ctx) -> Done {
    match active(ctx) {
        Some(v) => clear(ctx, &v),
        None if cancel_rtv(ctx) => {}
        None => return Err(tr(ctx, "no_vote", &[])),
    }
    LogEntry::new(ctx, "vote_cancel").write(ctx);
    tell_all(ctx, "vote_cancelled", &[("admin", s(ctx.caller().name()))]);
    Ok(tr(ctx, "ok_vote_cancelled", &[]))
}

/// How option `i` of a vote reads: "Yes, change to X" / "No, stay" for a single
/// map, else the map (or "keep the current map").
pub fn option_label(ctx: &Ctx, reader: Option<Player>, v: &Vote, i: usize) -> String {
    let o = v.options.get(i).map(String::as_str).unwrap_or_default();
    if v.options.len() == 2 && o.is_empty() {
        ctx.t(reader, "vote_no", &[])
    } else if v.options.len() == 2 {
        ctx.t(reader, "vote_yes", &[("map", &title(ctx, reader, o))])
    } else {
        title(ctx, reader, o)
    }
}

/// The vote as `p` sees it; a yes / no vote (change to one map, or stay) says
/// which big tile is which.
fn card(ctx: &Ctx, p: Player, v: &Vote) -> Card {
    let mut c = Card::new("admin_vote", ctx.t(Some(p), "vote_menu_title", &[]))
        .question(ctx.t(Some(p), "ui_vote_question", &[("secs", &v.ballot.secs_left(ctx).to_string())]))
        .footer(ctx.t(Some(p), "ui_vote_footer", &[]), ctx.t(Some(p), "ui_vote_footer_voted", &[]))
        .footer_playing(ctx.t(Some(p), "ui_vote_footer_playing", &[("n", &v.options.len().to_string())]));
    for (i, o) in v.options.iter().enumerate() {
        c = c.option(option_label(ctx, Some(p), v, i));
        if v.options.len() == 2 {
            let stay = o.is_empty();
            c = c.styled(Image::icon(if stay { "cancel" } else { "check" }), Some(if stay { Tone::Bad } else { Tone::Good }));
        }
    }
    c
}

#[on_map_start]
fn admin_maps_map_start(ctx: &mut Ctx) {
    // Map-scoped timers are gone with the old map; so is the vote.
    ctx.kv().remove(K_VOTE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(maps: &[&str]) -> Vec<String> {
        maps.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn vote_options() {
        assert_eq!(options(&v(&["de_nuke"]), true), v(&["de_nuke", ""]));
        assert_eq!(options(&v(&["de_nuke"]), false), v(&["de_nuke", ""]));
        assert_eq!(options(&v(&["a", "b", "A"]), true), v(&["a", "b", ""]));
        assert_eq!(options(&v(&["a", "b", "c", "d", "e", "f"]), true), v(&["a", "b", "c", "d", ""]));
        assert_eq!(options(&v(&["a", "b", "c", "d", "e", "f"]), false), v(&["a", "b", "c", "d", "e"]));
    }

    #[test]
    fn the_fallback_vote_changes_the_map() {
        let t = csrs::testing::TestServer::start();
        let (a, b) = (t.player("A"), t.player("B"));
        t.console_action("mapvote", &["mirage", "nuke"]);
        let opts = t.run(|ctx| active(ctx)).map(|v| v.options);
        assert_eq!(opts, Some(v(&["de_mirage", "de_nuke", ""])));
        assert!(t.action(a, "vote", &["2"]).ok);
        assert!(t.action(b, "vote", &["2"]).ok);
        assert!(!t.action(b, "vote", &["7"]).ok, "no such option");
        assert_eq!(t.run(|ctx| active(ctx).map(|v| v.ballot.counts(ctx))), Some(vec![0, 2, 0]));
        // The vote, the result on screen, the announced change.
        t.advance(25.5 + 4.5 + 7.5);
        assert!(t.run(|ctx| active(ctx)).is_none());
        assert!(t.printed_to(a).iter().any(|l| l.contains("won the map vote (2/2")), "{:?}", t.printed_to(a));
        assert_eq!(t.server_commands(), ["changelevel de_nuke"]);
    }

    #[test]
    fn who_joins_during_the_fallback_vote_can_type_the_numbers() {
        let t = csrs::testing::TestServer::start();
        t.player("A");
        t.console_action("mapvote", &["mirage", "nuke"]);
        let (b, c) = (t.player_with_ui("B"), t.player("C"));
        t.chat(b, "!2");
        t.chat(c, "!3");
        assert_eq!(t.run(|ctx| active(ctx).map(|v| v.ballot.counts(ctx))), Some(vec![0, 1, 1]));
    }

    /// Like rtv's: when everyone voted, the vote ends after its minimum time.
    #[test]
    fn the_fallback_vote_ends_when_everyone_voted() {
        let t = csrs::testing::TestServer::start();
        let (a, b) = (t.player("A"), t.player("B"));
        t.console_action("mapvote", &["mirage", "nuke"]);
        assert!(t.action(a, "vote", &["1"]).ok);
        assert!(t.action(b, "vote", &["2"]).ok);
        assert!(t.run(|ctx| active(ctx)).is_some(), "open its minimum time");
        t.advance(5.5);
        assert!(t.run(|ctx| active(ctx)).is_none(), "everyone voted");
    }

    /// A loaded rtv that fails is reported, not replaced by this plugin's vote.
    #[test]
    fn a_failing_rtv_is_not_bypassed() {
        let t = csrs::testing::TestServer::start();
        t.mock_export("rtv", "vote_state", |_: ()| false);
        assert!(!t.console_action("mapvote", &["mirage", "nuke"]).ok);
        assert!(t.run(|ctx| active(ctx)).is_none());
    }

    #[test]
    fn map_votes_go_to_rtv_when_it_is_loaded() {
        use std::sync::{Arc, Mutex};
        let t = csrs::testing::TestServer::start();
        // Without rtv: this plugin's own vote.
        t.console_action("mapvote", &["mirage", "nuke"]);
        assert_eq!(t.run(|ctx| active(ctx)).map(|v| v.options), Some(v(&["de_mirage", "de_nuke", ""])));
        t.console_action("cancelvote", &[]);
        assert!(t.run(|ctx| active(ctx)).is_none());
        // With rtv: rtv runs it, and a cancel goes to rtv.
        let asked: Arc<Mutex<Option<RtvMapVote>>> = Arc::default();
        let a = asked.clone();
        t.mock_export("rtv", "start_map_vote", move |r: RtvMapVote| {
            *a.lock().unwrap() = Some(r);
            true
        });
        let cancelled: Arc<Mutex<Vec<String>>> = Arc::default();
        let c = cancelled.clone();
        t.mock_export("rtv", "cancel_vote", move |tag: String| {
            c.lock().unwrap().push(tag);
            true
        });
        t.console_action("mapvote", &["mirage", "nuke"]);
        assert!(t.run(|ctx| active(ctx)).is_none(), "no second vote on screen");
        let r = asked.lock().unwrap().take().expect("rtv was asked");
        assert_eq!((r.maps, r.then.as_str(), r.keep, r.tag.as_str()), (v(&["de_mirage", "de_nuke"]), "now", true, RTV_TAG));
        t.console_action("cancelvote", &[]);
        assert_eq!(*cancelled.lock().unwrap(), [RTV_TAG]);
    }
}
