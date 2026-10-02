//! Map changes and map votes.
//!
//! A vote is a `Prompt` for every human with the UI kit (live counts, the player's
//! choice lit, a countdown), a chat menu (`!1`..`!5`) for the others, and `!vote <n>`
//! for everyone. State lives in the memory store, so it survives hot reloads; the
//! once-a-second timer is map-scoped. The option with the most votes wins (ties: the
//! earlier option); no votes, or "keep the current map" winning, changes nothing.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner, Prompt, act};

use crate::actions::{Done, need, s, tell_all, tr};
use crate::config::{self, MapEntry};
use crate::store::LogEntry;
use crate::util;

const K_VOTE: &str = "vote";
/// Maps with a picture in the UI kit.
const PICTURES: [&str; 23] = [
    "ar_baggage",
    "ar_pool_day",
    "ar_shoots",
    "ar_shoots_night",
    "cs_italy",
    "cs_office",
    "cs_shelter",
    "de_ancient",
    "de_ancient_night",
    "de_anubis",
    "de_boulder",
    "de_cache",
    "de_debris",
    "de_dust2",
    "de_eldorado",
    "de_fachwerk",
    "de_inferno",
    "de_mirage",
    "de_nuke",
    "de_overpass",
    "de_poseidon",
    "de_train",
    "de_vertigo",
];
/// Most options a vote can have (the prompt shows 5).
pub const MAX_OPTIONS: usize = 5;

/// The configured pool (entries with invalid names are skipped).
pub fn pool(ctx: &Ctx) -> Vec<MapEntry> {
    config::get(ctx).maps.into_iter().filter(|m| util::valid_map(&m.id)).collect()
}

/// Display name of a map id (pool title, then derived from the name).
pub fn title(ctx: &Ctx, reader: Option<Player>, id: &str) -> String {
    if id.is_empty() {
        return ctx.t(reader, "vote_keep", &[]);
    }
    if let Some(m) = pool(ctx).into_iter().find(|m| m.id.eq_ignore_ascii_case(id))
        && !m.title.trim().is_empty()
    {
        return m.title;
    }
    if util::is_workshop(id) { ctx.t(reader, "workshop_map", &[("id", id)]) } else { util::map_title(id) }
}

/// A map the server can load: its id (a name, or a Workshop id) and its name.
pub struct Installed {
    pub id: String,
    pub title: String,
    /// The map's own name (what the game reports while it runs).
    pub map: String,
}

/// Every map on the server: the pool first (in its order), then the other
/// installed maps, then the downloaded Workshop maps. Reads two folders.
pub fn installed(ctx: &Ctx) -> Vec<Installed> {
    let c = config::get(ctx);
    let hidden = |name: &str| c.map_list_hide.iter().any(|h| util::glob(h, name));
    let mut out: Vec<Installed> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m in pool(ctx) {
        if seen.insert(m.id.to_ascii_lowercase()) {
            out.push(Installed { title: title(ctx, None, &m.id), map: m.id.clone(), id: m.id });
        }
    }
    let mut local: Vec<String> = std::fs::read_dir(ctx.game_dir().join("maps"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".vpk").map(str::to_string))
        .filter(|n| util::valid_map(n) && !hidden(n) && !seen.contains(&n.to_ascii_lowercase()))
        .collect();
    local.sort();
    out.extend(local.into_iter().map(|id| Installed { title: util::map_title(&id), map: id.clone(), id }));
    let mut workshop: Vec<Installed> = std::fs::read_dir(workshop_dir(ctx))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().to_str()?.to_string();
            if !util::is_workshop(&id) || seen.contains(&id) {
                return None;
            }
            let (title, map) = publish_data(&e.path().join("publish_data.txt")).unwrap_or_default();
            let title = if title.is_empty() { ctx.t(None, "workshop_map", &[("id", &id)]) } else { title };
            Some(Installed { title, map, id })
        })
        .collect();
    workshop.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    out.extend(workshop);
    out
}

/// Where the game keeps the Workshop maps `host_workshop_map` downloaded.
fn workshop_dir(ctx: &Ctx) -> std::path::PathBuf {
    ctx.game_dir().join("../bin/linuxsteamrt64/steamapps/workshop/content/730")
}

/// A downloaded Workshop map's title and map name, from the `publish_data.txt`
/// the game writes next to it (`"title" "Pool Day (Classic)"`, `"source_folder" "fy_pool_day"`).
fn publish_data(path: &std::path::Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    Some((kv_value(&text, "title").unwrap_or_default(), kv_value(&text, "source_folder").unwrap_or_default()))
}

/// The value of `"key" "value"` in a KeyValues text.
fn kv_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut q = l.trim().split('"').filter(|s| !s.trim().is_empty());
        (q.next()? == key).then(|| q.next().map(str::to_string)).flatten()
    })
}

/// A Workshop id from what someone pasted: the id, or a link with `?id=`.
pub fn workshop_id(text: &str) -> Option<String> {
    let t = text.trim().trim_matches(|c| c == '"' || c == '<' || c == '>');
    if util::is_workshop(t) {
        return Some(t.to_string());
    }
    let after = t.split(['?', '&']).find_map(|kv| kv.strip_prefix("id="))?;
    let id: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!id.is_empty()).then_some(id)
}

/// The kit picture for a map, if it has one.
pub fn picture(id: &str) -> Option<&'static str> {
    PICTURES.iter().find(|m| m.eq_ignore_ascii_case(id)).copied()
}

/// A typed map name resolved against the pool, or taken as is if the map exists on
/// the server (or is a Workshop id).
pub fn resolve(ctx: &Ctx, typed: &str) -> Result<String, String> {
    let ids: Vec<String> = pool(ctx).into_iter().map(|m| m.id).collect();
    if let Some(m) = util::resolve_map(&ids, typed) {
        return Ok(m.to_string());
    }
    if let Some(id) = workshop_id(typed) {
        return Ok(id);
    }
    let t = typed.trim();
    if util::valid_map(t) && ctx.game_dir().join("maps").join(format!("{t}.vpk")).exists() {
        return Ok(t.to_string());
    }
    Err(tr(ctx, "unknown_map", &[("map", s(t))]))
}

/// Announces and changes the map after `map_change_delay_secs`.
fn schedule_change(ctx: &Ctx, id: &str) -> Result<(), String> {
    if util::map_command(id).is_none() {
        return Err(tr(ctx, "unknown_map", &[("map", s(id))]));
    }
    let delay = config::get(ctx).map_change_delay_secs;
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
        let mut tile = match picture(&m.id) {
            Some(pic) => Tile::new(m.title.clone()).map(pic),
            None => Tile::new(m.title.clone()).glyph(m.title.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase()),
        };
        if m.map.eq_ignore_ascii_case(&current) {
            tile = tile.active(true).subtitle(ctx.t(Some(p), "ui_map_grid_now", &[]));
        } else {
            if util::is_workshop(&m.id) {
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
        .subtitle(ctx.t(Some(p), "ui_map_grid_sub", &[("map", &maps.iter().find(|m| m.map.eq_ignore_ascii_case(&current)).map(|m| m.title.clone()).unwrap_or_else(|| title(ctx, Some(p), &current))), ("n", &maps.len().to_string())]))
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
    if let Some(cmd) = util::map_command(&id) {
        ctx.server_command(cmd);
    }
}

/// Changes the map now (after the short announcement).
pub fn change(ctx: &Ctx, id: &str) -> Done {
    need(ctx, "admin.map")?;
    let id = resolve(ctx, id)?;
    if active(ctx).is_some() {
        cancel_quietly(ctx);
    }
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
    if ids.is_empty() {
        // No maps given: the pool without the current map.
        let current = ctx.map_name();
        ids = pool(ctx).into_iter().map(|m| m.id).filter(|m| !m.eq_ignore_ascii_case(&current)).collect();
        if ids.is_empty() {
            return Err(tr(ctx, "vote_no_maps", &[]));
        }
    }
    let cfg = config::get(ctx);
    let opts = options(&ids, cfg.vote_keep_option);
    let secs = cfg.vote_secs.clamp(5, 120) as u64;
    let timer = ctx.schedule_every_map(Duration::from_secs(1), "admin_vote_tick", &()).ok();
    let v = Vote { options: opts.clone(), votes: BTreeMap::new(), ends: now_ms() + secs * 1000, by: ctx.caller().name(), timer };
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
            Banner::new(ctx.t(Some(p), &format!("ui_{key}"), &args)).subtitle(ctx.t(Some(p), "ui_vote_count", &args)).accent(Accent::Gold).secs(4.0).show(p);
        }
    }
    info!("map vote over: {:?} (counts {:?})", won, counts);
    if let Some(m) = change {
        let _ = schedule_change(ctx, &m);
    }
}

fn cancel_quietly(ctx: &Ctx) {
    if let Some(v) = active(ctx) {
        clear(ctx, &v);
    }
}

/// Stops the running vote.
pub fn cancel(ctx: &Ctx) -> Done {
    need(ctx, "admin.mapvote")?;
    let Some(v) = active(ctx) else { return Err(tr(ctx, "no_vote", &[])) };
    clear(ctx, &v);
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

    #[test]
    fn workshop_links_and_names() {
        assert_eq!(workshop_id("3070923343").as_deref(), Some("3070923343"));
        assert_eq!(workshop_id("https://steamcommunity.com/sharedfiles/filedetails/?id=3070923343").as_deref(), Some("3070923343"));
        assert_eq!(workshop_id("steamcommunity.com/sharedfiles/filedetails/?l=en&id=123&searchtext=").as_deref(), Some("123"));
        assert_eq!(workshop_id("de_dust2"), None);
        assert_eq!(workshop_id("https://example.com/?id="), None);
        // What the game writes next to a downloaded map.
        let data = "\"publish_data\"\n{\n\t\"title\"\t\t\"Pool Day (Classic)\"\n\t\"source_folder\"\t\t\"fy_pool_day\"\n}\n";
        assert_eq!(kv_value(data, "title").as_deref(), Some("Pool Day (Classic)"));
        assert_eq!(kv_value(data, "source_folder").as_deref(), Some("fy_pool_day"));
        assert_eq!(kv_value(data, "missing"), None);
    }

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
    fn pictures() {
        assert_eq!(picture("de_mirage"), Some("de_mirage"));
        assert_eq!(picture("3070284539"), None);
    }
}
