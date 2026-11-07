//! Chat colours. Use the constants directly or `{tags}` in messages:
//! `player.print_chat("{green}+100{default} for {lime}you")`. Tags are
//! applied by all chat printing functions.

pub use csrs_abi::colors::*;

static PREFIX: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Sets a prefix (with colour tags) added to every chat line this plugin sends:
/// `colors::set_prefix("{green}[Match]{default}")`. Call it in `#[on_load]`.
pub fn set_prefix(prefix: &str) {
    *PREFIX.lock().unwrap_or_else(|p| p.into_inner()) = prefix.to_string();
}

/// Applies the plugin's chat prefix and colour tags to a chat line.
pub fn chat_line(text: &str) -> String {
    let prefix = PREFIX.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if prefix.is_empty() { apply(text) } else { apply(&format!("{prefix} {text}")) }
}
