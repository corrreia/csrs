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
use std::sync::Mutex;
use std::time::Instant;

use csrs_abi::actions::{BriefSpec, SURFACE_CHAT, SURFACE_UI};
use csrs_abi::ui::*;
use csrs_util::fs::Watched;
use serde::de::DeserializeOwned;

use crate::state::with_core;
use crate::ui::HOST;
use crate::{actions, dispatch, menus, ui};

const PER_PAGE: usize = TILES;
/// The section of a tile that names none.
const DEFAULT_SECTION: &str = "play";
/// The menu's window width (the hub, its pages, and windows opened from it).
const MENU_WIDTH: &str = "l";
/// Pictures of the folders the host knows (others take their first tile's).
const FOLDER_IMAGES: [(&str, &str); 1] = [(FOLDER_MODES, "i-competitive")];

// ---------------------------------------------------------------------------
// `@csrs:` buttons
// ---------------------------------------------------------------------------

/// What an `@csrs:` button does: the host runs it (`CORE_ACTION_PREFIX` + its
/// name; the payload is msgpack of its fields, in order).
#[derive(Debug, Clone, PartialEq)]
pub enum HostAction {
    /// Plugins' own buttons (the SDK's `ui::run_action`, `ui::open_group`,
    /// `ui::hub_action`): one of the plugin's actions or groups; back to the hub.
    ActSelf { action: String, args: Vec<String> },
    GroupSelf(String),
    Hub,
    /// The hub: a section, a page of it, a folder of tiles, a plugin's tile
    /// (its handler, run so its window comes back to the hub), the kit on/off.
    Tab(String),
    Page(usize),
    Folder(String),
    FolderPage { name: String, page: usize },
    Launch { plugin: String, handler: String, payload: Vec<u8> },
    /// The generated pages (`flow.rs`).
    Commands,
    Players,
    Plugin(String),
    Player(i32),
    Group { plugin: String, group: String },
    Act { plugin: String, action: String, args: Vec<String> },
    Pick { value: String, label: String },
    Skip,
    /// A choice on the one-screen form: (parameter, value, label).
    FormPick { index: usize, value: String, label: String },
    /// Type the value of a parameter of the one-screen form in chat.
    FormType(usize),
    Type,
    Confirm,
    Replace,
    /// The map a game mode starts on (an id; "" = the running one).
    ModeMap(String),
    Cancel,
    FormPage(usize),
    Back,
}

fn encode<T: serde::Serialize + ?Sized>(v: &T) -> Vec<u8> {
    rmp_serde::to_vec(v).unwrap_or_default()
}

fn decode<T: DeserializeOwned>(b: &[u8]) -> Result<T, String> {
    rmp_serde::from_slice(b).map_err(|e| e.to_string())
}

impl HostAction {
    pub fn action(&self) -> Action {
        use HostAction::*;
        let (name, payload) = match self {
            ActSelf { action, args } => (HOST_ACT_SELF, encode(&(action, args))),
            GroupSelf(group) => (HOST_GROUP_SELF, encode(group)),
            Hub => (HOST_HUB, encode(&())),
            Tab(tab) => ("tab", encode(tab)),
            Page(page) => ("page", encode(page)),
            Folder(name) => ("folder", encode(name)),
            FolderPage { name, page } => ("folderpage", encode(&(name, page))),
            Launch { plugin, handler, payload } => ("launch", encode(&(plugin, handler, payload))),
            Commands => ("commands", encode(&())),
            Players => ("players", encode(&())),
            Plugin(key) => ("plugin", encode(key)),
            Player(slot) => ("player", encode(slot)),
            Group { plugin, group } => ("group", encode(&(plugin, group))),
            Act { plugin, action, args } => ("act", encode(&(plugin, action, args))),
            Pick { value, label } => ("pick", encode(&(value, label))),
            Skip => ("skip", encode(&())),
            FormPick { index, value, label } => ("fpick", encode(&(index, value, label))),
            FormType(index) => ("ftype", encode(index)),
            Type => ("type", encode(&())),
            Confirm => ("confirm", encode(&())),
            Replace => ("replace", encode(&())),
            ModeMap(id) => ("modemap", encode(id)),
            Cancel => ("cancel", encode(&())),
            FormPage(page) => ("fpage", encode(page)),
            Back => ("back", encode(&())),
        };
        Action::host(name, payload)
    }

    pub fn decode(a: &Action) -> Result<HostAction, String> {
        use HostAction::*;
        let Some(name) = a.host_name() else { return Err("not a host action".into()) };
        let b = &a.payload;
        Ok(match name {
            HOST_ACT_SELF => {
                let (action, args) = decode(b)?;
                ActSelf { action, args }
            }
            HOST_GROUP_SELF => GroupSelf(decode(b)?),
            HOST_HUB => Hub,
            "tab" => Tab(decode(b)?),
            "page" => Page(decode(b)?),
            "folder" => Folder(decode(b)?),
            "folderpage" => {
                let (name, page) = decode(b)?;
                FolderPage { name, page }
            }
            "launch" => {
                let (plugin, handler, payload) = decode(b)?;
                Launch { plugin, handler, payload }
            }
            "commands" => Commands,
            "players" => Players,
            "plugin" => Plugin(decode(b)?),
            "player" => Player(decode(b)?),
            "group" => {
                let (plugin, group) = decode(b)?;
                Group { plugin, group }
            }
            "act" => {
                let (plugin, action, args) = decode(b)?;
                Act { plugin, action, args }
            }
            "pick" => {
                let (value, label) = decode(b)?;
                Pick { value, label }
            }
            "skip" => Skip,
            "fpick" => {
                let (index, value, label) = decode(b)?;
                FormPick { index, value, label }
            }
            "ftype" => FormType(decode(b)?),
            "type" => Type,
            "confirm" => Confirm,
            "replace" => Replace,
            "modemap" => ModeMap(decode(b)?),
            "cancel" => Cancel,
            "fpage" => FormPage(decode(b)?),
            "back" => Back,
            other => return Err(format!("no host action '{other}'")),
        })
    }
}

impl HostAction {
    /// May a button `plugin` drew (not the host) do this? Its own actions,
    /// groups, page and tile, and moving around the menu; never another
    /// plugin's (the host would run it on that plugin's behalf), nor answering
    /// the host's own forms.
    fn may_be_drawn_by(&self, plugin: &str) -> bool {
        use HostAction::*;
        match self {
            Hub | Tab(_) | Page(_) | Folder(_) | FolderPage { .. } | Commands | Players => true,
            Launch { plugin: p, .. } | Plugin(p) | Group { plugin: p, .. } | Act { plugin: p, .. } => p == plugin,
            ActSelf { .. } | GroupSelf(_) => true,
            Player(_) | Pick { .. } | Skip | FormPick { .. } | FormType(_) | Type | Confirm | Replace | ModeMap(_) | Cancel | FormPage(_) | Back => false,
        }
    }
}

/// A plugin's buttons that name its own action or group, as the host's.
fn resolve_self(plugin: &str, a: HostAction) -> HostAction {
    match a {
        HostAction::ActSelf { action, args } => HostAction::Act { plugin: plugin.into(), action, args },
        HostAction::GroupSelf(group) => HostAction::Group { plugin: plugin.into(), group },
        other => other,
    }
}

/// A click a plugin put on something the host draws (a view's blocks), as the
/// host's own: its actions and groups by the plugin's name, its handlers as a
/// tile's. `None` for what a plugin's button may not do.
pub fn on_page(plugin: &str, a: Action) -> Option<Action> {
    if a.host_name().is_none() {
        return Some(HostAction::Launch { plugin: plugin.into(), handler: a.handler, payload: a.payload }.action());
    }
    let to = HostAction::decode(&a).ok().filter(|h| h.may_be_drawn_by(plugin))?;
    Some(resolve_self(plugin, to).action())
}

// ---------------------------------------------------------------------------
// Where each player is in the menu
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Nav {
    /// The last section and page.
    tab: Option<String>,
    page: usize,
    /// A plugin whose window was opened from the menu: its windows get the
    /// menu's frame and a back arrow to it.
    launched: Option<String>,
    /// The tiles last shown, for switching tabs and pages without asking every
    /// plugin again. Kept briefly: what matters now can change.
    shown: Option<(Instant, Vec<Entry>)>,
}

static NAV: Mutex<Option<HashMap<i32, Nav>>> = Mutex::new(None);
const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(10);

fn nav<R>(slot: i32, f: impl FnOnce(&mut Nav) -> R) -> R {
    let mut g = NAV.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new).entry(slot).or_default())
}

/// A plugin came or went: tiles shown before are out of date.
pub fn forget_shown() {
    if let Some(all) = NAV.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        for n in all.values_mut() {
            n.shown = None;
        }
    }
}

/// A player took or left the slot.
pub fn forget_slot(slot: i32) {
    if let Some(all) = NAV.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        all.remove(&slot);
    }
}

/// New map: no window is open, so none is one opened from the menu.
pub fn on_map_start() {
    if let Some(all) = NAV.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        for n in all.values_mut() {
            n.launched = None;
        }
    }
}

/// Which plugin's window the player opened from the menu (None: none, or they left it).
pub fn set_launched(slot: i32, plugin: Option<String>) {
    nav(slot, |n| n.launched = plugin);
}

/// A window `plugin` shows: one opened from the menu gets a back arrow to it
/// and the menu's frame, unless it floats or has a side of its own (the player
/// finds it in the same place however they opened it).
pub fn frame_launched(slot: i32, plugin: &str, w: &mut Window) {
    if !nav(slot, |n| n.launched.as_deref() == Some(plugin)) {
        return;
    }
    frame_as_page(w);
}

fn frame_as_page(w: &mut Window) {
    if w.back.is_none() {
        w.back = Some(HostAction::Hub.action());
    }
    if !w.floating && w.position == POSITION_DEFAULT {
        w.width = MENU_WIDTH.into();
    }
}

/// The menu's frame: the hub, its folders and the generated pages.
pub fn frame(title: String, subtitle: String, back: Option<HostAction>) -> Window {
    Window { title, subtitle, accent: ACCENT_DEFAULT.into(), width: MENU_WIDTH.into(), back: back.map(|b| b.action()), ..Default::default() }
}

/// Shows a page of the menu: the player is back in it, out of any plugin's window.
pub fn show_page(slot: i32, w: Window) {
    set_launched(slot, None);
    ui::show_host_window(slot, w);
}

/// "2 / 5" with the buttons to the pages around it; none for one page.
pub fn pager(page: usize, pages: usize, to: impl Fn(usize) -> HostAction) -> Option<Pager> {
    (pages > 1).then(|| Pager {
        label: format!("{} / {pages}", page + 1),
        prev: (page > 0).then(|| to(page - 1).action()),
        next: (page + 1 < pages).then(|| to(page + 1).action()),
    })
}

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
                s.title = csrs_abi::actions::label(&s.id);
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
        let title = self.section.iter().find(|s| s.id == section).map(|s| s.title.clone()).unwrap_or_else(|| csrs_abi::actions::label(section));
        // Files written before the titles were translated carry the built-in English ones.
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

static CONFIG: Mutex<Option<(MenuConfig, Watched)>> = Mutex::new(None);

fn read_config(path: &std::path::Path) -> MenuConfig {
    match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| MenuConfig::parse(&t)) {
        Ok(c) => c,
        Err(e) => {
            crate::log::error(&format!("menu.toml: {e} (using the default menu)"));
            MenuConfig::default()
        }
    }
}

/// A plugin just loaded: does what the menu does with it for the first time
/// (reads the menu's settings and texts, lists the plugin's actions) now, a
/// plugin a frame. Left to the first player who opens the menu, all of them
/// together were one long frame for everyone.
pub fn prepare(plugin: &str) {
    config();
    crate::lang::of(-1);
    actions::specs(plugin, -1);
}

/// The owner's menu settings (menu.toml, written on first use).
pub fn config() -> MenuConfig {
    let mut g = CONFIG.lock().unwrap_or_else(|p| p.into_inner());
    let (config, _) = g.get_or_insert_with(|| {
        let path = crate::state::paths().core_config(csrs_ipc::layout::MENU_TOML);
        crate::write_default(&path, DEFAULT_FILE);
        let file = Watched::new(path);
        (read_config(file.path()), file)
    });
    config.clone()
}

/// Every second: an edited menu.toml applies the next time a menu opens.
pub fn watch() {
    let mut g = CONFIG.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((config, file)) = g.as_mut()
        && file.changed()
    {
        *config = read_config(file.path());
    }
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
    let payload = encode(&slot);
    let mut out = Vec::new();
    for key in actions::plugin_keys() {
        let started = Instant::now();
        let reply = dispatch::call_export(&key, MENU_EXPORT, &payload, slot);
        costs.entry(key.clone()).or_default().0 += ms_since(started);
        let Some(reply) = reply else { continue };
        match rmp_serde::from_slice::<Vec<MenuEntry>>(&reply) {
            Ok(list) => out.extend(list.into_iter().map(|e| (key.clone(), e))),
            Err(e) => crate::log::line(crate::log::Level::Warning, &key, &format!("bad menu entries: {e}")),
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
    match a.host_name() {
        None => Target::Handler(a.handler.clone()),
        Some(name) => match HostAction::decode(a) {
            Ok(HostAction::ActSelf { action, .. }) => Target::Action(action),
            Ok(HostAction::GroupSelf(group)) => Target::Group(group),
            Ok(_) => Target::Handler(name.to_string()),
            Err(_) => Target::None,
        },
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
                let v = actions::visible_brief(plugin, slot, SURFACE_UI);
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
                action: Some(HostAction::Players.action()),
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
                action: Some(HostAction::Commands.action()),
                ..Default::default()
            },
        ));
    }

    out.retain(|e| !cfg.hidden(&e.id) && with_core(|c| c.has_permission(slot, &e.entry.permission)).unwrap_or(false));
    for e in &mut out {
        let rule = cfg.tile.get(&e.id);
        let wanted = rule.and_then(|r| r.section.clone()).unwrap_or_else(|| e.entry.category.clone());
        e.entry.category = cfg.section_of(if wanted.trim().is_empty() { DEFAULT_SECTION } else { &wanted });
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
    if warn && ms >= crate::log::SLOW_MS {
        crate::log::warn(&format!("slow: hub: collecting entries took {ms:.1} ms (slowest, tiles+actions ms: {}){}", slowest(&costs), crate::stolen::note(ms)));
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
                image: FOLDER_IMAGES.iter().find(|(f, _)| *f == name).map(|(_, i)| i.to_string()).unwrap_or_else(|| first.entry.image.clone()),
                category: first.entry.category.clone(),
                order: first.entry.order,
                highlight: inside.iter().any(|e| e.entry.highlight),
                action: Some(HostAction::Folder(name.clone()).action()),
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
    if t == key { csrs_abi::actions::label(name) } else { t }
}

fn folded(slot: i32, all: Vec<Entry>) -> Vec<Entry> {
    let l = crate::lang::of(slot);
    fold(all, |name| folder_title(&l, name))
}

/// A folder's page: its tiles, in the hub's frame. The game modes' says which
/// one is running, and has the tile that ends it for whoever may.
fn draw_folder(slot: i32, name: &str, page: usize) {
    let l = crate::lang::of(slot);
    let mut list: Vec<Entry> = entries(slot).into_iter().filter(|e| e.entry.folder == name).collect();
    list.sort_by(|a, b| b.entry.highlight.cmp(&a.entry.highlight).then(a.entry.order.cmp(&b.entry.order)));
    let mut tiles: Vec<Tile> = list.iter().map(tile).collect();
    let mut w = frame(folder_title(&l, name), String::new(), Some(HostAction::Hub));
    if name == FOLDER_MODES
        && let Some(key) = crate::modes::running_except("")
    {
        w.subtitle = l.f("mode_running", &[("mode", &crate::modes::title(&key))]);
        let stop = actions::visible(&key, slot, SURFACE_UI).into_iter().filter(|s| s.mode_stop);
        tiles.splice(0..0, stop.map(|s| Tile { title: s.title, image: s.image, action: Some(HostAction::Act { plugin: key.clone(), action: s.name, args: Vec::new() }.action()), ..Default::default() }));
    }
    let pages = tiles.len().div_ceil(PER_PAGE).max(1);
    let page = page.min(pages - 1);
    w.tiles = tiles.into_iter().skip(page * PER_PAGE).take(PER_PAGE).collect();
    w.pager = pager(page, pages, |page| HostAction::FolderPage { name: name.into(), page });
    if w.tiles.is_empty() {
        w.text = l.t("nothing");
    }
    crate::flow::at_hub(slot);
    show_page(slot, w);
}

/// Sections that have tiles, in the owner's order.
pub fn tabs(cfg: &MenuConfig, entries: &[Entry]) -> Vec<String> {
    cfg.section.iter().map(|s| s.id.clone()).filter(|id| entries.iter().any(|e| &e.entry.category == id)).collect()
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

/// Another tab or page of the hub that is on screen, from the tiles just shown.
fn turn(slot: i32, tab: Option<String>, page: Option<usize>) {
    let shown = nav(slot, |n| n.shown.as_ref().filter(|(at, _)| at.elapsed() < SHOWN_FOR).map(|(_, all)| all.clone()));
    match shown {
        Some(all) if ui::host_window_open(slot) && crate::flow::is_at_hub(slot) => draw(slot, &config(), folded(slot, all), tab, page),
        _ => open(slot, tab, page),
    }
}

/// Opens (or redraws) the hub for a player on `tab`/`page` (None: keep the last ones).
pub fn open(slot: i32, tab: Option<String>, page: Option<usize>) {
    let all = entries(slot);
    nav(slot, |n| n.shown = Some((Instant::now(), all.clone())));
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
    let (last_tab, last_page) = nav(slot, |n| (n.tab.clone(), n.page));
    let tab = tab.or(last_tab).filter(|t| tabs.contains(t)).or_else(|| tabs.first().cloned()).unwrap_or_else(|| cfg.section[0].id.clone());
    let list = in_tab(&all, &tab);
    let pages = list.len().div_ceil(PER_PAGE).max(1);
    let page = page.unwrap_or(last_page).min(pages - 1);
    nav(slot, |n| {
        n.tab = Some(tab.clone());
        n.page = page;
    });
    crate::flow::at_hub(slot);

    let name = with_core(|c| c.player(slot).map(|p| p.name.clone())).flatten().unwrap_or_default();
    let l = crate::lang::of(slot);
    let mut w = frame(l.t("menu"), name, None);
    // One section: no tabs to think about.
    if tabs.len() > 1 {
        for t in &tabs {
            w.tabs.push(Tab { label: cfg.title(t, &l), active: *t == tab, action: Some(HostAction::Tab(t.clone()).action()) });
        }
    }
    w.tiles = list.iter().skip(page * PER_PAGE).take(PER_PAGE).map(|e| tile(e)).collect();
    if list.is_empty() {
        w.text = l.t("empty_tab");
    }
    w.pager = pager(page, pages, HostAction::Page);
    w.footer = l.f("bind_hint", &[("command", &crate::state::console_command("menu"))]);
    show_page(slot, w);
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

/// Hub tiles run in their plugin: remember which one, so its windows get a back arrow.
fn tag(plugin: &str, a: Action) -> Action {
    if a.host_name().is_none() {
        return HostAction::Launch { plugin: plugin.into(), handler: a.handler, payload: a.payload }.action();
    }
    match HostAction::decode(&a) {
        Ok(h) => resolve_self(plugin, h).action(),
        Err(_) => a,
    }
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
            let (owner, a) = match a.host_name() {
                None => (e.plugin.clone(), a.clone()),
                Some(_) => match HostAction::decode(a).map(|h| resolve_self(&e.plugin, h)) {
                    Ok(h) if has_chat_form(&h) => (HOST.to_string(), h.action()),
                    // Host pages that only exist on screen have no chat form.
                    _ => continue,
                },
            };
            let label = if tabs.len() > 1 { format!("{} · {}", cfg.title(t, &l), e.entry.title) } else { e.entry.title.clone() };
            items.push((owner, ChatMenuItem { label, handler: a.handler, payload: a.payload, disabled: false }));
        }
    }
    menus::open_for(slot, l.t("menu"), items, chat_menu_pick);
}

/// A pick in the chat menu of the hub's tiles: a plugin's handler, or the host's.
fn chat_menu_pick(slot: i32, owner: &str, item: &ChatMenuItem) {
    if owner == HOST {
        chat_pick(slot, &Action { handler: item.handler.clone(), payload: item.payload.clone() });
    } else {
        dispatch::run_named_for(owner, &item.handler, &item.payload, slot);
    }
}

/// The host tiles `chat_pick` can do in chat.
fn has_chat_form(a: &HostAction) -> bool {
    matches!(a, HostAction::Act { .. } | HostAction::Group { .. } | HostAction::Commands)
}

/// A chat-menu pick of a host tile (players without the kit): run what needs no
/// more input, otherwise say what to type.
fn chat_pick(slot: i32, a: &Action) {
    let say = |msg: &str| crate::commands::reply(slot, true, msg);
    let l = crate::lang::of(slot);
    match HostAction::decode(a) {
        Ok(HostAction::Act { plugin, action, args }) => {
            let Some(spec) = actions::spec(&plugin, &action, slot) else { return };
            if spec.params.iter().filter(|p| !p.optional).count() > args.len() {
                return say(&l.f("chat_type", &[("title", &spec.title), ("usage", &actions::chat_usage(&spec))]));
            }
            let out = actions::run(&plugin, &action, args, slot, SURFACE_CHAT);
            if !out.message.is_empty() {
                say(&out.message);
            }
        }
        Ok(HostAction::Group { plugin, group }) => {
            for s in actions::visible(&plugin, slot, SURFACE_CHAT).iter().filter(|s| s.group == group) {
                say(&l.f("chat_command", &[("usage", &actions::chat_usage(s)), ("title", &s.title)]));
            }
        }
        Ok(HostAction::Commands) => say(&l.f("chat_help", &[("usage", &crate::state::chat_command("help"))])),
        Ok(_) => {}
        Err(e) => crate::log::warn(&format!("hub: bad chat menu pick {}: {e}", a.handler)),
    }
}

/// Runs an `@csrs:` button drawn by `plugin`.
pub fn host_click(slot: i32, plugin: &str, a: &Action) {
    let action = match HostAction::decode(a) {
        Ok(h) => resolve_self(plugin, h),
        Err(e) => return crate::log::line(crate::log::Level::Warning, plugin, &format!("bad button {}: {e}", a.handler)),
    };
    if plugin != HOST && !action.may_be_drawn_by(plugin) {
        return crate::log::line(crate::log::Level::Warning, plugin, &format!("button {} refused: a plugin's button may only run its own actions, groups and tiles, or move around the menu", a.handler));
    }
    if crate::flow::click(slot, &action) {
        return;
    }
    match action {
        HostAction::Hub => open(slot, None, None),
        HostAction::Folder(name) => draw_folder(slot, &name, 0),
        HostAction::FolderPage { name, page } => draw_folder(slot, &name, page),
        HostAction::Tab(tab) => turn(slot, Some(tab), Some(0)),
        HostAction::Page(page) => turn(slot, None, Some(page)),
        HostAction::Launch { plugin, handler, payload } => {
            set_launched(slot, Some(plugin.clone()));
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
    fn windows_from_the_menu_keep_their_side() {
        let framed = |mut w: Window| {
            frame_as_page(&mut w);
            assert_eq!(w.back, Some(HostAction::Hub.action()));
            (w.position, w.width)
        };
        let s = String::from;
        assert_eq!(framed(Window { width: s("s"), ..Default::default() }), (s(POSITION_DEFAULT), s(MENU_WIDTH)));
        assert_eq!(framed(Window { position: s("right"), width: s("s"), ..Default::default() }), (s("right"), s("s")));
        assert_eq!(framed(Window { floating: true, width: s("s"), ..Default::default() }), (s(POSITION_DEFAULT), s("s")));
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
    fn plugin_buttons_only_reach_their_own_plugin() {
        let drawn_by = |plugin: &str, a: HostAction| resolve_self(plugin, a).may_be_drawn_by(plugin);
        assert!(drawn_by("practice", HostAction::ActSelf { action: "spray".into(), args: Vec::new() }));
        assert!(drawn_by("practice", HostAction::GroupSelf("nades".into())));
        assert!(drawn_by("practice", HostAction::Hub) && drawn_by("practice", HostAction::Tab("play".into())));
        assert!(drawn_by("practice", HostAction::Launch { plugin: "practice".into(), handler: "open".into(), payload: Vec::new() }));
        assert!(!drawn_by("practice", HostAction::Launch { plugin: "admin".into(), handler: "ban".into(), payload: Vec::new() }), "another plugin's handler");
        assert!(!drawn_by("practice", HostAction::Act { plugin: "admin".into(), action: "ban".into(), args: vec!["#1".into()] }));
        assert!(!drawn_by("practice", HostAction::Group { plugin: "admin".into(), group: "players".into() }));
        assert!(!drawn_by("practice", HostAction::Confirm), "the host's own form");
    }

    #[test]
    fn plugin_buttons_resolve() {
        let a = tag("practice", Action { handler: "open".into(), payload: vec![1, 2] });
        assert_eq!(HostAction::decode(&a), Ok(HostAction::Launch { plugin: "practice".into(), handler: "open".into(), payload: vec![1, 2] }));
        assert_eq!(HostAction::decode(&tag("practice", HostAction::Hub.action())), Ok(HostAction::Hub));
        let g = tag("admin", HostAction::GroupSelf("maps".into()).action());
        assert_eq!(HostAction::decode(&g), Ok(HostAction::Group { plugin: "admin".into(), group: "maps".into() }));
        assert!(matches!(target(Some(&HostAction::ActSelf { action: "spray".into(), args: Vec::new() }.action())), Target::Action(n) if n == "spray"));
        assert_eq!(slug("Map vote!"), "map_vote");
    }

    #[test]
    fn host_actions_round_trip() {
        use HostAction::*;
        let s = |x: &str| x.to_string();
        let all = [
            ActSelf { action: s("kick"), args: vec![s("#3")] },
            GroupSelf(s("maps")),
            Hub,
            Tab(s("me")),
            Page(2),
            Folder(s("modes")),
            Launch { plugin: s("shop"), handler: s("open"), payload: vec![1, 2] },
            Commands,
            Players,
            Plugin(s("admin")),
            Player(7),
            Group { plugin: s("admin"), group: s("maps") },
            Act { plugin: s("admin"), action: s("kick"), args: vec![s("#3")] },
            Pick { value: s("#3"), label: s("Bob") },
            Skip,
            FormPick { index: 1, value: s("30m"), label: s("30 min") },
            FormType(1),
            Type,
            Confirm,
            Replace,
            Cancel,
            FormPage(3),
            Back,
        ];
        for a in all {
            assert_eq!(HostAction::decode(&a.action()), Ok(a.clone()), "{a:?}");
        }
        // What the SDK sends (csrs::ui::run_action, open_group, hub_action).
        let sdk = Action::host(HOST_ACT_SELF, rmp_serde::to_vec(&("kick", vec![s("#3")])).unwrap());
        assert_eq!(HostAction::decode(&sdk), Ok(ActSelf { action: s("kick"), args: vec![s("#3")] }));
        assert_eq!(HostAction::decode(&Action::host(HOST_GROUP_SELF, rmp_serde::to_vec("maps").unwrap())), Ok(GroupSelf(s("maps"))));
        assert_eq!(HostAction::decode(&Action::host(HOST_HUB, rmp_serde::to_vec(&()).unwrap())), Ok(Hub));
        // A bad payload or name is an error, not a silent no-op.
        assert!(HostAction::decode(&Action::host("act", vec![1])).is_err());
        assert!(HostAction::decode(&Action::host("view", Vec::new())).is_err());
        assert!(HostAction::decode(&Action { handler: s("open"), payload: Vec::new() }).is_err());
    }
}
