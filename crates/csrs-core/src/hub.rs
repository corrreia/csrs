//! `!menu`: the one menu every csrs server has, made for players. It is
//! curated, not generated: a tile is there because a plugin put it there with
//! `#[menu_entries]` (its own window, one action, or one group of actions) or
//! because the host offers it (players, commands, settings). Tiles sit in a few
//! sections by intent ("play", "me", "admin"), never one tab per plugin, so the
//! menu stays small however many plugins are loaded; what matters right now
//! (`highlight`) comes first. The server owner has the last word in
//! `configs/menu.toml`: sections, order, names, hidden tiles.
//!
//! Everything a plugin can do is still a command, and the "Commands" page
//! lists it all for whoever is looking (see `flow.rs`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use csrs_abi::actions::BriefSpec;
use csrs_abi::ui::*;
use csrs_abi::{Bytes, HandlerKind};

use crate::state::with_core;
use crate::{actions, dispatch, menus, ui};

/// Owner name of host-drawn UI and of `@csrs:` actions.
pub const HOST: &str = "csrs";
const PER_PAGE: usize = TILES;

// ---------------------------------------------------------------------------
// configs/menu.toml
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct Section {
    pub id: String,
    pub title: String,
}

/// What the owner changes about one tile (`[tile."shop.buy"]`: plugin `shop`, tile `buy`).
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct TileRule {
    pub section: Option<String>,
    pub order: Option<i32>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct MenuConfig {
    /// Tabs, in order. Tiles of sections not listed go to the first one.
    pub section: Vec<Section>,
    /// Tile ids (`plugin.id`) or whole plugins (`plugin.*`) left out.
    pub hide: Vec<String>,
    pub tile: HashMap<String, TileRule>,
}

impl Default for MenuConfig {
    fn default() -> Self {
        let s = |id: &str, title: &str| Section { id: id.into(), title: title.into() };
        MenuConfig { section: vec![s("play", "Play"), s("me", "Me"), s("admin", "Admin")], hide: Vec::new(), tile: HashMap::new() }
    }
}

impl MenuConfig {
    fn parse(text: &str) -> Result<MenuConfig, String> {
        let mut c: MenuConfig = toml::from_str(text).map_err(|e| e.to_string())?;
        c.section.retain(|s| !s.id.trim().is_empty());
        for s in &mut c.section {
            s.id = s.id.trim().to_ascii_lowercase();
            if s.title.is_empty() {
                s.title = default_label(&s.id);
            }
        }
        if c.section.is_empty() {
            c.section = MenuConfig::default().section;
        }
        c.hide = c.hide.iter().map(|h| h.trim().to_ascii_lowercase()).collect();
        c.tile = c.tile.into_iter().map(|(k, v)| (k.trim().to_ascii_lowercase(), v)).collect();
        Ok(c)
    }

    /// The section a tile asking for `wanted` lands in.
    fn section_of(&self, wanted: &str) -> String {
        let w = wanted.trim().to_ascii_lowercase();
        if self.section.iter().any(|s| s.id == w) { w } else { self.section[0].id.clone() }
    }

    fn hidden(&self, id: &str) -> bool {
        let plugin = id.split('.').next().unwrap_or("");
        self.hide.iter().any(|h| h == id || h.strip_suffix(".*") == Some(plugin)) || self.tile.get(id).is_some_and(|t| t.hidden)
    }

    /// A section's name for a player: the owner's, or the built-in one in the player's language.
    fn title(&self, section: &str, l: &crate::lang::Lang) -> String {
        let title = self.section.iter().find(|s| s.id == section).map(|s| s.title.clone()).unwrap_or_else(|| default_label(section));
        let built_in = MenuConfig::default().section.into_iter().any(|s| s.id == section && s.title == title);
        if built_in { l.t(&format!("section_{section}")) } else { title }
    }
}

const DEFAULT_FILE: &str = r#"# The !menu players see. Plugins propose tiles; this file has the last word.
# `cr_menu <player slot>` in the server console lists every tile with its id.
# Saved changes apply the next time someone opens the menu.

# Leave tiles out: one tile ("shop.buy") or everything of a plugin ("shop.*").
hide = []

# The tabs, in order. A tile asking for a section that isn't here goes to the
# first one. With tiles in only one section there are no tabs at all.
[[section]]
id = "play"
title = "Play"

[[section]]
id = "me"
title = "Me"

[[section]]
id = "admin"
title = "Admin"

# Move, reorder, rename or hide one tile:
# [tile."shop.buy"]
# section = "play"
# order = 1
# title = "Shop"
# subtitle = "Buy weapons"
# hidden = false
"#;

struct Loaded {
    config: MenuConfig,
    mtime: Option<SystemTime>,
    checked: Instant,
}

static CONFIG: Mutex<Option<Loaded>> = Mutex::new(None);

/// The owner's menu settings, re-read when the file changes (checked at most once a second).
pub fn config() -> MenuConfig {
    let mut g = CONFIG.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(l) = g.as_ref()
        && l.checked.elapsed().as_millis() < 1000
    {
        return l.config.clone();
    }
    let Some(path) = with_core(|c| c.paths.configs.join("menu.toml")) else { return MenuConfig::default() };
    if !path.exists() {
        let _ = std::fs::write(&path, DEFAULT_FILE);
    }
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    if let Some(l) = g.as_mut()
        && l.mtime == mtime
    {
        l.checked = Instant::now();
        return l.config.clone();
    }
    let config = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| MenuConfig::parse(&t)) {
        Ok(c) => c,
        Err(e) => {
            crate::log::error(&format!("menu.toml: {e} (using the default menu)"));
            MenuConfig::default()
        }
    };
    *g = Some(Loaded { config: config.clone(), mtime, checked: Instant::now() });
    config
}

// ---------------------------------------------------------------------------
// Tiles
// ---------------------------------------------------------------------------

/// A tile and the plugin that offered it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub plugin: String,
    /// `<plugin>.<id>`, what `menu.toml` calls it.
    pub id: String,
    pub entry: MenuEntry,
}

unsafe extern "C" fn collect(ud: *mut c_void, data: Bytes) {
    let out = unsafe { &mut *(ud as *mut Vec<u8>) };
    out.extend_from_slice(unsafe { data.as_slice() });
}

/// Milliseconds each plugin took to answer, for the slow warning: (tiles, actions).
type Costs = HashMap<String, (f64, f64)>;

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// The plugins that took longest, most first: "shop 4.1+0.3, ranks 2.0+1.2".
fn slowest(costs: &Costs) -> String {
    let mut v: Vec<(&String, &(f64, f64))> = costs.iter().collect();
    v.sort_by(|a, b| (b.1.0 + b.1.1).total_cmp(&(a.1.0 + a.1.1)));
    v.iter().take(5).map(|(k, (t, a))| format!("{k} {t:.1}+{a:.1}")).collect::<Vec<_>>().join(", ")
}

/// What plugins put on the menu for this player.
fn offered(slot: i32, costs: &mut Costs) -> Vec<(String, MenuEntry)> {
    let targets = with_core(|c| c.plugins.loaded.iter().filter_map(|p| c.plugins.handler(&p.key, HandlerKind::Export, MENU_EXPORT)).collect::<Vec<_>>())
        .unwrap_or_default();
    let payload = rmp_serde::to_vec(&slot).unwrap_or_default();
    let mut out = Vec::new();
    for t in targets {
        let mut reply: Vec<u8> = Vec::new();
        let mut call = dispatch::raw_call(HandlerKind::Export);
        call.payload = Bytes::new(&payload);
        call.caller_slot = slot;
        call.event_name = csrs_abi::Str::new(HOST);
        call.reply = Some(collect);
        call.reply_ud = &mut reply as *mut Vec<u8> as *mut c_void;
        let started = Instant::now();
        let ok = dispatch::invoke(&t, &mut call, "menu entries");
        costs.entry(t.plugin_key.clone()).or_default().0 += ms_since(started);
        if !ok {
            continue;
        }
        match rmp_serde::from_slice::<Vec<MenuEntry>>(&reply) {
            Ok(list) => out.extend(list.into_iter().map(|e| (t.plugin_key.clone(), e))),
            Err(e) => crate::log::line("warn", &t.plugin_key, &format!("bad menu entries: {e}")),
        }
    }
    out
}

fn slug(s: &str) -> String {
    let s: String = s.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    s.trim_matches('_').to_string()
}

/// What a plugin tile does, for ids and for checking the player may use it.
enum Target {
    Action(String),
    Group(String),
    Handler(String),
    None,
}

fn target(a: Option<&Action>) -> Target {
    let Some(a) = a else { return Target::None };
    match a.handler.strip_prefix(CORE_ACTION_PREFIX) {
        Some("act_self") => rmp_serde::from_slice::<(String, Vec<String>)>(&a.payload).map(|(n, _)| Target::Action(n)).unwrap_or(Target::None),
        Some("group_self") => rmp_serde::from_slice::<String>(&a.payload).map(Target::Group).unwrap_or(Target::None),
        Some(other) => Target::Handler(other.to_string()),
        None => Target::Handler(a.handler.clone()),
    }
}

/// Every tile the player sees, with the owner's `menu.toml` applied.
pub fn entries(slot: i32) -> Vec<Entry> {
    collect_entries(slot, true)
}

/// Console testing: how long collecting the tiles takes (`cr_menu <slot> time [n]`).
pub fn time(slot: i32, runs: usize) -> String {
    let mut ms: Vec<f64> = (0..runs.clamp(1, 200))
        .map(|_| {
            let t = Instant::now();
            collect_entries(slot, false);
            ms_since(t)
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    format!("[csrs] menu for slot {slot}, {} runs: min {:.2} ms, median {:.2} ms, max {:.2} ms", ms.len(), ms[0], ms[ms.len() / 2], ms[ms.len() - 1])
}

fn collect_entries(slot: i32, warn: bool) -> Vec<Entry> {
    let started = Instant::now();
    let cfg = config();
    let l = crate::lang::of(slot);
    let mut costs = Costs::new();
    let tiles = offered(slot, &mut costs);
    // A plugin's actions as this player sees them in the UI, read once per plugin.
    let mut seen: HashMap<String, Vec<BriefSpec>> = HashMap::new();
    let mut visible = |plugin: &str| -> Vec<BriefSpec> {
        seen.entry(plugin.to_string())
            .or_insert_with(|| {
                let t = Instant::now();
                let v = actions::visible_brief(plugin, slot, "ui");
                costs.entry(plugin.to_string()).or_default().1 += ms_since(t);
                v
            })
            .clone()
    };

    let mut out: Vec<Entry> = Vec::new();
    for (plugin, mut entry) in tiles {
        let what = target(entry.action.as_ref());
        // A tile for an action or a group is only for players who may use it.
        let usable = match &what {
            Target::Action(name) => visible(&plugin).iter().any(|s| &s.name == name),
            Target::Group(group) => visible(&plugin).iter().any(|s| &s.group == group),
            _ => true,
        };
        if !usable {
            continue;
        }
        if entry.id.trim().is_empty() {
            entry.id = match &what {
                Target::Action(n) | Target::Group(n) | Target::Handler(n) => slug(n),
                Target::None => slug(&entry.title),
            };
        }
        let mut id = format!("{plugin}.{}", slug(&entry.id));
        let mut n = 2;
        while out.iter().any(|e| e.id == id) {
            id = format!("{plugin}.{}-{n}", slug(&entry.id));
            n += 1;
        }
        out.push(Entry { plugin, id, entry });
    }

    let host = |id: &str, e: MenuEntry| Entry { plugin: HOST.into(), id: format!("{HOST}.{id}"), entry: e };
    let keys = actions::plugin_keys();
    // "Players" is for whoever may do something to a player, whichever plugin offers it.
    if keys.iter().any(|k| visible(k).iter().any(|s| s.takes_player)) {
        out.push(host(
            "players",
            MenuEntry {
                title: l.t("players"),
                subtitle: l.t("players_sub"),
                image: "i-player".into(),
                category: "admin".into(),
                order: -100,
                action: Some(host_action("players", &())),
                ..Default::default()
            },
        ));
    }
    if keys.iter().any(|k| !visible(k).is_empty()) {
        out.push(host(
            "commands",
            MenuEntry {
                title: l.t("commands"),
                subtitle: l.t("commands_sub"),
                image: "i-info".into(),
                category: "me".into(),
                order: 900,
                action: Some(host_action("commands", &())),
                ..Default::default()
            },
        ));
    }
    out.push(host(
        "hud",
        MenuEntry {
            title: l.t("hud"),
            subtitle: l.t("hud_sub"),
            image: "i-settings".into(),
            category: "me".into(),
            order: 1000,
            action: Some(host_action("hud", &())),
            ..Default::default()
        },
    ));

    out.retain(|e| !cfg.hidden(&e.id) && with_core(|c| c.has_permission(slot, &e.entry.permission)).unwrap_or(false));
    for e in &mut out {
        let rule = cfg.tile.get(&e.id);
        let wanted = rule.and_then(|r| r.section.clone()).unwrap_or_else(|| e.entry.category.clone());
        e.entry.category = cfg.section_of(if wanted.trim().is_empty() { "play" } else { &wanted });
        if let Some(r) = rule {
            if let Some(o) = r.order {
                e.entry.order = o;
            }
            if let Some(t) = &r.title {
                e.entry.title = t.clone();
            }
            if let Some(s) = &r.subtitle {
                e.entry.subtitle = s.clone();
            }
        }
    }
    let ms = ms_since(started);
    if warn && ms >= 8.0 {
        crate::log::warn(&format!("slow: hub: collecting entries took {ms:.1} ms (slowest, tiles+actions ms: {})", slowest(&costs)));
    }
    out
}

/// Folders plugins put tiles in (`MenuEntry::folder`): two or more tiles of a
/// folder become one tile where the first was (lit if one of them is) that
/// opens them; a lone one stays as it is. `title` names a folder.
fn fold(mut all: Vec<Entry>, title: impl Fn(&str) -> String) -> Vec<Entry> {
    let mut names: Vec<String> = Vec::new();
    for e in &all {
        if !e.entry.folder.is_empty() && !names.contains(&e.entry.folder) {
            names.push(e.entry.folder.clone());
        }
    }
    for name in names {
        let inside: Vec<&Entry> = all.iter().filter(|e| e.entry.folder == name).collect();
        if inside.len() < 2 {
            continue;
        }
        let first = inside.iter().min_by_key(|e| e.entry.order).copied().cloned().unwrap();
        let folded = Entry {
            plugin: HOST.into(),
            id: format!("{HOST}.{}", slug(&name)),
            entry: MenuEntry {
                title: title(&name),
                subtitle: inside.iter().map(|e| e.entry.title.as_str()).collect::<Vec<_>>().join(" · "),
                image: if name == "modes" { "i-competitive".into() } else { first.entry.image.clone() },
                category: first.entry.category.clone(),
                order: first.entry.order,
                highlight: inside.iter().any(|e| e.entry.highlight),
                action: Some(host_action("folder", &name)),
                ..Default::default()
            },
        };
        all.retain(|e| e.entry.folder != name);
        all.push(folded);
    }
    all
}

fn folder_title(l: &crate::lang::Lang, name: &str) -> String {
    let key = format!("folder_{name}");
    let t = l.t(&key);
    if t == key { default_label(name) } else { t }
}

fn folded(slot: i32, all: Vec<Entry>) -> Vec<Entry> {
    let l = crate::lang::of(slot);
    fold(all, |name| folder_title(&l, name))
}

/// A folder's page: its tiles, in the hub's frame.
fn draw_folder(slot: i32, name: &str) {
    let l = crate::lang::of(slot);
    let mut list: Vec<Entry> = entries(slot).into_iter().filter(|e| e.entry.folder == name).collect();
    list.sort_by(|a, b| b.entry.highlight.cmp(&a.entry.highlight).then(a.entry.order.cmp(&b.entry.order)));
    let mut w = Window { title: folder_title(&l, name), accent: "teal".into(), width: "l".into(), back: Some(host_action("hub", &())), ..Default::default() };
    w.tiles = list.iter().take(PER_PAGE).map(tile).collect();
    if list.is_empty() {
        w.text = l.t("nothing");
    }
    crate::flow::at_hub(slot);
    ui::show_host_window(slot, w);
}

/// An action the host runs itself (`@csrs:<name>`).
pub fn host_action<P: serde::Serialize + ?Sized>(name: &str, payload: &P) -> Action {
    Action { handler: format!("{CORE_ACTION_PREFIX}{name}"), payload: rmp_serde::to_vec(payload).unwrap_or_default() }
}

/// Sections that have tiles, in the owner's order.
pub fn tabs(cfg: &MenuConfig, entries: &[Entry]) -> Vec<String> {
    cfg.section.iter().map(|s| s.id.clone()).filter(|id| entries.iter().any(|e| &e.entry.category == id)).collect()
}

fn default_label(cat: &str) -> String {
    let mut c = cat.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The tiles of one section: what matters now first, then the owner's/plugin's order.
pub fn in_tab<'a>(entries: &'a [Entry], tab: &str) -> Vec<&'a Entry> {
    let mut v: Vec<&Entry> = entries.iter().filter(|e| e.entry.category == tab).collect();
    v.sort_by(|a, b| {
        b.entry.highlight.cmp(&a.entry.highlight).then(a.entry.order.cmp(&b.entry.order)).then_with(|| a.entry.title.to_lowercase().cmp(&b.entry.title.to_lowercase()))
    });
    v
}

/// Console testing: the tiles a slot would see, per section, with their ids; draws the hub there.
pub fn describe(slot: i32) -> String {
    let cfg = config();
    let all = folded(slot, entries(slot));
    let l = crate::lang::of(slot);
    let mut out = String::new();
    for t in tabs(&cfg, &all) {
        let list: Vec<String> = in_tab(&all, &t).iter().map(|e| format!("{}{} [{}]", if e.entry.highlight { "*" } else { "" }, e.entry.title, e.id)).collect();
        out += &format!("[csrs] {}: {}\n", cfg.title(&t, &l), list.join(" | "));
    }
    draw(slot, &cfg, all, None, None);
    out
}

/// The tiles each player was last shown, for switching tabs and pages without
/// asking every plugin again. Kept briefly: what matters now can change.
type Shown = HashMap<i32, (Instant, Vec<Entry>)>;
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(10);

/// A plugin came or went: tiles shown before are out of date.
pub fn forget_shown() {
    *SHOWN.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Another tab or page of the hub that is on screen, from the tiles just shown.
fn turn(slot: i32, tab: Option<String>, page: Option<usize>) {
    let shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&slot)).filter(|(at, _)| at.elapsed() < SHOWN_FOR).map(|(_, all)| all.clone());
    match shown {
        Some(all) if ui::host_window_open(slot) && crate::flow::is_at_hub(slot) => draw(slot, &config(), folded(slot, all), tab, page),
        _ => open(slot, tab, page),
    }
}

/// Opens (or redraws) the hub for a player on `tab`/`page` (None: keep the last ones).
pub fn open(slot: i32, tab: Option<String>, page: Option<usize>) {
    let all = entries(slot);
    SHOWN.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(slot, (Instant::now(), all.clone()));
    // Navigating inside a hub that is on screen stays there.
    if !ui::enabled(slot) && !ui::host_window_open(slot) {
        return open_chat(slot, &all);
    }
    draw(slot, &config(), folded(slot, all), tab, page);
}

/// `!menu`: opens the menu at its start, or closes it if it is already there
/// (so one key opens and closes it).
pub fn toggle(slot: i32) {
    if ui::host_window_open(slot) && crate::flow::is_at_hub(slot) {
        ui::close_host_window(slot);
        return;
    }
    let first = config().section.first().map(|s| s.id.clone());
    open(slot, first, Some(0));
}

fn draw(slot: i32, cfg: &MenuConfig, all: Vec<Entry>, tab: Option<String>, page: Option<usize>) {
    let tabs = tabs(cfg, &all);
    let (last_tab, last_page) = ui::hub_position(slot);
    let tab = tab.or(last_tab).filter(|t| tabs.contains(t)).or_else(|| tabs.first().cloned()).unwrap_or_else(|| cfg.section[0].id.clone());
    let list = in_tab(&all, &tab);
    let pages = list.len().div_ceil(PER_PAGE).max(1);
    let page = page.unwrap_or(last_page).min(pages - 1);
    ui::set_hub_position(slot, Some(tab.clone()), page);
    crate::flow::at_hub(slot);

    let name = with_core(|c| c.player(slot).map(|p| p.name.clone())).flatten().unwrap_or_default();
    let l = crate::lang::of(slot);
    let mut w = Window { title: l.t("menu"), subtitle: name, accent: "teal".into(), width: "l".into(), ..Default::default() };
    // One section: no tabs to think about.
    if tabs.len() > 1 {
        for t in &tabs {
            w.tabs.push(Tab { label: cfg.title(t, &l), active: *t == tab, action: Some(host_action("tab", t)) });
        }
    }
    w.tiles = list.iter().skip(page * PER_PAGE).take(PER_PAGE).map(|e| tile(e)).collect();
    if list.is_empty() {
        w.text = l.t("empty_tab");
    }
    if pages > 1 {
        w.pager = Some(Pager {
            label: format!("{} / {pages}", page + 1),
            prev: (page > 0).then(|| host_action("page", &(page - 1))),
            next: (page + 1 < pages).then(|| host_action("page", &(page + 1))),
        });
    }
    w.footer = l.t("bind_hint");
    ui::show_host_window(slot, w);
}

fn tile(e: &Entry) -> Tile {
    let m = &e.entry;
    Tile {
        title: m.title.clone(),
        sub: m.subtitle.clone(),
        image: m.image.clone(),
        glyph: if m.image.is_empty() && m.glyph.is_empty() { initials(&m.title) } else { m.glyph.clone() },
        active: m.highlight,
        action: m.action.clone().map(|a| tag(&e.plugin, a)),
        ..Default::default()
    }
}

/// Buttons drawn by a plugin that name its own action or group
/// (`ui::run_action`, `ui::open_group`): turn them into host clicks for that plugin.
pub fn resolve_self(plugin: &str, a: Action) -> Action {
    match a.handler.strip_prefix(CORE_ACTION_PREFIX) {
        Some("act_self") => match rmp_serde::from_slice::<(String, Vec<String>)>(&a.payload) {
            Ok((action, args)) => host_action("act", &(plugin.to_string(), action, args)),
            Err(_) => a,
        },
        Some("group_self") => match rmp_serde::from_slice::<String>(&a.payload) {
            Ok(group) => host_action("group", &(plugin.to_string(), group)),
            Err(_) => a,
        },
        _ => a,
    }
}

/// Hub tiles run in their plugin: remember which one, so its windows get a back arrow.
fn tag(plugin: &str, a: Action) -> Action {
    let a = resolve_self(plugin, a);
    if a.handler.starts_with(CORE_ACTION_PREFIX) {
        return a;
    }
    let payload = rmp_serde::to_vec(&(plugin, &a.handler, &a.payload)).unwrap_or_default();
    Action { handler: format!("{CORE_ACTION_PREFIX}launch"), payload }
}

fn initials(title: &str) -> String {
    title.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase()
}

/// Players without the kit get the same tiles as a chat menu.
fn open_chat(slot: i32, all: &[Entry]) {
    let cfg = config();
    let l = crate::lang::of(slot);
    let tabs = tabs(&cfg, all);
    let mut items = Vec::new();
    for t in &tabs {
        for e in in_tab(all, t) {
            let Some(a) = &e.entry.action else { continue };
            let a = resolve_self(&e.plugin, a.clone());
            let host = a.handler.strip_prefix(CORE_ACTION_PREFIX);
            // Host pages that only exist on screen have no chat form.
            if host.is_some_and(|n| !matches!(n, "act" | "group" | "commands")) {
                continue;
            }
            items.push(menus::MenuItem {
                label: if tabs.len() > 1 { format!("{} · {}", cfg.title(t, &l), e.entry.title) } else { e.entry.title.clone() },
                handler: a.handler.clone(),
                payload: a.payload.clone(),
                disabled: false,
                plugin: Some(if host.is_some() { HOST.to_string() } else { e.plugin.clone() }),
            });
        }
    }
    let spec = menus::MenuSpec { title: l.t("menu"), style: 0, exit: true, items, timeout: 0.0 };
    menus::open(slot, HOST.into(), spec);
}

/// A chat-menu pick of a host tile (players without the kit): run what needs no
/// more input, otherwise say what to type.
pub fn chat_pick(slot: i32, handler: &str, payload: &[u8]) {
    let say = |msg: &str| crate::commands::reply(slot, true, msg);
    let l = crate::lang::of(slot);
    let trigger = with_core(|c| c.config.chat_trigger.clone()).unwrap_or_else(|| "!".into());
    match handler.trim_start_matches(CORE_ACTION_PREFIX) {
        "act" => {
            let Ok((plugin, action, args)) = rmp_serde::from_slice::<(String, String, Vec<String>)>(payload) else { return };
            let Some(spec) = actions::spec(&plugin, &action, slot) else { return };
            if spec.params.iter().filter(|p| !p.optional).count() > args.len() {
                return say(&l.f("chat_type", &[("title", &spec.title), ("usage", &format!("{trigger}{}", spec.usage()))]));
            }
            let out = actions::run(&plugin, &action, args, slot, "chat");
            if !out.message.is_empty() {
                say(&out.message);
            }
        }
        "group" => {
            let Ok((plugin, group)) = rmp_serde::from_slice::<(String, String)>(payload) else { return };
            for s in actions::visible(&plugin, slot, "chat").iter().filter(|s| s.group == group) {
                say(&format!("[csrs] {trigger}{} — {}", s.usage(), s.title));
            }
        }
        "commands" => say(&l.f("chat_help", &[("usage", &format!("{trigger}help"))])),
        _ => {}
    }
}

/// Runs an `@csrs:` action from `slot`.
pub fn host_click(slot: i32, a: &Action) {
    let name = a.handler.trim_start_matches(CORE_ACTION_PREFIX);
    if crate::flow::click(slot, name, &a.payload) {
        return;
    }
    match name {
        "hub" => open(slot, None, None),
        "folder" => {
            if let Ok(name) = rmp_serde::from_slice::<String>(&a.payload) {
                draw_folder(slot, &name);
            }
        }
        "tab" => turn(slot, rmp_serde::from_slice::<String>(&a.payload).ok(), Some(0)),
        "page" => turn(slot, None, rmp_serde::from_slice::<usize>(&a.payload).ok()),
        "hud" => {
            ui::toggle(slot);
        }
        "launch" => {
            let Ok((plugin, handler, payload)) = rmp_serde::from_slice::<(String, String, Vec<u8>)>(&a.payload) else { return };
            ui::set_from_hub(slot, Some(plugin.clone()));
            dispatch::run_named_for(&plugin, &handler, &payload, slot);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(plugin: &str, cat: &str, title: &str, order: i32, highlight: bool) -> Entry {
        Entry { plugin: plugin.into(), id: format!("{plugin}.{}", slug(title)), entry: MenuEntry { title: title.into(), category: cat.into(), order, highlight, ..Default::default() } }
    }

    #[test]
    fn sections_and_order() {
        let cfg = MenuConfig::default();
        let all = vec![e("inventory", "me", "Skins", 0, false), e("admin", "admin", "Maps", 0, false), e("practice", "play", "Practice", 5, false), e("match", "play", "Ready", 9, true), e("x", "play", "Aim", 5, false)];
        assert_eq!(tabs(&cfg, &all), vec!["play", "me", "admin"]);
        // What matters now first, then order, then name.
        let play: Vec<&str> = in_tab(&all, "play").iter().map(|e| e.entry.title.as_str()).collect();
        assert_eq!(play, vec!["Ready", "Aim", "Practice"]);
        assert_eq!(initials("Map vote"), "MV");
        // Plugins don't get tabs of their own: unknown sections land in the first one.
        assert_eq!(cfg.section_of("zzz"), "play");
        assert_eq!(cfg.section_of(" Admin "), "admin");
    }

    #[test]
    fn folders_fold_two_or_more() {
        let inf = |plugin: &str, folder: &str, title: &str, order: i32, highlight: bool| {
            let mut x = e(plugin, "play", title, order, highlight);
            x.entry.folder = folder.into();
            x
        };
        let ids = |v: &[Entry]| v.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        let title = |n: &str| format!("<{n}>");
        // A lone tile of a folder stays a tile of its own.
        let one = fold(vec![inf("practice", "modes", "Practice", 10, false), e("inventory", "me", "Skins", 0, false)], title);
        assert_eq!(ids(&one), vec!["practice.practice", "inventory.skins"]);
        // Two or more: one folder tile where the first was, lit if any of them is;
        // tiles without a folder and other folders are left alone.
        let all = fold(
            vec![inf("practice", "modes", "Practice", 10, false), inf("match", "modes", "5v5 match", 11, true), inf("stats", "stats", "Ranks", 30, false), e("inventory", "me", "Skins", 0, false)],
            title,
        );
        assert_eq!(ids(&all), vec!["stats.ranks", "inventory.skins", "csrs.modes"]);
        let f = &all[2].entry;
        assert!(f.highlight && f.order == 10 && f.category == "play" && f.title == "<modes>");
        assert_eq!(f.subtitle, "Practice · 5v5 match");
    }

    #[test]
    fn owner_config() {
        let cfg = MenuConfig::parse(
            r#"
hide = ["demo.*", "Econ.Balance"]
[[section]]
id = "Play"
[[section]]
id = "vip"
title = "VIP"
[tile."inventory.ws"]
section = "vip"
order = 1
title = "Skins"
[tile."practice.practice"]
hidden = true
"#,
        )
        .unwrap();
        assert_eq!(cfg.section.iter().map(|s| (s.id.as_str(), s.title.as_str())).collect::<Vec<_>>(), vec![("play", "Play"), ("vip", "VIP")]);
        assert!(cfg.hidden("demo.anything") && cfg.hidden("econ.balance") && cfg.hidden("practice.practice"));
        assert!(!cfg.hidden("inventory.ws"));
        assert_eq!(cfg.tile["inventory.ws"].section.as_deref(), Some("vip"));
        // "admin" isn't a section on this server: its tiles go to the first one.
        assert_eq!(cfg.section_of("admin"), "play");
        // The file written on first run parses and matches the built-in menu.
        assert_eq!(MenuConfig::parse(DEFAULT_FILE).unwrap(), MenuConfig::default());
        assert!(MenuConfig::parse("").unwrap() == MenuConfig::default());
    }

    #[test]
    fn plugin_buttons_resolve() {
        let a = tag("practice", Action { handler: "open".into(), payload: vec![1, 2] });
        assert_eq!(a.handler, "@csrs:launch");
        let (p, h, pl): (String, String, Vec<u8>) = rmp_serde::from_slice(&a.payload).unwrap();
        assert_eq!((p.as_str(), h.as_str(), pl), ("practice", "open", vec![1, 2]));
        assert_eq!(tag("practice", host_action("hub", &())).handler, "@csrs:hub");
        let g = resolve_self("admin", host_action("group_self", "maps"));
        assert_eq!(g.handler, "@csrs:group");
        assert_eq!(rmp_serde::from_slice::<(String, String)>(&g.payload).unwrap(), ("admin".to_string(), "maps".to_string()));
        assert!(matches!(target(Some(&host_action("act_self", &("spray", Vec::<String>::new())))), Target::Action(n) if n == "spray"));
        assert_eq!(slug("Map vote!"), "map_vote");
    }
}
