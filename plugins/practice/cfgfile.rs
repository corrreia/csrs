//! Practice's enter, exit and dry-run `.cfg` files, run through
//! [`csrs::cfgfile`] with a built-in copy for each.

use csrs::prelude::*;

/// Built-in copies, used if the files were deleted from the plugin folder.
const DEFAULT_ENTER: &str = include_str!("cfg/prac.cfg");
const DEFAULT_EXIT: &str = include_str!("cfg/prac_exit.cfg");
const DEFAULT_DRYRUN: &str = include_str!("cfg/dryrun.cfg");

/// Which built-in copy to fall back to.
#[derive(Debug, Clone, Copy)]
pub enum Which {
    Enter,
    Exit,
    DryRun,
}

impl Which {
    fn builtin(self) -> &'static str {
        match self {
            Which::Enter => DEFAULT_ENTER,
            Which::Exit => DEFAULT_EXIT,
            Which::DryRun => DEFAULT_DRYRUN,
        }
    }
}

/// Executes `rel_path` (relative to the plugin folder). Returns how many
/// commands were sent.
pub fn exec(ctx: &Ctx, rel_path: &str, which: Which) -> usize {
    csrs::cfgfile::exec(ctx, rel_path, which.builtin())
}

#[cfg(test)]
mod tests {
    use super::Which;
    use csrs::cfgfile::parse;

    #[test]
    fn builtin_cfgs_parse() {
        let enter = parse(Which::Enter.builtin());
        assert!(enter.iter().any(|l| l.starts_with("sv_cheats")));
        let exit = parse(Which::Exit.builtin());
        assert_eq!(exit.iter().filter(|l| l.starts_with("sv_cheats")).count(), 1);
        // Cheat-protected convars must be reset before cheats are turned off.
        let cheats_off = exit.iter().position(|l| l.starts_with("sv_cheats")).unwrap();
        let buddha = exit.iter().position(|l| l.starts_with("buddha ")).unwrap();
        assert!(buddha < cheats_off);
        let dry = parse(Which::DryRun.builtin());
        assert!(dry.iter().any(|l| l == "mp_restartgame 1"));
    }
}
