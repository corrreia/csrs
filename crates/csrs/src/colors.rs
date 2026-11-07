//! Chat colours. Use the constants directly or `{tags}` in messages:
//! `player.print_chat("{green}+100{default} for {lime}you")`. Tags are
//! applied by all chat printing functions.

pub const DEFAULT: &str = "\x01";
pub const WHITE: &str = "\x01";
pub const DARK_RED: &str = "\x02";
pub const TEAM: &str = "\x03";
pub const GREEN: &str = "\x04";
pub const OLIVE: &str = "\x05";
pub const LIME: &str = "\x06";
pub const RED: &str = "\x07";
pub const GREY: &str = "\x08";
pub const GRAY: &str = "\x08";
pub const YELLOW: &str = "\x09";
pub const SILVER: &str = "\x0A";
pub const BLUE: &str = "\x0B";
pub const DARK_BLUE: &str = "\x0C";
pub const BLUE_GREY: &str = "\x0D";
pub const MAGENTA: &str = "\x0E";
pub const LIGHT_RED: &str = "\x0F";
pub const GOLD: &str = "\x10";

/// Every `{tag}` and its colour code.
pub const TAGS: &[(&str, &str)] = &[
    ("{default}", DEFAULT),
    ("{white}", WHITE),
    ("{darkred}", DARK_RED),
    ("{team}", TEAM),
    ("{green}", GREEN),
    ("{olive}", OLIVE),
    ("{lime}", LIME),
    ("{red}", RED),
    ("{grey}", GREY),
    ("{gray}", GRAY),
    ("{yellow}", YELLOW),
    ("{silver}", SILVER),
    ("{blue}", BLUE),
    ("{darkblue}", DARK_BLUE),
    ("{bluegrey}", BLUE_GREY),
    ("{magenta}", MAGENTA),
    ("{lightred}", LIGHT_RED),
    ("{gold}", GOLD),
];

/// Whether `name` (without braces) is a colour tag: `is_tag("green")`.
pub fn is_tag(name: &str) -> bool {
    TAGS.iter().any(|(t, _)| t.len() == name.len() + 2 && t[1..t.len() - 1] == *name)
}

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

/// Replaces `{color}` tags with colour codes.
pub fn apply(text: &str) -> String {
    if !text.contains('{') {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (tag, code) in TAGS {
        if out.contains(tag) {
            out = out.replace(tag, code);
        }
    }
    out
}

/// Removes `{color}` tags (for console output).
pub fn strip(text: &str) -> String {
    let mut out = text.to_string();
    for (tag, _) in TAGS {
        out = out.replace(tag, "");
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn tags() {
        assert_eq!(super::apply("{green}hi{default}!"), "\x04hi\x01!");
        assert_eq!(super::strip("{red}x"), "x");
        assert_eq!(super::apply("no {tags}"), "no {tags}");
    }
}
