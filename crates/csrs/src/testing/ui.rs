//! The fake on-screen UI: what players with the kit see and click
//! (`TestServer::player_with_ui`).

use csrs_abi::ui::*;
use serde::de::DeserializeOwned;

use super::{FakePlayer, Player, TestServer, named_handler, run_named_as, with};

/// One player's screen.
#[derive(Default)]
pub(super) struct Screen {
    window: Option<Window>,
    /// Windows drawn for them so far.
    drawn: usize,
    toasts: Vec<Toast>,
    status: Option<Status>,
    info: Option<Info>,
    /// In the order they were shown, with the time each hides itself.
    overlays: Vec<(Overlay, Option<f64>)>,
    form: Option<(String, Vec<String>)>,
    prompt: Option<Prompt>,
    /// The kit is off for them ([`ShownWindow::unseen`]).
    off: bool,
}

impl Screen {
    /// `HostApi::ui` as the core answers it.
    pub(super) fn call(&mut self, op: u32, spec: &[u8], now: f64) -> i32 {
        fn read<T: DeserializeOwned>(spec: &[u8]) -> T {
            rmp_serde::from_slice(spec).unwrap_or_else(|e| panic!("csrs::testing: a UI spec doesn't decode: {e}"))
        }
        match op {
            UI_ENABLED => return !self.off as i32,
            UI_WINDOW => {
                self.window = Some(read(spec));
                self.drawn += 1;
            }
            UI_WINDOW_OPEN => return self.window.is_some() as i32,
            UI_CLOSE_WINDOW => return self.window.take().is_some() as i32,
            UI_TOAST => self.toasts.push(read(spec)),
            UI_STATUS => self.status = Some(read(spec)),
            UI_CLEAR_STATUS => self.status = None,
            UI_INFO => self.info = Some(read(spec)),
            UI_CLEAR_INFO => self.info = None,
            UI_OPEN_HUB => self.window = None,
            UI_START_ACTION => {
                self.window = None;
                self.form = Some(read(spec));
            }
            UI_OVERLAY => {
                let o: Overlay = read(spec);
                self.overlays.retain(|(x, _)| x.name != o.name);
                if self.overlays.len() == OVERLAY_SLOTS {
                    self.overlays.remove(0); // the one shown the longest makes room
                }
                let until = (o.secs > 0.0).then(|| now + f64::from(o.secs.min(3600.0)));
                self.overlays.push((o, until));
            }
            UI_CLOSE_OVERLAY => {
                let name: String = if spec.is_empty() { String::new() } else { read(spec) };
                let before = self.overlays.len();
                self.overlays.retain(|(x, _)| !name.is_empty() && x.name != name);
                return (self.overlays.len() < before) as i32;
            }
            UI_PROMPT => self.prompt = Some(read(spec)),
            UI_CLOSE_PROMPT => return self.prompt.take().is_some() as i32,
            // Banners are drawn, but tests can't look at them yet.
            _ => {}
        }
        1
    }

    /// A new map: the core drops windows and overlays without telling the plugin; the strip and the panel stay.
    pub(super) fn map_changed(&mut self) {
        self.window = None;
        self.overlays.clear();
    }

    /// Overlays shown for a while hide themselves.
    pub(super) fn tick(&mut self, now: f64) {
        self.overlays.retain(|(_, until)| until.is_none_or(|t| now < t));
    }
}

fn screen<R>(p: Player, f: impl FnOnce(&mut Screen) -> R) -> R {
    with(|s| {
        let shown = s.players.get_mut(p.slot as usize).and_then(|x| x.as_mut()).and_then(|x: &mut FakePlayer| x.ui.as_mut());
        f(shown.expect("csrs::testing: this player has no UI kit (connect them with player_with_ui)"))
    })
}

/// A screen as `<name>.<kind>.json` in `CSRS_PREVIEW_DIR` (when set), for `tools/panorama/preview.py`.
fn keep_preview(name: &str, kind: &str, spec: &impl serde::Serialize) {
    let Some(dir) = std::env::var_os("CSRS_PREVIEW_DIR").map(std::path::PathBuf::from) else { return };
    let json = serde_json::to_string_pretty(spec).expect("a screen encodes");
    std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(format!("{name}.{kind}.json")), json)).expect("the preview folder can be written");
}

impl TestServer {
    /// True if the plugin's window is on `p`'s screen.
    pub fn window_open(&self, p: Player) -> bool {
        screen(p, |s| s.window.is_some())
    }

    /// The plugin's window on `p`'s screen, to look at and click. Fails the
    /// test if there is none (`window_open`).
    pub fn window(&self, p: Player) -> ShownWindow<'_> {
        assert!(self.window_open(p), "csrs::testing: no window is open for this player");
        ShownWindow { t: self, p }
    }

    /// How many times a window was drawn for `p` since they connected.
    pub fn windows_drawn(&self, p: Player) -> usize {
        screen(p, |s| s.drawn)
    }

    /// The menu or another plugin's window takes the place of `p`'s (the
    /// plugin isn't told, as on a server).
    pub fn cover_window(&self, p: Player) {
        screen(p, |s| s.window = None);
    }

    /// The window csrs draws for a view with a layout of its own
    /// ([`View::blocks`](crate::action::View::blocks)): its first page. Fails the test
    /// without one, or when a row has more cells than a window shows.
    ///
    /// With `CSRS_PREVIEW_DIR` set it is also written there as `<name>.window.json`,
    /// for `tools/panorama/preview.py` (see "Blocks" in docs/writing-plugins.md).
    pub fn view_window(&self, name: &str, out: &csrs_abi::actions::Outcome) -> Window {
        let view = out.view.as_ref().unwrap_or_else(|| panic!("csrs::testing: {name} isn't a view: {out:?}"));
        assert!(!view.blocks.is_empty(), "csrs::testing: {name} has no blocks: csrs shows its rows");
        assert!(view.blocks.iter().all(|r| r.blocks.len() <= BLOCK_COLS), "csrs::testing: {name} has a row of more than {BLOCK_COLS} blocks");
        // The arrows csrs draws: through the view's own list, and through blocks that don't fit.
        let arrow = |on: bool| on.then(|| Action { handler: "page".into(), payload: Vec::new() });
        let own = view.pager.as_ref().map(|p| Pager { label: p.label.clone(), prev: arrow(p.prev.is_some()), next: arrow(p.next.is_some()) });
        let pinned = view.pinned.min(BLOCK_ROWS - 1);
        let pages = view.blocks.len().saturating_sub(pinned).div_ceil(BLOCK_ROWS - pinned);
        let pager = if pages > 1 {
            let here = format!("1 / {pages}");
            let (label, prev) = own.map_or((here.clone(), None), |p| (format!("{} ({here})", p.label), p.prev));
            Some(Pager { label, prev, next: arrow(true) })
        } else {
            own
        };
        let w = Window { title: view.title.clone(), text: view.text.clone(), width: "l".into(), blocks: view.blocks.iter().take(BLOCK_ROWS).cloned().collect(), pager, look: view.look.clone(), ..Default::default() };
        keep_preview(name, "window", &w);
        w
    }

    /// Toasts `p` got, oldest first.
    pub fn toasts(&self, p: Player) -> Vec<Toast> {
        screen(p, |s| s.toasts.clone())
    }

    /// The plugin's status strip on `p`'s screen.
    pub fn status(&self, p: Player) -> Option<Status> {
        screen(p, |s| s.status.clone())
    }

    /// The plugin's info panel on `p`'s screen.
    pub fn info(&self, p: Player) -> Option<Info> {
        screen(p, |s| s.info.clone())
    }

    /// The plugin's overlay called `name` ("" for one without a name) on `p`'s
    /// screen. Written as a preview too, like [`TestServer::view_window`]'s.
    pub fn overlay(&self, p: Player, name: &str) -> Option<Overlay> {
        let o = screen(p, |s| s.overlays.iter().find(|(o, _)| o.name == name).map(|(o, _)| o.clone()))?;
        keep_preview(&format!("overlay-{name}"), "overlay", &o);
        Some(o)
    }

    /// The plugin's prompt on `p`'s screen (one that closes by itself stays here).
    pub fn prompt(&self, p: Player) -> Option<Prompt> {
        screen(p, |s| s.prompt.clone())
    }

    /// `p` clicks the block with this title in the plugin's overlay `name`.
    /// Fails the test if there is none, or it runs none of the plugin's handlers.
    pub fn click_overlay(&self, p: Player, name: &str, title: &str) {
        let o = self.overlay(p, name).unwrap_or_else(|| panic!("csrs::testing: no overlay '{name}'"));
        assert!(o.capture, "csrs::testing: the overlay '{name}' gives no cursor");
        let block = o.rows.into_iter().take(OVERLAY_ROWS).flat_map(|r| r.blocks.into_iter().take(OVERLAY_COLS)).find(|b| b.title == title && !b.disabled && !matches!(b.kind.as_str(), "spacer" | "divider"));
        let a = block.and_then(|b| b.action).filter(|a| a.host_name().is_none()).unwrap_or_else(|| panic!("csrs::testing: '{title}' can't be clicked in the overlay '{name}'"));
        assert!(named_handler(&a.handler), "csrs::testing: '{title}' runs '{}', which is no #[handler]", a.handler);
        run_named_as(&a.handler, &a.payload, p.slot);
        self.drain_posts();
    }

    /// The last action form csrs opened for `p` (`ui::run_action`,
    /// `ui::start_action`): the action and the arguments filled in. The form
    /// isn't simulated: run the action with `action`.
    pub fn opened_form(&self, p: Player) -> Option<(String, Vec<String>)> {
        screen(p, |s| s.form.clone())
    }
}

/// Something with a label in a window.
struct Part {
    label: String,
    active: bool,
    action: Option<Action>,
}

/// A window on a player's screen ([`TestServer::window`]). Labels are the
/// texts the player reads: tabs, chips, tiles, rows and their buttons, grid
/// buttons and blocks. It always looks at the window as it is now.
pub struct ShownWindow<'a> {
    t: &'a TestServer,
    p: Player,
}

impl ShownWindow<'_> {
    /// Everything about it, as sent to csrs.
    pub fn spec(&self) -> Window {
        screen(self.p, |s| s.window.clone()).expect("csrs::testing: the window is closed")
    }

    /// Writes it as a preview, like [`TestServer::view_window`] does.
    pub fn preview(&self, name: &str) {
        keep_preview(name, "window", &self.spec());
    }

    pub fn title(&self) -> String {
        self.spec().title
    }

    pub fn subtitle(&self) -> String {
        self.spec().subtitle
    }

    /// Only what fits in the kit: csrs leaves out the rest, so players can't click it.
    fn parts(&self) -> Vec<Part> {
        let mut w = self.spec();
        w.switch.truncate(SWITCHES);
        w.tabs.truncate(TABS);
        w.chips.truncate(CHIPS);
        w.tiles.truncate(TILES);
        w.rows.truncate(ROWS);
        w.grid.truncate(GRID_ROWS);
        w.grid.iter_mut().for_each(|g| g.cells.truncate(GRID_COLS));
        w.blocks.truncate(BLOCK_ROWS);
        w.blocks.iter_mut().for_each(|r| r.blocks.truncate(BLOCK_COLS));
        let part = |label: String, active: bool, action: Option<Action>| Part { label, active, action };
        let mut all: Vec<Part> = [w.switch, w.tabs, w.chips].into_iter().flatten().map(|t| part(t.label, t.active, t.action)).collect();
        all.extend(w.blocks.into_iter().flat_map(|r| r.blocks).map(|b| part(b.title, b.active, b.action.filter(|_| !b.disabled))));
        all.extend(w.tiles.into_iter().map(|t| part(t.title, t.active, t.action.filter(|_| !t.disabled))));
        all.extend(w.rows.into_iter().map(|r| part(r.title, r.active, r.action.filter(|_| !r.disabled))));
        all.extend(w.grid.into_iter().flat_map(|g| g.cells).map(|c| part(c.label, c.active, c.action.filter(|_| !c.disabled))));
        all
    }

    /// The labels, from top to bottom (rows without their buttons).
    pub fn labels(&self) -> Vec<String> {
        self.parts().into_iter().map(|p| p.label).filter(|l| !l.is_empty()).collect()
    }

    pub fn has(&self, label: &str) -> bool {
        self.parts().iter().any(|p| p.label == label)
    }

    fn find(&self, label: &str) -> Part {
        let mut found: Vec<Part> = self.parts().into_iter().filter(|p| p.label == label).collect();
        match found.len() {
            1 => found.remove(0),
            0 => panic!("csrs::testing: the window has no '{label}', only {:?}", self.labels()),
            n => panic!("csrs::testing: the window has {n} parts named '{label}'"),
        }
    }

    /// Is it lit (a chosen tab, a switch that is on)?
    pub fn active(&self, label: &str) -> bool {
        self.find(label).active
    }

    /// Clicks what has this label. Fails the test if it does nothing.
    pub fn click(&self, label: &str) {
        let action = self.find(label).action;
        self.run(action, label);
    }

    /// Clicks the button `button` of the row `row`.
    pub fn click_in_row(&self, row: &str, button: &str) {
        let action = self.spec().rows.into_iter().take(ROWS).find(|r| r.title == row && !r.disabled).and_then(|r| r.actions.into_iter().take(ROW_ACTIONS).find(|a| a.label == button)).and_then(|a| a.action);
        self.run(action, &format!("{row} / {button}"));
    }

    /// The pager's right arrow.
    pub fn next_page(&self) {
        self.run(self.spec().pager.and_then(|p| p.next), "next page");
    }

    /// The pager's left arrow.
    pub fn previous_page(&self) {
        self.run(self.spec().pager.and_then(|p| p.prev), "previous page");
    }

    /// The window's close button.
    pub fn close(&self) {
        let w = self.spec();
        assert!(w.closable, "csrs::testing: the window has no close button");
        screen(self.p, |s| s.window = None);
        if let Some(a) = w.on_close {
            self.run(Some(a), "close");
        }
    }

    /// csrs takes the window away and turns the kit off, as for someone who
    /// never clicked one (they don't have the addon).
    pub fn unseen(self) {
        let w = self.spec();
        screen(self.p, |s| {
            s.window = None;
            s.off = true;
        });
        if let Some(a) = w.on_unseen {
            self.run(Some(a), "unseen");
        }
    }

    fn run(&self, action: Option<Action>, what: &str) {
        let a = action.unwrap_or_else(|| panic!("csrs::testing: '{what}' can't be clicked"));
        match a.host_name() {
            None => run_named_as(&a.handler, &a.payload, self.p.slot),
            // csrs's own pages take the window's place.
            Some(name) => screen(self.p, |s| {
                s.window = None;
                if name == HOST_ACT_SELF {
                    s.form = rmp_serde::from_slice(&a.payload).ok();
                }
            }),
        }
        self.t.drain_posts();
    }
}
