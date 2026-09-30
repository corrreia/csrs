//! The generated UI of actions, drawn in the hub's window so every plugin
//! looks the same. It is not the menu: `!menu` only shows what plugins chose
//! to put there (`hub.rs`). These pages are what stands behind it:
//!
//! - the form of one action: each missing parameter on its own page (player
//!   list, choices as tiles or buttons, presets, yes/no, typing in chat), then
//!   a confirmation if the action asks for one, then the result. Tiles,
//!   buttons in plugin windows and a command typed without arguments all end
//!   up here;
//! - a group page: the actions of one plugin group, for tiles that open one;
//! - "Players": pick someone, then see everything you may do to them, from
//!   every plugin (any action whose first parameter is a player);
//! - "Commands": every plugin's actions for whoever is looking, the UI's `!help`;
//! - views: pages of rows whose buttons run other actions with arguments filled in.
//!
//! Pages form a trail, so "back" always goes to where the player came from.

use std::collections::HashMap;
use std::sync::Mutex;

use csrs_abi::actions::{kind, ActionSpec, Outcome, View};
use csrs_abi::ui::*;

use crate::actions;
use crate::hub::host_action;
use crate::state::with_core;
use crate::ui;

/// Rows per page (the kit's list pool).
const ROWS_PER_PAGE: usize = ROWS;

/// A page of the trail.
#[derive(Clone, Debug, PartialEq)]
enum Home {
    Hub,
    /// No window: a form started by a chat command closes when it is done.
    Closed,
    Commands,
    Plugin { plugin: String },
    Group { plugin: String, group: String },
    View { plugin: String, action: String, args: Vec<String> },
    Players,
    Player { target: i32 },
}

struct Form {
    plugin: String,
    spec: ActionSpec,
    args: Vec<String>,
    /// What people saw for each argument (names instead of `#3`).
    shown: Vec<String>,
    /// Arguments filled in by whoever started it (not undone by "back").
    fixed: usize,
    page: usize,
    /// Waiting for the value in chat.
    typing: bool,
}

#[derive(Default)]
struct State {
    forms: HashMap<i32, Form>,
    /// Pages the player went through, with the page number of each list.
    trail: HashMap<i32, Vec<(Home, usize)>>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(State::default))
}

fn plugin_name(key: &str) -> String {
    with_core(|c| c.plugins.get(key).map(|p| p.name.clone())).flatten().filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
}

fn crumb(parts: &[&str]) -> String {
    let mut v = vec!["Menu".to_string()];
    v.extend(parts.iter().filter(|p| !p.is_empty()).map(|p| p.to_string()));
    v.join(" › ")
}

fn chat_usage(spec: &ActionSpec) -> String {
    let trigger = with_core(|c| c.config.chat_trigger.clone()).unwrap_or_else(|| "!".into());
    format!("{trigger}{}", spec.usage())
}

/// A spec's group name as shown (translated by the plugin, else derived).
fn title_of(spec: &ActionSpec) -> String {
    if spec.group.is_empty() {
        String::new()
    } else if spec.group_title.is_empty() {
        actions::group_label(&spec.group)
    } else {
        spec.group_title.clone()
    }
}

fn frame(title: &str, subtitle: String) -> Window {
    Window { title: title.into(), subtitle, accent: "teal".into(), width: "l".into(), back: Some(host_action("back", &())), ..Default::default() }
}

fn tone_of(spec: &ActionSpec) -> String {
    if spec.danger { "bad".into() } else { String::new() }
}

fn count(n: usize) -> String {
    format!("{n} command{}", if n == 1 { "" } else { "s" })
}

/// Pages a list: (rows of `page`, page, pages).
fn paged<T>(v: &[T], page: usize, per: usize) -> (&[T], usize, usize) {
    let pages = v.len().div_ceil(per).max(1);
    let page = page.min(pages - 1);
    let start = (page * per).min(v.len());
    (&v[start..(start + per).min(v.len())], page, pages)
}

fn pager(page: usize, pages: usize) -> Option<Pager> {
    (pages > 1).then(|| Pager {
        label: format!("{} / {pages}", page + 1),
        prev: (page > 0).then(|| host_action("fpage", &(page - 1))),
        next: (page + 1 < pages).then(|| host_action("fpage", &(page + 1))),
    })
}

/// An action as a row: title, summary and the chat command that does the same.
fn action_row(plugin: &str, s: &ActionSpec, args: Vec<String>) -> Row {
    Row {
        title: s.title.clone(),
        sub: s.summary.clone(),
        meta: chat_usage(s),
        icon: s.image.clone(),
        tone: tone_of(s),
        // "act" asks for what is missing first (a view with everything it needs opens at once).
        action: Some(host_action("act", &(plugin.to_string(), s.name.clone(), args))),
        ..Default::default()
    }
}

/// True if the action is about a player: its first parameter picks one, and
/// has to (an optional one, like "whose balance", defaults to the caller).
pub fn takes_player(spec: &ActionSpec) -> bool {
    spec.params.first().is_some_and(|p| !p.optional && matches!(p.kind.as_str(), kind::PLAYER | kind::PLAYERS | kind::STEAMID))
}

fn online() -> Vec<(i32, String, bool, u64)> {
    with_core(|c| c.players.iter().enumerate().filter_map(|(i, p)| p.as_ref().map(|p| (i as i32, p.name.clone(), p.bot, p.steamid))).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// The trail
// ---------------------------------------------------------------------------

fn top(slot: i32) -> (Home, usize) {
    with(|s| s.trail.get(&slot).and_then(|t| t.last().cloned())).unwrap_or((Home::Hub, 0))
}

/// Goes to a page: onto the trail (unless it is already the current one), then draws it.
fn goto(slot: i32, home: Home) {
    with(|s| {
        s.forms.remove(&slot);
        let t = s.trail.entry(slot).or_default();
        match t.last_mut() {
            Some((h, page)) if *h == home => *page = 0,
            _ => t.push((home, 0)),
        }
    });
    show(slot);
}

/// Draws the current page of the trail.
fn show(slot: i32) {
    let (home, page) = top(slot);
    match home {
        Home::Hub => crate::hub::open(slot, None, None),
        Home::Closed => ui::close_host_window(slot),
        Home::Commands => draw_commands(slot, page),
        Home::Plugin { plugin } => draw_plugin(slot, &plugin, page),
        Home::Group { plugin, group } => draw_group(slot, &plugin, &group, page),
        Home::View { plugin, action, args } => draw_view(slot, &plugin, &action, args, page),
        Home::Players => draw_players(slot, page),
        Home::Player { target } => draw_player(slot, target, page),
    }
}

/// The hub was drawn: the trail starts there.
pub fn at_hub(slot: i32) {
    with(|s| {
        s.forms.remove(&slot);
        s.trail.insert(slot, vec![(Home::Hub, 0)]);
    });
}

/// True if the player is looking at the hub itself (no page, no form).
pub fn is_at_hub(slot: i32) -> bool {
    with(|s| !s.forms.contains_key(&slot) && s.trail.get(&slot).and_then(|t| t.last()).is_none_or(|(h, _)| *h == Home::Hub))
}

/// Forget a player's pages (disconnect, map change, window closed).
pub fn reset(slot: i32) {
    with(|s| {
        s.forms.remove(&slot);
        s.trail.remove(&slot);
    });
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

/// A plugin's group of actions as a list (what a group tile opens).
pub fn open_group(slot: i32, plugin: &str, group: &str) {
    goto(slot, Home::Group { plugin: plugin.into(), group: group.into() });
}

fn draw_group(slot: i32, plugin: &str, group: &str, page: usize) {
    let specs: Vec<ActionSpec> = actions::visible(plugin, slot, "ui").into_iter().filter(|s| s.group == group).collect();
    let name = plugin_name(plugin);
    let label = specs.first().map(title_of).unwrap_or_else(|| actions::group_label(group));
    let mut w = frame(&label, crumb(&[&name, &label]));
    let (rows, page, pages) = paged(&specs, page, ROWS_PER_PAGE);
    w.rows = rows.iter().map(|s| action_row(plugin, s, Vec::new())).collect();
    if specs.is_empty() {
        w.text = "Nothing here for you.".into();
    }
    w.pager = pager(page, pages);
    w.footer = "Every action here is also a chat and console command.".into();
    ui::show_host_window(slot, w);
}

/// Every plugin with something this player may run.
fn draw_commands(slot: i32, page: usize) {
    let mut w = frame("Commands", crumb(&["Commands"]));
    let plugins: Vec<(String, usize)> =
        actions::plugin_keys().into_iter().map(|k| (k.clone(), actions::visible(&k, slot, "ui").len())).filter(|(_, n)| *n > 0).collect();
    let (rows, page, pages) = paged(&plugins, page, ROWS_PER_PAGE);
    for (key, n) in rows {
        w.rows.push(Row { title: plugin_name(key), sub: count(*n), icon: "i-info".into(), action: Some(host_action("plugin", key)), ..Default::default() });
    }
    if plugins.is_empty() {
        w.text = "Nothing here for you.".into();
    }
    w.pager = pager(page, pages);
    w.footer = "Everything here is also a chat and console command.".into();
    ui::show_host_window(slot, w);
}

/// One plugin's groups, then its ungrouped actions.
fn draw_plugin(slot: i32, plugin: &str, page: usize) {
    let specs = actions::visible(plugin, slot, "ui");
    let name = plugin_name(plugin);
    let mut w = frame(&name, crumb(&["Commands", &name]));
    let mut all: Vec<Row> = Vec::new();
    let mut groups: Vec<&str> = Vec::new();
    for s in specs.iter().filter(|s| !s.group.is_empty()) {
        if !groups.contains(&s.group.as_str()) {
            groups.push(&s.group);
            let n = specs.iter().filter(|x| x.group == s.group).count();
            all.push(Row { title: title_of(s), sub: count(n), icon: s.image.clone(), action: Some(host_action("group", &(plugin.to_string(), s.group.clone()))), ..Default::default() });
        }
    }
    all.extend(specs.iter().filter(|s| s.group.is_empty()).map(|s| action_row(plugin, s, Vec::new())));
    let (rows, page, pages) = paged(&all, page, ROWS_PER_PAGE);
    w.rows = rows.to_vec();
    if all.is_empty() {
        w.text = "Nothing here for you.".into();
    }
    w.pager = pager(page, pages);
    ui::show_host_window(slot, w);
}

/// Who is on the server: pick one to see what you can do to them.
fn draw_players(slot: i32, page: usize) {
    let mut w = frame("Players", crumb(&["Players"]));
    let players = online();
    let (rows, page, pages) = paged(&players, page, ROWS_PER_PAGE);
    for (i, name, bot, sid) in rows {
        w.rows.push(Row {
            title: name.clone(),
            sub: if *bot { "bot".into() } else { sid.to_string() },
            meta: format!("#{i}"),
            icon: "i-player".into(),
            action: Some(host_action("player", i)),
            ..Default::default()
        });
    }
    w.pager = pager(page, pages);
    ui::show_host_window(slot, w);
}

/// Everything the viewer may do to one player, from every plugin.
fn draw_player(slot: i32, target: i32, page: usize) {
    let Some((_, name, bot, sid)) = online().into_iter().find(|(i, ..)| *i == target) else {
        let mut w = frame("Players", crumb(&["Players"]));
        w.text = "They left the server.".into();
        return ui::show_host_window(slot, w);
    };
    let mut w = frame(&name, crumb(&["Players", &name]));
    let mut all: Vec<Row> = Vec::new();
    for plugin in actions::plugin_keys() {
        for s in actions::visible(&plugin, slot, "ui").iter().filter(|s| takes_player(s)) {
            let by_steamid = s.params[0].kind == kind::STEAMID;
            // Bots have no SteamID to ban or look up.
            if by_steamid && bot {
                continue;
            }
            let arg = if by_steamid { sid.to_string() } else { format!("#{target}") };
            let mut row = action_row(&plugin, s, vec![arg]);
            row.meta = String::new();
            all.push(row);
        }
    }
    let (rows, page, pages) = paged(&all, page, ROWS_PER_PAGE);
    w.rows = rows.to_vec();
    if all.is_empty() {
        w.text = "Nothing you can do to this player.".into();
    }
    w.pager = pager(page, pages);
    w.footer = if bot { "bot".into() } else { sid.to_string() };
    ui::show_host_window(slot, w);
}

/// Runs a view and shows its rows.
pub fn open_view(slot: i32, plugin: &str, action: &str, args: Vec<String>) {
    goto(slot, Home::View { plugin: plugin.into(), action: action.into(), args });
}

fn draw_view(slot: i32, plugin: &str, action: &str, args: Vec<String>, page: usize) {
    let out = actions::run(plugin, action, args, slot, "ui");
    let Some(spec) = actions::spec(plugin, action, slot) else { return };
    let view = out.view.clone().unwrap_or_default();
    let title = if view.title.is_empty() { spec.title.clone() } else { view.title.clone() };
    let name = plugin_name(plugin);
    let group = title_of(&spec);
    let mut w = frame(&title, crumb(&[&name, &group, &spec.title]));
    draw_rows(&mut w, plugin, &view, page);
    if !out.message.is_empty() {
        let msg = strip_colors(&out.message);
        w.text = if w.text.is_empty() { msg } else { format!("{msg}\n\n{}", w.text) };
    }
    w.footer = chat_usage(&spec);
    ui::show_host_window(slot, w);
}

fn draw_rows(w: &mut Window, plugin: &str, view: &View, page: usize) {
    w.text = view.text.clone();
    let (rows, page, pages) = paged(&view.rows, page, ROWS_PER_PAGE);
    for r in rows {
        let link = |l: &csrs_abi::actions::RowLink| host_action("act", &(plugin.to_string(), l.action.clone(), l.args.clone()));
        w.rows.push(Row {
            title: r.title.clone(),
            sub: r.sub.clone(),
            meta: r.meta.clone(),
            icon: r.image.clone(),
            tone: r.tone.clone(),
            action: r.open.as_ref().map(link),
            actions: r.links.iter().take(ROW_ACTIONS).map(|l| RowAction { label: l.label.clone(), style: l.style.clone(), action: Some(link(l)) }).collect(),
            ..Default::default()
        });
    }
    if view.rows.is_empty() {
        let empty = if view.empty.is_empty() { "Nothing to show.".to_string() } else { view.empty.clone() };
        w.text = if w.text.is_empty() { empty } else { format!("{}\n\n{empty}", w.text) };
    }
    w.pager = pager(page, pages);
}

// ---------------------------------------------------------------------------
// Forms
// ---------------------------------------------------------------------------

/// Starts running an action from the UI with some arguments already filled in.
/// When it is done the player is back on the page they started it from.
pub fn start(slot: i32, plugin: &str, action: &str, args: Vec<String>) {
    let Some(spec) = actions::spec(plugin, action, slot) else { return };
    if !actions::allowed(slot, &spec) || spec.hidden_on("ui") {
        ui::host_toast(slot, &spec.title, "You don't have access to this.", "bad");
        return;
    }
    // A view runs at once unless required parameters are missing.
    let required = spec.params.iter().filter(|p| !p.optional).count();
    if spec.is_view() && args.len() >= required {
        return open_view(slot, plugin, action, args);
    }
    let shown = args.iter().map(|a| display(slot, a)).collect();
    let fixed = args.len();
    with(|s| {
        s.forms.insert(slot, Form { plugin: plugin.into(), spec, args, shown, fixed, page: 0, typing: false });
    });
    step(slot);
}

/// A command typed without its arguments: the form on its own, closing when done.
pub fn start_from_command(slot: i32, plugin: &str, action: &str, args: Vec<String>) {
    with(|s| {
        s.forms.remove(&slot);
        s.trail.insert(slot, vec![(Home::Closed, 0)]);
    });
    start(slot, plugin, action, args);
}

/// A value as people read it (`#3` -> the player's name).
fn display(slot: i32, value: &str) -> String {
    let _ = slot;
    if let Some(n) = value.strip_prefix('#').and_then(|s| s.parse::<usize>().ok()) {
        return with_core(|c| c.players.get(n).and_then(|p| p.as_ref().map(|p| p.name.clone()))).flatten().unwrap_or_else(|| value.to_string());
    }
    value.to_string()
}

/// Draws the page for the next missing argument, or confirms / runs.
fn step(slot: i32) {
    let Some((plugin, spec, idx, page, shown)) = with(|s| s.forms.get(&slot).map(|f| (f.plugin.clone(), f.spec.clone(), f.args.len(), f.page, f.shown.clone()))) else {
        return;
    };
    let name = plugin_name(&plugin);
    let group = title_of(&spec);
    let crumbs = crumb(&[&name, &group, &spec.title]);
    let Some(p) = spec.params.get(idx) else {
        if !spec.confirm.is_empty() {
            let mut w = frame(&spec.title, crumbs);
            w.text = actions::fill(&spec.confirm, &spec, &shown);
            let ok = Cell { label: "Confirm".into(), style: if spec.danger { "danger".into() } else { String::new() }, action: Some(host_action("confirm", &())), ..Default::default() };
            let no = Cell { label: "Cancel".into(), action: Some(host_action("cancel", &())), ..Default::default() };
            w.grid.push(GridRow { title: String::new(), cells: vec![ok, no] });
            w.footer = chat_usage(&spec);
            ui::show_host_window(slot, w);
            return;
        }
        return run(slot);
    };
    let mut w = frame(&spec.title, crumbs);
    w.text = if p.description.is_empty() { p.title.clone() } else { format!("{} — {}", p.title, p.description) };
    w.footer = chat_usage(&spec);
    let pick = |value: &str, label: &str| host_action("pick", &(value.to_string(), label.to_string()));
    let skip = p.optional.then(|| Cell { label: "Skip".into(), action: Some(host_action("skip", &())), ..Default::default() });
    match p.kind.as_str() {
        kind::PLAYER | kind::PLAYERS | kind::STEAMID => {
            let players = with_core(|c| {
                c.players.iter().enumerate().filter_map(|(i, p)| p.as_ref().map(|p| (i, p.name.clone(), p.bot, p.steamid))).collect::<Vec<_>>()
            })
            .unwrap_or_default();
            let players: Vec<_> = players.into_iter().filter(|(_, _, bot, _)| p.kind != kind::STEAMID || !bot).collect();
            if p.kind == kind::PLAYERS {
                for (v, l) in [("@all", "Everyone"), ("@ct", "CT"), ("@t", "T"), ("@humans", "Humans"), ("@bots", "Bots")] {
                    w.chips.push(Tab { label: l.into(), active: false, action: Some(pick(v, l)) });
                }
            }
            let (rows, page, pages) = paged(&players, page, ROWS_PER_PAGE);
            for (i, n, bot, sid) in rows {
                let value = if p.kind == kind::STEAMID { sid.to_string() } else { format!("#{i}") };
                w.rows.push(Row {
                    title: n.clone(),
                    sub: if *bot { "bot".into() } else { sid.to_string() },
                    meta: format!("#{i}"),
                    icon: "i-player".into(),
                    action: Some(pick(&value, n)),
                    ..Default::default()
                });
            }
            if players.is_empty() {
                w.text = format!("{}: nobody is on the server.", p.title);
            }
            w.pager = pager(page, pages);
            let mut cells = Vec::new();
            if p.kind == kind::STEAMID {
                cells.push(Cell { label: "Type a SteamID in chat".into(), action: Some(host_action("type", &())), ..Default::default() });
            }
            cells.extend(skip);
            if !cells.is_empty() {
                w.grid.push(GridRow { title: String::new(), cells });
            }
        }
        kind::BOOL => {
            let mut cells = vec![
                Cell { label: "Yes".into(), action: Some(pick("yes", "Yes")), ..Default::default() },
                Cell { label: "No".into(), action: Some(pick("no", "No")), ..Default::default() },
            ];
            cells.extend(skip);
            w.grid.push(GridRow { title: String::new(), cells });
        }
        _ => {
            let list: &[csrs_abi::actions::Choice] = if !p.choices.is_empty() { &p.choices } else { &p.presets };
            let label = |c: &csrs_abi::actions::Choice| if c.label.is_empty() { c.value.clone() } else { c.label.clone() };
            if list.iter().any(|c| !c.image.is_empty()) {
                let (tiles, page, pages) = paged(list, page, TILES);
                for c in tiles {
                    w.tiles.push(Tile { title: label(c), image: c.image.clone(), action: Some(pick(&c.value, &label(c))), ..Default::default() });
                }
                w.pager = pager(page, pages);
            } else {
                let (cells, page, pages) = paged(list, page, GRID_ROWS.saturating_sub(1) * GRID_COLS);
                for chunk in cells.chunks(GRID_COLS) {
                    w.grid.push(GridRow { title: String::new(), cells: chunk.iter().map(|c| Cell { label: label(c), action: Some(pick(&c.value, &label(c))), ..Default::default() }).collect() });
                }
                w.pager = pager(page, pages);
            }
            let mut cells = Vec::new();
            if p.choices.is_empty() {
                cells.push(Cell { label: "Type in chat".into(), action: Some(host_action("type", &())), ..Default::default() });
            }
            cells.extend(skip);
            if !cells.is_empty() {
                w.grid.push(GridRow { title: String::new(), cells });
            }
            if list.is_empty() {
                w.text = format!("{}: type it in chat.", p.title);
            }
        }
    }
    ui::show_host_window(slot, w);
}

fn run(slot: i32) {
    let Some(f) = with(|s| s.forms.remove(&slot)) else { return };
    if f.spec.is_view() {
        let args: Vec<String> = f.args.iter().map(|a| if a == "-" { String::new() } else { a.clone() }).collect();
        return open_view(slot, &f.plugin, &f.spec.name, args);
    }
    let out = actions::run(&f.plugin, &f.spec.name, f.args.clone(), slot, "ui");
    show_outcome(slot, &f.plugin, &f.spec, &out);
}

fn show_outcome(slot: i32, plugin: &str, spec: &ActionSpec, out: &Outcome) {
    if let Some(view) = &out.view {
        let mut w = frame(&spec.title, crumb(&[&plugin_name(plugin), &title_of(spec), &spec.title]));
        draw_rows(&mut w, plugin, view, 0);
        ui::show_host_window(slot, w);
        return;
    }
    let msg = if out.message.is_empty() { if out.ok { "Done.".into() } else { "Failed.".into() } } else { strip_colors(&out.message) };
    ui::host_toast(slot, &spec.title, &msg, if out.ok { "good" } else { "bad" });
    if out.ok && (out.close || spec.close) {
        ui::close_host_window(slot);
        reset(slot);
        return;
    }
    show(slot);
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// `@csrs:` actions of the generated UI. Returns false for names it doesn't know.
pub fn click(slot: i32, name: &str, payload: &[u8]) -> bool {
    match name {
        "commands" => goto(slot, Home::Commands),
        "plugin" => {
            if let Ok(plugin) = rmp_serde::from_slice::<String>(payload) {
                goto(slot, Home::Plugin { plugin });
            }
        }
        "players" => goto(slot, Home::Players),
        "player" => {
            if let Ok(target) = rmp_serde::from_slice::<i32>(payload) {
                goto(slot, Home::Player { target });
            }
        }
        "group" => {
            if let Ok((plugin, group)) = rmp_serde::from_slice::<(String, String)>(payload) {
                open_group(slot, &plugin, &group);
            }
        }
        "act" => {
            if let Ok((plugin, action, args)) = rmp_serde::from_slice::<(String, String, Vec<String>)>(payload) {
                start(slot, &plugin, &action, args);
            }
        }
        "view" => {
            if let Ok((plugin, action, args)) = rmp_serde::from_slice::<(String, String, Vec<String>)>(payload) {
                open_view(slot, &plugin, &action, args);
            }
        }
        "pick" => {
            if let Ok((value, label)) = rmp_serde::from_slice::<(String, String)>(payload) {
                push(slot, value, label);
            }
        }
        "skip" => push(slot, "-".into(), String::new()),
        "type" => {
            let ok = with(|s| s.forms.get_mut(&slot).map(|f| f.typing = true).is_some());
            if ok {
                let title = with(|s| s.forms.get(&slot).and_then(|f| f.spec.params.get(f.args.len()).map(|p| p.title.clone()))).unwrap_or_default();
                ui::host_toast(slot, "Type it in chat", &format!("Your next chat message is used as {title}."), "info");
                ui::close_host_window(slot);
            }
        }
        "confirm" => run(slot),
        "cancel" => {
            with(|s| s.forms.remove(&slot));
            show(slot);
        }
        "fpage" => {
            let Ok(page) = rmp_serde::from_slice::<usize>(payload) else { return true };
            let in_form = with(|s| s.forms.get_mut(&slot).map(|f| f.page = page).is_some());
            if in_form {
                step(slot);
            } else {
                with(|s| {
                    if let Some((_, p)) = s.trail.get_mut(&slot).and_then(|t| t.last_mut()) {
                        *p = page;
                    }
                });
                show(slot);
            }
        }
        "back" => back(slot),
        _ => return false,
    }
    true
}

fn push(slot: i32, value: String, label: String) {
    let shown = if label.is_empty() { display(slot, &value) } else { label };
    let ok = with(|s| {
        s.forms.get_mut(&slot).map(|f| {
            f.args.push(value);
            f.shown.push(shown);
            f.page = 0;
            f.typing = false;
        })
    });
    if ok.is_some() {
        step(slot);
    }
}

/// Back: one parameter back (not past the ones filled in for you), else the page before.
fn back(slot: i32) {
    let in_form = with(|s| match s.forms.get_mut(&slot) {
        Some(f) if f.args.len() > f.fixed => {
            f.args.pop();
            f.shown.pop();
            f.page = 0;
            Some(true)
        }
        Some(_) => {
            s.forms.remove(&slot);
            Some(false)
        }
        None => None,
    });
    match in_form {
        Some(true) => step(slot),
        // Out of the form: the page it was started from.
        Some(false) => show(slot),
        None => {
            with(|s| {
                if let Some(t) = s.trail.get_mut(&slot) {
                    t.pop();
                }
            });
            show(slot);
        }
    }
}

/// A chat message from `slot`. True if it was the value a form waited for.
pub fn chat(slot: i32, text: &str) -> bool {
    let waiting = with(|s| s.forms.get(&slot).is_some_and(|f| f.typing));
    if !waiting {
        return false;
    }
    let text = text.trim().trim_matches('"').trim().to_string();
    if text.is_empty() || text.eq_ignore_ascii_case("cancel") {
        with(|s| s.forms.remove(&slot));
        ui::host_toast(slot, "Cancelled", "", "muted");
        return true;
    }
    push(slot, text.clone(), text);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging() {
        let v: Vec<u32> = (0..23).collect();
        assert_eq!(paged(&v, 0, 10).0.len(), 10);
        assert_eq!(paged(&v, 5, 10), (&v[20..23], 2, 3));
        assert_eq!(crumb(&["Admin", "", "Kick"]), "Menu › Admin › Kick");
    }

    #[test]
    fn player_actions() {
        use csrs_abi::actions::ParamSpec;
        let spec = |kind: &str, optional: bool| ActionSpec { params: vec![ParamSpec { kind: kind.into(), optional, ..Default::default() }], ..Default::default() };
        assert!(takes_player(&spec(kind::PLAYERS, false)) && takes_player(&spec(kind::STEAMID, false)));
        // "Whose balance" defaults to the caller: not something you do to a player.
        assert!(!takes_player(&spec(kind::STEAMID, true)));
        assert!(!takes_player(&spec(kind::TEXT, false)) && !takes_player(&ActionSpec::default()));
    }
}

/// Removes `{green}`-style chat colour tags (messages written for chat).
pub fn strip_colors(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        out += &rest[..i];
        match rest[i..].find('}') {
            Some(j) if rest[i + 1..i + j].chars().all(|c| c.is_ascii_alphabetic() || c == '_') && j > 1 => rest = &rest[i + j + 1..],
            _ => {
                out.push('{');
                rest = &rest[i + 1..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod strip_tests {
    #[test]
    fn strips_tags_only() {
        assert_eq!(super::strip_colors("{green}Kicked{default} bob {x"), "Kicked bob {x");
        assert_eq!(super::strip_colors("a {1} b"), "a {1} b");
    }
}
