//! Runs `.cfg` files from the plugin folder line by line through the server
//! console, with a built-in copy for when the file was deleted.

use csrs::prelude::*;

pub const ENTER: &str = include_str!("cfg/dm.cfg");
pub const EXIT: &str = include_str!("cfg/dm_exit.cfg");
pub const FFA: &str = include_str!("cfg/ffa.cfg");
pub const TEAM: &str = include_str!("cfg/team.cfg");
pub const PRESET_NORMAL: &str = include_str!("cfg/presets/normal.cfg");
pub const PRESET_HEADSHOT: &str = include_str!("cfg/presets/headshot.cfg");
pub const PRESET_PISTOLS: &str = include_str!("cfg/presets/pistols.cfg");
pub const PRESET_RIFLES: &str = include_str!("cfg/presets/rifles.cfg");
pub const PRESET_RANDOM: &str = include_str!("cfg/presets/random.cfg");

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

/// Executes `rel_path` (relative to the plugin folder), or `builtin` if it
/// can't be read. Returns how many commands were sent.
pub fn exec(ctx: &Ctx, rel_path: &str, builtin: &str) -> usize {
    let path = ctx.plugin_dir().join(rel_path);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| builtin.to_string());
    let lines = parse(&text);
    for line in &lines {
        ctx.server_command(line);
    }
    lines.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("// c\n\nmp_a 1 // x\n# h\nhostname \"a // b\"\n"), vec!["mp_a 1", "hostname \"a // b\""]);
    }

    #[test]
    fn builtin_cfgs() {
        let enter = parse(ENTER);
        for want in ["mp_respawn_on_death_ct 1", "mp_respawn_on_death_t 1", "mp_ignore_round_win_conditions 1", "sv_disable_radar 1", "mp_buytime 0"] {
            assert!(enter.iter().any(|l| l == want), "dm.cfg lacks {want}");
        }
        let exit = parse(EXIT);
        for want in ["mp_respawn_on_death_ct 0", "mp_ignore_round_win_conditions 0", "mp_damage_headshot_only 0", "mp_teammates_are_enemies 0", "sv_disable_radar 0"] {
            assert!(exit.iter().any(|l| l == want), "dm_exit.cfg lacks {want}");
        }
        assert!(parse(FFA).iter().any(|l| l == "mp_teammates_are_enemies 1"));
        assert!(parse(TEAM).iter().any(|l| l == "mp_teammates_are_enemies 0"));
        assert!(parse(PRESET_HEADSHOT).iter().any(|l| l == "mp_damage_headshot_only 1"));
        for p in [PRESET_NORMAL, PRESET_PISTOLS, PRESET_RIFLES, PRESET_RANDOM] {
            assert!(parse(p).iter().any(|l| l == "mp_damage_headshot_only 0"));
        }
    }
}
