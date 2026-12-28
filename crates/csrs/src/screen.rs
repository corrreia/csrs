//! Screens: windows that stay open and follow the plugin's state.
//!
//! A [`Window`] shows once; a [`Screen`] is a window the SDK looks after. It
//! remembers who has it open (over a hot reload too), redraws it once after
//! every click, closes it when its `when` or `permission` no longer holds (seen
//! at the next draw or click: call `close_all` when a mode ends), and forgets it
//! when another window took its place. The plugin says how it looks:
//!
//! ```ignore
//! #[derive(Default, Serialize, Deserialize)]
//! struct Settings;
//!
//! #[screen(permission = "fun.use", when = "modes::is_on")]
//! impl Screen for Settings {
//!     fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
//!         Window::new("Settings").grid("", [Cell::new("Low gravity").active(low(ctx)).on_click(Self::run("gravity", &[]))])
//!     }
//! }
//!
//! Settings::toggle(ctx, p);      // from a command: opens it, or closes it if it is open
//! Settings::redraw_all(ctx);     // something it shows changed
//! Settings::close_all(ctx);      // the mode ended
//! ```
//!
//! [`Screen::run`] is a click that runs one of the plugin's `#[action]`s in
//! place. What belongs to the window alone (the tab, the page) goes in the
//! struct's fields, one value per player, with a click type of its own:
//!
//! ```ignore
//! #[derive(Default, Serialize, Deserialize)]
//! struct Shop { page: usize }
//!
//! #[derive(Serialize, Deserialize)]
//! enum Click { Page(usize) }
//!
//! #[screen]
//! impl Screen for Shop {
//!     type Click = Click;
//!     fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
//!         let all = items(ctx);
//!         let (items, page, pages) = ui::page(&all, self.page, 8);
//!         self.page = page;
//!         Window::new("Shop").rows(items.iter().map(row)).paged(page, pages, |n| Self::act(Click::Page(n)))
//!     }
//!     fn click(&mut self, _ctx: &mut Ctx, _p: Player, click: Click) -> Next {
//!         match click { Click::Page(n) => self.page = n }
//!         Next::Redraw
//!     }
//! }
//! ```
//!
//! The fields keep their values while the player is connected, so the window
//! opens again where they left it. In tests, `csrs::testing` opens and clicks
//! screens (`TestServer::window`).

use std::sync::atomic::{AtomicI32, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::ui::{self, Action, Window, act};
use crate::{Ctx, Player};

/// The player's data: the name of the screen they have open ("" = none).
const K_OPEN: &str = "csrs.screen";

/// The player whose click is being handled (-1: none). Their screen is drawn
/// once the click is over, so redraws asked for meanwhile are left out.
static CLICKING: AtomicI32 = AtomicI32::new(-1);

/// What happens to the window after a click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Redraw,
    Close,
}

/// What `#[screen]` adds to a [`Screen`].
#[doc(hidden)]
pub trait ScreenInfo {
    const NAME: &'static str;
    const HANDLER: &'static str;
    const PERMISSION: &'static str;
    const WHEN: Option<fn(&Ctx) -> bool>;
}

/// The payload of a screen's handler.
#[doc(hidden)]
#[derive(Serialize, Deserialize)]
pub enum Msg {
    Open,
    Closed,
    Unseen,
    Run(String, Vec<String>),
    /// The screen's own click type, encoded.
    Click(Vec<u8>),
}

/// A window the SDK keeps open, redraws and closes (see the module). Declared
/// with `#[screen]` on the `impl`; you write [`draw`](Screen::draw), and
/// [`click`](Screen::click) with a `Click` type if it has clicks of its own.
pub trait Screen: ScreenInfo + Default + Serialize + DeserializeOwned {
    /// What the screen's own clicks carry; `()` (the default) when every
    /// button runs an action.
    type Click: Serialize + DeserializeOwned;

    /// The window as it is now for `p`. What it changes in `self` (a page
    /// past the end) is kept.
    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window;

    /// Handles one of the screen's own clicks ([`Screen::act`]).
    fn click(&mut self, _ctx: &mut Ctx, _p: Player, _click: Self::Click) -> Next {
        Next::Redraw
    }

    /// The same in chat, for players without the UI kit. csrs calls it when it
    /// closed the window of someone who doesn't seem to see windows; call it
    /// from your command when [`Screen::open`] or [`Screen::toggle`] is false.
    fn in_chat(&mut self, _ctx: &Ctx, _p: Player) {}

    /// Opens the window for `p` (or draws it again). False when it isn't
    /// shown: the UI kit is off for them (fall back to chat), or the screen's
    /// `when` or `permission` says no.
    fn open(ctx: &Ctx, p: Player) -> bool {
        if !ui::enabled(p) || !allowed::<Self>(ctx, p) {
            return false;
        }
        set_open(p, Self::NAME);
        paint(ctx, p, load::<Self>(p))
    }

    /// Opens the window, or closes it if it is open. For the command that
    /// shows it; false as for [`Screen::open`].
    fn toggle(ctx: &Ctx, p: Player) -> bool {
        if Self::is_open(p) {
            Self::close(p);
            return true;
        }
        Self::open(ctx, p)
    }

    /// True if `p` has this window on screen.
    fn is_open(p: Player) -> bool {
        remembered::<Self>(p) && ui::is_open(p)
    }

    /// Closes the window for `p` if they have it open.
    fn close(p: Player) {
        if remembered::<Self>(p) {
            set_open(p, "");
            ui::close(p);
        }
    }

    fn close_all(ctx: &Ctx) {
        for p in ctx.players() {
            Self::close(p);
        }
    }

    /// Draws the window again for `p` if they have it open.
    fn redraw(ctx: &Ctx, p: Player) {
        if !remembered::<Self>(p) || CLICKING.load(Ordering::Relaxed) == p.slot {
            return;
        }
        refresh(ctx, p, load::<Self>(p));
    }

    /// Something the window shows changed: draws it again for everyone who has it open.
    fn redraw_all(ctx: &Ctx) {
        for p in ctx.players() {
            Self::redraw(ctx, p);
        }
    }

    /// A click that opens this screen (a `!menu` tile, a button of another window).
    fn opener() -> Action {
        act(Self::HANDLER, &Msg::Open)
    }

    /// A click that runs one of the plugin's `#[action]`s in place: with its
    /// own checks, its message as a toast, and the window drawn again (or
    /// closed, for an action that is `close`).
    fn run(action: &str, args: &[&str]) -> Action {
        act(Self::HANDLER, &Msg::Run(action.to_string(), args.iter().map(|a| a.to_string()).collect()))
    }

    /// One of the screen's own clicks, handled by [`Screen::click`].
    fn act(click: Self::Click) -> Action {
        // Encoded like any click: one that doesn't encode is logged there.
        act(Self::HANDLER, &Msg::Click(act(Self::HANDLER, &click).payload))
    }
}

fn state_key<S: Screen>() -> String {
    format!("{K_OPEN}.{}", S::NAME)
}

fn load<S: Screen>(p: Player) -> S {
    p.data().get(&state_key::<S>()).unwrap_or_default()
}

fn save<S: Screen>(p: Player, state: &S) {
    if let Err(e) = p.data().set(&state_key::<S>(), state) {
        crate::warn!("screen {}: {}", S::NAME, e.message());
    }
}

fn set_open(p: Player, name: &str) {
    if let Err(e) = p.data().set(K_OPEN, name) {
        crate::warn!("screen {name}: {}", e.message());
    }
}

/// `p` opened this screen and nothing closed it since; another plugin's window may be over it.
fn remembered<S: Screen>(p: Player) -> bool {
    p.data().get::<String>(K_OPEN).is_some_and(|open| open == S::NAME)
}

/// The plugin shows a window that isn't a screen: it takes the screen's place.
pub(crate) fn replaced(p: Player) {
    if p.data().get::<String>(K_OPEN).is_some_and(|open| !open.is_empty()) {
        set_open(p, "");
    }
}

fn allowed<S: Screen>(ctx: &Ctx, p: Player) -> bool {
    S::WHEN.is_none_or(|when| when(ctx)) && (S::PERMISSION.is_empty() || p.has_permission(S::PERMISSION))
}

fn paint<S: Screen>(ctx: &Ctx, p: Player, mut state: S) -> bool {
    let w = state.draw(ctx, p).on_close(act(S::HANDLER, &Msg::Closed)).on_unseen(act(S::HANDLER, &Msg::Unseen));
    save(p, &state);
    w.send(p)
}

/// Draws a remembered screen again, unless it should go or is gone.
fn refresh<S: Screen>(ctx: &Ctx, p: Player, state: S) {
    if !ui::is_open(p) {
        // Another window (the menu, another plugin's) took its place: don't draw over it.
        set_open(p, "");
    } else if !allowed::<S>(ctx, p) {
        S::close(p);
    } else {
        paint(ctx, p, state);
    }
}

/// A screen's handler (`#[screen]` registers it).
#[doc(hidden)]
pub fn dispatch<S: Screen>(ctx: &mut Ctx, msg: Msg) -> crate::Result<()> {
    let Some(p) = ctx.caller().player() else { return Ok(()) };
    if matches!(msg, Msg::Open) {
        S::open(ctx, p);
        return Ok(());
    }
    if !remembered::<S>(p) {
        // A click that was on its way when the window closed.
        return Ok(());
    }
    if matches!(msg, Msg::Closed) {
        set_open(p, "");
        return Ok(());
    }
    if matches!(msg, Msg::Unseen) {
        set_open(p, "");
        if allowed::<S>(ctx, p) {
            let mut state = load::<S>(p);
            state.in_chat(ctx, p);
            save(p, &state);
        }
        return Ok(());
    }
    if !allowed::<S>(ctx, p) {
        S::close(p);
        return Ok(());
    }
    // Reset even if the click panics.
    struct Clicking;
    impl Drop for Clicking {
        fn drop(&mut self) {
            CLICKING.store(-1, Ordering::Relaxed);
        }
    }
    let (state, next) = {
        CLICKING.store(p.slot, Ordering::Relaxed);
        let _clicking = Clicking;
        match msg {
            Msg::Run(action, args) => {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let close = crate::action::run_in_window(ctx, p, &action, &args);
                (load::<S>(p), if close { Next::Close } else { Next::Redraw })
            }
            Msg::Click(bytes) => {
                let click = rmp_serde::from_slice(&bytes)?;
                let mut state = load::<S>(p);
                let next = state.click(ctx, p, click);
                (state, next)
            }
            Msg::Open | Msg::Closed | Msg::Unseen => unreachable!("handled above"),
        }
    };
    save(p, &state);
    // The click may have closed the window itself (its mode ended) or opened another.
    if remembered::<S>(p) {
        match next {
            Next::Close => S::close(p),
            Next::Redraw => refresh(ctx, p, state),
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::testing::TestServer;
    use crate::ui::Cell;

    #[derive(Default, Serialize, Deserialize)]
    struct Pages {
        page: usize,
    }

    #[derive(Serialize, Deserialize)]
    enum Click {
        Page(usize),
        Done,
        Covered,
        Broken,
    }

    fn on(ctx: &Ctx) -> bool {
        ctx.kv().get("pages.on").unwrap_or(true)
    }

    #[crate::screen(when = "on")]
    impl Screen for Pages {
        type Click = Click;
        fn draw(&mut self, _ctx: &Ctx, _p: Player) -> Window {
            self.page = self.page.min(2);
            let cell = |label: &str, click: Click| Cell::new(label).on_click(Self::act(click));
            Window::new(format!("Page {}", self.page))
                .grid("", [cell("Done", Click::Done), cell("Another window", Click::Covered), cell("Broken", Click::Broken), Cell::new("Other").on_click(Other::opener())])
                .paged(self.page, 3, |n| Self::act(Click::Page(n)))
        }
        fn click(&mut self, ctx: &mut Ctx, p: Player, click: Click) -> Next {
            Self::redraw_all(ctx);
            match click {
                Click::Page(n) => self.page = n,
                Click::Done => return Next::Close,
                Click::Covered => {
                    Window::new("Plain").show(p);
                }
                Click::Broken => panic!("a bug in the plugin"),
            }
            Next::Redraw
        }
    }

    #[derive(Default, Serialize, Deserialize)]
    struct Other;

    #[crate::screen(permission = "test.other")]
    impl Screen for Other {
        fn draw(&mut self, _ctx: &Ctx, _p: Player) -> Window {
            Window::new("Other")
        }
    }

    #[test]
    fn a_click_draws_once_and_the_state_is_kept() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        assert!(t.run(|ctx| Pages::open(ctx, p)));
        t.window(p).next_page();
        assert_eq!((t.window(p).title(), t.windows_drawn(p)), ("Page 1".into(), 2), "the redraw asked for in the click is left out");
        t.window(p).click("Done");
        assert!(!t.window_open(p));
        assert!(t.run(|ctx| Pages::toggle(ctx, p)));
        assert_eq!(t.window(p).title(), "Page 1", "where they left it");
        assert!(t.run(|ctx| Pages::toggle(ctx, p)) && !t.window_open(p));
        assert!(!t.run(|ctx| Pages::open(ctx, Player::from_slot(t.player("Bob").slot))), "no kit: the plugin falls back to chat");
    }

    #[test]
    fn it_leaves_other_windows_alone() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.run(|ctx| Pages::open(ctx, p));
        t.window(p).click("Another window");
        assert_eq!(t.window(p).title(), "Plain", "a plain window of the plugin takes its place");
        t.run(|ctx| {
            Pages::redraw_all(ctx);
            Pages::close_all(ctx);
        });
        assert_eq!(t.window(p).title(), "Plain");
        t.run(|ctx| Pages::open(ctx, p));
        t.cover_window(p);
        t.run(|ctx| Pages::redraw_all(ctx));
        assert!(!t.window_open(p) && !t.run(|_| Pages::is_open(p)), "nor drawn over another plugin's");
        // One screen opens another; the first one's redraws don't bring it back.
        t.grant(p, "test.other");
        t.run(|ctx| Pages::open(ctx, p));
        t.window(p).click("Other");
        t.run(|ctx| Pages::redraw_all(ctx));
        assert_eq!(t.window(p).title(), "Other");
        t.deny(p, "test.other");
        t.run(|ctx| Other::redraw_all(ctx));
        assert!(!t.window_open(p), "without the permission it closes");
        assert!(!t.run(|ctx| Other::open(ctx, p)));
    }

    mod elsewhere {
        use super::*;

        #[derive(Default, Serialize, Deserialize)]
        pub struct Other;

        #[crate::screen]
        impl Screen for Other {
            fn draw(&mut self, _ctx: &Ctx, _p: Player) -> Window {
                let cell = |n: usize| Cell::new(format!("cell {n}")).on_click(Self::run("none", &[]));
                Window::new("Elsewhere").grid("", (0..5).map(cell)).row(ui::Row::new("Bomb").disabled(true).button("Buy", Self::run("none", &[])))
            }
        }
    }

    #[test]
    fn screens_of_the_same_name_are_apart() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.run(|ctx| elsewhere::Other::open(ctx, p));
        assert!(t.run(|_| elsewhere::Other::is_open(p) && !Other::is_open(p)));
        assert_ne!(Other::opener().handler, elsewhere::Other::opener().handler);
        assert!(t.window(p).has("cell 3") && !t.window(p).has("cell 4"), "the kit draws four");
        t.window(p).click("cell 0");
        assert_eq!(t.window(p).title(), "Elsewhere");
    }

    #[test]
    #[should_panic(expected = "can't be clicked")]
    fn a_disabled_rows_buttons_cant_be_clicked() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.run(|ctx| elsewhere::Other::open(ctx, p));
        t.window(p).click_in_row("Bomb", "Buy");
    }

    #[test]
    fn it_closes_when_its_time_is_over() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.run(|ctx| Pages::open(ctx, p));
        t.run(|ctx| ctx.kv().set("pages.on", &false).unwrap());
        t.window(p).next_page();
        assert!(!t.window_open(p) && !t.run(|ctx| Pages::open(ctx, p)));
    }

    #[test]
    fn a_click_that_panics_doesnt_stop_later_draws() {
        let t = TestServer::start();
        let p = t.player_with_ui("Ana");
        t.run(|ctx| Pages::open(ctx, p));
        t.window(p).click("Broken");
        let drawn = t.windows_drawn(p);
        t.run(|ctx| Pages::redraw_all(ctx));
        assert_eq!(t.windows_drawn(p), drawn + 1);
    }
}
