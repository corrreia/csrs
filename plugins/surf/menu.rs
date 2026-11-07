//! `!menu` tiles.
//!
//! While surf mode is off, one "Surf" tile in the shared Game mode folder (for
//! whoever may start it, not while another mode is busy). While it is on, one
//! lit "Surf" tile opening the play actions (restart, bonus, top times, your
//! best...) and, for admins, one "Surf zones" tile.

use csrs::prelude::*;
use csrs::ui::MenuEntry;

use crate::config;
use crate::world;

#[menu_entries]
fn surf_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |k: &str| ctx.t(Some(p), k, &[]);
    if !world::active(ctx) {
        // A match being played (or another busy mode): surf can't start now.
        if csrs::modes::busy(ctx, crate::KEY).is_some() {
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
