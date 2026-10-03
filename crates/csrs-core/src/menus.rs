//! Host-owned menus. A plugin opens a menu for a player; the host renders it
//! (chat, center HTML or console), handles paging and key presses (`!1`..`!9`,
//! `!0`, or `cr_1`..`cr_0` / binds), and on selection calls the option's named
//! handler in the plugin with its payload. Menus survive plugin hot reloads.

use std::time::{Duration, Instant};

use serde::Deserialize;

use csrs_abi::{DEST_CHAT, DEST_CONSOLE};

use crate::dispatch;
use crate::state::with_core;

#[allow(dead_code)]
pub const STYLE_CHAT: u8 = 0;
pub const STYLE_CENTER: u8 = 1;
pub const STYLE_CONSOLE: u8 = 2;

const PER_PAGE: usize = 7;

#[derive(Debug, Clone, Deserialize)]
pub struct MenuItem {
    pub label: String,
    pub handler: String,
    #[serde(default)]
    pub payload: Vec<u8>,
    #[serde(default)]
    pub disabled: bool,
    /// Plugin whose handler runs (host-built menus mixing plugins, e.g. the hub).
    #[serde(default)]
    pub plugin: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MenuSpec {
    pub title: String,
    #[serde(default)]
    pub style: u8,
    #[serde(default = "yes")]
    pub exit: bool,
    #[serde(default)]
    pub items: Vec<MenuItem>,
    /// Seconds before the menu closes by itself (0 = never).
    #[serde(default)]
    pub timeout: f32,
}

fn yes() -> bool {
    true
}

pub struct OpenMenu {
    pub plugin_key: String,
    pub spec: MenuSpec,
    pub page: usize,
    pub opened: Instant,
    pub last_render: Instant,
}

impl OpenMenu {
    fn pages(&self) -> usize {
        self.spec.items.len().div_ceil(PER_PAGE).max(1)
    }
}

pub fn open(slot: i32, plugin_key: String, spec: MenuSpec) -> bool {
    if !(0..64).contains(&slot) {
        return false;
    }
    let ok = with_core(|c| {
        if c.player(slot).is_none_or(|p| p.bot) {
            return false;
        }
        c.menus[slot as usize] = Some(OpenMenu { plugin_key, spec, page: 0, opened: Instant::now(), last_render: Instant::now() });
        true
    })
    .unwrap_or(false);
    if ok {
        render(slot);
    }
    ok
}

pub fn close(slot: i32) {
    let style = with_core(|c| c.menus.get_mut(slot as usize).and_then(|m| m.take()).map(|m| m.spec.style)).flatten();
    if style == Some(STYLE_CENTER) {
        crate::host::center_html(slot, " ", 1);
    }
}

pub fn is_open(slot: i32) -> bool {
    with_core(|c| c.menus.get(slot as usize).is_some_and(|m| m.is_some())).unwrap_or(false)
}

fn lines(m: &OpenMenu) -> Vec<(String, bool)> {
    let start = m.page * PER_PAGE;
    let mut out = Vec::new();
    for (i, item) in m.spec.items.iter().enumerate().skip(start).take(PER_PAGE) {
        out.push((format!("{}. {}", i - start + 1, item.label), !item.disabled));
    }
    if m.page > 0 {
        out.push(("8. Back".into(), true));
    }
    if m.page + 1 < m.pages() {
        out.push(("9. Next".into(), true));
    }
    if m.spec.exit {
        out.push(("0. Exit".into(), true));
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn render(slot: i32) {
    let Some((style, title, page, pages, rows)) = with_core(|c| {
        let m = c.menus.get_mut(slot as usize)?.as_mut()?;
        m.last_render = Instant::now();
        Some((m.spec.style, m.spec.title.clone(), m.page, m.pages(), lines(m)))
    })
    .flatten() else {
        return;
    };
    let title = if pages > 1 { format!("{title} ({}/{pages})", page + 1) } else { title };
    match style {
        STYLE_CENTER => {
            let mut html = format!("<font color='#ffcc44'>{}</font>", html_escape(&title));
            for (row, enabled) in rows {
                let color = if enabled { "#ffffff" } else { "#777777" };
                html.push_str(&format!("<br><font color='{color}'>{}</font>", html_escape(&row)));
            }
            crate::host::center_html(slot, &html, 3);
        }
        STYLE_CONSOLE => {
            crate::host::print_to(slot, DEST_CONSOLE, &format!("--- {title} ---"));
            for (row, _) in rows {
                crate::host::print_to(slot, DEST_CONSOLE, &format!("  {row}   (cr_{})", &row[..1]));
            }
        }
        _ => {
            crate::host::print_to(slot, DEST_CHAT, &format!(" \x04{title}"));
            for (row, enabled) in rows {
                let color = if enabled { "\x01" } else { "\x08" };
                crate::host::print_to(slot, DEST_CHAT, &format!(" {color}!{}", row.replacen(". ", " ", 1)));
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
        Choose(String, String, Vec<u8>),
    }
    let Some(action) = with_core(|c| {
        let entry = c.menus.get_mut(slot as usize)?;
        let m = entry.as_mut()?;
        let action = match n {
            0 if m.spec.exit => Action::Close,
            8 if m.page > 0 => {
                m.page -= 1;
                Action::Render
            }
            9 if m.page + 1 < m.pages() => {
                m.page += 1;
                Action::Render
            }
            1..=7 => match m.spec.items.get(m.page * PER_PAGE + n as usize - 1) {
                Some(item) if !item.disabled => Action::Choose(item.plugin.clone().unwrap_or_else(|| m.plugin_key.clone()), item.handler.clone(), item.payload.clone()),
                _ => Action::None,
            },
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
        Action::Choose(key, handler, payload) => {
            if with_core(|c| c.menus[slot as usize].is_none()).unwrap_or(true) {
                crate::host::center_html(slot, " ", 1);
            }
            if key == crate::hub::HOST {
                // A tile of the `!menu` chat fallback that the host runs itself.
                crate::hub::chat_pick(slot, &handler, &payload);
            } else {
                dispatch::run_named_for(&key, &handler, &payload, slot);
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
            } else if m.spec.style == STYLE_CENTER && now.duration_since(m.last_render) >= Duration::from_millis(1500) {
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
