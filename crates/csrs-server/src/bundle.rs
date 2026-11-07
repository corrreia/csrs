//! The bundle: a csrs package carries the `csrs` binary it was built with,
//! and the supervisor runs that one (systemd only launches whichever `csrs`
//! is installed). These environment variables pass between the processes.

use std::path::{Path, PathBuf};

use crate::home::Home;

/// Set by a supervisor that execs the package's binary (it mustn't do it again).
pub const ENV_TRAMPOLINED: &str = "CSRS_TRAMPOLINED";
/// Set to run this binary even when a package carries another.
pub const ENV_NO_BUNDLE: &str = "CSRS_NO_BUNDLE";
/// The handoff file a re-executed supervisor takes the running game from.
pub const ENV_HANDOFF: &str = "CSRS_HANDOFF";

/// The current package's supervisor binary, if it has one and bundles are on.
pub fn bundle_binary(home: &Home) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os(ENV_NO_BUNDLE).is_some() {
        return None;
    }
    let b = home.csrs_current().join(csrs_ipc::layout::package::SUPERVISOR);
    let m = std::fs::metadata(&b).ok()?;
    (m.is_file() && m.permissions().mode() & 0o111 != 0).then(|| std::fs::canonicalize(&b).unwrap_or(b))
}

fn running_binary() -> Option<PathBuf> {
    std::fs::canonicalize("/proc/self/exe").ok()
}

/// The package carries a supervisor other than this one, and bundles are on.
pub fn newer(home: &Home) -> bool {
    bundle_binary(home).is_some_and(|b| running_binary().as_deref() != Some(b.as_path()))
}

/// What a re-exec runs: the package's supervisor, else this binary.
pub fn binary_to_exec(home: &Home) -> PathBuf {
    bundle_binary(home).unwrap_or_else(|| PathBuf::from(std::env::args().next().unwrap_or_else(|| "csrs".into())))
}

/// Runs the package's supervisor instead of this binary, if they differ.
pub fn trampoline(home: &Home) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if std::env::var_os(ENV_TRAMPOLINED).is_some() {
        unsafe { std::env::remove_var(ENV_TRAMPOLINED) };
        return Ok(());
    }
    if !newer(home) {
        return Ok(());
    }
    let Some(b) = bundle_binary(home) else { return Ok(()) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    eprintln!("csrs: running the csrs package's supervisor ({})", b.display());
    let err = std::process::Command::new(&b).args(&args).env(ENV_TRAMPOLINED, "1").exec();
    Err(format!("exec {}: {err}", Path::new(&b).display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `CSRS_NO_BUNDLE` keeps a reload on the running binary too.
    #[test]
    fn no_bundle_execs_the_running_binary() {
        use std::os::unix::fs::PermissionsExt;
        let home = crate::home::temp_home("bundle");
        let b = home.csrs_current().join(csrs_ipc::layout::package::SUPERVISOR);
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::write(&b, "").unwrap();
        std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bundled = std::fs::canonicalize(&b).unwrap();
        assert_eq!(binary_to_exec(&home), bundled);
        unsafe { std::env::set_var(ENV_NO_BUNDLE, "1") };
        let (newer, exec) = (newer(&home), binary_to_exec(&home));
        unsafe { std::env::remove_var(ENV_NO_BUNDLE) };
        assert!(!newer);
        assert_ne!(exec, bundled);
        std::fs::remove_dir_all(&home.root).ok();
    }
}
