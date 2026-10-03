//! Map changes and map votes.
//!
//! A vote is a `Prompt` for every human with the UI kit (live counts, the player's
//! choice lit, a countdown), a chat menu (`!1`..`!5`) for the others, and `!vote <n>`
//! for everyone. State lives in the memory store, so it survives hot reloads; the
//! once-a-second timer is map-scoped. The option with the most votes wins (ties: the
//! earlier option); no votes, or "keep the current map" winning, changes nothing.
//!
//! When the rtv plugin is loaded, `!mapvote` asks it for the vote instead
//! (`start_map_vote`), so the server only ever shows one map vote; the vote
//! here is the fallback without rtv.

use std::collections::BTreeMap;

use csrs::maps::{self, Map};
use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner, Image, Prompt, Tone, act};

use crate::actions::{Done, need, s, tell_all, tr};
use crate::config;
use crate::store::LogEntry;
use crate::util;

const K_VOTE: &str = "vote";
/// Most options a vote can have (the prompt shows 5).
pub const MAX_OPTIONS: usize = 5;
/// The tag rtv gives votes started through its `start_map_vote` export.
const RTV_TAG: &str = "ext";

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
}

/// The configured pool (entries with invalid names are skipped).
pub fn pool(ctx: &Ctx) -> Vec<Map> {
    maps::pool(&config::get(ctx).maps)
}

/// A map's title for `reader`: its own, or "Workshop <id>" translated.
pub fn label(ctx: &Ctx, reader: Option<Player>, m: &Map) -> String {
    if m.has_own_title() { m.title.clone() } else { ctx.t(reader, "workshop_map", &[("id", &m.id)]) }
}

/// Display name of a map id (pool title, then derived from the name); "" = keep the current map.
pub fn title(ctx: &Ctx, reader: Option<Player>, id: &str) -> String {
    if id.is_empty() {
        return ctx.t(reader, "vote_keep", &[]);
    }
    label(ctx, reader, &pool(ctx).into_iter().find(|m| m.is(id)).unwrap_or_else(|| Map::new(id)))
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
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let name = title(ctx, Some(p), id);
        p.print_chat(ctx.t(Some(p), "changing_map", &[("map", &name), ("secs", &delay.to_string())]));
        if ui::enabled(p) {
            Banner::new(ctx.t(Some(p), "ui_changing_map", &[])).subtitle(name).accent(Accent::Gold).secs(delay.max(2) as f32).show(p);
        }
    }
    ctx.schedule_in(Duration::from_secs(delay as u64), "admin_changelevel", &id.to_string()).map_err(|e| e.message().to_string())?;
    Ok(())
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
        let name = label(ctx, Some(p), m);
        let mut tile = match m.picture {
            Some(pic) => Tile::new(name).map(pic),
            None => Tile::new(name.clone()).glyph(name.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase()),
        };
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
    let per = ui::TILES;
    let pages = tiles.len().div_ceil(per).max(1);
    let page = page.min(pages - 1);
    let mut w = Window::new(ctx.t(Some(p), "ui_map_grid", &[]))
        .subtitle(ctx.t(Some(p), "ui_map_grid_sub", &[("map", &maps.iter().find(|m| m.is(&current)).map(|m| label(ctx, Some(p), m)).unwrap_or_else(|| title(ctx, Some(p), &current))), ("n", &maps.len().to_string())]))
        .width(Width::Large);
    for t in tiles.into_iter().skip(page * per).take(per) {
        w = w.tile(t);
    }
    if pages > 1 {
        let to = |n: usize| ui::act("admin_map_grid", &n);
        w = w.pager(format!("{} / {pages}", page + 1), (page > 0).then(|| to(page - 1)), (page + 1 < pages).then(|| to(page + 1)));
    }
    w = w.footer(ctx.t(Some(p), "ui_map_grid_footer", &[]));
    w.show(p);
}

#[handler]
fn admin_changelevel(ctx: &mut Ctx, id: String) {
    if let Some(cmd) = maps::change_command(&id) {
        ctx.server_command(cmd);
    }
}

/// Changes the map now (after the short announcement).
pub fn change(ctx: &Ctx, id: &str) -> Done {
    need(ctx, "admin.map")?;
    let id = resolve(ctx, id)?;
    cancel_quietly(ctx);
    schedule_change(ctx, &id)?;
    LogEntry::new(ctx, "map").extra(&id).write(ctx);
    Ok(tr(ctx, "ok_map", &[("map", s(title(ctx, ctx.caller().player(), &id)))]))
}

// ---------------------------------------------------------------------------
// Votes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Vote {
    /// Map ids; "" = keep the current map.
    pub options: Vec<String>,
    /// Slot -> option.
    pub votes: BTreeMap<i32, usize>,
    /// Unix milliseconds when it ends.
    pub ends: u64,
    pub by: String,
    pub timer: Option<TimerId>,
}

impl Vote {
    /// Counts from players still connected.
    pub fn counts(&self, connected: &[i32]) -> Vec<usize> {
        util::tally(self.options.len(), self.votes.iter().filter(|(slot, _)| connected.contains(slot)).map(|(_, c)| *c))
    }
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

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn active(ctx: &Ctx) -> Option<Vote> {
    ctx.kv().get::<Vote>(K_VOTE).filter(|v| !v.options.is_empty())
}

fn save(ctx: &Ctx, v: &Vote) {
    let _ = ctx.kv().set(K_VOTE, v);
}

pub fn connected_slots(ctx: &Ctx) -> Vec<i32> {
    ctx.players().filter(|p| !p.is_bot()).map(|p| p.slot).collect()
}

pub fn secs_left(v: &Vote) -> u64 {
    v.ends.saturating_sub(now_ms()).div_ceil(1000)
}

/// Starts a vote between `maps` (typed names; one map = yes/no).
pub fn start(ctx: &Ctx, maps: &[String]) -> Done {
    need(ctx, "admin.mapvote")?;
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
    let req = RtvMapVote { maps: ids.clone(), keep: cfg.vote_keep_option, secs, then: "now".into() };
    if let Ok(started) = ctx.call::<_, bool>("rtv", "start_map_vote", &req) {
        if !started {
            return Err(tr(ctx, "vote_running", &[]));
        }
        LogEntry::new(ctx, "mapvote").extra(ids.join(", ")).write(ctx);
        return Ok(tr(ctx, "ok_vote_started", &[]));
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
    let timer = ctx.schedule_every_map(Duration::from_secs(1), "admin_vote_tick", &()).ok();
    let v = Vote { options: opts.clone(), votes: BTreeMap::new(), ends: now_ms() + u64::from(secs) * 1000, by: ctx.caller().name(), timer };
    save(ctx, &v);
    LogEntry::new(ctx, "mapvote").extra(opts.iter().filter(|o| !o.is_empty()).cloned().collect::<Vec<_>>().join(", ")).write(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let list: Vec<String> = opts.iter().enumerate().map(|(i, o)| format!("{}. {}", i + 1, title(ctx, Some(p), o))).collect();
        p.print_chat(ctx.t(Some(p), "vote_started", &[("admin", &v.by), ("secs", &secs.to_string())]));
        p.print_chat(ctx.t(Some(p), "vote_options", &[("list", &list.join("  "))]));
        if ui::enabled(p) {
            vote_prompt(ctx, p, &v);
        } else {
            vote_menu(ctx, p, &v);
        }
    }
    Ok(tr(ctx, "ok_vote_started", &[]))
}

/// Shows the running vote again to one player (hub tile, `!vote` without a number).
pub fn reopen(ctx: &Ctx, p: Player) -> Done {
    let Some(v) = active(ctx) else { return Err(tr(ctx, "no_vote", &[])) };
    if ui::enabled(p) {
        let mut v2 = v.clone();
        // Show it with the cursor even if they voted, so they can change their vote.
        v2.votes.remove(&p.slot);
        vote_prompt(ctx, p, &v2);
    } else {
        vote_menu(ctx, p, &v);
    }
    Ok(String::new())
}

/// A player votes for option `idx` (0-based).
pub fn cast(ctx: &Ctx, p: Player, idx: usize) -> Done {
    need(ctx, "admin.vote")?;
    let Some(mut v) = active(ctx) else { return Err(tr(ctx, "no_vote", &[])) };
    if p.is_bot() {
        return Err(tr(ctx, "failed", &[]));
    }
    let Some(opt) = v.options.get(idx).cloned() else {
        return Err(tr(ctx, "vote_bad_option", &[("n", s(v.options.len().to_string()))]));
    };
    v.votes.insert(p.slot, idx);
    save(ctx, &v);
    for q in ctx.players().filter(|q| !q.is_bot() && ui::enabled(*q)) {
        vote_prompt(ctx, q, &v);
    }
    Ok(tr(ctx, "ok_voted", &[("map", s(title(ctx, Some(p), &opt)))]))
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

#[handler]
fn admin_vote_tick(ctx: &mut Ctx) {
    let Some(v) = active(ctx) else {
        return;
    };
    if now_ms() >= v.ends {
        finish(ctx, v);
        return;
    }
    for p in ctx.players().filter(|p| !p.is_bot() && ui::enabled(*p)) {
        vote_prompt(ctx, p, &v);
    }
}

fn clear(ctx: &Ctx, v: &Vote) {
    if let Some(t) = v.timer {
        ctx.cancel(t);
    }
    ctx.kv().remove(K_VOTE);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::close_prompt(p);
    }
}

fn finish(ctx: &Ctx, v: Vote) {
    clear(ctx, &v);
    let counts = v.counts(&connected_slots(ctx));
    let total: usize = counts.iter().sum();
    let won = util::winner(&counts).map(|i| v.options[i].clone());
    let (key, change) = match &won {
        None => ("vote_no_votes", None),
        Some(m) if m.is_empty() => ("vote_kept", None),
        Some(m) if m.eq_ignore_ascii_case(&ctx.map_name()) => ("vote_kept", None),
        Some(m) => ("vote_won", Some(m.clone())),
    };
    let votes = won.as_ref().and_then(|w| v.options.iter().position(|o| o == w)).map(|i| counts[i]).unwrap_or(0);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let map = won.as_deref().map(|m| title(ctx, Some(p), m)).unwrap_or_default();
        let args = [("map", map.as_str()), ("votes", &votes.to_string()), ("total", &total.to_string())];
        p.print_chat(ctx.t(Some(p), key, &args));
        if ui::enabled(p) {
            let hold = config::get(ctx).vote_result_hold_secs.clamp(3, 30);
            Banner::new(ctx.t(Some(p), &format!("ui_{key}"), &args)).subtitle(ctx.t(Some(p), "ui_vote_count", &args)).accent(Accent::Gold).secs(hold as f32).show(p);
        }
    }
    info!("map vote over: {:?} (counts {:?})", won, counts);
    if let Some(m) = change {
        let hold = config::get(ctx).vote_result_hold_secs.clamp(3, 30);
        let _ = ctx.schedule_in_map(Duration::from_secs(u64::from(hold)), "admin_change_after_vote", &m);
    }
}

#[handler]
fn admin_change_after_vote(ctx: &mut Ctx, map: String) {
    if let Err(e) = schedule_change(ctx, &map) {
        warn!("map vote change: {e}");
    }
}

/// Stops a map vote rtv runs for this plugin; whether there was one.
fn cancel_rtv(ctx: &Ctx) -> bool {
    ctx.call::<_, bool>("rtv", "cancel_vote", &RTV_TAG.to_string()).unwrap_or(false)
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
    need(ctx, "admin.mapvote")?;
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

/// The server-wide vote card for one player: live counts, their choice lit, a
/// countdown (cursor until they vote).
pub fn vote_prompt(ctx: &Ctx, p: Player, v: &Vote) {
    let counts = v.counts(&connected_slots(ctx));
    let total: usize = counts.iter().sum();
    let mine = v.votes.get(&p.slot).copied();
    let left = secs_left(v);
    let mut pr = Prompt::new(ctx.t(Some(p), "ui_vote_question", &[("secs", &left.to_string())])).accent(Accent::Gold).secs(left as f32 + 1.0);
    for (i, count) in counts.iter().enumerate() {
        let label = option_label(ctx, Some(p), v, i);
        pr = pr.option_with(format!("{}. {label}", i + 1), count.to_string(), util::percent(*count, total), mine == Some(i), act("admin_vote", &i));
        // Yes / no (change to one map, or stay): the two big tiles say which is which.
        if v.options.len() == 2 {
            let stay = v.options[i].is_empty();
            pr = pr.styled(Image::icon(if stay { "cancel" } else { "check" }), Some(if stay { Tone::Bad } else { Tone::Good }));
        }
    }
    pr = match mine {
        Some(_) => pr.footer(ctx.t(Some(p), "ui_vote_footer_voted", &[])).no_cursor(),
        None => pr.footer(ctx.t(Some(p), "ui_vote_footer", &[])),
    };
    pr.show(p);
}

/// The vote as a chat menu (players without the UI kit).
pub fn vote_menu(ctx: &Ctx, p: Player, v: &Vote) {
    let mut m = Menu::new(ctx.t(Some(p), "vote_menu_title", &[])).timeout(secs_left(v) as f32);
    for i in 0..v.options.len() {
        match m.item(option_label(ctx, Some(p), v, i), "admin_vote", &i) {
            Ok(next) => m = next,
            Err(_) => return,
        }
    }
    let _ = m.show(p);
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
    fn counts_skip_disconnected() {
        let mut vote = Vote { options: v(&["a", "b", ""]), ..Default::default() };
        vote.votes.insert(1, 0);
        vote.votes.insert(2, 1);
        vote.votes.insert(3, 1);
        vote.votes.insert(9, 0);
        assert_eq!(vote.counts(&[1, 2, 3]), vec![1, 2, 0]);
        assert_eq!(util::winner(&vote.counts(&[1, 2, 3])), Some(1));
        assert_eq!(vote.counts(&[1, 9]), vec![2, 0, 0]);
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
        assert_eq!((r.maps, r.then.as_str(), r.keep), (v(&["de_mirage", "de_nuke"]), "now", true));
        t.console_action("cancelvote", &[]);
        assert_eq!(*cancelled.lock().unwrap(), [RTV_TAG]);
    }
}
