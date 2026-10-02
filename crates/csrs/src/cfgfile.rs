//! `.cfg` files a plugin ships (a game mode's enter and exit settings), run
//! line by line through the server console. Admins edit the files; a built-in
//! copy is used when one is missing.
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

/// Runs `rel_path` (relative to the plugin's folder), or `builtin` if the file
/// can't be read. Needs the `server_commands` capability. Returns how many
/// commands were sent.
pub fn exec(ctx: &Ctx, rel_path: &str, builtin: &str) -> usize {
    let path = ctx.plugin_dir().join(rel_path);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        crate::warn!("can't read {} ({e}); using the built-in copy", path.display());
        builtin.to_string()
    });
    let lines = parse(&text);
    for line in &lines {
        ctx.server_command(line);
    }
    crate::info!("executed {} ({} commands)", path.display(), lines.len());
    lines.len()
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn lines_and_comments() {
        let cfg = "// header\n\nsv_cheats 1 // cheats\n  mp_roundtime 60  \n# hash comment\nhostname \"a // b\"\n";
        assert_eq!(parse(cfg), vec!["sv_cheats 1", "mp_roundtime 60", "hostname \"a // b\""]);
    }
}
