//! Menus. The host renders them, handles paging and key presses (`!1`..`!9`,
//! `!0`, or the bindable `cr_1`..`cr_0`), and calls the chosen option's
//! `#[handler]` with its payload. `ctx.caller()` in that handler is the player
//! who chose. Menus keep working across hot reloads.
//!
//! ```ignore
//! Menu::new("Pick a weapon")
//!     .item("AK-47", "give_weapon", &"weapon_ak47")?
//!     .item("M4A1-S", "give_weapon", &"weapon_m4a1_silencer")?
//!     .disabled("AWP (VIP only)")
//!     .show(player)?;
//!
//! #[handler]
//! fn give_weapon(ctx: &mut Ctx, weapon: String) -> Result<()> { ... }
//! ```

use csrs_abi::ui::{ChatMenu, ChatMenuItem, MENU_CENTER, MENU_CHAT, MENU_CONSOLE};
use serde::Serialize;

use crate::{Error, Player, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuStyle {
    /// Numbered lines in chat.
    #[default]
    Chat,
    /// HTML panel in the center of the screen.
    Center,
    /// Player console.
    Console,
}

pub struct Menu(ChatMenu);

impl Menu {
    pub fn new(title: impl Into<String>) -> Menu {
        Menu(ChatMenu { title: title.into(), ..Default::default() })
    }
    pub fn style(mut self, style: MenuStyle) -> Menu {
        self.0.style = match style {
            MenuStyle::Chat => MENU_CHAT,
            MenuStyle::Center => MENU_CENTER,
            MenuStyle::Console => MENU_CONSOLE,
        };
        self
    }
    /// Center-screen HTML menu.
    pub fn center(self) -> Menu {
        self.style(MenuStyle::Center)
    }
    /// Hide the "0. Exit" option.
    pub fn no_exit(mut self) -> Menu {
        self.0.exit = false;
        self
    }
    /// Close automatically after this many seconds.
    pub fn timeout(mut self, secs: f32) -> Menu {
        self.0.timeout = secs;
        self
    }
    /// An option that runs `#[handler] fn <handler>(ctx, payload)` when chosen.
    pub fn item<P: Serialize>(mut self, label: impl Into<String>, handler: &str, payload: &P) -> Result<Menu> {
        let payload = rmp_serde::to_vec_named(payload)?;
        self.0.items.push(ChatMenuItem { label: label.into(), handler: handler.to_string(), payload, disabled: false });
        Ok(self)
    }
    /// A greyed-out option that can't be chosen.
    pub fn disabled(mut self, label: impl Into<String>) -> Menu {
        self.0.items.push(ChatMenuItem { label: label.into(), disabled: true, ..Default::default() });
        self
    }
    pub fn show(&self, player: Player) -> Result<()> {
        let bytes = rmp_serde::to_vec_named(&self.0)?;
        let host = crate::private::host();
        let ok = unsafe { (host.menu_open)(crate::private::plugin_id(), player.slot, csrs_abi::Bytes::new(&bytes)) };
        if ok { Ok(()) } else { Err(Error::msg("could not open menu (player not in game, or a bot)")) }
    }
}

/// Closes whatever menu the player has open.
pub fn close(player: Player) {
    unsafe { (crate::private::host().menu_close)(player.slot) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_reads_what_a_menu_sends() {
        let m = Menu::new("Pick").center().no_exit().timeout(5.0).item("AK-47", "give", &"weapon_ak47").unwrap().disabled("AWP");
        let bytes = rmp_serde::to_vec_named(&m.0).unwrap();
        let read: ChatMenu = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!((read.title.as_str(), read.style, read.exit, read.timeout), ("Pick", MENU_CENTER, false, 5.0));
        assert_eq!((read.items[0].handler.as_str(), read.items[1].disabled), ("give", true));
        assert_eq!(rmp_serde::from_slice::<String>(&read.items[0].payload).unwrap(), "weapon_ak47");
    }
}
