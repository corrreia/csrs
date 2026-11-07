//! `.cfg` files a plugin ships (a game mode's enter and exit settings), run
//! line by line through the server console. Admins edit the files; a built-in
//! copy is used when one is missing. An admin's `<name>_override.cfg` next to
//! a file runs right after it: their own changes, which a plugin update
//! (which ships new copies of its files) doesn't overwrite.
//!
//! ```ignore
//! csrs::cfgfile::exec(ctx, "cfg/retakes.cfg", include_str!("cfg/retakes.cfg"));
//! ```

use crate::Ctx;

/// The commands of a cfg text: one per line; `//` comments (outside quotes),
/// `#` comment lines and blank lines dropped.
pub fn parse(text: &str) -> Vec<String> {
    text.lines().map(strip_comment).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

fn strip_comment(line: &str) -> &str {
    if line.trim_start().starts_with('#') {
        return "";
    }
    let bytes = line.as_bytes();
    let mut quoted = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            b'/' if !quoted && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

/// The admins' override of a cfg file: `cfg/live.cfg` -> `cfg/live_override.cfg`.
pub fn override_name(rel_path: &str) -> String {
    match rel_path.strip_suffix(".cfg") {
        Some(stem) => format!("{stem}_override.cfg"),
        None => format!("{rel_path}_override"),
    }
}

/// Runs `rel_path` (relative to the plugin's folder), or `builtin` if the file
/// can't be read, then its [`override_name`] if there is one. Needs the
/// `server_commands` capability. Returns how many commands were sent.
pub fn exec(ctx: &Ctx, rel_path: &str, builtin: &str) -> usize {
    let path = ctx.plugin_dir().join(rel_path);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        crate::warn!("can't read {} ({e}); using the built-in copy", path.display());
        builtin.to_string()
    });
    let mut lines = parse(&text);
    if let Ok(text) = std::fs::read_to_string(ctx.plugin_dir().join(override_name(rel_path))) {
        lines.extend(parse(&text));
    }
    for line in &lines {
        ctx.server_command(line);
    }
    crate::info!("executed {} ({} commands)", path.display(), lines.len());
    lines.len()
}

/// The console variables `enter` sets (a name and a value) that `exit`
/// doesn't set back, but for `except` (commands such as `mp_restartgame`):
/// for a test that a mode's exit file undoes its enter files.
pub fn not_restored(enter: &[&str], exit: &str, except: &[&str]) -> Vec<String> {
    let set = |text: &str| -> Vec<String> { parse(text).iter().filter_map(|l| l.split_once(char::is_whitespace)).map(|(name, _)| name.to_ascii_lowercase()).collect() };
    let restored = set(exit);
    let mut out: Vec<String> = enter.iter().flat_map(|t| set(t)).filter(|n| !restored.contains(n) && !except.iter().any(|e| e.eq_ignore_ascii_case(n))).collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::{not_restored, override_name, parse};

    #[test]
    fn overrides_sit_next_to_the_file() {
        assert_eq!(override_name("cfg/live.cfg"), "cfg/live_override.cfg");
        assert_eq!(override_name("warmup"), "warmup_override");
    }

    #[test]
    fn exit_files_undo_enter_files() {
        let enter = "mp_friendlyfire 0\nmp_warmup_end\nmp_restartgame 5\nsv_cheats 1";
        assert_eq!(not_restored(&[enter], "sv_cheats 0", &["mp_restartgame"]), ["mp_friendlyfire"]);
        assert!(not_restored(&[enter, "MP_FRIENDLYFIRE 1"], "mp_friendlyfire 1\nsv_cheats 0", &["mp_restartgame"]).is_empty());
    }

    #[test]
    fn lines_and_comments() {
        let cfg = "// header\n\nsv_cheats 1 // cheats\n  mp_roundtime 60  \n# hash comment\nhostname \"a // b\"\n";
        assert_eq!(parse(cfg), vec!["sv_cheats 1", "mp_roundtime 60", "hostname \"a // b\""]);
    }
}
