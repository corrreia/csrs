//! GunGame on the csrs UI kit: when the panel at the left edge is up
//! (`screens::panel` draws it), banners for the last level and the winner,
//! and the `!menu` tiles. Players without the kit get the same news in chat.

use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner, MenuEntry};

use crate::config;
use crate::game::{self, Game};
use crate::screens;

fn shown(ctx: &Ctx, p: Player) -> bool {
    !p.is_bot() && ui::enabled(p) && config::get(ctx).ui_enabled
}

/// "Name (level 7)" for the leader, or "nobody yet".
pub fn leader_text(ctx: &Ctx, reader: Player, g: &Game) -> String {
    match g.leader.and_then(|slot| g.players.get(&slot).map(|pr| (slot, pr))) {
        Some((slot, pr)) => ctx.t(Some(reader), "ui_leader_is", &[("name", &Player::from_slot(slot).name()), ("level", &(pr.level + 1).to_string())]),
        None => ctx.t(Some(reader), "ui_leader_none", &[]),
    }
}

/// Redraws one player's panel (or clears it when GunGame is off).
pub fn draw(ctx: &Ctx, p: Player) {
    if !shown(ctx, p) {
        return;
    }
    let g = game::load(ctx);
    if !csrs::modes::is_on(ctx) {
        ui::close_overlay_named(p, screens::PANEL);
        return;
    }
    screens::panel(ctx, p, &g, &config::get(ctx).ladder()).show(p);
}

pub fn draw_all(ctx: &Ctx) {
    let g = game::load(ctx);
    let lad = config::get(ctx).ladder();
    for p in ctx.players().filter(|p| shown(ctx, *p)) {
        if csrs::modes::is_on(ctx) {
            screens::panel(ctx, p, &g, &lad).show(p);
        } else {
            ui::close_overlay_named(p, screens::PANEL);
        }
    }
}

pub fn clear_all(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::close_overlay_named(p, screens::PANEL);
    }
}

/// A big banner for everyone with the kit (chat already has the news).
/// `weapon` (a short name) fills `{weapon}` in each reader's language.
pub fn banner_all(ctx: &Ctx, title: &str, sub: &str, args: &[(&str, &str)], weapon: Option<&str>, accent: Accent) {
    for p in ctx.players().filter(|p| shown(ctx, *p)) {
        let w = weapon.map(|w| game::weapon_title(ctx, Some(p), w)).unwrap_or_default();
        let mut all = args.to_vec();
        all.push(("weapon", &w));
        let secs = config::get(ctx).banner_secs.clamp(3.0, 30.0);
        Banner::new(ctx.t(Some(p), title, &all)).subtitle(ctx.t(Some(p), sub, &all)).accent(accent).secs(secs).show(p);
    }
}

// ---------------------------------------------------------------------------
// !menu: the mode tile (off), or your level and the leader (on); one admin page.
// ---------------------------------------------------------------------------

#[menu_entries]
fn gg_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(p), key, args);
    let admin = MenuEntry::group(t("ui_hub_admin", &[]), "control").id("control").subtitle(t("ui_hub_admin_sub", &[])).section("admin").icon("armsrace").order(43);
    let g = game::load(ctx);
    if !csrs::modes::is_on(ctx) {
        let start = MenuEntry::action(t("ui_hub_start", &[]), "gungame").id("gungame").subtitle(t("ui_hub_start_sub", &[])).icon("armsrace").mode().order(12);
        return vec![start, admin];
    }
    let lad = config::get(ctx).ladder();
    let mut tile = match g.players.get(&p.slot).and_then(|pr| game::level_of(&lad, pr).map(|l| (pr, l))) {
        Some((pr, level)) => MenuEntry::action(t("ui_hub_level", &[("level", &(pr.level + 1).to_string()), ("total", &lad.len().to_string())]), "top")
            .weapon(&level.weapon),
        None => MenuEntry::action(t("ui_hub_running", &[]), "top").icon("armsrace"),
    };
    tile = tile.id("gungame").subtitle(leader_text(ctx, p, &g)).highlight(true).order(0);
    vec![tile, admin]
}
