//! The bhop window (opened from its `!menu` tile or `!bhopmenu`) and the
//! `!menu` tiles. Every button runs one of the plugin's actions, in place, so
//! the console, chat, API and the window always do the same thing.

use csrs::prelude::*;
use csrs::ui::{self, Accent, Cell, MenuEntry, Toast, Tone, Window, act};

use csrs::timer::speed;

use crate::{config, session};

const K_OPEN: &str = "bhop_window_open";
/// Speed cap presets in the window (0 = off).
pub const CAP_PRESETS: [u32; 4] = [0, 400, 600, 1000];
/// Actions the window's buttons run.
pub const BUTTONS: [&str; 7] = ["speed", "speedreset", "autobhop", "bhoprespawn", "nofall", "speedcap", "exitbhop"];

/// What a click does (the payload of `bhop_ui`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiAct {
    Run(String, Vec<String>),
    Closed,
}

fn t(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(Some(p), key, args)
}

fn title(ctx: &Ctx, p: Player, action: &str) -> String {
    t(ctx, p, &format!("action.{action}"), &[])
}

fn run(name: &str, args: &[&str]) -> ui::Action {
    act("bhop_ui", &UiAct::Run(name.to_string(), args.iter().map(|a| a.to_string()).collect()))
}

/// True if this player gets the window (kit on for them and in the settings).
pub fn has_kit(ctx: &Ctx, p: Player) -> bool {
    config::get(ctx).ui_enabled && ui::enabled(p)
}

fn window(ctx: &Ctx, p: Player) -> Window {
    let cfg = config::get(ctx);
    let s = session(ctx);
    let on_off = |b: bool| t(ctx, p, if b { "ui_on" } else { "ui_off" }, &[]);
    let cap = if s.speed_cap > 0.0 { speed::units(s.speed_cap) } else { on_off(false) };
    let mut w = Window::new(t(ctx, p, "ui_title", &[]))
        .subtitle(t(ctx, p, "ui_subtitle", &[("auto", &on_off(s.auto_bhop)), ("cap", &cap)]))
        .accent(Accent::Teal)
        .on_close(act("bhop_ui", &UiAct::Closed))
        .grid(
            t(ctx, p, "ui_you", &[]),
            [
                Cell::new(title(ctx, p, "speed")).active(speed::enabled(p, cfg.speedometer_default)).on_click(run("speed", &[])),
                Cell::new(title(ctx, p, "speedreset")).on_click(run("speedreset", &[])),
            ],
        );
    if p.has_permission("bhop.toggle") {
        w = w
            .grid(
                t(ctx, p, "ui_server", &[]),
                [
                    Cell::new(title(ctx, p, "autobhop")).active(s.auto_bhop).on_click(run("autobhop", &[])),
                    Cell::new(title(ctx, p, "bhoprespawn")).active(s.respawn).on_click(run("bhoprespawn", &[])),
                    Cell::new(title(ctx, p, "nofall")).active(s.no_fall).on_click(run("nofall", &[])),
                ],
            )
            .grid(
                t(ctx, p, "ui_speed_cap", &[]),
                CAP_PRESETS.map(|c| {
                    let label = if c == 0 { on_off(false) } else { c.to_string() };
                    Cell::new(label).active(s.speed_cap.round() as u32 == c).on_click(run("speedcap", &[&c.to_string()]))
                }),
            )
            .grid("", [Cell::new(title(ctx, p, "exitbhop")).danger().on_click(run("exitbhop", &[]))]);
    }
    w.footer(t(ctx, p, "ui_footer", &[]))
}

/// Opens (or redraws) the window.
pub fn open(ctx: &Ctx, p: Player) {
    let _ = p.data().set(K_OPEN, &true);
    window(ctx, p).show(p);
}

/// Closes the window if it is ours and open.
pub fn close(p: Player) {
    if p.data().get::<bool>(K_OPEN).unwrap_or(false) {
        let _ = p.data().set(K_OPEN, &false);
        ui::close(p);
    }
}

/// Closes everyone's window (the mode ended).
pub fn close_all(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        close(p);
    }
}

/// Redraws the window for everyone who has it open (a setting changed).
pub fn redraw_all(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        if p.data().get::<bool>(K_OPEN).unwrap_or(false) {
            if ui::is_open(p) {
                window(ctx, p).show(p);
            } else {
                // Another window took its place.
                let _ = p.data().set(K_OPEN, &false);
            }
        }
    }
}

/// The hub tile while bhop mode is on: the window where the player left it.
#[handler]
fn bhop_window(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    if crate::active(ctx) {
        open(ctx, p);
    }
}

#[handler]
fn bhop_ui(ctx: &mut Ctx, a: UiAct) -> Result<()> {
    let Some(p) = ctx.caller().player() else { return Ok(()) };
    match a {
        UiAct::Closed => {
            let _ = p.data().set(K_OPEN, &false);
        }
        UiAct::Run(name, args) => {
            if !BUTTONS.contains(&name.as_str()) {
                return Ok(());
            }
            // The action's own permission check and parsing (as every surface).
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let out = csrs::action::run_action(ctx, &name, &args);
            if !out.message().is_empty() {
                let tone = if out.is_ok() { Tone::Good } else { Tone::Bad };
                Toast::new(title(ctx, p, &name)).text(colors::strip(out.message())).tone(tone).show(p);
            }
            if crate::active(ctx) {
                open(ctx, p);
            } else {
                close(p);
            }
        }
    }
    Ok(())
}

/// `!menu`: the mode tile (in the shared "Game mode" folder) while bhop mode
/// is off, one lit "Bhop" tile while it is on.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let name = t(ctx, p, "hub_bhop", &[]);
    if !crate::active(ctx) {
        // Not while another mode can't be interrupted (a match being played).
        if csrs::modes::busy(ctx, "bhop").is_some() {
            return Vec::new();
        }
        return vec![MenuEntry::action(name, "bhop").id("bhop").subtitle(t(ctx, p, "hub_bhop_off", &[])).icon("exojump").mode().order(20)];
    }
    let tile = if has_kit(ctx, p) {
        MenuEntry::new(name, act("bhop_window", &())).permission("bhop.use")
    } else {
        // No kit: the generated page of the bhop actions (chat menu).
        MenuEntry::group(name, "bhop")
    };
    vec![tile.id("bhop").subtitle(t(ctx, p, "hub_bhop_on", &[])).icon("exojump").highlight(true).order(20)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_round_trip() {
        for a in [UiAct::Run("speedcap".into(), vec!["600".into()]), UiAct::Closed] {
            let bytes = rmp_serde::to_vec(&a).unwrap();
            assert_eq!(rmp_serde::from_slice::<UiAct>(&bytes).unwrap(), a);
        }
    }

    /// Every button of the window runs an action that exists.
    #[test]
    fn buttons_are_actions() {
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        for b in BUTTONS {
            assert!(names.contains(&b), "no action {b}");
        }
    }
}
