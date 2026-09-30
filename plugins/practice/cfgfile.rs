//! Runs `.cfg` files from the plugin folder line by line through the server console.

use csrs::prelude::*;

/// Built-in copies, used if the files were deleted from the plugin folder.
const DEFAULT_ENTER: &str = include_str!("cfg/prac.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/prac_exit.cfg");
const DEFAULT_DRYRUN: &str = include_str!("cfg/dryrun.cfg");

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

/// Which built-in copy to fall back to.
#[derive(Debug, Clone, Copy)]
pub enum Which {
    Enter,
    Exit,
    DryRun,
}

/// Executes `rel_path` (relative to the plugin folder). Returns how many
/// commands were sent.
pub fn exec(ctx: &Ctx, rel_path: &str, which: Which) -> usize {
    let path = ctx.plugin_dir().join(rel_path);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            warn!("practice: can't read {} ({e}); using the built-in copy", path.display());
            match which {
                Which::Enter => DEFAULT_ENTER.to_string(),
                Which::Exit => DEFAULT_EXIT.to_string(),
                Which::DryRun => DEFAULT_DRYRUN.to_string(),
            }
        }
    };
    let lines = parse(&text);
    for line in &lines {
        ctx.server_command(line);
    }
    info!("practice: executed {} ({} commands)", path.display(), lines.len());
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

    #[test]
    fn builtin_cfgs_parse() {
        let enter = parse(super::DEFAULT_ENTER);
        assert!(enter.iter().any(|l| l.starts_with("sv_cheats")));
        let exit = parse(super::DEFAULT_EXIT);
        assert_eq!(exit.iter().filter(|l| l.starts_with("sv_cheats")).count(), 1);
        // Cheat-protected convars must be reset before cheats are turned off.
        let cheats_off = exit.iter().position(|l| l.starts_with("sv_cheats")).unwrap();
        let buddha = exit.iter().position(|l| l.starts_with("buddha ")).unwrap();
        assert!(buddha < cheats_off);
        let dry = parse(super::DEFAULT_DRYRUN);
        assert!(dry.iter().any(|l| l == "mp_restartgame 1"));
    }
}
