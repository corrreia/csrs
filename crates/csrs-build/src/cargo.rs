//! Running cargo for a plugin build, the same way everywhere: the server's
//! builds (csrs-server), `csrs build`/`check`/`test` (csrs-cli).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Linker flags every plugin needs: plugins bind their own TLS-destructor
/// hook (see `csrs::__private`), without which they can't be unloaded.
pub const RUSTFLAGS: &str = "-C link-arg=-Wl,-Bsymbolic";

/// The cargo to run: `configured` when set, else rustup's
/// (`~/.cargo/bin/cargo`), else the one on `$PATH`. `None`: no Rust toolchain.
pub fn find(configured: &str) -> Option<PathBuf> {
    if !configured.is_empty() {
        return Some(PathBuf::from(configured)).filter(|p| p.exists());
    }
    std::env::var_os("HOME").map(|h| Path::new(&h).join(".cargo/bin/cargo")).filter(|p| p.exists()).or_else(|| csrs_util::fs::which("cargo"))
}

/// [`find`], or what to name in the error when there is none.
pub fn program(configured: &str) -> PathBuf {
    find(configured).unwrap_or_else(|| PathBuf::from(if configured.is_empty() { "cargo" } else { configured }))
}

/// `cargo <sub> --manifest-path <manifest> --target-dir <target_dir>` with
/// the flags plugins need (the same for every command, so they share what
/// they compiled).
pub fn command(cargo: &Path, sub: &str, manifest: &Path, target_dir: &Path) -> Command {
    let mut cmd = Command::new(cargo);
    cmd.arg(sub).arg("--manifest-path").arg(manifest).arg("--target-dir").arg(target_dir);
    cmd.env("RUSTFLAGS", RUSTFLAGS).env("CARGO_TERM_COLOR", "never");
    cmd
}

/// `cargo build` of plugins: always `--release` (what servers load);
/// `locked`: with the versions in the plugin's Cargo.lock (`--locked`).
pub fn build(cargo: &Path, manifest: &Path, target_dir: &Path, locked: bool) -> Command {
    let mut cmd = command(cargo, "build", manifest, target_dir);
    cmd.arg("--release");
    if locked {
        cmd.arg("--locked");
    }
    cmd
}

/// Where [`build`] leaves the libraries under `target_dir`.
pub fn output_dir(target_dir: &Path) -> PathBuf {
    target_dir.join("release")
}

/// The message when cargo can't be started.
pub fn not_runnable(cargo: &Path, e: &std::io::Error) -> String {
    format!("could not run {} ({e}); install Rust (rustup, or `csrs server install --rust` on a server) or set [plugins] cargo", cargo.display())
}

/// The last `max` lines of cargo's stderr without its progress lines.
pub fn errors(stderr: &str, max: usize) -> String {
    let lines: Vec<&str> = stderr.lines().filter(|l| !["Compiling", "Updating", "Locking", "Downloading", "Downloaded"].iter().any(|p| l.trim_start().starts_with(p))).collect();
    lines[lines.len().saturating_sub(max)..].join("\n")
}

/// Did cargo refuse because the lock file doesn't fit the package any more?
pub fn lock_outdated(stderr: &str) -> bool {
    stderr.contains("Cargo.lock") && (stderr.contains("needs to be updated") || stderr.contains("--locked"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output() {
        assert!(lock_outdated("error: the lock file /x/Cargo.lock needs to be updated but --locked was passed to prevent this"));
        assert!(!lock_outdated("error[E0425]: cannot find value"));
        assert_eq!(errors("   Compiling a v1\nerror: x\n  Updating index\nwarning: y\n", 1), "warning: y");
        assert_eq!(errors("   Compiling a v1\nerror: x\n", 10), "error: x");
        let c = command(Path::new("cargo"), "build", Path::new("/m/Cargo.toml"), Path::new("/t"));
        assert_eq!(c.get_args().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["build", "--manifest-path", "/m/Cargo.toml", "--target-dir", "/t"]);
        assert_eq!(find("/no/such/cargo"), None);
        let b = build(Path::new("cargo"), Path::new("/m/Cargo.toml"), Path::new("/t"), true);
        assert_eq!(b.get_args().skip(5).map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["--release", "--locked"]);
        assert_eq!(output_dir(Path::new("/t")), Path::new("/t/release"));
    }
}
