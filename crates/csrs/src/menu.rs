//! Menus. The host renders them, handles paging and key presses (`!1`..`!9`,
//! `!0`, or the bindable `crs_1`..`crs_0`), and calls the chosen option's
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

#[derive(Serialize)]
struct Item {
    label: String,
    handler: String,
    payload: Vec<u8>,
    disabled: bool,
}

#[derive(Serialize)]
struct Spec<'a> {
    title: &'a str,
    style: u8,
    exit: bool,
    items: &'a [Item],
    timeout: f32,
}

pub struct Menu {
    title: String,
    style: MenuStyle,
    exit: bool,
    timeout: f32,
    items: Vec<Item>,
}

impl Menu {
    pub fn new(title: impl Into<String>) -> Menu {
        Menu { title: title.into(), style: MenuStyle::Chat, exit: true, timeout: 0.0, items: Vec::new() }
    }
    pub fn style(mut self, style: MenuStyle) -> Menu {
        self.style = style;
        self
    }
    /// Center-screen HTML menu.
    pub fn center(self) -> Menu {
        self.style(MenuStyle::Center)
    }
    /// Hide the "0. Exit" option.
    pub fn no_exit(mut self) -> Menu {
        self.exit = false;
        self
    }
    /// Close automatically after this many seconds.
    pub fn timeout(mut self, secs: f32) -> Menu {
        self.timeout = secs;
        self
    }
    /// An option that runs `#[handler] fn <handler>(ctx, payload)` when chosen.
    pub fn item<P: Serialize>(mut self, label: impl Into<String>, handler: &str, payload: &P) -> Result<Menu> {
        let payload = rmp_serde::to_vec_named(payload)?;
        self.items.push(Item { label: label.into(), handler: handler.to_string(), payload, disabled: false });
        Ok(self)
    }
    /// A greyed-out option that can't be chosen.
    pub fn disabled(mut self, label: impl Into<String>) -> Menu {
        self.items.push(Item { label: label.into(), handler: String::new(), payload: Vec::new(), disabled: true });
        self
    }
    pub fn show(&self, player: Player) -> Result<()> {
        let style = match self.style {
            MenuStyle::Chat => 0,
            MenuStyle::Center => 1,
            MenuStyle::Console => 2,
        };
        let spec = Spec { title: &self.title, style, exit: self.exit, items: &self.items, timeout: self.timeout };
        let bytes = rmp_serde::to_vec_named(&spec)?;
        let host = crate::private::host();
        let ok = unsafe { (host.menu_open)(crate::private::plugin_id(), player.slot, csrs_abi::Bytes::new(&bytes)) };
        if ok { Ok(()) } else { Err(Error::msg("could not open menu (player not in game, or a bot)")) }
    }
}

/// Closes whatever menu the player has open.
pub fn close(player: Player) {
    unsafe { (crate::private::host().menu_close)(player.slot) }
}
