//! Chat colours: the codes the game reads in chat lines and the `{tags}`
//! messages write them with. Plugins use them through the SDK's `colors`;
//! the core colours its own chat lines and strips tags for the UI and the API.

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

/// `{tags}` as their colour codes.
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

/// Removes the `{tag}`s (other `{words}` stay).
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
        assert!(super::is_tag("green") && !super::is_tag("name"));
        // Outcome messages are written for chat; the UI and the API show them plain.
        assert_eq!(super::strip("{green}Kicked{default} bob {x"), "Kicked bob {x");
        assert_eq!(super::strip("a {1} b {name}"), "a {1} b {name}");
        assert_eq!(super::strip("{red}x {name} {1}"), "x {name} {1}");
    }
}
