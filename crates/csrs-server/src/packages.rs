//! Packages: csrs (versions side by side, `current` and `previous`),
//! Metamod and MultiAddonManager (pinned in `[versions]`).
//!
//! A running server keeps the csrs.so it loaded mapped in memory, so switching
//! `current` never affects it; the next start loads the new version.

use std::path::{Path, PathBuf};

use csrs_ipc::layout::package;
use serde::Deserialize;

use crate::home::{CURRENT_LINK, Home, PREVIOUS_LINK};
use crate::util::copy_dir;

/// The version a link points at.
fn link_target(p: &Path) -> Option<String> {
    std::fs::read_link(p).ok().and_then(|t| t.file_name().map(|n| n.to_string_lossy().into_owned()))
}

pub fn csrs_current(home: &Home) -> Option<String> {
    link_target(&home.csrs_current())
}

pub fn csrs_previous(home: &Home) -> Option<String> {
    link_target(&home.csrs_packages().join(PREVIOUS_LINK))
}

fn set_link(dir: &Path, name: &str, version: &str) -> std::io::Result<()> {
    let tmp = dir.join(format!(".{name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(version, &tmp)?;
    std::fs::rename(&tmp, dir.join(name))
}

/// A package's version (its `VERSION` file).
fn version_of(pkg: &Path) -> Option<String> {
    std::fs::read_to_string(pkg.join(package::VERSION)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Unpacks a csrs package (a folder like `build/package`, or a .tar.gz of one)
/// as a new version and makes it current. Returns (version, previous version).
pub fn install_csrs(home: &Home, from: &Path) -> Result<(String, Option<String>), String> {
    let dir = home.csrs_packages();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let staging = dir.join(format!(".incoming-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    if from.is_dir() {
        copy_dir(from, &staging).map_err(|e| format!("{}: {e}", from.display()))?;
    } else {
        crate::steam::untar(from, &staging)?;
    }
    // A tarball may wrap everything in one folder.
    let root = if staging.join("addons").is_dir() {
        staging.clone()
    } else {
        std::fs::read_dir(&staging).ok().and_then(|mut rd| rd.find_map(|e| e.ok().map(|e| e.path()).filter(|p| p.join("addons").is_dir()))).unwrap_or(staging.clone())
    };
    if !package::library(&root).exists() || !root.join(package::METAMOD_VDF).exists() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("{} is not a csrs package (no {}/{} and {})", from.display(), package::CORE, package::LIBRARY, package::METAMOD_VDF));
    }
    let version = version_of(&root).unwrap_or_else(|| format!("dev-{}", csrs_util::time::unix_secs()));
    let target = dir.join(&version);
    let current = csrs_current(home);
    if current.as_deref() == Some(version.as_str()) {
        // Same version again (a dev build without a new VERSION): replace it under a new name.
        let v2 = format!("{version}-{}", csrs_util::time::unix_secs());
        return finish(home, &dir, &root, &staging, &v2, current);
    }
    if target.exists() {
        let _ = std::fs::remove_dir_all(&target);
    }
    finish(home, &dir, &root, &staging, &version, current)
}

fn finish(home: &Home, dir: &Path, root: &Path, staging: &Path, version: &str, current: Option<String>) -> Result<(String, Option<String>), String> {
    std::fs::rename(root, dir.join(version)).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(staging);
    if let Some(c) = &current {
        set_link(dir, PREVIOUS_LINK, c).map_err(|e| e.to_string())?;
    }
    set_link(dir, CURRENT_LINK, version).map_err(|e| e.to_string())?;
    prune(home);
    Ok((version.to_string(), current))
}

/// Makes the previous version current again. Returns (now current, the one rolled back from).
pub fn rollback_csrs(home: &Home) -> Result<(String, String), String> {
    let dir = home.csrs_packages();
    let prev = csrs_previous(home).ok_or("there is no previous csrs version")?;
    let cur = csrs_current(home).unwrap_or_default();
    if !dir.join(&prev).is_dir() {
        return Err(format!("the previous version {prev} is gone"));
    }
    set_link(&dir, CURRENT_LINK, &prev).map_err(|e| e.to_string())?;
    if !cur.is_empty() {
        set_link(&dir, PREVIOUS_LINK, &cur).map_err(|e| e.to_string())?;
    }
    Ok((prev, cur))
}

/// Deletes a version that failed (after an automatic rollback), so a manual
/// `rollback` never goes back to it: `previous` becomes the newest other one.
pub fn discard_failed(home: &Home, failed: &str) {
    let dir = home.csrs_packages();
    if csrs_current(home).as_deref() == Some(failed) {
        return;
    }
    let _ = std::fs::remove_dir_all(dir.join(failed));
    if csrs_previous(home).as_deref() == Some(failed) {
        let cur = csrs_current(home);
        match csrs_versions(home).into_iter().find(|v| Some(v) != cur.as_ref()) {
            Some(v) => {
                let _ = set_link(&dir, PREVIOUS_LINK, &v);
            }
            None => {
                let _ = std::fs::remove_file(dir.join(PREVIOUS_LINK));
            }
        }
    }
}

/// A release channel's manifest (`make release` writes it with
/// tools/release_manifest.py).
#[derive(Deserialize, Debug, PartialEq)]
pub struct ReleaseManifest {
    pub version: String,
    /// The tarball: a full URL, or a path relative to the manifest's URL.
    pub url: String,
    pub sha256: String,
}

impl ReleaseManifest {
    pub fn parse(text: &str) -> Result<ReleaseManifest, String> {
        serde_json::from_str(text).map_err(|e| format!("not a release manifest (version, url, sha256): {e}"))
    }

    /// The tarball's URL, for a manifest read from `manifest_url`.
    pub fn tarball_url(&self, manifest_url: &str) -> String {
        if self.url.contains("://") { self.url.clone() } else { format!("{}/{}", manifest_url.rsplit_once('/').map(|(b, _)| b).unwrap_or(manifest_url), self.url) }
    }
}

/// Checks a release manifest and downloads a version we don't run and that
/// didn't fail before, verifying its checksum. `Ok(None)`: nothing new.
pub fn from_channel(manifest: &str, current: &str, failed: &[String], dir: &Path) -> Result<Option<(String, PathBuf)>, String> {
    let m = ReleaseManifest::parse(&crate::steam::get_text(manifest, 30)?).map_err(|e| format!("{manifest}: {e}"))?;
    let (version, sum) = (m.version.as_str(), m.sha256.as_str());
    // A dev build of the same commit is the same version.
    let same = |a: &str, b: &str| a == b || a.trim_end_matches(".dirty") == b.trim_end_matches(".dirty");
    if same(version, current) || current.starts_with(&format!("{version}-")) || failed.iter().any(|f| f == version) {
        return Ok(None);
    }
    let url = m.tarball_url(manifest);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!(".channel-{}.tar.gz", version.replace('/', "_")));
    crate::steam::download(&url, &file)?;
    let o = std::process::Command::new("sha256sum").arg(&file).output().map_err(|e| format!("sha256sum: {e}"))?;
    let got = String::from_utf8_lossy(&o.stdout).split_whitespace().next().unwrap_or("").to_string();
    if !got.eq_ignore_ascii_case(sum.trim()) {
        let _ = std::fs::remove_file(&file);
        return Err(format!("{url}: checksum {got} doesn't match the manifest's {sum}: not installed"));
    }
    Ok(Some((version.to_string(), file)))
}

/// Every unpacked csrs version, newest first.
pub fn csrs_versions(home: &Home) -> Vec<String> {
    let mut v: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(home.csrs_packages())
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.reverse();
    v.into_iter().map(|(_, n)| n).collect()
}

/// Keeps `[versions] keep` csrs versions (never current or previous).
fn prune(home: &Home) {
    let keep = home.cfg.versions.keep.max(2);
    let (cur, prev) = (csrs_current(home), csrs_previous(home));
    for (i, v) in csrs_versions(home).into_iter().enumerate() {
        if i >= keep && Some(&v) != cur.as_ref() && Some(&v) != prev.as_ref() {
            let _ = std::fs::remove_dir_all(home.csrs_packages().join(v));
        }
    }
}

// ---------------------------------------------------------------------------
// Metamod and MultiAddonManager
// ---------------------------------------------------------------------------

fn installed_marker(home: &Home, name: &str) -> PathBuf {
    home.packages.join(name).join("installed")
}

pub fn installed(home: &Home, name: &str) -> Option<String> {
    std::fs::read_to_string(installed_marker(home, name)).ok().map(|s| s.trim().to_string())
}

pub fn metamod_url(version: &str) -> String {
    format!("https://mms.alliedmods.net/mmsdrop/2.0/mmsource-{version}-linux.tar.gz")
}

pub fn mam_url(version: &str, runtime: &str) -> String {
    format!("https://github.com/Source2ZE/MultiAddonManager/releases/download/v{version}/MultiAddonManager-v{version}-{runtime}.tar.gz")
}

/// Downloads (once) and copies a package's `addons/` into the game.
fn install_into_game(home: &Home, name: &str, version: &str, url: &str, log: &mut dyn FnMut(&str)) -> Result<bool, String> {
    if installed(home, name).as_deref() == Some(version) && home.csgo().join("addons").join(name).is_dir() {
        return Ok(false);
    }
    let dir = home.packages.join(name).join(version);
    if !dir.join("addons").is_dir() {
        log(&format!("downloading {name} {version}: {url}"));
        let tgz = home.packages.join(name).join(format!("{version}.tar.gz"));
        crate::steam::download(url, &tgz)?;
        crate::steam::untar(&tgz, &dir)?;
        let _ = std::fs::remove_file(&tgz);
    }
    if !dir.join("addons").is_dir() {
        return Err(format!("{name} {version}: the archive has no addons/ folder"));
    }
    copy_dir(&dir.join("addons"), &home.csgo().join("addons")).map_err(|e| e.to_string())?;
    std::fs::write(installed_marker(home, name), version).map_err(|e| e.to_string())?;
    log(&format!("{name} {version} installed"));
    Ok(true)
}

/// Metamod and MultiAddonManager at the versions in `[versions]`. Returns what changed.
pub fn ensure_game_packages(home: &Home, log: &mut dyn FnMut(&str)) -> Result<Vec<String>, String> {
    let v = &home.cfg.versions;
    let mut changed = Vec::new();
    if install_into_game(home, "metamod", &v.metamod, &metamod_url(&v.metamod), log)? {
        changed.push(format!("metamod {}", v.metamod));
    }
    if !v.multiaddonmanager.is_empty() && install_into_game(home, "multiaddonmanager", &v.multiaddonmanager, &mam_url(&v.multiaddonmanager, &v.multiaddonmanager_runtime), log)? {
        changed.push(format!("multiaddonmanager {}", v.multiaddonmanager));
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_package(dir: &Path, version: &str) {
        std::fs::create_dir_all(package::library(dir).parent().unwrap()).unwrap();
        std::fs::create_dir_all(dir.join(package::METAMOD_VDF).parent().unwrap()).unwrap();
        std::fs::write(package::library(dir), version).unwrap();
        std::fs::write(dir.join(package::METAMOD_VDF), "x").unwrap();
        std::fs::write(dir.join(package::VERSION), version).unwrap();
    }

    #[test]
    fn versions_and_rollback() {
        let h = crate::home::temp_home("pkg");
        let src = h.root.join("src");
        fake_package(&src, "0.1.0+a");
        assert_eq!(install_csrs(&h, &src).unwrap(), ("0.1.0+a".into(), None));
        fake_package(&src, "0.1.0+b");
        assert_eq!(install_csrs(&h, &src).unwrap(), ("0.1.0+b".into(), Some("0.1.0+a".into())));
        assert_eq!(std::fs::read_to_string(package::library(&h.csrs_current())).unwrap(), "0.1.0+b");
        assert_eq!(rollback_csrs(&h).unwrap(), ("0.1.0+a".into(), "0.1.0+b".into()));
        assert_eq!(csrs_current(&h).as_deref(), Some("0.1.0+a"));
        // b failed: gone, and not the rollback target any more.
        discard_failed(&h, "0.1.0+b");
        assert!(!h.packages.join("csrs/0.1.0+b").exists());
        assert_eq!(csrs_previous(&h), None);
        // The same version again gets its own folder.
        fake_package(&src, "0.1.0+a");
        let (v, _) = install_csrs(&h, &src).unwrap();
        assert!(v.starts_with("0.1.0+a-"), "{v}");
        // Not a package.
        assert!(install_csrs(&h, &h.root.join("instances")).is_err());
        std::fs::remove_dir_all(&h.root).ok();
    }

    const REPO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

    /// What `make release` writes (tools/release_manifest.py) reads as a
    /// manifest, its tarball next to it or at RELEASE_URL.
    #[test]
    fn release_manifest_from_the_release_script() {
        let dir = std::env::temp_dir().join(format!("csrs-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tarball = dir.join("csrs-0.2.0+abc.tar.gz");
        std::fs::write(&tarball, "x").unwrap();
        let write = |base: &str| {
            let out = dir.join("latest.json");
            let st = std::process::Command::new("python3").arg(format!("{REPO}/tools/release_manifest.py")).args(["0.2.0+abc", &tarball.display().to_string(), base, &out.display().to_string()]).status();
            assert!(st.expect("python3 runs tools/release_manifest.py").success());
            ReleaseManifest::parse(&std::fs::read_to_string(out).unwrap()).unwrap()
        };
        let m = write("");
        // sha256("x")
        assert_eq!((m.version.as_str(), m.sha256.as_str()), ("0.2.0+abc", "2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881"));
        assert_eq!(m.tarball_url("https://example.org/csrs/latest.json"), "https://example.org/csrs/csrs-0.2.0+abc.tar.gz");
        assert_eq!(write("https://dl.example.org/r/").tarball_url("https://example.org/latest.json"), "https://dl.example.org/r/csrs-0.2.0+abc.tar.gz");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The Makefile's `package` target writes the layout the supervisor reads,
    /// and `deploy-supervisor` the bundle where the package keeps it.
    #[test]
    fn the_makefile_writes_this_layout() {
        let mk = std::fs::read_to_string(format!("{REPO}/Makefile")).unwrap();
        let pkg = mk.replace("$(BIN)", "$(PKG)/csrs/bin/linuxsteamrt64").replace("$(PKG)", "$(OUT)/package/addons");
        let core = format!("$(OUT)/package/{}", package::CORE);
        for path in [format!("{core}/{}", package::LIBRARY), format!("{core}/{}", package::GAMEDATA), format!("{core}/{}/", package::SDK), format!("$(OUT)/package/{}", package::METAMOD_VDF), format!("$(OUT)/package/{}\n", package::VERSION), format!("$(OUT)/package/{}\n", package::SUPERVISOR)] {
            assert!(pkg.contains(&path), "the Makefile doesn't write {path}");
        }
        assert!(mk.contains(&format!("packages/csrs/{}/{}", crate::home::CURRENT_LINK, package::SUPERVISOR)), "deploy-supervisor");
    }
}
