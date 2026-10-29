//! The csrs UI kit: draws plugins' windows, status strips, info panels, toasts,
//! banners and prompts onto the `csrs_ui` Panorama layout (one `custom_hud_layout`
//! entity, published as a Workshop addon from `addon/`), per player, and routes
//! button clicks back to the plugin that drew the button (its `#[handler]` +
//! payload, like menus).
//!
//! Every draw writes the whole component, so the client always converges on the
//! last spec. Exclusive class groups (icons, accents, tones, bar steps) remember
//! what they applied so only the change is sent.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use csrs_abi::ui::*;

use crate::state::{self, with_core};
use crate::{caption, dispatch, ffi};

/// Root panel that carries every dialog variable.
const ROOT: &str = "ui";
const ACCENTS: [&str; 8] = ["teal", "blue", "orange", "red", "purple", "green", "gold", "grey"];
const TONES: [&str; 5] = ["good", "bad", "warn", "info", "muted"];

#[derive(Default)]
struct Owned<T> {
    plugin: String,
    spec: T,
}

#[derive(Default)]
struct Slot {
    window: Option<Owned<Window>>,
    window_clicks: HashMap<String, (String, Action)>,
    prompt: Option<(Owned<Prompt>, Option<Instant>)>,
    prompt_clicks: HashMap<String, (String, Action)>,
    /// The overlays by slot: (spec, hides at, shown at).
    overlays: [Option<(Owned<Overlay>, Option<Instant>, Instant)>; OVERLAY_SLOTS],
    overlay_clicks: HashMap<String, (String, Action)>,
    status: Option<Owned<Status>>,
    info: Option<Owned<Info>>,
    toasts: VecDeque<(Toast, Instant)>,
    banner: Option<(Banner, Instant)>,
    /// Later banners wait their turn instead of erasing news before it can be read.
    banners: VecDeque<(Banner, Duration)>,
    /// Player turned the kit off (`!hud`).
    off: bool,
    /// (panel, group) -> class applied, for exclusive groups.
    applied: HashMap<(String, &'static str), String>,
    /// Redraw status/info after a map change (new entity).
    redraw: bool,
    /// Last hub tab and page.
    hub_tab: Option<String>,
    hub_page: usize,
    /// Plugin launched from the hub: its windows get a back arrow to it.
    from_hub: Option<String>,
    /// Pending re-send after the client loaded in (see `on_player_active`).
    settle: Option<(Instant, Settle)>,
    /// The addon's build code is on screen until then (`!uiversion`).
    build_until: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq)]
enum Settle {
    Clear,
    Redraw,
}

struct Ui {
    slots: Vec<Slot>,
    entity: Option<u32>,
    redraw_at: Option<Instant>,
    /// Class names sent to the entity: the game keeps at most 1024 and drops
    /// more without a word, so plugins' utility classes stop short of that.
    interned: HashSet<String>,
}

/// Class names plugins' blocks may bring to the entity: the game keeps 1024,
/// and the rest is room for the kit's own (its pictures alone are ~630, of
/// which a map uses a few dozen).
const CLASS_BUDGET: usize = 800;

static UI: Mutex<Option<Ui>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Ui) -> R) -> R {
    let mut g = UI.lock().unwrap_or_else(|p| p.into_inner());
    let ui = g.get_or_insert_with(|| Ui { slots: (0..state::MAX_PLAYERS).map(|_| Slot::default()).collect(), entity: None, redraw_at: None, interned: HashSet::new() });
    f(ui)
}

fn config() -> (bool, String) {
    with_core(|c| (c.config.ui_enabled, c.config.ui_layout.clone())).unwrap_or((false, String::new()))
}

// ---------------------------------------------------------------------------
// The layout entity
// ---------------------------------------------------------------------------

fn layout_of(e: *mut c_void) -> Option<String> {
    if e.is_null() || unsafe { ffi::from_cstr(ffi::shim_entity_classname(e)) } != "custom_hud_layout" {
        return None;
    }
    let mut off = 0i32;
    let name = ffi::cstring("CCSCustomHudLayout");
    let field = ffi::cstring("m_strLayout");
    if !unsafe { ffi::shim_schema_field(name.as_ptr(), field.as_ptr(), &mut off) } {
        return None;
    }
    let p = unsafe { *((e as *const u8).add(off as usize) as *const *const std::ffi::c_char) };
    (!p.is_null()).then(|| unsafe { ffi::from_cstr(p) }.into_owned())
}

/// The kit's entity, found or created. `None` before a map runs.
fn entity() -> Option<*mut c_void> {
    let (enabled, layout) = config();
    if !enabled {
        return None;
    }
    if let Some(h) = with(|u| u.entity) {
        let e = unsafe { ffi::shim_entity_by_handle(h) };
        if layout_of(e).as_deref() == Some(layout.as_str()) {
            return Some(e);
        }
    }
    // Find one (plugin reload, core restart), else create it.
    let mut cursor = std::ptr::null_mut();
    loop {
        let mut e = std::ptr::null_mut();
        cursor = unsafe { ffi::shim_entity_iter(cursor, &mut e) };
        if cursor.is_null() {
            break;
        }
        if layout_of(e).as_deref() == Some(layout.as_str()) {
            let h = unsafe { ffi::shim_entity_handle(e) };
            with(|u| u.entity = Some(h));
            return Some(e);
        }
    }
    let _t = crate::log::Timed::new("ui: creating the layout entity");
    let create = crate::host::gamedata_fn("UTIL_CreateEntityByName")?;
    let spawn = crate::host::gamedata_fn("CBaseEntity_DispatchSpawn")?;
    let create: unsafe extern "C" fn(*const std::ffi::c_char, i32) -> *mut c_void = unsafe { std::mem::transmute(create) };
    let class = ffi::cstring("custom_hud_layout");
    let e = unsafe { create(class.as_ptr(), -1) };
    if e.is_null() {
        return None;
    }
    let (k, v) = (ffi::cstring("layout"), ffi::cstring(&layout));
    unsafe { ffi::shim_dispatch_spawn_kv(spawn as *mut c_void, e, &k.as_ptr(), &v.as_ptr(), 1) };
    let h = unsafe { ffi::shim_entity_handle(e) };
    with(|u| {
        u.entity = Some(h);
        // Fresh entity: nothing applied yet.
        for s in &mut u.slots {
            s.applied.clear();
        }
        u.interned.clear();
    });
    Some(e)
}

/// Tells the engine the layout's networked state changed. The shim edits the
/// per-player states and string tables in place, which the network layer does
/// not see by itself: without this, a draw only reached clients once something
/// unrelated (a round restart, another full update) re-sent the entity.
pub(crate) fn mark_changed(e: *mut c_void) {
    static OFFSETS: std::sync::OnceLock<Vec<i32>> = std::sync::OnceLock::new();
    let idx = crate::host::STATE_CHANGED_INDEX.load(std::sync::atomic::Ordering::Relaxed);
    if idx < 0 || e.is_null() {
        return;
    }
    let offsets = OFFSETS.get_or_init(|| {
        ["m_vecPanelIds", "m_vecClassNames", "m_vecDialogVariableNames", "m_vecPlayerLayoutStates", "m_globalLayoutState"]
            .iter()
            .filter_map(|f| ffi::schema_field("CCSCustomHudLayout", f))
            .collect()
    });
    for off in offsets {
        unsafe { ffi::shim_state_changed(e, *off, idx) };
    }
}

// ---------------------------------------------------------------------------
// Drawing primitives
// ---------------------------------------------------------------------------

struct Pen {
    e: *mut c_void,
    slot: i32,
}

impl Pen {
    fn class(&self, panel: &str, class: &str, on: bool) {
        if on {
            with(|u| {
                if !u.interned.contains(class) {
                    u.interned.insert(class.to_string());
                }
            });
        }
        let (p, c) = (ffi::cstring(panel), ffi::cstring(class));
        unsafe { ffi::shim_hud_set_class(self.e, self.slot, p.as_ptr(), c.as_ptr(), on as i32) };
    }
    fn on(&self, panel: &str, on: bool) {
        self.class(panel, "on", on);
    }
    fn text(&self, var: &str, value: &str) {
        let (p, n, v) = (ffi::cstring(ROOT), ffi::cstring(var), ffi::cstring(value));
        unsafe { ffi::shim_hud_set_text(self.e, self.slot, p.as_ptr(), n.as_ptr(), v.as_ptr(), true) };
    }
    /// One class out of a group (`None` = none of them).
    fn exclusive(&self, panel: &str, group: &'static str, class: Option<String>) {
        let key = (panel.to_string(), group);
        let old = with(|u| u.slots[self.slot as usize].applied.get(&key).cloned());
        if old == class {
            return;
        }
        if let Some(o) = &old {
            self.class(panel, o, false);
        }
        if let Some(c) = &class {
            self.class(panel, c, true);
        }
        with(|u| match class {
            Some(c) => u.slots[self.slot as usize].applied.insert(key, c),
            None => u.slots[self.slot as usize].applied.remove(&key),
        });
    }
    /// A panel's classes chosen by a plugin (a block's kind, state and
    /// utilities): only the difference from the last draw is sent, and a new
    /// name past the entity's class budget is left out.
    fn set(&self, panel: &str, classes: &[String]) {
        let key = (panel.to_string(), "set");
        let old = with(|u| u.slots[self.slot as usize].applied.get(&key).cloned()).unwrap_or_default();
        let old: Vec<&str> = old.split(' ').filter(|c| !c.is_empty()).collect();
        for o in &old {
            if !classes.iter().any(|c| c == o) {
                self.class(panel, o, false);
            }
        }
        let mut now: Vec<&str> = Vec::with_capacity(classes.len());
        // The entity's own count (right after a core reload too); ours if the
        // shim can't tell.
        let count = match unsafe { ffi::shim_hud_count(self.e, 1) } {
            n if n >= 0 => n as usize,
            _ => with(|u| u.interned.len()),
        };
        let mut added = 0;
        for c in classes {
            if !old.contains(&c.as_str()) {
                let known = with(|u| u.interned.contains(c.as_str()));
                let room = known || count + added < CLASS_BUDGET;
                if room && !known {
                    added += 1;
                }
                if !room {
                    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        crate::log::warn(&format!("ui: blocks have used the HUD's {CLASS_BUDGET} class names this map; new ones (\"{c}\") are left out"));
                    }
                    continue;
                }
                self.class(panel, c, true);
            }
            now.push(c);
        }
        let now = now.join(" ");
        with(|u| u.slots[self.slot as usize].applied.insert(key, now));
    }
    fn capture(&self, on: bool) {
        unsafe { ffi::shim_hud_capture(self.e, self.slot, on as i32) };
    }
}

/// Class names come from plugins: keep them to a safe charset.
fn clean(s: &str) -> Option<String> {
    let ok = !s.is_empty() && s.len() <= 48 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then(|| s.to_ascii_lowercase())
}

fn accent(s: &str) -> Option<String> {
    let a = if s.is_empty() { "teal" } else { s };
    ACCENTS.contains(&a).then(|| format!("acc-{a}"))
}

fn tone(s: &str) -> Option<String> {
    TONES.contains(&s).then(|| format!("tone-{s}"))
}

/// A side's look on a window, banner or prompt (`th-t`, `th-ct`).
fn theme(s: &str) -> Option<String> {
    THEMES.contains(&s).then(|| format!("th-{s}"))
}

/// The colour of a prompt option's big tile: a tone or a side.
fn option_tone(s: &str) -> Option<String> {
    (TONES.contains(&s) || THEMES.contains(&s)).then(|| format!("tone-{s}"))
}

/// What a copy of the addon without the board shows instead: a list row per
/// picture ("AK-47", "Full buy · Primary"), clicking what the picture clicks.
fn column_rows(columns: &[Column]) -> Vec<Row> {
    let mut rows = Vec::new();
    for c in columns.iter().take(COLUMNS) {
        for t in c.items.iter().take(COLUMN_ITEMS) {
            let sub = if t.sub.is_empty() { c.title.clone() } else { format!("{} · {}", c.title, t.sub) };
            rows.push(Row { title: t.title.clone(), sub, icon: t.image.clone(), active: t.active, disabled: t.disabled, action: t.action.clone(), ..Default::default() });
        }
    }
    rows.truncate(ROWS);
    rows
}

/// What a copy of the addon without blocks shows instead: a list row per
/// block that says something, clicking what the block clicks.
fn block_rows(rows: &[BlockRow]) -> Vec<Row> {
    let mut out = Vec::new();
    for b in rows.iter().flat_map(|r| r.blocks.iter()) {
        if b.title.is_empty() || matches!(b.kind.as_str(), "spacer" | "divider") {
            continue;
        }
        let tone = match b.tone.as_str() {
            "primary" | "t" | "ct" => "info",
            "danger" => "bad",
            t if TONES.contains(&t) => t,
            _ if b.kind == "heading" => "muted",
            _ => "",
        };
        out.push(Row { title: b.title.clone(), sub: b.sub.clone(), meta: b.badge.clone(), icon: b.image.clone(), tone: tone.into(), active: b.active, disabled: b.disabled, action: b.action.clone(), ..Default::default() });
    }
    out.truncate(ROWS);
    out
}

/// Utility classes the addon doesn't have: said once per plugin and class.
fn warn_unknown(plugin: &str, unknown: &[String]) {
    static SAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    if unknown.is_empty() {
        return;
    }
    let mut g = SAID.lock().unwrap_or_else(|p| p.into_inner());
    let said = g.get_or_insert_with(HashSet::new);
    let new: Vec<&str> = unknown.iter().filter(|u| said.insert(format!("{plugin} {u}"))).map(String::as_str).collect();
    if !new.is_empty() {
        crate::log::warn(&format!("ui: {plugin}: no such block class: {} (addon/ui_classes.txt lists them)", new.join(", ")));
    }
}

/// Where blocks are drawn: the window's pool (`b`) or the overlay's (`o`).
struct BlockPool {
    container: &'static str,
    /// Rows `<p>r<r>`, cells `<p><r>_<c>`, texts `<p>t / <p>s / <p>b<r>_<c>`.
    prefix: &'static str,
    size: crate::blocks::Pool,
}

const WINDOW_BLOCKS: BlockPool = BlockPool { container: "w_blocks", prefix: "b", size: crate::blocks::WINDOW };
const OVERLAY_BLOCKS: [BlockPool; OVERLAY_SLOTS] = [
    BlockPool { container: "ov", prefix: "o", size: crate::blocks::OVERLAY },
    BlockPool { container: "ov1", prefix: "p", size: crate::blocks::OVERLAY },
    BlockPool { container: "ov2", prefix: "q", size: crate::blocks::OVERLAY },
];

/// The slot an overlay goes in: the plugin's own of that name, else a free
/// one, else the one shown the longest. `slots`: (plugin, name, shown at).
fn overlay_slot(slots: &[Option<(&str, &str, Instant)>], plugin: &str, name: &str) -> usize {
    slots
        .iter()
        .position(|s| s.is_some_and(|(p, n, _)| p == plugin && n == name))
        .or_else(|| slots.iter().position(Option::is_none))
        .unwrap_or_else(|| slots.iter().enumerate().min_by_key(|(_, s)| s.map(|(_, _, t)| t)).map(|(i, _)| i).unwrap_or(0))
}

fn draw_blocks(pen: &Pen, plugin: &str, rows: &[BlockRow], pool: &BlockPool, clicks: &mut Clicks) {
    let plan = crate::blocks::plan(rows, pool.size, icon);
    warn_unknown(plugin, &plan.unknown);
    let p = pool.prefix;
    if pool.container == "w_blocks" {
        pen.on(pool.container, !plan.rows.is_empty());
    }
    if plan.rows.is_empty() {
        return;
    }
    for r in 0..pool.size.rows {
        let rid = format!("{p}r{r}");
        let Some(row) = plan.rows.get(r) else {
            pen.on(&rid, false);
            continue;
        };
        pen.on(&rid, true);
        pen.set(&rid, &row.classes);
        for c in 0..pool.size.cols {
            let id = format!("{p}{r}_{c}");
            let Some(cell) = row.cells.get(c) else {
                pen.on(&id, false);
                continue;
            };
            pen.on(&id, true);
            pen.set(&id, &cell.classes);
            pen.exclusive(&format!("{id}_img"), "icon", cell.image.clone());
            pen.text(&format!("{p}t{r}_{c}"), &cell.title);
            pen.text(&format!("{p}s{r}_{c}"), &cell.sub);
            pen.text(&format!("{p}b{r}_{c}"), &cell.badge);
            bind(clicks, plugin, id, &cell.action, cell.enabled);
        }
    }
}

/// True if a tile picture is shown whole above the caption instead of filling
/// the tile: weapon renders, icons, and anything asked for with `@fit`.
fn fitted(image: &str) -> bool {
    image.starts_with("w-") || image.starts_with("i-") || image.ends_with(FIT)
}

/// `@fit` after a picture's name: show it whole (see `fitted`).
const FIT: &str = "@fit";

fn icon(s: &str) -> Option<String> {
    let s = s.strip_suffix(FIT).unwrap_or(s);
    clean(s).map(|c| format!("ic-{c}"))
}

/// Bar fill class (5% steps).
pub fn step(percent: f32) -> String {
    let p = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 };
    format!("p{}", (p / 5.0).round() as u32)
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

type Clicks = HashMap<String, (String, Action)>;

fn bind(clicks: &mut Clicks, plugin: &str, id: String, action: &Option<Action>, enabled: bool) {
    if let (true, Some(a)) = (enabled, action)
        && !a.handler.is_empty()
    {
        // `@csrs:` actions run in the host whoever drew the button.
        let a = crate::hub::resolve_self(plugin, a.clone());
        let owner = if a.handler.starts_with(CORE_ACTION_PREFIX) { crate::hub::HOST } else { plugin };
        clicks.insert(id, (owner.to_string(), a));
    }
}

fn draw_window(pen: &Pen, w: Option<&Owned<Window>>) -> Clicks {
    let mut clicks = Clicks::new();
    let Some(Owned { plugin, spec: w }) = w else {
        pen.class("win", "open", false);
        return clicks;
    };
    pen.exclusive("win", "accent", accent(&w.accent));
    pen.exclusive("win", "theme", theme(&w.theme));
    pen.exclusive("win", "pos", ["left", "right"].contains(&w.position.as_str()).then(|| format!("pos-{}", w.position)));
    pen.exclusive("win", "width", ["s", "l"].contains(&w.width.as_str()).then(|| format!("w-{}", w.width)));
    pen.text("w_title", &w.title);
    pen.text("w_sub", &w.subtitle);
    pen.on("win_back", w.back.is_some());
    bind(&mut clicks, plugin, "win_back".into(), &w.back, true);
    pen.on("win_close", w.closable);

    // The header switch. A copy of the addon without it gets it as tabs (when
    // the window has none), which the newer copy hides (`fb-tabs`).
    let switch = &w.switch[..w.switch.len().min(SWITCHES)];
    pen.on("w_switch", !switch.is_empty());
    if !switch.is_empty() {
        for i in 0..SWITCHES {
            let id = format!("sw{i}");
            let Some(t) = switch.get(i) else {
                pen.on(&id, false);
                continue;
            };
            pen.on(&id, true);
            pen.class(&id, "active", t.active);
            pen.text(&id, &t.label);
            bind(&mut clicks, plugin, id, &t.action, true);
        }
    }
    let fb_tabs = w.tabs.is_empty() && !switch.is_empty();
    pen.class("win", "fb-tabs", fb_tabs);
    let tabs = if fb_tabs { switch } else { &w.tabs[..w.tabs.len().min(TABS)] };
    pen.on("w_tabs", !tabs.is_empty());
    for i in 0..TABS {
        let id = format!("tab{i}");
        match tabs.get(i) {
            Some(t) => {
                pen.on(&id, true);
                pen.class(&id, "active", t.active);
                pen.text(&format!("tab{i}"), &t.label);
                bind(&mut clicks, plugin, id, &t.action, true);
            }
            None => pen.on(&id, false),
        }
    }
    let chips = &w.chips[..w.chips.len().min(CHIPS)];
    pen.on("w_chips", !chips.is_empty());
    for i in 0..CHIPS {
        let id = format!("chip{i}");
        match chips.get(i) {
            Some(t) => {
                pen.on(&id, true);
                pen.class(&id, "active", t.active);
                pen.text(&format!("chip{i}"), &t.label);
                bind(&mut clicks, plugin, id, &t.action, true);
            }
            None => pen.on(&id, false),
        }
    }
    pen.on("w_text", !w.text.is_empty());
    pen.text("w_text", &w.text);
    draw_blocks(pen, plugin, &w.blocks, &WINDOW_BLOCKS, &mut clicks);

    let tiles = &w.tiles[..w.tiles.len().min(TILES)];
    pen.on("w_tiles", !tiles.is_empty());
    let cards = w.tile_style == TILE_CARDS;
    pen.class("w_tiles", "cards", cards);
    let room = caption::tile_room(&w.width, cards);
    for i in 0..TILES {
        let id = format!("tile{i}");
        match tiles.get(i) {
            Some(t) => {
                pen.on(&id, true);
                pen.class(&id, "active", t.active);
                pen.class(&id, "disabled", t.disabled);
                pen.class(&id, "struck", t.struck);
                // Nothing behind it: it shouldn't look like a button.
                pen.class(&id, "inert", t.action.is_none() && !t.disabled);
                pen.exclusive(&format!("tile{i}_img"), "icon", icon(&t.image));
                // Weapon renders and icons are fitted; map screenshots fill the tile.
                pen.class(&format!("tile{i}_img"), "fit", fitted(&t.image));
                // The game's icons stay icon-sized where weapon renders fill a card.
                pen.class(&format!("tile{i}_img"), "icon", t.image.starts_with("i-"));
                pen.on(&format!("tile{i}_gl"), !t.glyph.is_empty());
                pen.text(&format!("tgl{i}"), &t.glyph);
                pen.text(&format!("ti{i}"), &caption::one_line(&t.title, room, caption::TILE_TITLE));
                pen.text(&format!("ts{i}"), &caption::one_line(&t.sub, room, if cards { caption::CARD_SUB } else { caption::TILE_SUB }));
                bind(&mut clicks, plugin, id, &t.action, !t.disabled);
            }
            None => pen.on(&id, false),
        }
    }

    // The board. A copy of the addon without it gets it as list rows (when the
    // window has none), which the newer copy hides (`fb-rows`).
    let columns = &w.columns[..w.columns.len().min(COLUMNS)];
    pen.on("w_cols", !columns.is_empty());
    if !columns.is_empty() {
        let room = caption::item_room(&w.width, columns.len());
        for c in 0..COLUMNS {
            let id = format!("col{c}");
            let Some(col) = columns.get(c) else {
                pen.on(&id, false);
                continue;
            };
            pen.on(&id, true);
            pen.class(&id, "active", col.active);
            pen.class(&id, "last", c + 1 == columns.len());
            pen.text(&format!("ch{c}"), &col.title);
            pen.on(&format!("col{c}_b"), !col.badge.is_empty());
            pen.text(&format!("cb{c}"), &col.badge);
            pen.on(&format!("col{c}_s"), !col.sub.is_empty());
            pen.text(&format!("cs{c}"), &col.sub);
            for k in 0..COLUMN_ITEMS {
                let iid = format!("colit{c}_{k}");
                let Some(t) = col.items.get(k) else {
                    pen.on(&iid, false);
                    continue;
                };
                pen.on(&iid, true);
                pen.class(&iid, "active", t.active);
                pen.class(&iid, "disabled", t.disabled);
                pen.class(&iid, "inert", t.action.is_none() && !t.disabled);
                pen.exclusive(&format!("{iid}_img"), "icon", icon(&t.image));
                pen.class(&format!("{iid}_img"), "icon", t.image.starts_with("i-"));
                pen.text(&format!("cit{c}_{k}"), &caption::one_line(&t.title, room, caption::ITEM_TITLE));
                pen.text(&format!("cis{c}_{k}"), &caption::one_line(&t.sub, room, caption::ITEM_SUB));
                bind(&mut clicks, plugin, iid, &t.action, !t.disabled);
            }
        }
    }
    let fb_rows = w.rows.is_empty() && !columns.is_empty();
    pen.class("win", "fb-rows", fb_rows);
    // The same for blocks: list rows only an older copy of the addon shows.
    let fb_blocks = w.rows.is_empty() && columns.is_empty() && !w.blocks.is_empty();
    pen.class("win", "fb-blocks", fb_blocks);
    let rows: Cow<[Row]> = if fb_rows {
        Cow::Owned(column_rows(columns))
    } else if fb_blocks {
        Cow::Owned(block_rows(&w.blocks))
    } else {
        Cow::Borrowed(&w.rows[..w.rows.len().min(ROWS)])
    };
    let rows = &rows[..];
    pen.on("w_list", !rows.is_empty());
    for i in 0..ROWS {
        let id = format!("row{i}");
        let Some(r) = rows.get(i) else {
            pen.on(&id, false);
            continue;
        };
        pen.on(&id, true);
        pen.class(&id, "active", r.active);
        pen.class(&id, "disabled", r.disabled);
        pen.exclusive(&id, "tone", tone(&r.tone));
        let ic = icon(&r.icon);
        pen.on(&format!("row{i}_ic"), ic.is_some());
        pen.exclusive(&format!("row{i}_ic"), "icon", ic);
        pen.text(&format!("r{i}"), &r.title);
        pen.text(&format!("rs{i}"), &r.sub);
        pen.text(&format!("rm{i}"), &r.meta);
        pen.class(&format!("row{i}_hit"), "inert", r.action.is_none());
        bind(&mut clicks, plugin, format!("row{i}_hit"), &r.action, !r.disabled);
        for a in 0..ROW_ACTIONS {
            let aid = format!("row{i}_a{a}");
            match r.actions.get(a) {
                Some(ra) => {
                    pen.on(&aid, true);
                    pen.exclusive(&aid, "style", ["primary", "danger"].contains(&ra.style.as_str()).then(|| ra.style.clone()));
                    pen.text(&format!("ra{i}_{a}"), &ra.label);
                    bind(&mut clicks, plugin, aid, &ra.action, !r.disabled);
                }
                None => pen.on(&aid, false),
            }
        }
    }

    let grid = &w.grid[..w.grid.len().min(GRID_ROWS)];
    pen.on("w_grid", !grid.is_empty());
    for r in 0..GRID_ROWS {
        let gid = format!("grow{r}");
        let Some(g) = grid.get(r) else {
            pen.on(&gid, false);
            continue;
        };
        pen.on(&gid, true);
        pen.class(&gid, "duo", g.style == GRID_DUO);
        pen.on(&format!("grow{r}_h"), !g.title.is_empty());
        pen.text(&format!("gh{r}"), &g.title);
        for c in 0..GRID_COLS {
            let id = format!("cell{r}_{c}");
            match g.cells.get(c) {
                Some(cell) => {
                    pen.on(&id, true);
                    pen.class(&id, "active", cell.active);
                    pen.class(&id, "disabled", cell.disabled);
                    pen.class(&id, "danger", cell.style == "danger");
                    pen.class(&id, "primary", cell.style == "primary");
                    pen.text(&format!("c{r}_{c}"), &cell.label);
                    bind(&mut clicks, plugin, id, &cell.action, !cell.disabled);
                }
                None => pen.on(&id, false),
            }
        }
    }

    pen.on("w_pager", w.pager.is_some());
    if let Some(p) = &w.pager {
        pen.text("w_page", &p.label);
        pen.class("pg_prev", "disabled", p.prev.is_none());
        pen.class("pg_next", "disabled", p.next.is_none());
        bind(&mut clicks, plugin, "pg_prev".into(), &p.prev, true);
        bind(&mut clicks, plugin, "pg_next".into(), &p.next, true);
    }
    pen.on("w_foot", !w.footer.is_empty());
    pen.text("w_foot", &w.footer);
    pen.class("win", "open", true);
    clicks
}

fn draw_overlay(pen: &Pen, pool: &BlockPool, o: Option<&Owned<Overlay>>) -> Clicks {
    let mut clicks = Clicks::new();
    let id = pool.container;
    let Some(Owned { plugin, spec: o }) = o else {
        pen.on(id, false);
        return clicks;
    };
    let place = if OVERLAY_PLACES.contains(&o.place.as_str()) { o.place.as_str() } else { "c" };
    let width = if OVERLAY_WIDTHS.contains(&o.width.as_str()) { o.width.as_str() } else { "m" };
    pen.exclusive(id, "place", Some(format!("ov-{place}")));
    pen.exclusive(id, "width", Some(format!("ov-w-{width}")));
    pen.exclusive(id, "theme", theme(&o.theme));
    pen.exclusive(id, "accent", accent(&o.accent));
    pen.class(id, "ov-panel", o.panel);
    draw_blocks(pen, plugin, &o.rows, pool, &mut clicks);
    pen.on(id, true);
    clicks
}

fn draw_status(pen: &Pen, s: Option<&Owned<Status>>) {
    let Some(Owned { spec: s, .. }) = s else {
        pen.on("st", false);
        return;
    };
    pen.exclusive("st", "accent", accent(&s.accent));
    pen.on("st_badge", !s.badge.is_empty());
    pen.text("st_b", &s.badge);
    for i in 0..STATUS_SEGS {
        let id = format!("st{i}");
        let seg = s.segments.get(i).filter(|g| !g.text.is_empty());
        pen.on(&id, seg.is_some());
        pen.exclusive(&id, "tone", seg.and_then(|g| tone(&g.tone)));
        pen.text(&id, seg.map(|g| g.text.as_str()).unwrap_or(""));
    }
    pen.on("st_hint", !s.hint.is_empty());
    pen.text("st_h", &s.hint);
    pen.on("st", true);
}

fn draw_info(pen: &Pen, s: Option<&Owned<Info>>) {
    let Some(Owned { spec: s, .. }) = s else {
        pen.on("info", false);
        return;
    };
    pen.exclusive("info", "accent", accent(&s.accent));
    pen.exclusive("info", "pos", (s.position == "right").then(|| "pos-right".to_string()));
    pen.on("i_title", !s.title.is_empty());
    pen.text("i_title", &s.title);
    for i in 0..INFO_LINES {
        let id = format!("il{i}");
        let line = s.lines.get(i);
        pen.on(&id, line.is_some());
        pen.exclusive(&id, "tone", line.and_then(|l| tone(&l.tone)));
        pen.text(&format!("ik{i}"), line.map(|l| l.key.as_str()).unwrap_or(""));
        pen.text(&format!("iv{i}"), line.map(|l| l.value.as_str()).unwrap_or(""));
    }
    pen.on("ibar", s.bar.is_some());
    if let Some(b) = &s.bar {
        pen.exclusive("ibar_fill", "step", Some(step(b.percent)));
        pen.text("i_bar", &b.label);
    }
    pen.on("info", true);
}

fn draw_toasts(pen: &Pen, toasts: &VecDeque<(Toast, Instant)>) {
    for i in 0..TOASTS {
        let id = format!("toast{i}");
        let t = toasts.get(i).map(|(t, _)| t);
        pen.on(&id, t.is_some());
        if let Some(t) = t {
            pen.exclusive(&id, "tone", tone(if t.tone.is_empty() { "info" } else { &t.tone }));
            pen.text(&format!("tt{i}"), &t.title);
            pen.text(&format!("tx{i}"), &t.text);
        }
    }
}

fn draw_banner(pen: &Pen, b: Option<&Banner>) {
    pen.on("banner", b.is_some());
    if let Some(b) = b {
        pen.exclusive("banner", "accent", accent(&b.accent));
        pen.exclusive("banner", "theme", theme(&b.theme));
        pen.text("bn_t", &b.title);
        pen.text("bn_s", &b.sub);
    }
}

fn draw_prompt(pen: &Pen, p: Option<&Owned<Prompt>>) -> Clicks {
    let mut clicks = Clicks::new();
    let Some(Owned { plugin, spec: p }) = p else {
        pen.on("vote", false);
        return clicks;
    };
    pen.exclusive("vote", "accent", accent(&p.accent));
    pen.exclusive("vote", "theme", theme(&p.theme));
    // Two options: two big tiles (the list stays for older copies of the addon,
    // which have no tiles; the newer copy hides it under `duo`).
    let duo = p.options.len() == 2;
    pen.class("vote", "duo", duo);
    pen.text("v_q", &p.question);
    pen.text("v_foot", &p.footer);
    for i in 0..PROMPT_OPTIONS {
        let id = format!("vopt{i}");
        let Some(o) = p.options.get(i) else {
            pen.on(&id, false);
            continue;
        };
        pen.on(&id, true);
        pen.class(&id, "active", o.active);
        pen.class(&id, "disabled", o.disabled);
        pen.exclusive(&format!("vopt{i}_bar"), "step", Some(step(o.percent)));
        pen.text(&format!("vo{i}"), &o.label);
        pen.text(&format!("vc{i}"), &o.count);
        bind(&mut clicks, plugin, id, &o.action, !o.disabled);
        if duo {
            let tid = format!("vduo{i}");
            pen.class(&tid, "active", o.active);
            pen.class(&tid, "disabled", o.disabled);
            pen.class(&tid, "bar", !o.count.is_empty() || o.percent > 0.0);
            pen.exclusive(&tid, "tone", option_tone(&o.tone));
            let ic = icon(&o.icon);
            pen.on(&format!("vduo{i}_ic"), ic.is_some());
            pen.exclusive(&format!("vduo{i}_ic"), "icon", ic);
            pen.exclusive(&format!("vduo{i}_bar"), "step", Some(step(o.percent)));
            bind(&mut clicks, plugin, tid, &o.action, !o.disabled);
        }
    }
    pen.on("vote", true);
    clicks
}

/// Which parts of a slot to redraw.
#[derive(Clone, Copy)]
struct Parts {
    window: bool,
    status: bool,
    info: bool,
    toasts: bool,
    banner: bool,
    prompt: bool,
    overlay: bool,
}

/// After the client reports it is in: wait, clear its state, wait, draw it all again.
const SETTLE_AFTER: Duration = Duration::from_millis(1500);
const SETTLE_GAP: Duration = Duration::from_millis(400);

const ALL: Parts = Parts { window: true, status: true, info: true, toasts: true, banner: true, prompt: true, overlay: true };
const NONE: Parts = Parts { window: false, status: false, info: false, toasts: false, banner: false, prompt: false, overlay: false };

fn draw(slot: i32, parts: Parts) {
    // csrs is unloading at shutdown: the HUD entity may already be gone (a
    // write to it crashed the server on every stop).
    if crate::plugins::shutting_down() {
        return;
    }
    let Some(e) = entity() else { return };
    let _t = crate::log::Timed::new("ui: draw");
    let pen = Pen { e, slot };
    // Take a snapshot so drawing (which touches `applied`) doesn't hold the lock.
    let snap = with(|u| {
        let s = &mut u.slots[slot as usize];
        if s.off {
            return None;
        }
        Some((
            parts.window.then(|| s.window.as_ref().map(|w| Owned { plugin: w.plugin.clone(), spec: w.spec.clone() })),
            parts.status.then(|| s.status.as_ref().map(|w| Owned { plugin: w.plugin.clone(), spec: w.spec.clone() })),
            parts.info.then(|| s.info.as_ref().map(|w| Owned { plugin: w.plugin.clone(), spec: w.spec.clone() })),
            parts.toasts.then(|| s.toasts.clone()),
            parts.banner.then(|| s.banner.as_ref().map(|(b, _)| b.clone())),
            parts.prompt.then(|| s.prompt.as_ref().map(|(p, _)| Owned { plugin: p.plugin.clone(), spec: p.spec.clone() })),
            parts.overlay.then(|| s.overlays.iter().map(|o| o.as_ref().map(|(o, _, _)| Owned { plugin: o.plugin.clone(), spec: o.spec.clone() })).collect::<Vec<_>>()),
        ))
    });
    let Some((window, status, info, toasts, banner, prompt, overlay)) = snap else {
        hide_all(&pen);
        mark_changed(e);
        return;
    };
    if let Some(w) = window {
        let clicks = draw_window(&pen, w.as_ref());
        with(|u| u.slots[slot as usize].window_clicks = clicks);
    }
    if let Some(s) = status {
        draw_status(&pen, s.as_ref());
    }
    if let Some(s) = info {
        draw_info(&pen, s.as_ref());
    }
    if let Some(t) = toasts {
        draw_toasts(&pen, &t);
    }
    if let Some(b) = banner {
        draw_banner(&pen, b.as_ref());
    }
    if let Some(p) = prompt {
        let clicks = draw_prompt(&pen, p.as_ref());
        with(|u| u.slots[slot as usize].prompt_clicks = clicks);
    }
    if let Some(overlays) = overlay {
        let mut clicks = Clicks::new();
        for (pool, o) in OVERLAY_BLOCKS.iter().zip(&overlays) {
            clicks.extend(draw_overlay(&pen, pool, o.as_ref()));
        }
        with(|u| u.slots[slot as usize].overlay_clicks = clicks);
    }
    let (capture, window_open) = with(|u| {
        let s = &u.slots[slot as usize];
        let wants = s.prompt.as_ref().is_some_and(|(p, _)| p.spec.capture) || s.overlays.iter().flatten().any(|(o, _, _)| o.spec.capture);
        (s.window.is_some() || wants, s.window.is_some())
    });
    // Lets the stylesheet move side panels out of the way of an open window.
    pen.class(ROOT, "winopen", window_open);
    pen.capture(capture);
    mark_changed(e);
}

fn hide_all(pen: &Pen) {
    pen.class("win", "open", false);
    for id in ["st", "info", "banner", "vote", "ov", "ov1", "ov2"] {
        pen.on(id, false);
    }
    for i in 0..TOASTS {
        pen.on(&format!("toast{i}"), false);
    }
    pen.capture(false);
}

// ---------------------------------------------------------------------------
// Host entry point
// ---------------------------------------------------------------------------

fn valid(slot: i32) -> bool {
    (0..state::MAX_PLAYERS as i32).contains(&slot)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    rmp_serde::from_slice(bytes).map_err(|e| crate::log::warn(&format!("ui: bad spec: {e}"))).ok()
}

/// `HostApi::ui`.
pub fn call(plugin: &str, slot: i32, op: u32, spec: &[u8]) -> i32 {
    if !valid(slot) {
        return 0;
    }
    let now = Instant::now();
    fn own<T>(plugin: &str, spec: T) -> Owned<T> {
        Owned { plugin: plugin.to_string(), spec }
    }
    let parts = match op {
        UI_WINDOW => {
            let Some(mut w) = decode::<Window>(spec) else { return 0 };
            with(|u| {
                let s = &mut u.slots[slot as usize];
                if s.from_hub.as_deref() == Some(plugin) {
                    if w.back.is_none() {
                        w.back = Some(crate::hub::host_action("hub", &()));
                    }
                    // Windows opened from the hub use the hub's frame unless they float.
                    if !w.floating {
                        w.position = "center".into();
                        w.width = "l".into();
                    }
                }
                s.window = Some(own(plugin, w));
            });
            Parts { window: true, ..NONE }
        }
        UI_OPEN_HUB => {
            // Optional payload: the tab to open ("" or none = the last one).
            let tab = rmp_serde::from_slice::<String>(spec).ok().filter(|t| !t.is_empty());
            crate::hub::open(slot, tab, Some(0));
            return 1;
        }
        UI_START_ACTION => {
            let Some((action, args)) = decode::<(String, Vec<String>)>(spec) else { return 0 };
            if !enabled(slot) {
                return 0;
            }
            crate::flow::start_from_command(slot, plugin, &action, args);
            return 1;
        }
        UI_CLOSE_WINDOW => {
            let closed = with(|u| {
                let s = &mut u.slots[slot as usize];
                let mine = s.window.as_ref().is_some_and(|w| w.plugin == plugin);
                if mine {
                    s.window = None;
                    s.window_clicks.clear();
                    s.from_hub = None;
                }
                mine
            });
            if !closed {
                return 0;
            }
            Parts { window: true, ..NONE }
        }
        UI_STATUS => {
            let Some(s) = decode::<Status>(spec) else { return 0 };
            with(|u| u.slots[slot as usize].status = Some(own(plugin, s)));
            Parts { status: true, ..NONE }
        }
        UI_CLEAR_STATUS => {
            with(|u| {
                let s = &mut u.slots[slot as usize];
                if s.status.as_ref().is_some_and(|x| x.plugin == plugin) {
                    s.status = None;
                }
            });
            Parts { status: true, ..NONE }
        }
        UI_INFO => {
            let Some(i) = decode::<Info>(spec) else { return 0 };
            with(|u| u.slots[slot as usize].info = Some(own(plugin, i)));
            Parts { info: true, ..NONE }
        }
        UI_CLEAR_INFO => {
            with(|u| {
                let s = &mut u.slots[slot as usize];
                if s.info.as_ref().is_some_and(|x| x.plugin == plugin) {
                    s.info = None;
                }
            });
            Parts { info: true, ..NONE }
        }
        UI_TOAST => {
            let Some(t) = decode::<Toast>(spec) else { return 0 };
            let secs = if t.secs > 0.0 { t.secs.min(60.0) } else { 4.0 };
            with(|u| {
                let q = &mut u.slots[slot as usize].toasts;
                q.push_back((t, now + Duration::from_secs_f32(secs)));
                while q.len() > TOASTS {
                    q.pop_front();
                }
            });
            Parts { toasts: true, ..NONE }
        }
        UI_BANNER => {
            let Some(b) = decode::<Banner>(spec) else { return 0 };
            let secs = if b.secs > 0.0 { b.secs.min(60.0) } else { 3.0 };
            let duration = Duration::from_secs_f32(secs);
            let show_now = with(|u| {
                let s = &mut u.slots[slot as usize];
                if s.banner.as_ref().is_some_and(|(_, until)| *until > now) {
                    s.banners.push_back((b, duration));
                    while s.banners.len() > 4 {
                        s.banners.pop_front();
                    }
                    false
                } else {
                    s.banner = Some((b, now + duration));
                    true
                }
            });
            Parts { banner: show_now, ..NONE }
        }
        UI_PROMPT => {
            let Some(p) = decode::<Prompt>(spec) else { return 0 };
            let until = (p.secs > 0.0).then(|| now + Duration::from_secs_f32(p.secs.min(600.0)));
            with(|u| u.slots[slot as usize].prompt = Some((own(plugin, p), until)));
            Parts { prompt: true, ..NONE }
        }
        UI_OVERLAY => {
            let Some(o) = decode::<Overlay>(spec) else { return 0 };
            let until = (o.secs > 0.0).then(|| now + Duration::from_secs_f32(o.secs.min(3600.0)));
            with(|u| {
                let s = &mut u.slots[slot as usize];
                let shown: Vec<Option<(&str, &str, Instant)>> = s.overlays.iter().map(|x| x.as_ref().map(|(o, _, t)| (o.plugin.as_str(), o.spec.name.as_str(), *t))).collect();
                let i = overlay_slot(&shown, plugin, &o.name);
                s.overlays[i] = Some((own(plugin, o), until, now));
            });
            Parts { overlay: true, ..NONE }
        }
        UI_CLOSE_OVERLAY => {
            let name = rmp_serde::from_slice::<String>(spec).unwrap_or_default();
            let mine = with(|u| {
                let s = &mut u.slots[slot as usize];
                let mut any = false;
                for o in &mut s.overlays {
                    if o.as_ref().is_some_and(|(o, _, _)| o.plugin == plugin && (name.is_empty() || o.spec.name == name)) {
                        *o = None;
                        any = true;
                    }
                }
                any
            });
            if !mine {
                return 0;
            }
            Parts { overlay: true, ..NONE }
        }
        UI_CLOSE_PROMPT => {
            with(|u| {
                let s = &mut u.slots[slot as usize];
                if s.prompt.as_ref().is_some_and(|(p, _)| p.plugin == plugin) {
                    s.prompt = None;
                    s.prompt_clicks.clear();
                }
            });
            Parts { prompt: true, ..NONE }
        }
        UI_WINDOW_OPEN => return with(|u| u.slots[slot as usize].window.as_ref().is_some_and(|w| w.plugin == plugin)) as i32,
        UI_ENABLED => return enabled(slot) as i32,
        _ => return 0,
    };
    draw(slot, parts);
    1
}

/// The kit is on for this player (server setting, human, not turned off with `!hud`).
pub fn enabled(slot: i32) -> bool {
    valid(slot)
        && config().0
        && with_core(|c| c.players[slot as usize].as_ref().is_some_and(|p| !p.bot)).unwrap_or(false)
        && !with(|u| u.slots[slot as usize].off)
}

// ---------------------------------------------------------------------------
// Clicks, time, lifecycle
// ---------------------------------------------------------------------------

/// A click from `slot` on the kit's layout (what `on_click` handles)?
pub fn is_ours(slot: i32, layout_handle: Option<u32>) -> bool {
    valid(slot) && matches!((layout_handle, with(|u| u.entity)), (Some(packed), Some(h)) if packed_matches(packed, h))
}

/// A `CustomHudClicked` from `slot`. Returns true if it was for the kit's layout.
pub fn on_click(slot: i32, layout_handle: Option<u32>, button: &str) -> bool {
    if !valid(slot) {
        return false;
    }
    let ours = with(|u| u.entity);
    match (layout_handle, ours) {
        (Some(packed), Some(h)) if packed_matches(packed, h) => {}
        _ => return false,
    }
    if button == "win_close" {
        let on_close = with(|u| {
            let s = &mut u.slots[slot as usize];
            let w = s.window.take();
            s.window_clicks.clear();
            s.from_hub = None;
            if w.as_ref().is_some_and(|w| w.plugin == crate::hub::HOST) {
                // The menu was closed: its trail of pages ends here.
                crate::flow::reset(slot);
            }
            w.and_then(|w| w.spec.on_close.map(|a| (w.plugin, a)))
        });
        draw(slot, Parts { window: true, ..NONE });
        if let Some((plugin, a)) = on_close {
            dispatch::run_named_for(&plugin, &a.handler, &a.payload, slot);
        }
        return true;
    }
    let target = with(|u| {
        let s = &u.slots[slot as usize];
        s.window_clicks.get(button).or_else(|| s.prompt_clicks.get(button)).or_else(|| s.overlay_clicks.get(button)).cloned()
    });
    match target {
        Some((plugin, a)) if plugin == crate::hub::HOST => crate::hub::host_click(slot, &a),
        Some((plugin, a)) => dispatch::run_named_for(&plugin, &a.handler, &a.payload, slot),
        None => {}
    }
    true
}

/// The hub's last tab and page for a player.
pub fn hub_position(slot: i32) -> (Option<String>, usize) {
    if !valid(slot) {
        return (None, 0);
    }
    with(|u| (u.slots[slot as usize].hub_tab.clone(), u.slots[slot as usize].hub_page))
}

pub fn set_hub_position(slot: i32, tab: Option<String>, page: usize) {
    if valid(slot) {
        with(|u| {
            u.slots[slot as usize].hub_tab = tab;
            u.slots[slot as usize].hub_page = page;
        });
    }
}

pub fn set_from_hub(slot: i32, plugin: Option<String>) {
    if valid(slot) {
        with(|u| u.slots[slot as usize].from_hub = plugin);
    }
}

/// A toast from the host (generated UI results).
pub fn host_toast(slot: i32, title: &str, text: &str, tone: &str) {
    let t = Toast { title: title.into(), text: text.into(), tone: tone.into(), secs: 5.0 };
    if let Ok(bytes) = rmp_serde::to_vec_named(&t) {
        call(crate::hub::HOST, slot, UI_TOAST, &bytes);
    }
}

/// Closes the host's window (e.g. while the player types a value in chat).
pub fn close_host_window(slot: i32) {
    if host_window_open(slot) {
        call(crate::hub::HOST, slot, UI_CLOSE_WINDOW, &[]);
    }
}

/// True if the player's window is `plugin`'s own (not the hub's).
pub fn plugin_window_open(slot: i32, plugin: &str) -> bool {
    valid(slot) && plugin != crate::hub::HOST && with(|u| u.slots[slot as usize].window.as_ref().is_some_and(|w| w.plugin == plugin))
}

/// True if the player's window is the host's (the hub).
pub fn host_window_open(slot: i32) -> bool {
    valid(slot) && with(|u| u.slots[slot as usize].window.as_ref().is_some_and(|w| w.plugin == crate::hub::HOST))
}

/// Shows a window drawn by the host itself (the hub).
pub fn show_host_window(slot: i32, w: Window) {
    if !valid(slot) {
        return;
    }
    with(|u| {
        let s = &mut u.slots[slot as usize];
        s.window = Some(Owned { plugin: crate::hub::HOST.into(), spec: w });
        s.from_hub = None;
    });
    draw(slot, Parts { window: true, ..NONE });
}

/// The kit's entity as clients name it in their clicks.
pub fn entity_packed() -> Option<u32> {
    with(|u| u.entity).map(to_packed)
}

/// Entity handles travel in net messages "packed" (CEntityHandle::ToPackedInt):
/// index in the low 14 bits, the low 10 bits of the serial above. Our handles are
/// the full form (15-bit index, serial above).
pub fn to_packed(handle: u32) -> u32 {
    (handle & 0x7FFF) | (((handle >> 15) & 0x3FF) << 14)
}

pub fn packed_matches(packed: u32, handle: u32) -> bool {
    packed != 0xFF_FFFF && to_packed(handle) == packed
}

/// Every frame: expire toasts, banners and prompts; redraw after a map change.
pub fn tick() {
    let now = Instant::now();
    let mut redraw: Vec<(i32, Parts)> = Vec::new();
    let after_map = with(|u| {
        for (i, s) in u.slots.iter_mut().enumerate() {
            let mut p = NONE;
            let before = s.toasts.len();
            s.toasts.retain(|(_, until)| *until > now);
            p.toasts = s.toasts.len() != before;
            if s.banner.as_ref().is_some_and(|(_, until)| *until <= now) {
                s.banner = s.banners.pop_front().map(|(b, duration)| (b, now + duration));
                p.banner = true;
            }
            if s.prompt.as_ref().is_some_and(|(_, until)| until.is_some_and(|t| t <= now)) {
                s.prompt = None;
                s.prompt_clicks.clear();
                p.prompt = true;
            }
            for o in &mut s.overlays {
                if o.as_ref().is_some_and(|(_, until, _)| until.is_some_and(|t| t <= now)) {
                    *o = None;
                    p.overlay = true;
                }
            }
            if p.toasts || p.banner || p.prompt || p.overlay {
                redraw.push((i as i32, p));
            }
        }
        match u.redraw_at {
            Some(t) if t <= now => {
                u.redraw_at = None;
                true
            }
            _ => false,
        }
    });
    for (slot, p) in redraw {
        draw(slot, p);
    }
    let expired: Vec<i32> = with(|u| {
        let mut out = Vec::new();
        for (i, s) in u.slots.iter_mut().enumerate() {
            if s.build_until.is_some_and(|t| t <= now) {
                s.build_until = None;
                out.push(i as i32);
            }
        }
        out
    });
    if !expired.is_empty()
        && let Some(e) = entity()
    {
        for slot in expired {
            Pen { e, slot }.class("build", "on", false);
            mark_changed(e);
        }
    }
    let settling: Vec<(i32, Settle)> = with(|u| {
        let mut due = Vec::new();
        for (i, s) in u.slots.iter_mut().enumerate() {
            match s.settle {
                Some((at, Settle::Clear)) if at <= now => {
                    // Off and on again only reaches the client with a pause in between.
                    s.settle = Some((now + SETTLE_GAP, Settle::Redraw));
                    s.applied.clear();
                    due.push((i as i32, Settle::Clear));
                }
                Some((at, Settle::Redraw)) if at <= now => {
                    s.settle = None;
                    due.push((i as i32, Settle::Redraw));
                }
                _ => {}
            }
        }
        due
    });
    for (slot, what) in settling {
        match what {
            Settle::Clear => {
                if let Some(e) = entity() {
                    unsafe { ffi::shim_hud_reset(e, slot) };
                    mark_changed(e);
                }
            }
            Settle::Redraw => draw(slot, ALL),
        }
    }
    if after_map {
        // Create the entity now rather than on the first player's click: spawning
        // it takes ~100 ms, which must not land inside a client's command.
        let _ = entity();
        let slots: Vec<i32> = with(|u| u.slots.iter().enumerate().filter(|(_, s)| s.redraw).map(|(i, _)| i as i32).collect());
        for slot in slots {
            with(|u| u.slots[slot as usize].redraw = false);
            draw(slot, Parts { status: true, info: true, ..NONE });
        }
    }
}

/// New map: the entity is gone. Windows, prompts and notifications end; a new
/// entity is created shortly after, and status strips and info panels come back.
pub fn on_map_start() {
    with(|u| {
        u.entity = None;
        u.redraw_at = Some(Instant::now() + Duration::from_secs(2));
        for s in &mut u.slots {
            s.window = None;
            s.window_clicks.clear();
            s.prompt = None;
            s.prompt_clicks.clear();
            s.overlays = Default::default();
            s.overlay_clicks.clear();
            s.toasts.clear();
            s.banner = None;
            s.banners.clear();
            s.applied.clear();
            s.redraw = s.status.is_some() || s.info.is_some();
        }
    });
}

/// The build code of the UI addon this core was built with (addon/make_layout.py
/// writes it; the addon's layout carries the same code in a label).
pub const ADDON_BUILD: &str = include_str!("../../../addon/build_id.txt").trim_ascii();
/// How long `!uiversion` shows the label.
pub const BUILD_SECS: u64 = 12;

/// `!uiversion`: shows the build code the player's copy of the addon carries.
pub fn show_build(slot: i32) {
    if !valid(slot) {
        return;
    }
    let Some(e) = entity() else { return };
    with(|u| u.slots[slot as usize].build_until = Some(Instant::now() + Duration::from_secs(BUILD_SECS)));
    Pen { e, slot }.class("build", "on", true);
    mark_changed(e);
}

/// The client finished loading. What was drawn for it before that (a status
/// strip at connect, say) may not have landed: classes that arrive before the
/// client has built the layout are dropped, the game clears the "is set" flag
/// of a slot's texts when a player takes it, and the entity only ships
/// differences, so drawing the same thing again sends nothing. Take the
/// slot's state away, then draw everything again a moment later.
pub fn on_player_active(slot: i32) {
    if valid(slot) {
        with(|u| u.slots[slot as usize].settle = Some((Instant::now() + SETTLE_AFTER, Settle::Clear)));
    }
}

/// A player took (or left) the slot: forget everything about it.
pub fn reset_slot(slot: i32) {
    if valid(slot) {
        with(|u| u.slots[slot as usize] = Slot::default());
    }
}

/// A plugin was unloaded for good: drop what it drew.
pub fn drop_plugin(plugin: &str) {
    let slots: Vec<i32> = with(|u| {
        let mut touched = Vec::new();
        for (i, s) in u.slots.iter_mut().enumerate() {
            let mut t = false;
            if s.window.as_ref().is_some_and(|w| w.plugin == plugin) {
                s.window = None;
                s.window_clicks.clear();
                t = true;
            }
            if s.prompt.as_ref().is_some_and(|(p, _)| p.plugin == plugin) {
                s.prompt = None;
                s.prompt_clicks.clear();
                t = true;
            }
            for o in &mut s.overlays {
                if o.as_ref().is_some_and(|(o, _, _)| o.plugin == plugin) {
                    *o = None;
                    t = true;
                }
            }
            if s.status.as_ref().is_some_and(|x| x.plugin == plugin) {
                s.status = None;
                t = true;
            }
            if s.info.as_ref().is_some_and(|x| x.plugin == plugin) {
                s.info = None;
                t = true;
            }
            if t {
                touched.push(i as i32);
            }
        }
        touched
    });
    for slot in slots {
        draw(slot, ALL);
    }
}

/// `!hud`: turns the kit off/on for a player. Returns the new state (true = on).
pub fn toggle(slot: i32) -> bool {
    if !valid(slot) {
        return false;
    }
    let on = with(|u| {
        let s = &mut u.slots[slot as usize];
        s.off = !s.off;
        !s.off
    });
    draw(slot, ALL);
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banners_wait_their_turn() {
        let now = Instant::now();
        let mut slot = Slot::default();
        slot.banner = Some((Banner { title: "result".into(), ..Default::default() }, now + Duration::from_secs(4)));
        slot.banners.push_back((Banner { title: "next".into(), ..Default::default() }, Duration::from_secs(3)));

        let before = now + Duration::from_secs(2);
        if slot.banner.as_ref().is_some_and(|(_, until)| *until <= before) {
            slot.banner = slot.banners.pop_front().map(|(b, duration)| (b, before + duration));
        }
        assert_eq!(slot.banner.as_ref().map(|(b, _)| b.title.as_str()), Some("result"));

        let after = now + Duration::from_secs(5);
        if slot.banner.as_ref().is_some_and(|(_, until)| *until <= after) {
            slot.banner = slot.banners.pop_front().map(|(b, duration)| (b, after + duration));
        }
        assert_eq!(slot.banner.as_ref().map(|(b, _)| b.title.as_str()), Some("next"));
    }

    #[test]
    fn the_board_falls_back_to_rows() {
        let pick = Action { handler: "pick".into(), payload: vec![1] };
        let cols = vec![
            Column { title: "Pistol round".into(), items: vec![Tile { title: "Glock-18".into(), sub: "Pistol · always".into(), image: "w-glock".into(), ..Default::default() }], ..Default::default() },
            Column {
                title: "Full buy".into(),
                items: vec![
                    Tile { title: "AK-47".into(), sub: "Primary".into(), image: "w-ak47".into(), action: Some(pick.clone()), ..Default::default() },
                    Tile { title: "Desert Eagle".into(), image: "w-deagle".into(), active: true, ..Default::default() },
                ],
                ..Default::default()
            },
        ];
        let rows = column_rows(&cols);
        assert_eq!(rows.iter().map(|r| (r.title.as_str(), r.sub.as_str())).collect::<Vec<_>>(), vec![("Glock-18", "Pistol round · Pistol · always"), ("AK-47", "Full buy · Primary"), ("Desert Eagle", "Full buy")]);
        assert_eq!((rows[1].icon.as_str(), rows[1].action.as_ref()), ("w-ak47", Some(&pick)), "the row clicks what the picture clicks");
        assert!(rows[0].action.is_none() && rows[2].active);
        let many = vec![Column { items: vec![Tile::default(); 3], ..Default::default() }; 4];
        assert_eq!(column_rows(&many).len(), ROWS, "no more than the list holds");
        assert_eq!(theme("ct"), Some("th-ct".into()));
        assert_eq!(theme("teal"), None);
        assert_eq!(option_tone("t"), Some("tone-t".into()));
        assert_eq!(option_tone("good"), Some("tone-good".into()));
        assert_eq!(option_tone("pink"), None);
    }

    #[test]
    fn overlays_take_their_own_slot() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(5);
        let none: Vec<Option<(&str, &str, Instant)>> = vec![None; OVERLAY_SLOTS];
        assert_eq!(overlay_slot(&none, "retakes", ""), 0);
        let one = vec![Some(("retakes", "", t0)), None, None];
        assert_eq!(overlay_slot(&one, "retakes", ""), 0, "its own again");
        assert_eq!(overlay_slot(&one, "timer", ""), 1, "another plugin: a free slot");
        assert_eq!(overlay_slot(&one, "retakes", "queue"), 1, "another name: a free slot");
        let full = vec![Some(("a", "", later)), Some(("b", "", t0)), Some(("c", "", later))];
        assert_eq!(overlay_slot(&full, "d", ""), 1, "all taken: the one shown the longest");
        assert_eq!(overlay_slot(&full, "c", ""), 2);
    }

    #[test]
    fn blocks_for_an_older_addon() {
        let pick = Action { handler: "pick".into(), payload: vec![] };
        let b = |kind: &str, title: &str, tone: &str| Block { kind: kind.into(), title: title.into(), tone: tone.into(), ..Default::default() };
        let rows = vec![
            BlockRow { class: String::new(), blocks: vec![b("heading", "Pistols", ""), b("divider", "", ""), b("spacer", "x", "")] },
            BlockRow { class: String::new(), blocks: vec![Block { image: "w-glock".into(), badge: "$200".into(), action: Some(pick.clone()), ..b("card", "Glock", "") }, b("button", "Cancel", "danger")] },
        ];
        let r = block_rows(&rows);
        assert_eq!(r.len(), 3, "spacers and dividers say nothing");
        assert_eq!((r[0].title.as_str(), r[0].tone.as_str()), ("Pistols", "muted"));
        assert_eq!((r[1].icon.as_str(), r[1].meta.as_str(), r[1].action.as_ref()), ("w-glock", "$200", Some(&pick)));
        assert_eq!(r[2].tone, "bad");
        let many = vec![BlockRow { class: String::new(), blocks: vec![b("", "x", ""); BLOCK_COLS] }; 3];
        assert_eq!(block_rows(&many).len(), ROWS);
    }

    #[test]
    fn packed_handles() {
        // index 204, serial 3 -> full 204 | 3 << 15; packed 204 | 3 << 14
        let full = 204 | (3 << 15);
        assert_eq!(to_packed(full), 204 | (3 << 14));
        assert!(packed_matches(204 | (3 << 14), full));
        assert!(!packed_matches(205 | (3 << 14), full));
        assert!(!packed_matches(204 | (4 << 14), full));
        assert!(!packed_matches(0xFF_FFFF, full));
        // serials wrap to 10 bits in the packed form
        let big = 7 | (1025 << 15);
        assert!(packed_matches(7 | (1 << 14), big));
    }

    #[test]
    fn classes() {
        assert_eq!(step(0.0), "p0");
        assert_eq!(step(52.0), "p10");
        assert_eq!(step(100.0), "p20");
        assert_eq!(step(250.0), "p20");
        assert_eq!(step(f32::NAN), "p0");
        assert_eq!(accent(""), Some("acc-teal".into()));
        assert_eq!(accent("gold"), Some("acc-gold".into()));
        assert_eq!(accent("pink"), None);
        assert_eq!(tone("warn"), Some("tone-warn".into()));
        assert_eq!(tone(""), None);
        assert_eq!(icon("m-de_mirage"), Some("ic-m-de_mirage".into()));
        assert_eq!(icon("x y"), None);
        assert_eq!(icon(""), None);
    }

    #[test]
    fn layout_has_every_id() {
        let xml = include_str!("../../../addon/panorama/layout/custom_game/csrs_ui.xml");
        let mut ids: Vec<String> = ["ui", "win", "win_back", "win_close", "w_tabs", "w_chips", "w_text", "w_tiles", "w_list", "w_grid", "w_pager", "w_foot",
            "pg_prev", "pg_next", "st", "st_badge", "st_hint", "info", "i_title", "ibar", "ibar_fill", "toasts", "banner", "vote"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        ids.extend((0..TABS).map(|i| format!("tab{i}")));
        ids.extend((0..CHIPS).map(|i| format!("chip{i}")));
        for i in 0..TILES {
            ids.push(format!("tile{i}"));
            ids.push(format!("tile{i}_img"));
        }
        for i in 0..ROWS {
            ids.extend([format!("row{i}"), format!("row{i}_hit"), format!("row{i}_ic")]);
            ids.extend((0..ROW_ACTIONS).map(|a| format!("row{i}_a{a}")));
        }
        for r in 0..GRID_ROWS {
            ids.extend([format!("grow{r}"), format!("grow{r}_h")]);
            ids.extend((0..GRID_COLS).map(|c| format!("cell{r}_{c}")));
        }
        ids.extend((0..STATUS_SEGS).map(|i| format!("st{i}")));
        ids.extend((0..INFO_LINES).map(|i| format!("il{i}")));
        ids.extend((0..TOASTS).map(|i| format!("toast{i}")));
        for i in 0..PROMPT_OPTIONS {
            ids.extend([format!("vopt{i}"), format!("vopt{i}_bar")]);
        }
        // Newer parts: the header switch, the board, the two-option tiles.
        ids.push("w_switch".into());
        ids.extend((0..SWITCHES).map(|i| format!("sw{i}")));
        ids.push("w_cols".into());
        for c in 0..COLUMNS {
            ids.extend([format!("col{c}"), format!("col{c}_b"), format!("col{c}_s")]);
            for k in 0..COLUMN_ITEMS {
                ids.extend([format!("colit{c}_{k}"), format!("colit{c}_{k}_img")]);
            }
        }
        for i in 0..2 {
            ids.extend([format!("vduo{i}"), format!("vduo{i}_ic"), format!("vduo{i}_bar")]);
        }
        let gen_css = include_str!("../../../addon/panorama/styles/custom_game/csrs_ui_gen.css");
        for pool in &OVERLAY_BLOCKS {
            let p = pool.prefix;
            ids.push(pool.container.into());
            for r in 0..OVERLAY_ROWS {
                ids.push(format!("{p}r{r}"));
                for c in 0..OVERLAY_COLS {
                    ids.extend([format!("{p}{r}_{c}"), format!("{p}{r}_{c}_img")]);
                    for v in ["t", "s", "b"] {
                        assert!(xml.contains(&format!("{{s:{p}{v}{r}_{c}}}")), "layout lacks {{s:{p}{v}{r}_{c}}}");
                    }
                }
            }
        }
        for p in OVERLAY_PLACES {
            assert!(gen_css.contains(&format!(".ui-ov.ov-{p} ")), "no place {p}");
        }
        for w in OVERLAY_WIDTHS {
            assert!(gen_css.contains(&format!(".ui-ov.ov-w-{w} ")), "no width {w}");
        }
        assert!(xml.contains("csrs_brand.vcss_c"), "the server's own stylesheet is loaded");
        ids.push("w_blocks".into());
        for r in 0..BLOCK_ROWS {
            ids.push(format!("br{r}"));
            for c in 0..BLOCK_COLS {
                ids.extend([format!("b{r}_{c}"), format!("b{r}_{c}_img")]);
                for v in ["bt", "bs", "bb"] {
                    assert!(xml.contains(&format!("{{s:{v}{r}_{c}}}")), "layout lacks {{s:{v}{r}_{c}}}");
                }
            }
        }
        for id in ids {
            assert!(xml.contains(&format!("id=\"{id}\"")), "layout lacks id {id}");
        }
        let vars = ["w_title", "w_sub", "w_text", "w_page", "w_foot", "tab5", "chip7", "ti7", "ts7", "r9", "rs9", "rm9", "ra9_1", "gh5", "c5_3", "st_b", "st3", "st_h",
            "i_title", "ik7", "iv7", "i_bar", "tt3", "tx3", "bn_t", "bn_s", "v_q", "vo4", "vc4", "v_foot", "sw2", "ch3", "cb3", "cs3", "cit3_2", "cis3_2"];
        for v in vars {
            assert!(xml.contains(&format!("{{s:{v}}}")), "layout lacks {{s:{v}}}");
        }
        // Every icon class the SDK offers exists in the generated stylesheet.
        let css = include_str!("../../../addon/panorama/styles/custom_game/csrs_ui_gen.css");
        for c in ["ic-w-ak47", "ic-w-smokegrenade", "ic-w-incgrenade", "ic-m-de_mirage", "ic-m-de_dust2", "ic-f-t", "ic-f-ct", "ic-i-check", "ic-i-cancel", "p0", "p20", "acc-grey"] {
            assert!(css.contains(&format!(".{c} ")), "stylesheet lacks .{c}");
        }
        // Every class the core sets for the newer parts has a rule.
        let hand = include_str!("../../../addon/panorama/styles/custom_game/csrs_ui.css");
        for t in THEMES {
            assert!(css.contains(&format!(".ui-win.th-{t} ")) && css.contains(&format!(".ui-duo-opt.tone-{t} ")), "no look for theme {t}");
        }
        for t in TONES {
            assert!(css.contains(&format!(".ui-duo-opt.tone-{t} ")), "no tile colour for tone {t}");
        }
        for c in [".ui-tiles.cards ", ".ui-win.fb-tabs ", ".ui-win.fb-rows ", ".ui-win.fb-blocks ", ".ui-vote.duo ", ".ui-grow.duo ", ".ui-col.last ", ".ui-duo-opt.bar "] {
            assert!(hand.contains(c), "stylesheet lacks {c}");
        }
    }
}
