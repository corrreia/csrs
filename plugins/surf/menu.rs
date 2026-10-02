//! `!menu` tiles and the chat shortcuts.
//!
//! Tiles: while surf mode is off, one "Surf" tile in the shared Game mode
//! folder (for whoever may start it, not during a match). While it is on, one
//! lit "Surf" tile opening the play actions (restart, bonus, top times, your
//! best...) and, for admins, one "Surf zones" tile.

use csrs::prelude::*;
use csrs::ui::MenuEntry;

use crate::config;
use crate::world;

#[menu_entries]
fn surf_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |k: &str| ctx.t(Some(p), k, &[]);
    if !world::active() {
        let state: Result<String> = ctx.call("match", "state", &());
        if state.as_deref().is_ok_and(|s| crate::MATCH_IN_PROGRESS.contains(&s)) {
            return Vec::new();
        }
        let surf_map = config::get(ctx).is_surf_map(&ctx.map_name());
        return vec![MenuEntry::action(t("menu_surf"), "surf").id("surf").subtitle(t("menu_surf_off")).icon("exojump").mode().highlight(surf_map).order(20)];
    }
    vec![
        MenuEntry::group(t("menu_surf"), "play").id("surf").subtitle(t("menu_surf_on")).icon("exojump").highlight(true).order(20),
        MenuEntry::group(t("menu_zones"), "zones").id("zones").section("admin").subtitle(t("menu_zones_sub")).icon("buyzone").order(60),
    ]
}

/// Chat words surf answers while its mode is on -> its action.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("r", "surfrestart"),
    ("restart", "surfrestart"),
    ("b", "surfbonus"),
    ("bonus", "surfbonus"),
    ("s", "surfstage"),
    ("stage", "surfstage"),
    ("top", "surftop"),
    ("maptop", "surftop"),
    ("pb", "surfpb"),
    ("wr", "surfwr"),
    ("sr", "surfwr"),
    ("cp", "surfcp"),
    ("saveloc", "surfcp"),
    ("tele", "surftele"),
    ("tp", "surftele"),
    ("speedometer", "surfhud"),
];

/// `!r`, `/top b1` (the `say` argument, maybe quoted) -> ("surfrestart", "") / ("surftop", "b1").
pub fn shortcut(msg: &str) -> Option<(&'static str, String)> {
    let msg = msg.trim();
    let msg = msg.strip_prefix('"').and_then(|m| m.strip_suffix('"')).unwrap_or(msg).trim();
    let rest = msg.strip_prefix('!').or_else(|| msg.strip_prefix('/'))?;
    let (word, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let word = word.to_ascii_lowercase();
    SHORTCUTS.iter().find(|(w, _)| *w == word).map(|(_, a)| (*a, args.trim().to_string()))
}

/// While surf mode is on, the shortcuts run surf's actions even if another
/// plugin registered `r`, `top`... first (the core keeps the first plugin's
/// command of a name). The line is swallowed so it runs once.
fn chat_shortcut(ctx: &Ctx, args: &Args) -> HookResult {
    if !world::active() {
        return HookResult::Continue;
    }
    let Some(p) = ctx.caller().player() else { return HookResult::Continue };
    let Some((action, rest)) = shortcut(args.raw()) else { return HookResult::Continue };
    if !config::get(ctx).chat_shortcuts {
        return HookResult::Continue;
    }
    // As if typed: the action's own permission, parsing, views and forms.
    p.run_command(&format!("{action} {rest}"));
    HookResult::Handled
}

#[command_listener("say")]
fn surf_say(ctx: &mut Ctx, args: Args) -> HookResult {
    chat_shortcut(ctx, &args)
}

#[command_listener("say_team")]
fn surf_say_team(ctx: &mut Ctx, args: Args) -> HookResult {
    chat_shortcut(ctx, &args)
}

#[cfg(test)]
mod tests {
    use super::shortcut;

    #[test]
    fn shortcuts() {
        assert_eq!(shortcut("!r"), Some(("surfrestart", String::new())));
        assert_eq!(shortcut("\"/TOP b1\""), Some(("surftop", "b1".into())));
        assert_eq!(shortcut("!b 2"), Some(("surfbonus", "2".into())));
        assert_eq!(shortcut("r"), None);
        assert_eq!(shortcut("!ready"), None);
        assert_eq!(shortcut("hello !r"), None);
    }

    #[test]
    fn shortcut_targets_are_actions() {
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        for (_, a) in super::SHORTCUTS {
            assert!(names.contains(a), "no action {a}");
        }
    }
}
