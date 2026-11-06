//! Host-owned menus. A plugin opens a menu for a player; the host renders it
//! (chat, center HTML or console), handles paging and key presses (`!1`..`!9`,
//! `!0`, or `cr_1`..`cr_0` / binds), and on selection calls the option's named
//! handler in the plugin with its payload. Menus survive plugin hot reloads.

use std::time::{Duration, Instant};

use csrs_abi::ui::{ChatMenu, ChatMenuItem, MENU_CENTER, MENU_CHAT, MENU_CONSOLE};
use csrs_abi::{DEST_CHAT, DEST_CONSOLE};

use crate::dispatch;
use crate::state::{self, with_core};

const PER_PAGE: usize = 7;

/// Runs a pick in a menu the host built: (slot, who the item is for, the item).
pub type Pick = fn(i32, &str, &ChatMenuItem);

pub struct OpenMenu {
    pub plugin_key: String,
    pub spec: ChatMenu,
    /// A menu the host built from several plugins' items: who each item is for
    /// (by index) and what runs a pick. None: `plugin_key`'s handlers.
    pub host: Option<(Vec<String>, Pick)>,
    pub page: usize,
    pub opened: Instant,
    pub last_render: Instant,
}

impl OpenMenu {
    fn pages(&self) -> usize {
        self.spec.items.len().div_ceil(PER_PAGE).max(1)
    }
}

/// Opens a plugin's menu for a player (not a bot). False if it can't be shown.
pub fn open(slot: i32, plugin_key: String, spec: ChatMenu) -> bool {
    show(slot, OpenMenu { plugin_key, spec, host: None, page: 0, opened: Instant::now(), last_render: Instant::now() })
}

/// Opens a chat menu the host built: `items` (who each is for, the item), a
/// pick run by `pick`.
pub fn open_for(slot: i32, title: String, items: Vec<(String, ChatMenuItem)>, pick: Pick) -> bool {
    let (owners, items): (Vec<String>, Vec<ChatMenuItem>) = items.into_iter().unzip();
    let spec = ChatMenu { title, style: MENU_CHAT, items, ..Default::default() };
    show(slot, OpenMenu { plugin_key: crate::ui::HOST.into(), spec, host: Some((owners, pick)), page: 0, opened: Instant::now(), last_render: Instant::now() })
}

fn show(slot: i32, menu: OpenMenu) -> bool {
    if !(0..state::MAX_PLAYERS as i32).contains(&slot) {
        return false;
    }
    let ok = with_core(|c| {
        if c.player(slot).is_none_or(|p| p.bot) {
            return false;
        }
        c.menus[slot as usize] = Some(menu);
        true
    })
    .unwrap_or(false);
    if ok {
        render(slot);
    }
    ok
}

pub fn close(slot: i32) {
    if forget_slot(slot) == Some(MENU_CENTER) {
        crate::host::center_html(slot, " ", 1);
    }
}

/// Drops the player's menu without a word (they left). Its style, if one was open.
pub fn forget_slot(slot: i32) -> Option<u8> {
    with_core(|c| c.menus.get_mut(slot as usize).and_then(|m| m.take()).map(|m| m.spec.style)).flatten()
}

pub fn is_open(slot: i32) -> bool {
    with_core(|c| c.menus.get(slot as usize).is_some_and(|m| m.is_some())).unwrap_or(false)
}

/// The lines of the menu's page: (key, label, can be picked).
fn lines(m: &OpenMenu, l: &crate::lang::Lang) -> Vec<(u32, String, bool)> {
    let start = m.page * PER_PAGE;
    let mut out = Vec::new();
    for (i, item) in m.spec.items.iter().enumerate().skip(start).take(PER_PAGE) {
        out.push(((i - start + 1) as u32, item.label.clone(), !item.disabled));
    }
    if m.page > 0 {
        out.push((KEY_BACK, l.t("menu_back"), true));
    }
    if m.page + 1 < m.pages() {
        out.push((KEY_NEXT, l.t("menu_next"), true));
    }
    if m.spec.exit {
        out.push((KEY_EXIT, l.t("menu_exit"), true));
    }
    out
}

const KEY_BACK: u32 = 8;
const KEY_NEXT: u32 = 9;
const KEY_EXIT: u32 = 0;

// Chat colour codes (the SDK's `colors` names them).
const CHAT_GREEN: char = '\x04';
const CHAT_DEFAULT: char = '\x01';
const CHAT_GREY: char = '\x08';

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn render(slot: i32) {
    let l = crate::lang::of(slot);
    let Some((style, title, page, pages, rows)) = with_core(|c| {
        let m = c.menus.get_mut(slot as usize)?.as_mut()?;
        m.last_render = Instant::now();
        Some((m.spec.style, m.spec.title.clone(), m.page, m.pages(), lines(m, &l)))
    })
    .flatten() else {
        return;
    };
    let title = if pages > 1 { format!("{title} ({}/{pages})", page + 1) } else { title };
    match style {
        MENU_CENTER => {
            let mut html = format!("<font color='#ffcc44'>{}</font>", html_escape(&title));
            for (key, label, enabled) in rows {
                let color = if enabled { "#ffffff" } else { "#777777" };
                html.push_str(&format!("<br><font color='{color}'>{}</font>", html_escape(&format!("{key}. {label}"))));
            }
            crate::host::center_html(slot, &html, 3);
        }
        MENU_CONSOLE => {
            let prefix = with_core(|c| c.config.command_prefix.clone()).unwrap_or_default();
            crate::host::print_to(slot, DEST_CONSOLE, &format!("--- {title} ---"));
            for (key, label, _) in rows {
                crate::host::print_to(slot, DEST_CONSOLE, &format!("  {key}. {label}   ({prefix}{key})"));
            }
        }
        _ => {
            crate::host::print_to(slot, DEST_CHAT, &format!(" {CHAT_GREEN}{title}"));
            for (key, label, enabled) in rows {
                let color = if enabled { CHAT_DEFAULT } else { CHAT_GREY };
                crate::host::print_to(slot, DEST_CHAT, &format!(" {color}!{key} {label}"));
            }
        }
    }
}

/// Handles key `n` (0-9) for the player's open menu. Returns false if no menu is open.
pub fn select(slot: i32, n: u32) -> bool {
    enum Action {
        None,
        Render,
        Close,
        Choose(String, ChatMenuItem, Option<Pick>),
    }
    let Some(action) = with_core(|c| {
        let entry = c.menus.get_mut(slot as usize)?;
        let m = entry.as_mut()?;
        let action = match n {
            KEY_EXIT if m.spec.exit => Action::Close,
            KEY_BACK if m.page > 0 => {
                m.page -= 1;
                Action::Render
            }
            KEY_NEXT if m.page + 1 < m.pages() => {
                m.page += 1;
                Action::Render
            }
            1..=7 => {
                let i = m.page * PER_PAGE + n as usize - 1;
                match m.spec.items.get(i) {
                    Some(item) if !item.disabled => match &m.host {
                        Some((owners, pick)) => Action::Choose(owners.get(i).cloned().unwrap_or_default(), item.clone(), Some(*pick)),
                        None => Action::Choose(m.plugin_key.clone(), item.clone(), None),
                    },
                    _ => Action::None,
                }
            }
            _ => Action::None,
        };
        if matches!(action, Action::Choose(..)) {
            *entry = None;
        }
        Some(action)
    })
    .flatten() else {
        return false;
    };
    match action {
        Action::None => {}
        Action::Render => render(slot),
        Action::Close => close(slot),
        Action::Choose(owner, item, pick) => {
            if with_core(|c| c.menus[slot as usize].is_none()).unwrap_or(true) {
                crate::host::center_html(slot, " ", 1);
            }
            match pick {
                Some(pick) => pick(slot, &owner, &item),
                None => dispatch::run_named_for(&owner, &item.handler, &item.payload, slot),
            }
        }
    }
    true
}

/// Called every frame: keeps center menus visible and expires timed-out menus.
pub fn tick() {
    let now = Instant::now();
    let (rerender, expired): (Vec<i32>, Vec<i32>) = with_core(|c| {
        let mut rerender = Vec::new();
        let mut expired = Vec::new();
        for (slot, m) in c.menus.iter().enumerate() {
            let Some(m) = m else { continue };
            if m.spec.timeout > 0.0 && now.duration_since(m.opened) >= Duration::from_secs_f32(m.spec.timeout) {
                expired.push(slot as i32);
            } else if m.spec.style == MENU_CENTER && now.duration_since(m.last_render) >= Duration::from_millis(1500) {
                rerender.push(slot as i32);
            }
        }
        (rerender, expired)
    })
    .unwrap_or_default();
    for s in expired {
        close(s);
    }
    for s in rerender {
        render(s);
    }
}

/// Drops menus owned by an unloaded plugin (not on hot reload).
pub fn close_for_plugin(key: &str) {
    // At shutdown there is nobody left to tell, and the game is being torn down.
    if crate::plugins::shutting_down() {
        return;
    }
    let slots: Vec<i32> = with_core(|c| {
        c.menus.iter().enumerate().filter(|(_, m)| m.as_ref().is_some_and(|m| m.plugin_key == key)).map(|(i, _)| i as i32).collect()
    })
    .unwrap_or_default();
    for s in slots {
        close(s);
    }
}
