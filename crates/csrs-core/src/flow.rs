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

use csrs_abi::actions::{kind, target, ActionSpec, ModeMap, Outcome, View, SKIPPED_ARG, SURFACE_UI};
use csrs_abi::ui::*;

use crate::actions::{self, chat_usage, Gate};
use crate::hub::{self, show_page, HostAction};
use crate::lang::{self, Lang};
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

impl Home {
    /// The plugin the page is about.
    fn plugin(&self) -> Option<&str> {
        match self {
            Home::Plugin { plugin } | Home::Group { plugin, .. } | Home::View { plugin, .. } => Some(plugin),
            _ => None,
        }
    }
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
    /// The one-screen part of the form: what is chosen so far for each of the
    /// remaining parameters (value, what people read). Empty while parameters
    /// are still asked one page at a time.
    picks: Vec<Option<(String, String)>>,
    /// Which of `picks` the chat message is for.
    typing_for: Option<usize>,
    /// Who each `#slot` argument was when it was chosen: the slot's
    /// [`PlayerInfo::connection`](crate::state::PlayerInfo::connection) then (0: nobody).
    bound: HashMap<i32, u64>,
    /// A game mode's map: None = not asked yet, Some(None) = the running one.
    map: Option<Option<ModeMap>>,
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

fn crumb(l: &Lang, parts: &[&str]) -> String {
    let mut v = vec![l.t("menu")];
    v.extend(parts.iter().filter(|p| !p.is_empty()).map(|p| p.to_string()));
    v.join(" › ")
}

/// A spec's group name as shown (translated by the plugin, else derived).
fn title_of(spec: &ActionSpec) -> String {
    if spec.group.is_empty() {
        String::new()
    } else if spec.group_title.is_empty() {
        csrs_abi::actions::label(&spec.group)
    } else {
        spec.group_title.clone()
    }
}

fn frame(title: &str, subtitle: String) -> Window {
    hub::frame(title.into(), subtitle, Some(HostAction::Back))
}

/// The style of the button that runs it.
fn run_style(spec: &ActionSpec) -> &'static str {
    if spec.danger { STYLE_DANGER } else { STYLE_PRIMARY }
}

fn tone_of(spec: &ActionSpec) -> String {
    if spec.danger { "bad".into() } else { String::new() }
}

/// Pages a list: (rows of `page`, page, pages).
fn paged<T>(v: &[T], page: usize, per: usize) -> (&[T], usize, usize) {
    let pages = v.len().div_ceil(per).max(1);
    let page = page.min(pages - 1);
    let start = (page * per).min(v.len());
    (&v[start..(start + per).min(v.len())], page, pages)
}

fn pager(page: usize, pages: usize) -> Option<Pager> {
    hub::pager(page, pages, HostAction::FormPage)
}

/// An action as a row: title, summary and the chat command that does the same.
fn action_row(plugin: &str, s: &ActionSpec, args: Vec<String>) -> Row {
    Row {
        title: s.title.clone(),
        sub: s.summary.clone(),
        meta: chat_usage(s),
        icon: s.image.clone(),
        tone: tone_of(s),
        // `Act` asks for what is missing first (a view with everything it needs opens at once).
        action: Some(HostAction::Act { plugin: plugin.into(), action: s.name.clone(), args }.action()),
        ..Default::default()
    }
}

/// Who is on the server: (slot, name, bot, SteamID).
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

fn show(slot: i32) {
    let (home, page) = top(slot);
    match home {
        Home::Hub => hub::open(slot, None, None),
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

/// Forget a player's pages (they left, or closed the menu).
pub fn forget_slot(slot: i32) {
    with(|s| {
        s.forms.remove(&slot);
        s.trail.remove(&slot);
    });
}

/// New map: every window is gone, and with it everyone's pages.
pub fn on_map_start() {
    with(|s| *s = State::default());
}

/// A plugin was unloaded for good: its forms and pages end.
pub fn forget_plugin(plugin: &str) {
    with(|s| {
        s.forms.retain(|_, f| f.plugin != plugin);
        for t in s.trail.values_mut() {
            t.retain(|(h, _)| h.plugin() != Some(plugin));
        }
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
    let specs: Vec<ActionSpec> = actions::visible(plugin, slot, SURFACE_UI).into_iter().filter(|s| s.group == group).collect();
    let l = lang::of(slot);
    let name = plugin_name(plugin);
    let label = specs.first().map(title_of).unwrap_or_else(|| csrs_abi::actions::label(group));
    let mut w = frame(&label, crumb(&l, &[&name, &label]));
    let (rows, page, pages) = paged(&specs, page, ROWS_PER_PAGE);
    w.rows = rows.iter().map(|s| action_row(plugin, s, Vec::new())).collect();
    if specs.is_empty() {
        w.text = l.t("nothing");
    }
    w.pager = pager(page, pages);
    w.footer = l.t("also_commands");
    show_page(slot, w);
}

/// Every plugin with something this player may run.
fn draw_commands(slot: i32, page: usize) {
    let l = lang::of(slot);
    let title = l.t("commands");
    let mut w = frame(&title, crumb(&l, &[&title]));
    let plugins: Vec<(String, usize)> =
        actions::plugin_keys().into_iter().map(|k| (k.clone(), actions::visible(&k, slot, SURFACE_UI).len())).filter(|(_, n)| *n > 0).collect();
    let (rows, page, pages) = paged(&plugins, page, ROWS_PER_PAGE);
    for (key, n) in rows {
        w.rows.push(Row { title: plugin_name(key), sub: l.count(*n), icon: "i-info".into(), action: Some(HostAction::Plugin(key.clone()).action()), ..Default::default() });
    }
    if plugins.is_empty() {
        w.text = l.t("nothing");
    }
    w.pager = pager(page, pages);
    w.footer = l.t("also_commands");
    show_page(slot, w);
}

/// One plugin's groups, then its ungrouped actions.
fn draw_plugin(slot: i32, plugin: &str, page: usize) {
    let specs = actions::visible(plugin, slot, SURFACE_UI);
    let l = lang::of(slot);
    let name = plugin_name(plugin);
    let mut w = frame(&name, crumb(&l, &[&l.t("commands"), &name]));
    let mut all: Vec<Row> = Vec::new();
    let mut groups: Vec<&str> = Vec::new();
    for s in specs.iter().filter(|s| !s.group.is_empty()) {
        if !groups.contains(&s.group.as_str()) {
            groups.push(&s.group);
            let n = specs.iter().filter(|x| x.group == s.group).count();
            all.push(Row { title: title_of(s), sub: l.count(n), icon: s.image.clone(), action: Some(HostAction::Group { plugin: plugin.into(), group: s.group.clone() }.action()), ..Default::default() });
        }
    }
    all.extend(specs.iter().filter(|s| s.group.is_empty()).map(|s| action_row(plugin, s, Vec::new())));
    let (rows, page, pages) = paged(&all, page, ROWS_PER_PAGE);
    w.rows = rows.to_vec();
    if all.is_empty() {
        w.text = l.t("nothing");
    }
    w.pager = pager(page, pages);
    show_page(slot, w);
}

/// Who is on the server: pick one to see what you can do to them.
fn draw_players(slot: i32, page: usize) {
    let l = lang::of(slot);
    let title = l.t("players");
    let mut w = frame(&title, crumb(&l, &[&title]));
    let players = online();
    let (rows, page, pages) = paged(&players, page, ROWS_PER_PAGE);
    for (i, name, bot, sid) in rows {
        w.rows.push(Row {
            title: name.clone(),
            sub: if *bot { l.t("bot") } else { sid.to_string() },
            meta: target::slot(i),
            icon: "i-player".into(),
            action: Some(HostAction::Player(*i).action()),
            ..Default::default()
        });
    }
    w.pager = pager(page, pages);
    show_page(slot, w);
}

/// Everything the viewer may do to one player, from every plugin.
fn draw_player(slot: i32, target: i32, page: usize) {
    let l = lang::of(slot);
    let players = l.t("players");
    let Some((_, name, bot, sid)) = online().into_iter().find(|(i, ..)| *i == target) else {
        let mut w = frame(&players, crumb(&l, &[&players]));
        w.text = l.t("left");
        return show_page(slot, w);
    };
    let mut w = frame(&name, crumb(&l, &[&players, &name]));
    let mut all: Vec<Row> = Vec::new();
    for plugin in actions::plugin_keys() {
        for s in actions::visible(&plugin, slot, SURFACE_UI).iter().filter(|s| s.takes_player()) {
            let by_steamid = s.params[0].kind == kind::STEAMID;
            // Bots have no SteamID to ban or look up.
            if by_steamid && bot {
                continue;
            }
            let arg = if by_steamid { sid.to_string() } else { csrs_abi::actions::target::slot(target) };
            let mut row = action_row(&plugin, s, vec![arg]);
            row.meta = String::new();
            all.push(row);
        }
    }
    let (rows, page, pages) = paged(&all, page, ROWS_PER_PAGE);
    w.rows = rows.to_vec();
    if all.is_empty() {
        w.text = l.t("nothing_player");
    }
    w.pager = pager(page, pages);
    w.footer = if bot { l.t("bot") } else { sid.to_string() };
    show_page(slot, w);
}

/// Runs a view and shows its rows.
pub fn open_view(slot: i32, plugin: &str, action: &str, args: Vec<String>) {
    goto(slot, Home::View { plugin: plugin.into(), action: action.into(), args });
}

fn draw_view(slot: i32, plugin: &str, action: &str, args: Vec<String>, page: usize) {
    let out = actions::run(plugin, action, args, slot, SURFACE_UI);
    let Some(spec) = actions::spec(plugin, action, slot) else { return };
    let view = out.view.clone().unwrap_or_default();
    let title = if view.title.is_empty() { spec.title.clone() } else { view.title.clone() };
    let l = lang::of(slot);
    let name = plugin_name(plugin);
    let group = title_of(&spec);
    let mut w = frame(&title, crumb(&l, &[&name, &group, &spec.title]));
    draw_body(&mut w, &l, plugin, &view, page);
    if !out.message.is_empty() {
        let msg = csrs_abi::colors::strip(&out.message);
        w.text = if w.text.is_empty() { msg } else { format!("{msg}\n\n{}", w.text) };
    }
    w.footer = chat_usage(&spec);
    show_page(slot, w);
}

fn draw_body(w: &mut Window, l: &Lang, plugin: &str, view: &View, page: usize) {
    w.look = view.look.clone();
    if view.blocks.is_empty() { draw_rows(w, l, plugin, view, page) } else { draw_blocks(w, plugin, view, page) }
}

/// A view with a layout of its own: its pinned rows on every page, then a page of the rest.
fn draw_blocks(w: &mut Window, plugin: &str, view: &View, page: usize) {
    w.text = view.text.clone();
    let (pinned, rest) = view.blocks.split_at(view.pinned.min(view.blocks.len()).min(BLOCK_ROWS - 1));
    let (rows, page, pages) = paged(rest, page, BLOCK_ROWS - pinned.len());
    w.blocks = pinned.iter().chain(rows).cloned().collect();
    for b in w.blocks.iter_mut().flat_map(|r| &mut r.blocks) {
        b.action = b.action.take().and_then(|a| hub::on_page(plugin, a));
    }
    let link = |l: &csrs_abi::actions::RowLink| HostAction::Act { plugin: plugin.into(), action: l.action.clone(), args: l.args.clone() }.action();
    let own = view.pager.as_ref().map(|p| Pager { label: p.label.clone(), prev: p.prev.as_ref().map(link), next: p.next.as_ref().map(link) });
    w.pager = match (pager(page, pages), own) {
        // A page of the view's own list that takes several here: past its first and last, the list goes on.
        (Some(here), Some(own)) => Some(Pager { label: format!("{} ({})", own.label, here.label), prev: here.prev.or(own.prev), next: here.next.or(own.next) }),
        (here, own) => here.or(own),
    };
}

fn draw_rows(w: &mut Window, l: &Lang, plugin: &str, view: &View, page: usize) {
    w.text = view.text.clone();
    let (rows, page, pages) = paged(&view.rows, page, ROWS_PER_PAGE);
    for r in rows {
        let link = |l: &csrs_abi::actions::RowLink| HostAction::Act { plugin: plugin.into(), action: l.action.clone(), args: l.args.clone() }.action();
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
        let empty = if view.empty.is_empty() { l.t("nothing_to_show") } else { view.empty.clone() };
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
    if !actions::allowed(plugin, slot, &spec) || spec.hidden_on(SURFACE_UI) {
        ui::host_toast(slot, &spec.title, &lang::of(slot).t("no_access"), "bad");
        return;
    }
    // A view runs at once unless required parameters are missing.
    let required = spec.params.iter().filter(|p| !p.optional).count();
    if spec.is_view() && args.len() >= required {
        return open_view(slot, plugin, action, args);
    }
    let shown = args.iter().map(|a| display(a)).collect();
    let fixed = args.len();
    let bound = bindings(&args);
    with(|s| {
        s.forms.insert(slot, Form { plugin: plugin.into(), spec, args, shown, fixed, page: 0, typing: false, picks: Vec::new(), typing_for: None, bound, map: None });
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
fn display(value: &str) -> String {
    if let Some(n) = target::parse_slot(value).and_then(|n| usize::try_from(n).ok()) {
        return with_core(|c| c.players.get(n).and_then(|p| p.as_ref().map(|p| p.name.clone()))).flatten().unwrap_or_else(|| value.to_string());
    }
    value.to_string()
}

/// The connection in `slot` now (0: nobody).
fn connection_in(slot: i32) -> u64 {
    with_core(|c| c.player(slot).map(|p| p.connection)).flatten().unwrap_or(0)
}

/// Who the `#slot` arguments among `args` are now.
fn bindings(args: &[String]) -> HashMap<i32, u64> {
    args.iter().filter_map(|a| target::parse_slot(a)).map(|n| (n, connection_in(n))).collect()
}

/// True if every `#slot` argument of the form is still who it was when it
/// was chosen (one chosen on the confirming screen itself is).
fn same_targets(f: &Form) -> bool {
    f.args.iter().filter_map(|a| target::parse_slot(a)).all(|n| f.bound.get(&n).is_none_or(|c| *c == connection_in(n)))
}

/// Forms aimed at the player in `gone` end: who had one, and its title.
fn drop_forms_aimed_at(forms: &mut HashMap<i32, Form>, gone: i32) -> Vec<(i32, String)> {
    let mut dropped = Vec::new();
    forms.retain(|owner, f| {
        let aimed = f.args.iter().any(|a| target::parse_slot(a) == Some(gone));
        if aimed {
            dropped.push((*owner, f.spec.title.clone()));
        }
        !aimed
    });
    dropped
}

/// The player in `gone` left: forms aimed at them end, and whoever had one
/// is told and back on the page they came from.
pub fn target_left(gone: i32) {
    for (owner, title) in with(|s| drop_forms_aimed_at(&mut s.forms, gone)) {
        if owner != gone {
            ui::host_toast(owner, &title, &lang::of(owner).t("left"), "bad");
            show(owner);
        }
    }
}

/// Draws the page for the next missing argument, or confirms / runs.
fn step(slot: i32) {
    let Some((plugin, spec, idx, page, shown)) = with(|s| s.forms.get(&slot).map(|f| (f.plugin.clone(), f.spec.clone(), f.args.len(), f.page, f.shown.clone()))) else {
        return;
    };
    let l = lang::of(slot);
    let name = plugin_name(&plugin);
    let group = title_of(&spec);
    let crumbs = crumb(&l, &[&name, &group, &spec.title]);
    let Some(p) = spec.params.get(idx) else {
        if map_page(slot, &plugin, &spec, page) {
            return;
        }
        // Another game mode is running: this page asks instead of the confirmation.
        if replace_page(slot, &plugin, &spec) {
            return;
        }
        if !spec.confirm.is_empty() {
            let mut w = frame(&spec.title, crumbs);
            w.text = actions::fill(&spec.confirm, &spec, &shown);
            let ok = Cell { label: spec.title.clone(), style: run_style(&spec).into(), action: Some(HostAction::Confirm.action()), ..Default::default() };
            let no = Cell { label: l.t("cancel"), action: Some(HostAction::Cancel.action()), ..Default::default() };
            w.grid.push(GridRow { title: String::new(), cells: vec![ok, no], style: GRID_DUO.into() });
            w.footer = chat_usage(&spec);
            show_page(slot, w);
            return;
        }
        return run(slot);
    };
    // Everything that is left fits on one screen: choose it all there, then run.
    let rest = &spec.params[idx..];
    if (rest.len() >= 2 || !spec.confirm.is_empty()) && rest.iter().all(inline) && rest.iter().map(|p| option_count(p).div_ceil(GRID_COLS).max(1)).sum::<usize>() < GRID_ROWS {
        return draw_inline(slot, &l, &spec, idx, crumbs, &shown);
    }
    let mut w = frame(&spec.title, crumbs);
    w.text = if p.description.is_empty() { p.title.clone() } else { format!("{} — {}", p.title, p.description) };
    w.footer = chat_usage(&spec);
    let pick = |value: &str, label: &str| HostAction::Pick { value: value.into(), label: label.into() }.action();
    let skip = p.optional.then(|| Cell { label: l.t("skip"), action: Some(HostAction::Skip.action()), ..Default::default() });
    match p.kind.as_str() {
        kind::PLAYER | kind::PLAYERS | kind::STEAMID => {
            let players: Vec<_> = online().into_iter().filter(|(_, _, bot, _)| p.kind != kind::STEAMID || !bot).collect();
            if p.kind == kind::PLAYERS {
                for (v, name) in [(target::ALL, l.t("everyone")), (target::CT, l.t("team_ct")), (target::T, l.t("team_t")), (target::HUMANS, l.t("humans")), (target::BOTS, l.t("bots"))] {
                    w.chips.push(Tab { label: name.clone(), active: false, action: Some(pick(v, &name)) });
                }
            }
            let (rows, page, pages) = paged(&players, page, ROWS_PER_PAGE);
            for (i, n, bot, sid) in rows {
                let value = if p.kind == kind::STEAMID { sid.to_string() } else { target::slot(i) };
                w.rows.push(Row {
                    title: n.clone(),
                    sub: if *bot { l.t("bot") } else { sid.to_string() },
                    meta: target::slot(i),
                    icon: "i-player".into(),
                    action: Some(pick(&value, n)),
                    ..Default::default()
                });
            }
            if players.is_empty() {
                w.text = l.f("nobody", &[("title", &p.title)]);
            }
            w.pager = pager(page, pages);
            let mut cells = Vec::new();
            if p.kind == kind::STEAMID {
                cells.push(Cell { label: l.t("type_steamid"), action: Some(HostAction::Type.action()), ..Default::default() });
            }
            cells.extend(skip);
            if !cells.is_empty() {
                w.grid.push(GridRow { title: String::new(), cells, ..Default::default() });
            }
        }
        kind::BOOL => {
            let mut cells = vec![
                Cell { label: l.t("yes"), action: Some(pick("yes", &l.t("yes"))), ..Default::default() },
                Cell { label: l.t("no"), action: Some(pick("no", &l.t("no"))), ..Default::default() },
            ];
            cells.extend(skip);
            // Just yes and no: two big buttons.
            let style = if cells.len() == 2 { GRID_DUO.into() } else { String::new() };
            w.grid.push(GridRow { title: String::new(), cells, style });
        }
        _ => {
            let list: &[csrs_abi::actions::Choice] = if !p.choices.is_empty() { &p.choices } else { &p.presets };
            let label = |c: &csrs_abi::actions::Choice| if c.label.is_empty() { c.value.clone() } else { c.label.clone() };
            if list.iter().any(|c| !c.image.is_empty()) {
                let (tiles, page, pages) = paged(list, page, TILES);
                for c in tiles {
                    w.tiles.push(Tile { title: label(c), image: c.image.clone(), action: Some(pick(&c.value, &label(c))), ..Default::default() });
                }
                // Weapon pictures read best as cards.
                if tiles.iter().all(|c| c.image.starts_with(PICTURE_WEAPON)) {
                    w.tile_style = TILE_CARDS.into();
                }
                w.pager = pager(page, pages);
            } else {
                let (cells, page, pages) = paged(list, page, GRID_ROWS.saturating_sub(1) * GRID_COLS);
                for chunk in cells.chunks(GRID_COLS) {
                    w.grid.push(GridRow { style: String::new(), title: String::new(), cells: chunk.iter().map(|c| Cell { label: label(c), action: Some(pick(&c.value, &label(c))), ..Default::default() }).collect() });
                }
                w.pager = pager(page, pages);
            }
            let mut cells = Vec::new();
            if p.choices.is_empty() {
                cells.push(Cell { label: l.t("type_chat"), action: Some(HostAction::Type.action()), ..Default::default() });
            }
            cells.extend(skip);
            if !cells.is_empty() {
                w.grid.push(GridRow { title: String::new(), cells, ..Default::default() });
            }
            if list.is_empty() {
                w.text = l.f("type_prompt", &[("title", &p.title)]);
            }
        }
    }
    show_page(slot, w);
}

/// True if a parameter can be chosen with a few buttons (no list, no pictures).
fn inline(p: &csrs_abi::actions::ParamSpec) -> bool {
    match p.kind.as_str() {
        kind::PLAYER | kind::PLAYERS | kind::STEAMID => false,
        _ => {
            let list = if !p.choices.is_empty() { &p.choices } else { &p.presets };
            list.iter().all(|c| c.image.is_empty()) && option_count(p) <= 2 * GRID_COLS
        }
    }
}

/// How many buttons an inline parameter takes.
fn option_count(p: &csrs_abi::actions::ParamSpec) -> usize {
    if p.kind == kind::BOOL {
        2
    } else if !p.choices.is_empty() {
        p.choices.len()
    } else {
        p.presets.len() + 1
    }
}

/// The buttons of an inline parameter: (value, label); an empty value is "type it in chat".
fn options(p: &csrs_abi::actions::ParamSpec, l: &Lang) -> Vec<(String, String)> {
    if p.kind == kind::BOOL {
        return vec![("yes".into(), l.t("yes")), ("no".into(), l.t("no"))];
    }
    let list = if !p.choices.is_empty() { &p.choices } else { &p.presets };
    let mut v: Vec<(String, String)> = list.iter().map(|c| (c.value.clone(), if c.label.is_empty() { c.value.clone() } else { c.label.clone() })).collect();
    // Anything else can be typed, unless only the listed values are accepted.
    if p.choices.is_empty() {
        v.push((String::new(), l.t("type_short")));
    }
    v
}

/// The rest of a form on one screen: a row of buttons per parameter (the chosen
/// one lit), then the button that runs it. Nothing runs until that is pressed.
fn draw_inline(slot: i32, l: &Lang, spec: &ActionSpec, idx: usize, crumbs: String, shown: &[String]) {
    let rest = &spec.params[idx..];
    let picks = with(|s| {
        s.forms.get_mut(&slot).map(|f| {
            if f.picks.len() != rest.len() {
                // Defaults start chosen, so the common case is one click.
                f.picks = rest.iter().map(|p| (!p.default.is_empty()).then(|| (p.default.clone(), p.default.clone()))).collect();
            }
            f.picks.clone()
        })
    })
    .unwrap_or_default();
    let mut w = frame(&spec.title, crumbs);
    let mut all: Vec<String> = shown.to_vec();
    all.extend(picks.iter().map(|p| p.as_ref().map(|(_, l)| l.clone()).unwrap_or_default()));
    w.text = if spec.confirm.is_empty() { shown.join(" · ") } else { actions::fill(&spec.confirm, spec, &all) };
    for (i, p) in rest.iter().enumerate() {
        let chosen = picks.get(i).cloned().flatten();
        let opts = options(p, l);
        // A typed value isn't one of the buttons: show it on the "Type..." one.
        let typed = chosen.as_ref().filter(|(v, _)| !opts.iter().any(|(o, _)| o.eq_ignore_ascii_case(v))).map(|(_, l)| l.clone());
        for (n, chunk) in opts.chunks(GRID_COLS).enumerate() {
            let title = if n > 0 {
                String::new()
            } else if p.optional {
                l.f("optional", &[("title", &p.title)])
            } else {
                p.title.clone()
            };
            let cells = chunk
                .iter()
                .map(|(value, label)| {
                    if value.is_empty() {
                        Cell { label: typed.clone().unwrap_or_else(|| label.clone()), active: typed.is_some(), action: Some(HostAction::FormType(i).action()), ..Default::default() }
                    } else {
                        let active = chosen.as_ref().is_some_and(|(v, _)| v.eq_ignore_ascii_case(value));
                        Cell { label: label.clone(), active, action: Some(HostAction::FormPick { index: i, value: value.clone(), label: label.clone() }.action()), ..Default::default() }
                    }
                })
                .collect();
            w.grid.push(GridRow { title, cells, ..Default::default() });
        }
    }
    let ready = rest.iter().zip(&picks).all(|(p, pick)| p.optional || pick.is_some());
    let go = Cell { label: spec.title.clone(), style: run_style(spec).into(), disabled: !ready, action: Some(HostAction::Confirm.action()), ..Default::default() };
    let no = Cell { label: l.t("cancel"), action: Some(HostAction::Cancel.action()), ..Default::default() };
    // A blank heading sets the buttons that act apart from the choices.
    w.grid.push(GridRow { title: " ".into(), cells: vec![go, no], style: GRID_DUO.into() });
    w.footer = chat_usage(spec);
    show_page(slot, w);
}

/// Moves the one-screen choices into the arguments. False if a required one is missing.
fn commit_picks(slot: i32) -> bool {
    with(|s| {
        let Some(f) = s.forms.get_mut(&slot) else { return false };
        if f.picks.is_empty() {
            return true;
        }
        let rest = &f.spec.params[f.args.len().min(f.spec.params.len())..];
        if rest.iter().zip(&f.picks).any(|(p, pick)| !p.optional && pick.is_none()) {
            return false;
        }
        for pick in std::mem::take(&mut f.picks) {
            let (value, label) = pick.unwrap_or_else(|| (SKIPPED_ARG.into(), String::new()));
            f.args.push(value);
            f.shown.push(label);
        }
        true
    })
}

/// "Practice is running. Stop it and start the 5v5 match?" when `spec` starts
/// a game mode while another one runs (`modes`). True if it was shown.
fn replace_page(slot: i32, plugin: &str, spec: &ActionSpec) -> bool {
    let Gate::Ask(other) = actions::gate::gate_on(plugin, spec, slot, chosen_map(slot).is_some()) else { return false };
    let l = lang::of(slot);
    let mode = crate::modes::title(&other);
    let mut w = frame(&l.f("mode_replace_title", &[("mode", &mode)]), crumb(&l, &[&plugin_name(plugin), &title_of(spec), &spec.title]));
    w.text = l.f("mode_replace_text", &[("mode", &mode), ("this", &crate::modes::title(plugin))]);
    let ok = Cell { label: l.f("mode_replace_button", &[("mode", &mode)]), style: STYLE_PRIMARY.into(), action: Some(HostAction::Replace.action()), ..Default::default() };
    let no = Cell { label: l.t("cancel"), action: Some(HostAction::Cancel.action()), ..Default::default() };
    w.grid.push(GridRow { title: String::new(), cells: vec![ok, no], style: GRID_DUO.into() });
    show_page(slot, w);
    true
}

/// The other map the player's form starts a game mode on, if they chose one.
fn chosen_map(slot: i32) -> Option<ModeMap> {
    with(|s| s.forms.get(&slot).and_then(|f| f.map.clone().flatten()))
}

/// The maps of the game mode `spec` starts, when the running map isn't one of
/// them. True if it was shown.
fn map_page(slot: i32, plugin: &str, spec: &ActionSpec, page: usize) -> bool {
    if !spec.mode || with(|s| s.forms.get(&slot).is_none_or(|f| f.map.is_some())) {
        return false;
    }
    let current = crate::ffi::map_name();
    let maps = crate::modes::maps(plugin);
    if maps.is_empty() || (maps.iter().any(|m| m.is(&current)) && crate::modes::check(plugin, slot).is_empty()) {
        return false;
    }
    let l = lang::of(slot);
    // Another mode that can't be stopped: say so now, not after the choice.
    if let Gate::Refuse(out) = actions::gate::gate_on(plugin, spec, slot, true) {
        with(|s| s.forms.remove(&slot));
        ui::host_toast(slot, &spec.title, &csrs_abi::colors::strip(&out.message), "bad");
        show(slot);
        return true;
    }
    let why = csrs_abi::colors::strip(&crate::modes::check(plugin, slot));
    let mut tiles: Vec<Tile> = Vec::new();
    if why.is_empty() {
        tiles.push(Tile { title: l.t("mode_here"), sub: csrs_abi::actions::label(&current), image: "i-play".into(), action: Some(HostAction::ModeMap(String::new()).action()), ..Default::default() });
    }
    tiles.extend(maps.into_iter().filter(|m| !m.is(&current)).map(|m| Tile { title: m.title, image: m.image, action: Some(HostAction::ModeMap(m.id).action()), ..Default::default() }));
    let (shown, page, pages) = paged(&tiles, page, TILES);
    let mut w = frame(&spec.title, crumb(&l, &[&plugin_name(plugin), &title_of(spec), &spec.title]));
    w.text = l.f("mode_pick_map", &[("mode", &crate::modes::title(plugin))]);
    w.footer = why;
    w.tiles = shown.to_vec();
    w.pager = pager(page, pages);
    show_page(slot, w);
    true
}

/// Starts the game mode of `f` on another map.
fn run_on_map(slot: i32, f: Form, map: ModeMap) {
    let l = lang::of(slot);
    let out = match actions::gate::gate_on(&f.plugin, &f.spec, slot, true) {
        _ if !actions::allowed(&f.plugin, slot, &f.spec) => Outcome { ok: false, message: l.t("no_access"), ..Default::default() },
        Gate::Refuse(out) => out,
        // Another mode started since: asked for this start, not for ending that one.
        Gate::Ask(other) => Outcome { ok: false, message: l.f("mode_running", &[("mode", &crate::modes::title(&other))]), ..Default::default() },
        Gate::Go => {
            let message = l.f("mode_going", &[("mode", &crate::modes::title(&f.plugin)), ("map", &map.title)]);
            crate::modes::start_on_map(&f.plugin, &f.spec.name, f.args.clone(), map);
            Outcome { ok: true, message, close: true, ..Default::default() }
        }
    };
    show_outcome(slot, &f.plugin, &f.spec, &out);
}

fn run(slot: i32) {
    if !commit_picks(slot) {
        return;
    }
    if let Some((plugin, spec)) = with(|s| s.forms.get(&slot).map(|f| (f.plugin.clone(), f.spec.clone())))
        && replace_page(slot, &plugin, &spec)
    {
        return;
    }
    let Some(f) = with(|s| s.forms.remove(&slot)) else { return };
    // The player it was aimed at left, and someone else has the slot now.
    if !same_targets(&f) {
        ui::host_toast(slot, &f.spec.title, &lang::of(slot).t("left"), "bad");
        return show(slot);
    }
    if f.spec.is_view() {
        let args: Vec<String> = f.args.iter().map(|a| if a == SKIPPED_ARG { String::new() } else { a.clone() }).collect();
        return open_view(slot, &f.plugin, &f.spec.name, args);
    }
    if let Some(map) = f.map.clone().flatten() {
        return run_on_map(slot, f, map);
    }
    // A window the action opens (a plugin's own menu) is one opened from the
    // hub: it gets the hub's frame and a back arrow to it.
    hub::set_launched(slot, Some(f.plugin.clone()));
    let out = actions::run(&f.plugin, &f.spec.name, f.args.clone(), slot, SURFACE_UI);
    show_outcome(slot, &f.plugin, &f.spec, &out);
}

fn show_outcome(slot: i32, plugin: &str, spec: &ActionSpec, out: &Outcome) {
    let l = lang::of(slot);
    if let Some(view) = &out.view {
        let mut w = frame(&spec.title, crumb(&l, &[&plugin_name(plugin), &title_of(spec), &spec.title]));
        draw_body(&mut w, &l, plugin, view, 0);
        show_page(slot, w);
        return;
    }
    // The action opened its own window (`!guns`): leave it up, and say
    // nothing unless the action did.
    if out.ok && ui::plugin_window_open(slot, plugin) {
        if !out.message.is_empty() {
            ui::host_toast(slot, &spec.title, &csrs_abi::colors::strip(&out.message), "good");
        }
        forget_slot(slot);
        return;
    }
    hub::set_launched(slot, None);
    let msg = if out.message.is_empty() { l.t(if out.ok { "done" } else { "failed" }) } else { csrs_abi::colors::strip(&out.message) };
    ui::host_toast(slot, &spec.title, &msg, if out.ok { "good" } else { "bad" });
    if out.ok && (out.close || spec.close) {
        ui::close_host_window(slot);
        forget_slot(slot);
        return;
    }
    show(slot);
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// `@csrs:` buttons of the generated pages. Returns false for the others.
pub fn click(slot: i32, a: &HostAction) -> bool {
    match a.clone() {
        HostAction::Commands => goto(slot, Home::Commands),
        HostAction::Plugin(plugin) => goto(slot, Home::Plugin { plugin }),
        HostAction::Players => goto(slot, Home::Players),
        HostAction::Player(target) => goto(slot, Home::Player { target }),
        HostAction::Group { plugin, group } => open_group(slot, &plugin, &group),
        HostAction::Act { plugin, action, args } => start(slot, &plugin, &action, args),
        HostAction::Pick { value, label } => push(slot, value, label),
        HostAction::Skip => push(slot, SKIPPED_ARG.into(), String::new()),
        HostAction::FormPick { index, value, label } => {
            with(|s| {
                if let Some(pick) = s.forms.get_mut(&slot).and_then(|f| f.picks.get_mut(index)) {
                    // Clicking the chosen one again takes it back.
                    *pick = if pick.as_ref().is_some_and(|(v, _)| *v == value) { None } else { Some((value, label)) };
                }
            });
            step(slot);
        }
        HostAction::FormType(index) => {
            let title = with(|s| {
                let f = s.forms.get_mut(&slot)?;
                let title = f.spec.params.get(f.args.len() + index)?.title.clone();
                f.typing = true;
                f.typing_for = Some(index);
                Some(title)
            });
            if let Some(title) = title {
                ask_in_chat(slot, &title);
            }
        }
        HostAction::Type => {
            let title = with(|s| {
                let f = s.forms.get_mut(&slot)?;
                f.typing = true;
                Some(f.spec.params.get(f.args.len()).map(|p| p.title.clone()).unwrap_or_default())
            });
            if let Some(title) = title {
                ask_in_chat(slot, &title);
            }
        }
        HostAction::Confirm => run(slot),
        // "Stop practice and start": agreed, so the action stops the other mode.
        HostAction::Replace => {
            if let Some((plugin, action)) = with(|s| s.forms.get(&slot).map(|f| (f.plugin.clone(), f.spec.name.clone()))) {
                crate::modes::approve(slot, &plugin, &action);
                run(slot);
            }
        }
        HostAction::ModeMap(id) => {
            let Some(plugin) = with(|s| s.forms.get(&slot).map(|f| f.plugin.clone())) else { return true };
            let map = crate::modes::maps(&plugin).into_iter().find(|m| m.id == id);
            // A map that is gone since: asked again.
            if id.is_empty() || map.is_some() {
                with(|s| {
                    if let Some(f) = s.forms.get_mut(&slot) {
                        f.map = Some(map);
                        f.page = 0;
                    }
                });
            }
            step(slot);
        }
        HostAction::Cancel => {
            with(|s| s.forms.remove(&slot));
            show(slot);
        }
        HostAction::FormPage(page) => {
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
        HostAction::Back => back(slot),
        _ => return false,
    }
    true
}

/// The form waits for a value typed in chat: say so and get the window out of the way.
fn ask_in_chat(slot: i32, title: &str) {
    let l = lang::of(slot);
    ui::host_toast(slot, &l.t("type_toast"), &l.f("type_toast_text", &[("title", title)]), "info");
    ui::close_host_window(slot);
}

fn push(slot: i32, value: String, label: String) {
    let shown = if label.is_empty() { display(&value) } else { label };
    let binding = target::parse_slot(&value).map(|n| (n, connection_in(n)));
    let ok = with(|s| {
        s.forms.get_mut(&slot).map(|f| {
            f.bound.extend(binding);
            f.args.push(value);
            f.shown.push(shown);
            f.page = 0;
            f.typing = false;
            f.picks.clear();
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
            f.picks.clear();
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

/// A form of `slot`'s is waiting for a value typed in chat.
pub fn is_typing(slot: i32) -> bool {
    with(|s| s.forms.get(&slot).is_some_and(|f| f.typing))
}

/// A chat message from `slot`. True if it was the value a form waited for.
pub fn chat(slot: i32, text: &str) -> bool {
    if !is_typing(slot) {
        return false;
    }
    let text = text.trim().trim_matches('"').trim().to_string();
    if text.is_empty() || text.eq_ignore_ascii_case("cancel") {
        with(|s| s.forms.remove(&slot));
        ui::host_toast(slot, &lang::of(slot).t("cancelled"), "", "muted");
        return true;
    }
    // A value for one of the one-screen choices goes back into that screen.
    let inline = with(|s| {
        let f = s.forms.get_mut(&slot)?;
        let i = f.typing_for.take()?;
        f.typing = false;
        *f.picks.get_mut(i)? = Some((text.clone(), text.clone()));
        Some(())
    });
    if inline.is_some() {
        step(slot);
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
        let l = lang::english();
        assert_eq!(crumb(&l, &["Admin", "", "Kick"]), "Menu › Admin › Kick");
        assert_eq!((l.count(1), l.count(3)), ("1 command".to_string(), "3 commands".to_string()));
    }

    /// A view's own layout takes the place of its rows: what is pinned stays
    /// on every page, and its clicks run the plugin's own actions and handlers.
    #[test]
    fn a_view_with_blocks() {
        use csrs_abi::actions::ViewPager;
        let act = |name: &str| Action::host(HOST_ACT_SELF, rmp_serde::to_vec(&(name, vec!["7"])).unwrap());
        let row = |title: &str, action: Option<Action>| BlockRow { blocks: vec![Block { title: title.into(), action, ..Default::default() }], ..Default::default() };
        let mut blocks = vec![row("head", None)];
        blocks.extend((1..=12).map(|i| row(&i.to_string(), Some(act("stats")))));
        let view = View { blocks, pinned: 1, rows: vec![Default::default()], ..Default::default() };
        let draw = |view: &View, page: usize| {
            let mut w = Window::default();
            draw_body(&mut w, &lang::english(), "ranks", view, page);
            w
        };
        let titles = |w: &Window| w.blocks.iter().map(|r| r.blocks[0].title.clone()).collect::<Vec<_>>();
        let w = draw(&view, 0);
        assert!(w.rows.is_empty(), "the rows are for the console and the API");
        assert_eq!(w.pager.as_ref().unwrap().label, "1 / 2");
        assert_eq!(titles(&w), ["head", "1", "2", "3", "4", "5", "6", "7", "8", "9"]);
        assert_eq!(titles(&draw(&view, 1)), ["head", "10", "11", "12"]);
        assert_eq!(w.blocks[1].blocks[0].action, Some(HostAction::Act { plugin: "ranks".into(), action: "stats".into(), args: vec!["7".into()] }.action()));
        // A handler of the plugin's runs as a tile's does; the host's own forms stay the host's.
        let own = Action { handler: "open".into(), payload: vec![1] };
        let w = draw(&View { blocks: vec![row("own", Some(own)), row("no", Some(HostAction::Confirm.action()))], ..Default::default() }, 0);
        assert_eq!(w.blocks[0].blocks[0].action, Some(HostAction::Launch { plugin: "ranks".into(), handler: "open".into(), payload: vec![1] }.action()));
        assert_eq!(w.blocks[1].blocks[0].action, None);
        // A page of the plugin's own list has the plugin's pager.
        let link = csrs_abi::actions::RowLink { action: "top".into(), args: vec!["2".into()], ..Default::default() };
        let own = ViewPager { label: "1 / 3".into(), prev: None, next: Some(link) };
        let w = draw(&View { blocks: vec![row("x", None)], pager: Some(own), ..Default::default() }, 0).pager.unwrap();
        assert_eq!((w.label.as_str(), w.prev), ("1 / 3", None));
        assert_eq!(w.next, Some(HostAction::Act { plugin: "ranks".into(), action: "top".into(), args: vec!["2".into()] }.action()));
        // A page of its own list that takes two windows: the arrows go through both, then on.
        let to = |n: &str| Some(csrs_abi::actions::RowLink { action: "top".into(), args: vec![n.into()], ..Default::default() });
        let both = View { pager: Some(ViewPager { label: "2 / 3".into(), prev: to("1"), next: to("3") }), ..view.clone() };
        let (first, last) = (draw(&both, 0).pager.unwrap(), draw(&both, 1).pager.unwrap());
        let list = |n: &str| Some(HostAction::Act { plugin: "ranks".into(), action: "top".into(), args: vec![n.into()] }.action());
        assert_eq!((first.label.as_str(), first.prev, first.next), ("2 / 3 (1 / 2)", list("1"), Some(HostAction::FormPage(1).action())));
        assert_eq!((last.label.as_str(), last.prev, last.next), ("2 / 3 (2 / 2)", Some(HostAction::FormPage(0).action()), list("3")));
        // Pinning everything still leaves room to page.
        assert_eq!(draw(&View { pinned: 99, ..view }, 0).blocks.len(), BLOCK_ROWS);
    }

    #[test]
    fn one_screen_parameters() {
        use csrs_abi::actions::{Choice, ParamSpec};
        let c = |v: &str| Choice { value: v.into(), ..Default::default() };
        let length = ParamSpec { kind: kind::DURATION.into(), presets: vec![c("30m"), c("1d"), c("perm")], ..Default::default() };
        // Presets are suggestions: anything else can be typed.
        assert!(inline(&length));
        let l = lang::english();
        assert_eq!(options(&length, &l).iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), vec!["30m", "1d", "perm", ""]);
        assert_eq!(option_count(&length), 4);
        // Choices are all there is.
        let team = ParamSpec { kind: kind::CHOICE.into(), choices: vec![c("ct"), c("t")], ..Default::default() };
        assert_eq!(options(&team, &l).len(), 2);
        assert_eq!(options(&ParamSpec { kind: kind::BOOL.into(), ..Default::default() }, &l).len(), 2);
        // Lists of players, pictures and long lists get a page of their own.
        assert!(!inline(&ParamSpec { kind: kind::PLAYER.into(), ..Default::default() }));
        let maps = ParamSpec { kind: kind::TEXT.into(), presets: vec![Choice { value: "de_mirage".into(), image: "m-de_mirage".into(), ..Default::default() }], ..Default::default() };
        assert!(!inline(&maps));
        let many = ParamSpec { kind: kind::CHOICE.into(), choices: (0..9).map(|i| c(&i.to_string())).collect(), ..Default::default() };
        assert!(!inline(&many));
    }

    /// A staged action aimed at `#1` doesn't land on whoever takes slot 1
    /// after its player left: the form ends when they leave, and confirming
    /// one whose slot changed hands is refused.
    #[test]
    fn a_form_stays_with_the_player_it_was_aimed_at() {
        use crate::state::{Core, PlayerInfo, with_test_core};
        let mut core = Core::for_tests();
        core.players[1] = Some(PlayerInfo::new("Alice".into(), 76561198008066729, true));
        core.players[5] = Some(PlayerInfo::new("Admin".into(), 76561198000000005, true));
        with_test_core(core, || {
            let ban = ActionSpec { name: "ban".into(), title: "Ban".into(), ..Default::default() };
            let form = |args: Vec<String>| Form {
                plugin: "admin".into(),
                spec: ban.clone(),
                shown: args.iter().map(|a| display(a)).collect(),
                bound: bindings(&args),
                fixed: args.len(),
                args,
                page: 0,
                typing: false,
                picks: Vec::new(),
                typing_for: None,
                map: None,
            };
            let staged = form(vec!["#1".into(), "1d".into()]);
            assert_eq!(staged.shown[0], "Alice");
            assert!(same_targets(&staged), "Alice is still there");

            // Alice leaves, Bob takes slot 1 (a bot too: SteamID 0 like every bot).
            with_core(|c| c.players[1] = Some(PlayerInfo::new("Bob".into(), 0, true)));
            assert!(!same_targets(&staged), "confirming would ban Bob");
            let chosen_now = form(vec!["#1".into()]);
            assert!(same_targets(&chosen_now), "Bob, picked as Bob");

            // Forms aimed at a player who leaves end; others' stay.
            let mut forms: HashMap<i32, Form> = [(5, form(vec!["#1".into()])), (6, form(vec!["#5".into()])), (7, form(vec!["#11".into()]))].into();
            assert_eq!(drop_forms_aimed_at(&mut forms, 1), vec![(5, "Ban".to_string())]);
            assert!(!forms.contains_key(&5) && forms.contains_key(&6) && forms.contains_key(&7));
        });
    }

    /// Pages end with the map (every window is gone) and with their plugin.
    #[test]
    fn pages_end_with_the_map_and_the_plugin() {
        with(|s| {
            s.trail.insert(40, vec![(Home::Hub, 0), (Home::Plugin { plugin: "shop".into() }, 1)]);
            s.trail.insert(41, vec![(Home::Hub, 0), (Home::Commands, 0)]);
        });
        forget_plugin("shop");
        assert_eq!(with(|s| s.trail[&40].clone()), vec![(Home::Hub, 0)]);
        assert_eq!(with(|s| s.trail[&41].len()), 2);
        on_map_start();
        assert!(with(|s| s.trail.is_empty() && s.forms.is_empty()));
    }
}
