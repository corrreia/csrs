//! The UI kit's renderer: draws plugins' windows, status strips, info panels,
//! toasts, banners, prompts and overlays onto the `csrs_ui` Panorama layout
//! (one `custom_hud_layout` entity, published as a Workshop addon from
//! `addon/`), per player, and says which button a click was on. It knows
//! nothing about the menu: `ui.rs` routes what it reports.
//!
//! Every draw writes the whole component, so the client always converges on the
//! last spec. Exclusive class groups (icons, accents, tones, bar steps) remember
//! what they applied so only the change is sent.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use csrs_abi::ui::*;

use crate::state::{self, with_core};
use crate::{blocks, caption, ffi};

pub use crate::state::HOST;
/// Root panel that carries every dialog variable.
const ROOT: &str = "ui";
use csrs_abi::hud::{LAYOUT_CLASSNAME as HUD_LAYOUT_CLASS, to_packed};

#[derive(Default, Clone)]
struct Owned<T> {
    plugin: String,
    spec: T,
}

/// What plugins show in a place that holds one at a time (the status strip,
/// the info panel), oldest first: the last one is on screen, and when it goes
/// the one before it comes back. A plugin that draws again keeps its place, so
/// two that refresh every second don't take turns.
struct Layers<T>(Vec<Owned<T>>);

impl<T> Default for Layers<T> {
    fn default() -> Self {
        Layers(Vec::new())
    }
}

impl<T> Layers<T> {
    fn put(&mut self, plugin: &str, spec: T) {
        match self.0.iter_mut().find(|x| x.plugin == plugin) {
            Some(mine) => mine.spec = spec,
            None => self.0.push(own(plugin, spec)),
        }
    }
    /// Takes `plugin`'s away. True if it had one.
    fn clear(&mut self, plugin: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|x| x.plugin != plugin);
        self.0.len() != before
    }
    fn top(&self) -> Option<&Owned<T>> {
        self.0.last()
    }
}

/// How long a window is open without a click before the player is told what to
/// do if they can't see it (`unseen_windows`).
const HINT_AFTER: Duration = Duration::from_secs(8);
/// How long until it is taken away: it holds their cursor.
pub const GIVE_UP_SECS: u64 = 30;
const GIVE_UP_AFTER: Duration = Duration::from_secs(GIVE_UP_SECS);

/// What to do about a window its player doesn't seem to see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unseen {
    Hint,
    GiveUp,
}

/// Seconds between the hint and taking the window away.
pub fn hint_leaves() -> u64 {
    (GIVE_UP_AFTER - HINT_AFTER).as_secs()
}

/// Whether a player seems to see windows: without the addon they get a cursor
/// and nothing else, and the server can't tell. Someone who clicks sees them.
#[derive(Default)]
struct Sight {
    /// They clicked the kit, or lost it: nothing more to do while connected.
    settled: bool,
    /// They said they don't see windows: having clicked one before doesn't count.
    doubted: bool,
    /// Told what to do about the window that is open.
    hinted: bool,
    /// Since when a window is open.
    since: Option<Instant>,
}

impl Sight {
    /// They say they don't see windows: watch again, from now.
    fn doubt(&mut self) {
        *self = Sight { doubted: true, ..Default::default() };
    }

    /// `open`: a window is open now. Each step once per window, when it has
    /// been open that long without a click.
    fn unseen(&mut self, open: bool, now: Instant) -> Option<Unseen> {
        if self.settled || !open {
            self.since = None;
            self.hinted = false;
            return None;
        }
        let waited = now.duration_since(*self.since.get_or_insert(now));
        if waited >= GIVE_UP_AFTER {
            self.settled = true;
            return Some(Unseen::GiveUp);
        }
        (waited >= HINT_AFTER && !std::mem::replace(&mut self.hinted, true)).then_some(Unseen::Hint)
    }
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
    status: Layers<Status>,
    info: Layers<Info>,
    sight: Sight,
    toasts: VecDeque<(Toast, Instant)>,
    banner: Option<(Banner, Instant)>,
    /// Later banners wait their turn instead of erasing news before it can be read.
    banners: VecDeque<(Banner, Duration)>,
    /// The kit is off for them: they didn't seem to see it (`give_up`).
    off: bool,
    /// (panel, group) -> class applied, for exclusive groups.
    applied: HashMap<(String, &'static str), String>,
    /// Redraw status/info after a map change (new entity).
    redraw: bool,
    /// Pending re-send after the client loaded in (see `on_player_active`).
    settle: Option<(Instant, Settle)>,
    /// The addon's build code is on screen until then (`!uiversion`).
    build_until: Option<Instant>,
}

impl Slot {
    /// Turns the kit back on. Returns true if it was off.
    fn turn_on(&mut self) -> bool {
        std::mem::take(&mut self.off)
    }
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
    /// Class names sent to the entity (see `CLASS_BUDGET`).
    interned: HashSet<String>,
}

/// Class names plugins' blocks may bring to the entity: the game keeps 1024
/// and drops more without a word, and the rest is room for the kit's own (its
/// pictures alone are ~630, of which a map uses a few dozen).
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

/// True if `e` is a Panorama HUD entity (the kit's or a plugin's own).
pub fn is_hud_layout(e: *mut c_void) -> bool {
    !e.is_null() && ffi::entity_classname(e) == HUD_LAYOUT_CLASS
}

/// The layout file a HUD entity shows.
fn layout_of(e: *mut c_void) -> Option<String> {
    if !is_hud_layout(e) {
        return None;
    }
    let off = ffi::schema_field("CCSCustomHudLayout", "m_strLayout")?;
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
    let e = crate::host::create_entity(HUD_LAYOUT_CLASS);
    if e.is_null() || !crate::host::spawn_entity(e, &[("layout", &layout)]) {
        return None;
    }
    let h = unsafe { ffi::shim_entity_handle(e) };
    with(|u| {
        u.entity = Some(h);
        for s in &mut u.slots {
            s.applied.clear();
        }
        u.interned.clear();
    });
    Some(e)
}

/// Tells the engine a HUD entity's networked state changed. The shim edits the
/// per-player states and string tables in place, which the network layer does
/// not see by itself: without this, a draw only reached clients once something
/// unrelated (a round restart, another full update) re-sent the entity.
pub fn mark_changed(e: *mut c_void) {
    let idx = crate::host::STATE_CHANGED_INDEX.load(std::sync::atomic::Ordering::Relaxed);
    if idx < 0 || e.is_null() {
        return;
    }
    unsafe { ffi::shim_hud_mark_changed(e, idx) };
}

// ---------------------------------------------------------------------------
// Drawing primitives
// ---------------------------------------------------------------------------

/// Where a draw goes: one player's state on the kit's entity, or (in tests) a record of it.
trait Canvas {
    fn class(&self, panel: &str, class: &str, on: bool);
    /// Dialog variables all live on the root panel.
    fn text(&self, var: &str, value: &str);
    fn capture(&self, on: bool);
    /// Class names the entity holds, if it can tell.
    fn class_count(&self) -> Option<usize>;
}

/// One player's state on a HUD entity.
struct Hud {
    e: *mut c_void,
    slot: i32,
}

impl Canvas for Hud {
    fn class(&self, panel: &str, class: &str, on: bool) {
        let (p, c) = (ffi::cstring(panel), ffi::cstring(class));
        unsafe { ffi::shim_hud_set_class(self.e, self.slot, p.as_ptr(), c.as_ptr(), on as i32) };
    }
    fn text(&self, var: &str, value: &str) {
        let (p, n, v) = (ffi::cstring(ROOT), ffi::cstring(var), ffi::cstring(value));
        unsafe { ffi::shim_hud_set_text(self.e, self.slot, p.as_ptr(), n.as_ptr(), v.as_ptr(), true) };
    }
    fn capture(&self, on: bool) {
        unsafe { ffi::shim_hud_capture(self.e, self.slot, on as i32) };
    }
    fn class_count(&self) -> Option<usize> {
        usize::try_from(unsafe { ffi::shim_hud_class_count(self.e) }).ok()
    }
}

/// (panel, group) -> class applied, for exclusive groups and plugins' class sets.
type Applied = HashMap<(String, &'static str), String>;

/// Draws on a canvas, sending only what changed in exclusive groups.
struct Pen<'a> {
    canvas: &'a dyn Canvas,
    /// The slot's, taken for the draw.
    applied: RefCell<Applied>,
}

impl Pen<'_> {
    fn class(&self, panel: &str, class: &str, on: bool) {
        if on {
            with(|u| {
                if !u.interned.contains(class) {
                    u.interned.insert(class.to_string());
                }
            });
        }
        self.canvas.class(panel, class, on);
    }
    fn on(&self, panel: &str, on: bool) {
        self.class(panel, "on", on);
    }
    fn text(&self, var: &str, value: &str) {
        self.canvas.text(var, value);
    }
    /// One class out of a group (`None` = none of them).
    fn exclusive(&self, panel: &str, group: &'static str, class: Option<String>) {
        let key = (panel.to_string(), group);
        let old = self.applied.borrow().get(&key).cloned();
        if old == class {
            return;
        }
        // A picture of a weapon's finish is several classes: only the difference is sent.
        let names = |c: &Option<String>| -> Vec<String> { c.iter().flat_map(|c| c.split(' ')).map(str::to_string).collect() };
        let (before, now) = (names(&old), names(&class));
        for o in before.iter().filter(|o| !now.contains(o)) {
            self.class(panel, o, false);
        }
        for c in now.iter().filter(|c| !before.contains(c)) {
            self.class(panel, c, true);
        }
        let mut applied = self.applied.borrow_mut();
        match class {
            Some(c) => applied.insert(key, c),
            None => applied.remove(&key),
        };
    }
    /// A panel's classes chosen by a plugin (a block's kind, state and
    /// utilities): only the difference from the last draw is sent, and a new
    /// name past the entity's class budget is left out.
    fn set(&self, panel: &str, classes: &[String]) {
        let key = (panel.to_string(), "set");
        let old = self.applied.borrow().get(&key).cloned().unwrap_or_default();
        let old: Vec<&str> = old.split(' ').filter(|c| !c.is_empty()).collect();
        for o in &old {
            if !classes.iter().any(|c| c == o) {
                self.class(panel, o, false);
            }
        }
        let mut now: Vec<&str> = Vec::with_capacity(classes.len());
        // The entity's own count (right after a core reload too); ours if the
        // shim can't tell.
        let count = self.canvas.class_count().unwrap_or_else(|| with(|u| u.interned.len()));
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
        self.applied.borrow_mut().insert(key, now);
    }
    fn capture(&self, on: bool) {
        self.canvas.capture(on);
    }
}

/// Class names come from plugins: keep them to a safe charset.
fn clean(s: &str) -> Option<String> {
    let ok = !s.is_empty() && s.len() <= 48 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then(|| s.to_ascii_lowercase())
}

fn accent(s: &str) -> Option<String> {
    let a = if s.is_empty() { ACCENT_DEFAULT } else { s };
    ACCENTS.contains(&a).then(|| format!("acc-{a}"))
}

fn tone(s: &str) -> Option<String> {
    TONES.contains(&s).then(|| format!("tone-{s}"))
}

/// A side's look on a window, banner or prompt (`th-t`, `th-ct`).
fn theme(s: &str) -> Option<String> {
    THEMES.contains(&s).then(|| format!("th-{s}"))
}

/// A window's or an overlay's look (csrs_looks.css).
fn look(s: &str) -> Option<String> {
    LOOKS.contains(&s).then(|| format!("lk-{s}"))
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
/// block that says something, clicking what the block clicks. A row of texts
/// that click the same (a table's line) stays one row.
fn block_rows(rows: &[BlockRow]) -> Vec<Row> {
    let line = |r: &BlockRow| {
        let same = |b: &Block| b.kind == "text" && b.sub.is_empty() && b.image.is_empty() && (&b.action, b.disabled) == (&r.blocks[0].action, r.blocks[0].disabled);
        let texts = r.blocks.len() > 1 && r.blocks.iter().all(same);
        texts.then(|| {
            let said: Vec<&str> = r.blocks.iter().map(|b| b.title.as_str()).filter(|t| !t.is_empty()).collect();
            Block { title: said.join(" · "), ..r.blocks[0].clone() }
        })
    };
    let mut out = Vec::new();
    for b in rows.iter().flat_map(|r| line(r).map_or_else(|| r.blocks.clone(), |b| vec![b])) {
        if b.title.is_empty() || matches!(b.kind.as_str(), "spacer" | "divider") {
            continue;
        }
        let tone = match b.tone.as_str() {
            STYLE_PRIMARY | THEME_T | THEME_CT => "info",
            STYLE_DANGER => "bad",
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

/// A pool of blocks: the window's or an overlay's ([`WINDOW_BLOCK_POOL`], [`OVERLAY_POOLS`]).
struct BlockPool {
    container: &'static str,
    /// Rows `<p>r<r>`, cells `<p><r>_<c>`, texts `<p>t / <p>s / <p>b<r>_<c>`.
    prefix: &'static str,
    size: blocks::Pool,
    /// The container shows only when there are blocks (an overlay's shows with the overlay).
    shown_by_blocks: bool,
}

const WINDOW_BLOCKS: BlockPool = BlockPool { container: WINDOW_BLOCK_POOL.0, prefix: WINDOW_BLOCK_POOL.1, size: blocks::WINDOW, shown_by_blocks: true };
const fn overlay_blocks(i: usize) -> BlockPool {
    BlockPool { container: OVERLAY_POOLS[i].0, prefix: OVERLAY_POOLS[i].1, size: blocks::OVERLAY, shown_by_blocks: false }
}
const OVERLAY_BLOCKS: [BlockPool; OVERLAY_SLOTS] = [overlay_blocks(0), overlay_blocks(1), overlay_blocks(2)];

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
    let plan = blocks::plan(rows, pool.size, icon);
    warn_unknown(plugin, &plan.unknown);
    let p = pool.prefix;
    if pool.shown_by_blocks {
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
/// the tile: weapon renders, icons, rank emblems, and anything asked for with [`PICTURE_FIT`].
fn fitted(image: &str) -> bool {
    image.starts_with(PICTURE_WEAPON) || image.starts_with(PICTURE_ICON) || image.starts_with(PICTURE_RANK) || image.ends_with(PICTURE_FIT)
}

/// The game's icons stay icon-sized where weapon renders fill a card.
fn is_icon(image: &str) -> bool {
    image.starts_with(PICTURE_ICON)
}

fn icon(s: &str) -> Option<String> {
    let s = s.strip_suffix(PICTURE_FIT).unwrap_or(s);
    let Some((weapon, mark)) = s.split_once(PICTURE_SKIN) else { return clean(s).map(|c| format!("ic-{c}")) };
    // The plain weapon's class too: what shows when the addon lacks the finish.
    let weapon = clean(weapon).map(|c| format!("ic-{c}"))?;
    Some(skin_classes(mark).map_or(weapon.clone(), |c| format!("{weapon} {}", c.join(" "))))
}

/// Bar fill class (`p0`..`p<BAR_STEPS>`).
fn step(percent: f32) -> String {
    format!("p{}", blocks::bar_step(percent))
}

// ---------------------------------------------------------------------------
// Components
// ---------------------------------------------------------------------------

/// Button id -> (the plugin that drew it, what it does).
type Clicks = HashMap<String, (String, Action)>;

fn bind(clicks: &mut Clicks, plugin: &str, id: String, action: &Option<Action>, enabled: bool) {
    if let (true, Some(a)) = (enabled, action)
        && !a.handler.is_empty()
    {
        clicks.insert(id, (plugin.to_string(), a.clone()));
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
    pen.exclusive("win", "look", look(&w.look));
    pen.exclusive("win", "pos", (POSITIONS.contains(&w.position.as_str()) && w.position != POSITION_DEFAULT).then(|| format!("pos-{}", w.position)));
    pen.exclusive("win", "width", (WINDOW_WIDTHS.contains(&w.width.as_str()) && w.width != WINDOW_WIDTH_DEFAULT).then(|| format!("w-{}", w.width)));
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
                pen.class(&format!("tile{i}_img"), "fit", fitted(&t.image));
                pen.class(&format!("tile{i}_img"), "icon", is_icon(&t.image));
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
                pen.class(&format!("{iid}_img"), "icon", is_icon(&t.image));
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
                    pen.exclusive(&aid, "style", STYLES.contains(&ra.style.as_str()).then(|| ra.style.clone()));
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
                    for style in STYLES {
                        pen.class(&id, style, cell.style == style);
                    }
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
    let place = if OVERLAY_PLACES.contains(&o.place.as_str()) { o.place.as_str() } else { OVERLAY_PLACE_DEFAULT };
    let width = if OVERLAY_WIDTHS.contains(&o.width.as_str()) { o.width.as_str() } else { OVERLAY_WIDTH_DEFAULT };
    pen.exclusive(id, "place", Some(format!("ov-{place}")));
    pen.exclusive(id, "width", Some(format!("ov-w-{width}")));
    pen.exclusive(id, "theme", theme(&o.theme));
    pen.exclusive(id, "look", look(&o.look));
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
            pen.exclusive(&id, "tone", tone(if t.tone.is_empty() { TONE_DEFAULT_TOAST } else { &t.tone }));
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
    let duo = p.options.len() == PROMPT_DUO;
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
    let applied = with(|u| std::mem::take(&mut u.slots[slot as usize].applied));
    let pen = Pen { canvas: &Hud { e, slot }, applied: RefCell::new(applied) };
    paint(&pen, slot, parts);
    with(|u| u.slots[slot as usize].applied = pen.applied.into_inner());
    mark_changed(e);
}

/// Draws a slot's parts and keeps what their buttons do.
fn paint(pen: &Pen, slot: i32, parts: Parts) {
    // A snapshot, so drawing doesn't hold the lock.
    let snap = with(|u| {
        let s = &u.slots[slot as usize];
        if s.off {
            return None;
        }
        Some((
            parts.window.then(|| s.window.clone()),
            parts.status.then(|| s.status.top().cloned()),
            parts.info.then(|| s.info.top().cloned()),
            parts.toasts.then(|| s.toasts.clone()),
            parts.banner.then(|| s.banner.as_ref().map(|(b, _)| b.clone())),
            parts.prompt.then(|| s.prompt.as_ref().map(|(p, _)| p.clone())),
            parts.overlay.then(|| s.overlays.iter().map(|o| o.as_ref().map(|(o, _, _)| o.clone())).collect::<Vec<_>>()),
        ))
    });
    let Some((window, status, info, toasts, banner, prompt, overlay)) = snap else {
        hide_all(pen);
        return;
    };
    if let Some(w) = window {
        let clicks = draw_window(pen, w.as_ref());
        with(|u| u.slots[slot as usize].window_clicks = clicks);
    }
    if let Some(s) = status {
        draw_status(pen, s.as_ref());
    }
    if let Some(s) = info {
        draw_info(pen, s.as_ref());
    }
    if let Some(t) = toasts {
        draw_toasts(pen, &t);
    }
    if let Some(b) = banner {
        draw_banner(pen, b.as_ref());
    }
    if let Some(p) = prompt {
        let clicks = draw_prompt(pen, p.as_ref());
        with(|u| u.slots[slot as usize].prompt_clicks = clicks);
    }
    if let Some(overlays) = overlay {
        let mut clicks = Clicks::new();
        for (pool, o) in OVERLAY_BLOCKS.iter().zip(&overlays) {
            clicks.extend(draw_overlay(pen, pool, o.as_ref()));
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
}

fn hide_all(pen: &Pen) {
    pen.class("win", "open", false);
    for id in ["st", "info", "banner", "vote"] {
        pen.on(id, false);
    }
    for pool in &OVERLAY_BLOCKS {
        pen.on(pool.container, false);
    }
    for i in 0..TOASTS {
        pen.on(&format!("toast{i}"), false);
    }
    pen.capture(false);
}

// ---------------------------------------------------------------------------
// What plugins and the host show
// ---------------------------------------------------------------------------

pub fn valid(slot: i32) -> bool {
    (0..state::MAX_PLAYERS as i32).contains(&slot)
}

/// A spec from a plugin (a bad one is logged).
pub fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    rmp_serde::from_slice(bytes).map_err(|e| crate::log::warn(&format!("ui: bad spec: {e}"))).ok()
}

fn own<T>(plugin: &str, spec: T) -> Owned<T> {
    Owned { plugin: plugin.to_string(), spec }
}

/// `HostApi::ui` for everything but the window (`ui.rs` frames windows opened
/// from the menu) and the menu's own operations: 0 for those.
pub fn call(plugin: &str, slot: i32, op: u32, spec: &[u8]) -> i32 {
    if !valid(slot) {
        return 0;
    }
    let now = Instant::now();
    let parts = match op {
        UI_STATUS => {
            let Some(s) = decode::<Status>(spec) else { return 0 };
            with(|u| u.slots[slot as usize].status.put(plugin, s));
            Parts { status: true, ..NONE }
        }
        UI_CLEAR_STATUS => {
            with(|u| u.slots[slot as usize].status.clear(plugin));
            Parts { status: true, ..NONE }
        }
        UI_INFO => {
            let Some(i) = decode::<Info>(spec) else { return 0 };
            with(|u| u.slots[slot as usize].info.put(plugin, i));
            Parts { info: true, ..NONE }
        }
        UI_CLEAR_INFO => {
            with(|u| u.slots[slot as usize].info.clear(plugin));
            Parts { info: true, ..NONE }
        }
        UI_TOAST => {
            let Some(t) = decode::<Toast>(spec) else { return 0 };
            toast(slot, t);
            return 1;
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
            // No payload: all of the plugin's overlays.
            let name = if spec.is_empty() {
                String::new()
            } else {
                let Some(name) = decode::<String>(spec) else { return 0 };
                name
            };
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

/// Shows `plugin`'s window, in place of whatever window the player had.
pub fn show_window(slot: i32, plugin: &str, w: Window) {
    if !valid(slot) {
        return;
    }
    with(|u| u.slots[slot as usize].window = Some(own(plugin, w)));
    draw(slot, Parts { window: true, ..NONE });
}

/// Closes the player's window if it is `plugin`'s. True if it was.
pub fn close_window(slot: i32, plugin: &str) -> bool {
    if !valid(slot) {
        return false;
    }
    let closed = with(|u| {
        let s = &mut u.slots[slot as usize];
        let mine = s.window.as_ref().is_some_and(|w| w.plugin == plugin);
        if mine {
            s.window = None;
            s.window_clicks.clear();
        }
        mine
    });
    if closed {
        draw(slot, Parts { window: true, ..NONE });
    }
    closed
}

fn toast(slot: i32, t: Toast) {
    let secs = if t.secs > 0.0 { t.secs.min(60.0) } else { 4.0 };
    with(|u| {
        let q = &mut u.slots[slot as usize].toasts;
        q.push_back((t, Instant::now() + Duration::from_secs_f32(secs)));
        while q.len() > TOASTS {
            q.pop_front();
        }
    });
    draw(slot, Parts { toasts: true, ..NONE });
}

/// The kit is on for this player (server setting, human, not given up on).
pub fn enabled(slot: i32) -> bool {
    valid(slot)
        && config().0
        && with_core(|c| c.players[slot as usize].as_ref().is_some_and(|p| !p.bot)).unwrap_or(false)
        && !with(|u| u.slots[slot as usize].off)
}

/// A toast from the host (generated UI results).
pub fn host_toast(slot: i32, title: &str, text: &str, tone: &str) {
    if valid(slot) {
        toast(slot, Toast { title: title.into(), text: text.into(), tone: tone.into(), secs: 5.0 });
    }
}

/// Closes the host's window (e.g. while the player types a value in chat).
pub fn close_host_window(slot: i32) {
    close_window(slot, HOST);
}

/// True if the player's window is `plugin`'s own (not the hub's).
pub fn plugin_window_open(slot: i32, plugin: &str) -> bool {
    valid(slot) && plugin != HOST && with(|u| u.slots[slot as usize].window.as_ref().is_some_and(|w| w.plugin == plugin))
}

pub fn host_window_open(slot: i32) -> bool {
    valid(slot) && with(|u| u.slots[slot as usize].window.as_ref().is_some_and(|w| w.plugin == HOST))
}

pub fn show_host_window(slot: i32, w: Window) {
    show_window(slot, HOST, w);
}

// ---------------------------------------------------------------------------
// Clicks, time, lifecycle
// ---------------------------------------------------------------------------

/// A click from `slot` on the kit's layout (what `click` handles)?
pub fn is_ours(slot: i32, layout_handle: Option<u32>) -> bool {
    valid(slot) && matches!((layout_handle, with(|u| u.entity)), (Some(packed), Some(h)) if packed_matches(packed, h))
}

/// What a click on the kit's layout was on.
#[derive(Debug, PartialEq)]
pub enum Click {
    /// The window's close button (the window is closed now): whose window it
    /// was, and what it asked to run on closing.
    Closed { plugin: Option<String>, on_close: Option<Action> },
    /// A button: the plugin that drew it, and what it does.
    Button { plugin: String, action: Action },
    /// Nothing that does anything.
    Nothing,
}

/// A `CustomHudClicked` from `slot`: `None` if it wasn't on the kit's layout.
pub fn click(slot: i32, layout_handle: Option<u32>, button: &str) -> Option<Click> {
    // Checked again: the click is handled a frame after it came (lib.rs), and
    // a new map replaces the entity.
    if !is_ours(slot, layout_handle) {
        return None;
    }
    sees_windows(slot);
    if button == "win_close" {
        let w = with(|u| {
            let s = &mut u.slots[slot as usize];
            s.window_clicks.clear();
            s.window.take()
        });
        draw(slot, Parts { window: true, ..NONE });
        let (plugin, on_close) = w.map(|w| (Some(w.plugin), w.spec.on_close)).unwrap_or_default();
        return Some(Click::Closed { plugin, on_close });
    }
    let target = with(|u| {
        let s = &u.slots[slot as usize];
        s.window_clicks.get(button).or_else(|| s.prompt_clicks.get(button)).or_else(|| s.overlay_clicks.get(button)).cloned()
    });
    Some(target.map(|(plugin, action)| Click::Button { plugin, action }).unwrap_or(Click::Nothing))
}

/// The kit's entity as clients name it in their clicks.
pub fn entity_packed() -> Option<u32> {
    with(|u| u.entity).map(to_packed)
}

fn packed_matches(packed: u32, handle: u32) -> bool {
    packed != csrs_abi::hud::NO_LAYOUT && to_packed(handle) == packed
}

/// What of a slot ran out by `now` (toasts, banners, prompts, overlays): gone
/// from the slot, and the parts to redraw.
fn expire(s: &mut Slot, now: Instant) -> Parts {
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
    p
}

/// Players who may not see the window they have open: they didn't click it for
/// a while, nor anything of the kit since they connected.
pub fn unseen_windows() -> Vec<(i32, Unseen)> {
    let now = Instant::now();
    with(|u| u.slots.iter_mut().enumerate().filter_map(|(i, s)| Some((i as i32, s.sight.unseen(s.window.is_some() && !s.off, now)?))).collect())
}

/// This player sees windows: `unseen_windows` leaves them alone.
pub fn sees_windows(slot: i32) {
    if valid(slot) {
        with(|u| u.slots[slot as usize].sight.settled = true);
    }
}

/// This player says they don't see windows: watch the ones they open again,
/// from now, until they click one.
pub fn doubt(slot: i32) {
    if valid(slot) {
        with(|u| u.slots[slot as usize].sight.doubt());
    }
}

/// See `doubt`.
pub fn doubts(slot: i32) -> bool {
    valid(slot) && with(|u| u.slots[slot as usize].sight.doubted)
}

/// Closes the window of a player who doesn't see it and turns the kit off for
/// them (`!hud` turns it back on): whose window it was, and what it asked to run.
pub fn give_up(slot: i32) -> Option<(String, Option<Action>)> {
    let w = with(|u| {
        let s = &mut u.slots[slot as usize];
        s.off = true;
        s.window_clicks.clear();
        s.window.take()
    });
    draw(slot, ALL);
    w.map(|w| (w.plugin, w.spec.on_unseen))
}

/// Every frame: expire toasts, banners and prompts; redraw after a map change.
pub fn tick() {
    let now = Instant::now();
    let mut redraw: Vec<(i32, Parts)> = Vec::new();
    let after_map = with(|u| {
        for (i, s) in u.slots.iter_mut().enumerate() {
            let p = expire(s, now);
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
            build_label(&Hud { e, slot }, false);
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
            s.redraw = s.status.top().is_some() || s.info.top().is_some();
        }
    });
}

/// The build code of the UI addon this core was built with (addon/make_layout.py
/// writes it; the addon's layout carries the same code in a label).
pub const ADDON_BUILD: &str = include_str!("../../../../addon/build_id.txt").trim_ascii();
/// How long `!uiversion` shows the label.
pub const BUILD_SECS: u64 = 12;

/// The label with the build code the player's copy of the addon carries.
fn build_label(canvas: &dyn Canvas, on: bool) {
    canvas.class("build", "on", on);
}

/// `!uiversion`: shows the build code the player's copy of the addon carries.
pub fn show_build(slot: i32) {
    if !valid(slot) {
        return;
    }
    let Some(e) = entity() else { return };
    with(|u| u.slots[slot as usize].build_until = Some(Instant::now() + Duration::from_secs(BUILD_SECS)));
    build_label(&Hud { e, slot }, true);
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
pub fn forget_slot(slot: i32) {
    if valid(slot) {
        with(|u| u.slots[slot as usize] = Slot::default());
    }
}

/// A plugin was unloaded for good: drop what it drew.
pub fn forget_plugin(plugin: &str) {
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
            t |= s.status.clear(plugin);
            t |= s.info.clear(plugin);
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

/// Turns the kit back on for a player. Returns true if it was off.
pub fn turn_on(slot: i32) -> bool {
    let was_off = valid(slot) && with(|u| u.slots[slot as usize].turn_on());
    if was_off {
        draw(slot, ALL);
    }
    was_off
}

#[cfg(test)]
mod preview;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banners_wait_their_turn() {
        let now = Instant::now();
        let mut slot = Slot::default();
        slot.banner = Some((Banner { title: "result".into(), ..Default::default() }, now + Duration::from_secs(4)));
        slot.banners.push_back((Banner { title: "next".into(), ..Default::default() }, Duration::from_secs(3)));

        let p = expire(&mut slot, now + Duration::from_secs(2));
        assert!(!p.banner);
        assert_eq!(slot.banner.as_ref().map(|(b, _)| b.title.as_str()), Some("result"));

        let after = now + Duration::from_secs(5);
        let p = expire(&mut slot, after);
        assert!(p.banner);
        assert_eq!(slot.banner.as_ref().map(|(b, until)| (b.title.as_str(), *until)), Some(("next", after + Duration::from_secs(3))), "its own time starts when it shows");
        assert!(slot.banners.is_empty());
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
        // Unknown names set no class (the stylesheet test checks the known ones have a rule).
        assert!(theme("ct").is_some() && theme("teal").is_none());
        assert!(option_tone("t").is_some() && option_tone("good").is_some() && option_tone("pink").is_none());
    }

    #[test]
    fn the_strip_before_comes_back() {
        let top = |l: &Layers<&'static str>| l.top().map(|x| (x.plugin.clone(), x.spec));
        let s = |plugin: &str, text: &'static str| Some((plugin.to_string(), text));
        let mut l = Layers::default();
        l.put("speedo", "300 u/s");
        l.put("practice", "god mode");
        assert_eq!(top(&l), s("practice", "god mode"), "the newest");
        l.put("speedo", "310 u/s");
        assert_eq!(top(&l), s("practice", "god mode"), "an update keeps its place");
        assert!(l.clear("practice") && !l.clear("practice"));
        assert_eq!(top(&l), s("speedo", "310 u/s"), "the one before, as it is now");
        l.put("practice", "noclip");
        assert!(l.clear("speedo"));
        assert_eq!(top(&l), s("practice", "noclip"), "one under it goes: nothing changes");
        assert!(l.clear("practice") && l.top().is_none());
    }

    #[test]
    fn who_never_clicks_is_told_then_freed() {
        let t0 = Instant::now();
        let at = |secs: u64| t0 + Duration::from_secs(secs);
        let (hint, end) = (HINT_AFTER.as_secs(), GIVE_UP_AFTER.as_secs());
        let mut s = Sight::default();
        assert_eq!((s.unseen(true, at(0)), s.unseen(true, at(hint - 1))), (None, None));
        assert_eq!(s.unseen(false, at(hint)), None, "closed in time");
        // Another window: counted from its start.
        assert_eq!(s.unseen(true, at(100)), None);
        assert_eq!(s.unseen(true, at(100 + hint)), Some(Unseen::Hint));
        assert_eq!(s.unseen(true, at(100 + end - 1)), None, "told once");
        assert_eq!(s.unseen(true, at(100 + end)), Some(Unseen::GiveUp));
        assert_eq!(s.unseen(true, at(100 + 9 * end)), None);
        let mut clicked = Sight { settled: true, ..Default::default() };
        assert_eq!((clicked.unseen(true, at(0)), clicked.unseen(true, at(9 * end))), (None, None), "a click: they see it");
    }

    #[test]
    fn hud_only_ever_turns_windows_on() {
        let mut s = Slot { off: true, ..Default::default() };
        assert!(s.turn_on(), "it was off");
        assert!(!s.turn_on() && !s.off, "on already: it stays on");
        s.sight.settled = true;
        s.sight.doubt();
        assert!(s.sight.doubted && !s.sight.settled, "watched again, whatever they clicked before");
        let t0 = Instant::now();
        assert_eq!(s.sight.unseen(true, t0), None);
        assert_eq!(s.sight.unseen(true, t0 + GIVE_UP_AFTER), Some(Unseen::GiveUp));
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
        let line = |cells: [&str; 3]| BlockRow { class: String::new(), blocks: cells.map(|c| Block { action: Some(pick.clone()), ..b("text", c, "") }).to_vec() };
        let table = block_rows(&[line(["1", "Ana", "1.50"]), line(["2", "Bob", ""])]);
        assert_eq!(table.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["1 · Ana · 1.50", "2 · Bob"], "a table's line stays one row");
        assert_eq!(table[0].action.as_ref(), Some(&pick));
        let mut two = line(["Yes", "No", ""]);
        two.blocks[1].action = Some(Action { handler: "no".into(), payload: vec![] });
        assert_eq!(block_rows(&[two]).len(), 2, "two different clicks stay two rows");
    }

    #[test]
    fn packed_handles() {
        // index 204, serial 3 -> full 204 | 3 << 15; packed 204 | 3 << 14
        let full = 204 | (3 << 15);
        assert!(packed_matches(204 | (3 << 14), full));
        assert!(!packed_matches(205 | (3 << 14), full));
        assert!(!packed_matches(204 | (4 << 14), full));
        assert!(!packed_matches(csrs_abi::hud::NO_LAYOUT, full));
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
        // Unknown names set no class; the stylesheet test checks the known ones have a rule.
        assert!(accent("").is_some() && accent("") == accent(ACCENT_DEFAULT), "no accent is the default one");
        assert!(accent("gold").is_some() && accent("pink").is_none());
        assert!(tone("warn").is_some() && tone("").is_none());
        assert_eq!(icon(&format!("m-de_mirage{PICTURE_FIT}")), icon("m-de_mirage"), "fitted or not, the same picture");
        assert!(icon("x y").is_none() && icon("").is_none());
        assert_eq!(icon(&format!("w-ak47{}", skin_mark(282, 0.2))).as_deref(), Some("ic-w-ak47 sk-a2 sk-b82 sk-m"));
        assert_eq!(icon("w-ak47+what").as_deref(), Some("ic-w-ak47"), "a mark nobody knows: the plain weapon");
    }

    /// What a draw leaves on a player's screen, and every panel and variable it touched.
    #[derive(Default)]
    pub(super) struct Record {
        pub on: RefCell<std::collections::BTreeSet<(String, String)>>,
        pub panels: RefCell<HashSet<String>>,
        pub vars: RefCell<HashMap<String, String>>,
    }

    impl Canvas for Record {
        fn class(&self, panel: &str, class: &str, on: bool) {
            self.panels.borrow_mut().insert(panel.to_string());
            let key = (panel.to_string(), class.to_string());
            if on {
                self.on.borrow_mut().insert(key);
            } else {
                self.on.borrow_mut().remove(&key);
            }
        }
        fn text(&self, var: &str, value: &str) {
            self.vars.borrow_mut().insert(var.to_string(), value.to_string());
        }
        fn capture(&self, _on: bool) {}
        fn class_count(&self) -> Option<usize> {
            None
        }
    }

    pub(super) fn pen(r: &Record) -> Pen<'_> {
        Pen { canvas: r, applied: RefCell::default() }
    }

    /// A window with every part, each pool full.
    fn full_window() -> Window {
        let a = || Some(Action { handler: "h".into(), payload: vec![] });
        let tab = |i: usize| Tab { label: format!("t{i}"), active: i == 0, action: a() };
        let tile = |i: usize| Tile { title: format!("tile {i}"), sub: "sub".into(), image: "w-ak47".into(), glyph: "5v5".into(), action: a(), ..Default::default() };
        let block = Block { title: "b".into(), sub: "s".into(), badge: "1".into(), image: "i-check".into(), action: a(), ..Default::default() };
        Window {
            title: "Every part".into(),
            subtitle: "sub".into(),
            back: a(),
            tabs: (0..TABS).map(tab).collect(),
            chips: (0..CHIPS).map(tab).collect(),
            switch: (0..SWITCHES).map(tab).collect(),
            text: "text".into(),
            tiles: (0..TILES).map(tile).collect(),
            columns: (0..COLUMNS).map(|c| Column { title: format!("c{c}"), sub: "sub".into(), badge: "now".into(), active: true, items: (0..COLUMN_ITEMS).map(tile).collect() }).collect(),
            rows: (0..ROWS)
                .map(|i| Row {
                    title: format!("r{i}"),
                    sub: "sub".into(),
                    meta: "meta".into(),
                    icon: "i-player".into(),
                    tone: "good".into(),
                    action: a(),
                    actions: (0..ROW_ACTIONS).map(|_| RowAction { label: "go".into(), style: STYLE_PRIMARY.into(), action: a() }).collect(),
                    ..Default::default()
                })
                .collect(),
            grid: (0..GRID_ROWS).map(|_| GridRow { title: "head".into(), cells: (0..GRID_COLS).map(|_| Cell { label: "c".into(), action: a(), ..Default::default() }).collect(), style: String::new() }).collect(),
            pager: Some(Pager { label: "1 / 2".into(), prev: a(), next: a() }),
            footer: "foot".into(),
            blocks: vec![BlockRow { class: String::new(), blocks: vec![block; BLOCK_COLS] }; BLOCK_ROWS],
            ..Default::default()
        }
    }

    /// Every panel and variable the renderer draws exists in the published
    /// layout: drawn with every pool full, not listed by hand.
    #[test]
    fn layout_has_every_id() {
        let xml = include_str!("../../../../addon/panorama/layout/custom_game/csrs_ui.xml");
        let r = Record::default();
        let p = pen(&r);
        let w = full_window();
        draw_window(&p, Some(&own("x", w.clone())));
        // The fallbacks of a window with a board or blocks and no rows.
        draw_window(&p, Some(&own("x", Window { rows: Vec::new(), ..w.clone() })));
        draw_window(&p, Some(&own("x", Window { rows: Vec::new(), columns: Vec::new(), ..w })));
        let option = |i: usize| PromptOption { label: format!("o{i}"), count: "1".into(), percent: 50.0, icon: "i-check".into(), tone: "good".into(), ..Default::default() };
        for n in [PROMPT_DUO, PROMPT_OPTIONS] {
            draw_prompt(&p, Some(&own("x", Prompt { question: "q".into(), footer: "f".into(), options: (0..n).map(option).collect(), ..Default::default() })));
        }
        draw_status(&p, Some(&own("x", Status { badge: "b".into(), hint: "h".into(), segments: (0..STATUS_SEGS).map(|_| Segment { text: "s".into(), tone: "bad".into() }).collect(), ..Default::default() })));
        let info = Info { title: "i".into(), lines: (0..INFO_LINES).map(|_| InfoLine { key: "k".into(), value: "v".into(), tone: "warn".into() }).collect(), bar: Some(Bar { percent: 30.0, label: "l".into() }), ..Default::default() };
        draw_info(&p, Some(&own("x", info)));
        draw_toasts(&p, &(0..TOASTS).map(|_| (Toast { title: "t".into(), text: "x".into(), ..Default::default() }, Instant::now())).collect());
        draw_banner(&p, Some(&Banner { title: "b".into(), sub: "s".into(), ..Default::default() }));
        let rows = vec![BlockRow { class: String::new(), blocks: vec![Block { title: "b".into(), image: "i-check".into(), ..Default::default() }; OVERLAY_COLS] }; OVERLAY_ROWS];
        for pool in &OVERLAY_BLOCKS {
            draw_overlay(&p, pool, Some(&own("x", Overlay { rows: rows.clone(), ..Default::default() })));
        }
        hide_all(&p);
        build_label(&r, true);
        let panels = r.panels.borrow();
        assert!(panels.len() > 500, "drew every part ({})", panels.len());
        for id in panels.iter() {
            assert!(xml.contains(&format!("id=\"{id}\"")), "layout lacks id {id}");
        }
        let vars = r.vars.borrow();
        assert!(vars.len() > 500, "wrote every text ({})", vars.len());
        for v in vars.keys() {
            assert!(xml.contains(&format!("{{s:{v}}}")), "layout lacks {{s:{v}}}");
        }
        assert!(xml.contains("csrs_looks.vcss_c"), "the looks are loaded");
        assert!(xml.contains("csrs_brand.vcss_c"), "the server's own stylesheet is loaded");
    }

    /// Every class the renderer sets from the vocabulary has a rule.
    #[test]
    fn stylesheets_have_every_class() {
        let css = include_str!("../../../../addon/panorama/styles/custom_game/csrs_ui_gen.css");
        let hand = include_str!("../../../../addon/panorama/styles/custom_game/csrs_ui.css");
        for p in OVERLAY_PLACES {
            assert!(css.contains(&format!(".ui-ov.ov-{p} ")), "no place {p}");
        }
        for w in OVERLAY_WIDTHS {
            assert!(css.contains(&format!(".ui-ov.ov-w-{w} ")), "no width {w}");
        }
        for a in ACCENTS {
            assert!(css.contains(&format!(".{} ", accent(a).unwrap())), "no accent {a}");
        }
        for s in 0..=BAR_STEPS {
            assert!(css.contains(&format!(".p{s} ")), "no bar step {s}");
        }
        for picture in ["w-ak47", "w-smokegrenade", "w-incgrenade", "w-ak47+282m", "m-de_mirage", "m-de_dust2", "f-t", "f-ct", "i-check", "i-cancel"] {
            let c = icon(picture).unwrap().replace(' ', ".");
            assert!(css.contains(&format!(".{c} ")), "stylesheet lacks .{c}");
        }
        for t in THEMES {
            assert!(css.contains(&format!(".ui-win.{} ", theme(t).unwrap())) && css.contains(&format!(".ui-duo-opt.{} ", option_tone(t).unwrap())), "no look for theme {t}");
        }
        let looks = include_str!("../../../../addon/panorama/styles/custom_game/csrs_looks.css");
        for l in LOOKS {
            assert!(looks.contains(&format!(".{} ", look(l).unwrap())), "no rules for look {l}");
        }
        for t in TONES {
            assert!(css.contains(&format!(".ui-duo-opt.{} ", option_tone(t).unwrap())), "no tile colour for tone {t}");
            assert!(hand.contains(&format!(".{} ", tone(t).unwrap())), "no text colour for tone {t}");
        }
        for w in WINDOW_WIDTHS.iter().filter(|w| **w != WINDOW_WIDTH_DEFAULT) {
            assert!(hand.contains(&format!(".ui-win.w-{w} ")), "no window width {w}");
        }
        for p in POSITIONS.iter().filter(|p| **p != POSITION_DEFAULT) {
            assert!(hand.contains(&format!(".ui-win.pos-{p} ")), "no window position {p}");
        }
        for c in [".ui-tiles.cards ", ".ui-win.fb-tabs ", ".ui-win.fb-rows ", ".ui-win.fb-blocks ", ".ui-vote.duo ", ".ui-grow.duo ", ".ui-col.last ", ".ui-duo-opt.bar "] {
            assert!(hand.contains(c), "stylesheet lacks {c}");
        }
    }
}
