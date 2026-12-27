//! The bhop window (opened from its `!menu` tile or `!bhopmenu`) and the
//! `!menu` tiles. Every button runs one of the plugin's actions, in place, so
//! the console, chat, API and the window always do the same thing.

use csrs::prelude::*;
use csrs::action::Choice;
use csrs::ui::{self, Accent, Cell, MenuEntry, Window};

use csrs::timer::speed;

use crate::{config, session};

/// Speed cap presets in the window and the form (0 = off).
pub const CAP_PRESETS: [u32; 4] = [0, 400, 600, 1000];

/// The speed cap presets for `!speedcap`'s form.
pub fn cap_presets(_ctx: &Ctx) -> Vec<Choice> {
    CAP_PRESETS.iter().map(|c| Choice { value: c.to_string(), label: c.to_string(), image: String::new() }).collect()
}

/// The bhop window: the speedometer for everyone, the mode's switches for admins.
#[derive(Default, Serialize, Deserialize)]
pub struct BhopScreen;

#[screen(permission = "bhop.use", when = "csrs::modes::is_on")]
impl Screen for BhopScreen {
    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
        window(ctx, p)
    }
}

fn run(name: &str, args: &[&str]) -> ui::Action {
    BhopScreen::run(name, args)
}

/// True if this player gets the window (kit on for them and in the settings).
pub fn has_kit(ctx: &Ctx, p: Player) -> bool {
    config::get(ctx).ui_enabled && ui::enabled(p)
}

fn window(ctx: &Ctx, p: Player) -> Window {
    let cfg = config::get(ctx);
    let s = session(ctx);
    let on_off = |b: bool| ctx.t(Some(p), if b { "ui_on" } else { "ui_off" }, &[]);
    let cap = if s.speed_cap > 0.0 { speed::units(s.speed_cap) } else { on_off(false) };
    let mut w = Window::new(ctx.t(Some(p), "ui_title", &[]))
        .subtitle(ctx.t(Some(p), "ui_subtitle", &[("auto", &on_off(s.auto_bhop)), ("cap", &cap)]))
        .accent(Accent::Teal)
        .grid(
            ctx.t(Some(p), "ui_you", &[]),
            [
                Cell::new(csrs::action::title(ctx, p, "speed")).active(speed::enabled(p, cfg.speedometer_default)).on_click(run("speed", &[])),
                Cell::new(csrs::action::title(ctx, p, "speedreset")).on_click(run("speedreset", &[])),
            ],
        );
    if p.has_permission("bhop.toggle") {
        w = w
            .grid(
                ctx.t(Some(p), "ui_server", &[]),
                [
                    Cell::new(csrs::action::title(ctx, p, "autobhop")).active(s.auto_bhop).on_click(run("autobhop", &[])),
                    Cell::new(csrs::action::title(ctx, p, "bhoprespawn")).active(s.respawn).on_click(run("bhoprespawn", &[])),
                    Cell::new(csrs::action::title(ctx, p, "nofall")).active(s.no_fall).on_click(run("nofall", &[])),
                ],
            )
            .grid(
                ctx.t(Some(p), "ui_speed_cap", &[]),
                CAP_PRESETS.map(|c| {
                    let label = if c == 0 { on_off(false) } else { c.to_string() };
                    Cell::new(label).active(s.speed_cap.round() as u32 == c).on_click(run("speedcap", &[&c.to_string()]))
                }),
            )
            .grid("", [Cell::new(csrs::action::title(ctx, p, "exitbhop")).danger().on_click(run("exitbhop", &[]))]);
    }
    w.footer(ctx.t(Some(p), "ui_footer", &[]))
}

/// `!menu`: the mode tile (in the shared "Game mode" folder) while bhop mode
/// is off, one lit "Bhop" tile while it is on.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let name = ctx.t(Some(p), "hub_bhop", &[]);
    if !csrs::modes::is_on(ctx) {
        return vec![MenuEntry::action(name, "bhop").id("bhop").subtitle(ctx.t(Some(p), "hub_bhop_off", &[])).icon("exojump").mode().order(20)];
    }
    let tile = if has_kit(ctx, p) {
        MenuEntry::new(name, BhopScreen::opener()).permission("bhop.use")
    } else {
        // No kit: the generated page of the bhop actions (chat menu).
        MenuEntry::group(name, "bhop")
    };
    vec![tile.id("bhop").subtitle(ctx.t(Some(p), "hub_bhop_on", &[])).icon("exojump").highlight(true).order(20)]
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    /// Bhop mode is on; Ana may change its settings, Bob may not. Both see windows.
    fn playing() -> (TestServer, csrs::Player, csrs::Player) {
        let t = TestServer::start();
        let (ana, bob) = (t.player_with_ui("Ana"), t.player_with_ui("Bob"));
        t.op(ana);
        assert!(t.action(ana, "bhop", &[]).ok);
        (t, ana, bob)
    }

    #[test]
    fn the_command_opens_and_closes_the_window() {
        let (t, ana, bob) = playing();
        t.chat(ana, "!bhopmenu");
        assert_eq!(t.window(ana).title(), "Bunny hop");
        assert!(t.window(ana).has("Auto bhop"));
        t.chat(ana, "!bhopmenu");
        assert!(!t.window_open(ana), "open: the command closes it");
        t.chat(bob, "!bhopmenu");
        assert!(t.window(bob).has("Speedometer") && !t.window(bob).has("Auto bhop"), "no server switches without bhop.toggle");
    }

    #[test]
    fn a_click_changes_the_setting_and_draws_once() {
        let (t, ana, bob) = playing();
        t.chat(ana, "!bhopmenu");
        t.chat(bob, "!bhopmenu");
        let before = t.window(ana).active("Auto bhop");
        let (drawn, drawn_bob) = (t.windows_drawn(ana), t.windows_drawn(bob));
        t.window(ana).click("Auto bhop");
        assert_eq!(t.window(ana).active("Auto bhop"), !before);
        assert_eq!(t.windows_drawn(ana), drawn + 1, "one draw for a click");
        assert_eq!(t.windows_drawn(bob), drawn_bob + 1, "everyone who has it open sees the change");
        assert!(!t.toasts(ana).is_empty(), "what the action says is a toast");
        t.window(ana).click("600");
        assert!(t.window(ana).active("600") && !t.window(ana).active("400"));
    }

    #[test]
    fn it_goes_with_the_mode_and_stays_closed() {
        let (t, ana, bob) = playing();
        t.chat(ana, "!bhopmenu");
        t.chat(bob, "!bhopmenu");
        t.window(ana).click("Exit bhop");
        assert!(!t.window_open(ana) && !t.window_open(bob));
        assert!(t.action(ana, "bhop", &[]).ok);
        t.action(ana, "autobhop", &[]);
        assert!(!t.window_open(ana), "a change doesn't open it again");
        t.chat(ana, "!bhopmenu");
        t.window(ana).close();
        t.action(ana, "autobhop", &[]);
        assert!(!t.window_open(ana), "closed with its button: stays closed");
        t.chat(ana, "!bhopmenu");
        t.cover_window(ana);
        t.action(ana, "autobhop", &[]);
        assert!(!t.window_open(ana), "it isn't drawn over another window");
    }

    /// Every button of the window runs an action that exists and may run.
    #[test]
    fn every_button_works() {
        let (t, ana, _) = playing();
        for label in ["Speedometer", "Reset best speed", "Auto bhop", "Respawn on death", "No fall damage", "1000", "Exit bhop"] {
            if !t.window_open(ana) {
                t.chat(ana, "!bhopmenu");
            }
            let toasts = t.toasts(ana).len();
            t.window(ana).click(label);
            let said = &t.toasts(ana)[toasts..];
            assert!(said.len() == 1 && said[0].tone == "good", "{label}: {said:?}");
        }
    }
}
