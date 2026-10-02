//! Runs `.cfg` files from the plugin folder line by line through the server
//! console (shared layer: the same thing practice does for its mode cfgs).
//!
//! Self-contained (SDK only). API: [`parse`] the commands of a cfg text,
//! [`exec`] runs a file relative to the plugin folder, falling back to a
//! built-in copy when the file is missing.

use csrs::prelude::*;

/// The commands of a cfg file: one per line, `//` comments (outside quotes)
/// and `#` comment lines dropped, blank lines skipped.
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

/// Executes `rel_path` (relative to the plugin folder), or `builtin` if the
/// file can't be read. Returns how many commands were sent.
pub fn exec(ctx: &Ctx, rel_path: &str, builtin: &str) -> usize {
    let path = ctx.plugin_dir().join(rel_path);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        warn!("can't read {} ({e}); using the built-in copy", path.display());
        builtin.to_string()
    });
    let lines = parse(&text);
    for line in &lines {
        ctx.server_command(line);
    }
    info!("executed {} ({} commands)", path.display(), lines.len());
    lines.len()
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_lines_and_comments() {
        let cfg = "// header\n\nsv_cheats 1 // cheats\n  mp_roundtime 60  \n# hash comment\nhostname \"a // b\"\n";
        assert_eq!(parse(cfg), vec!["sv_cheats 1", "mp_roundtime 60", "hostname \"a // b\""]);
    }
}
