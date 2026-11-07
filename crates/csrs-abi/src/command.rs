//! Commands: how a typed line is split into arguments, and what someone is
//! told when the host refuses to run a command. The core runs commands; the
//! fake server (`csrs::testing`) and the SDK's action commands follow the same
//! rules.

/// Splits a command line into words, keeping "quoted text" together (`""` is
/// an empty word).
pub fn tokenize(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    for ch in line.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// Why the host didn't run a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal<'a> {
    /// The caller lacks the permission node.
    NoAccess { permission: &'a str },
    /// `who = "player"`, run from the console.
    PlayersOnly,
    /// `who = "console"`, run by a player.
    ConsoleOnly,
    /// Fewer arguments than `min_args`.
    Usage { usage: &'a str },
}

impl<'a> Refusal<'a> {
    /// Its text's key in the core's `lang/*.toml`.
    pub fn lang_key(&self) -> &'static str {
        match self {
            Refusal::NoAccess { .. } => "command_no_access",
            Refusal::PlayersOnly => "command_players_only",
            Refusal::ConsoleOnly => "command_console_only",
            Refusal::Usage { .. } => "command_usage",
        }
    }

    /// The placeholders its text fills, for command `name`.
    pub fn args<'b>(&'b self, name: &'b str) -> [(&'static str, &'b str); 3] {
        let (permission, usage) = match self {
            Refusal::NoAccess { permission } => (*permission, ""),
            Refusal::Usage { usage } => ("", *usage),
            _ => ("", ""),
        };
        [("name", name), ("permission", permission), ("usage", usage)]
    }

    /// What the caller is told about command `name`, in English: the test
    /// server's words (the core's `lang/en.toml` has the same, tested there).
    pub fn text(&self, name: &str) -> String {
        let english = match self {
            Refusal::NoAccess { .. } => "[csrs] You don't have access to '{name}' (needs {permission}).",
            Refusal::PlayersOnly => "[csrs] '{name}' can only be used by players.",
            Refusal::ConsoleOnly => "[csrs] '{name}' can only be used from the server console.",
            Refusal::Usage { .. } => "[csrs] usage: {name} {usage}",
        };
        crate::lang::fill(english, &self.args(name))
    }
}

/// The host's checks before it runs a command, in its order: `allowed` is
/// whether the caller has the command's permission, `slot` -1 the console.
pub fn check<'a>(slot: i32, allowed: bool, permission: &'a str, who: u32, min_args: u32, usage: &'a str, args: usize) -> Result<(), Refusal<'a>> {
    if !allowed {
        return Err(Refusal::NoAccess { permission });
    }
    if who == crate::WHO_PLAYER && slot < 0 {
        return Err(Refusal::PlayersOnly);
    }
    if who == crate::WHO_CONSOLE && slot >= 0 {
        return Err(Refusal::ConsoleOnly);
    }
    if (args as u64) < u64::from(min_args) {
        return Err(Refusal::Usage { usage });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_quotes() {
        assert_eq!(tokenize(r#"slay "bot bob" 5"#), vec!["slay", "bot bob", "5"]);
        assert_eq!(tokenize("  a   b "), vec!["a", "b"]);
        assert_eq!(tokenize(r#"x """#), vec!["x", ""]);
        assert_eq!(tokenize(r#"ban STEAM_1:0:12 1d "very rude" x"#), vec!["ban", "STEAM_1:0:12", "1d", "very rude", "x"]);
    }

    #[test]
    fn checks_in_the_hosts_order() {
        use crate::{WHO_ANY, WHO_CONSOLE, WHO_PLAYER};
        assert_eq!(check(1, false, "a.b", WHO_CONSOLE, 2, "<x>", 0), Err(Refusal::NoAccess { permission: "a.b" }));
        assert_eq!(check(-1, true, "", WHO_PLAYER, 0, "", 0), Err(Refusal::PlayersOnly));
        assert_eq!(check(1, true, "", WHO_CONSOLE, 0, "", 0), Err(Refusal::ConsoleOnly));
        assert_eq!(check(1, true, "", WHO_ANY, 1, "<x>", 0), Err(Refusal::Usage { usage: "<x>" }));
        assert_eq!(check(1, true, "", WHO_ANY, 1, "<x>", 1), Ok(()));
        assert_eq!(Refusal::Usage { usage: "<x>" }.text("slay"), "[csrs] usage: slay <x>");
    }
}
