//! SteamCMD (installed and run without root) and Steam's "is this server
//! up to date" check.
//!
//! SteamCMD is a 32-bit program. When the system has no 32-bit C library,
//! it runs through a private copy of Debian's i386 loader and libc
//! (`steamcmd/lib32/`), unpacked from `[steamcmd] i386_debs`: no root, no apt.

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::home::Home;

fn agent(timeout: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(timeout))).build().into()
}

/// Downloads `url` into `to`.
pub fn download(url: &str, to: &Path) -> Result<(), String> {
    let mut resp = agent(1800).get(url).call().map_err(|e| format!("{url}: {e}"))?;
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let tmp = to.with_extension("part");
    let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut r = resp.body_mut().with_config().limit(u64::MAX).reader();
    std::io::copy(&mut r, &mut f).map_err(|e| format!("{url}: {e}"))?;
    drop(f);
    std::fs::rename(&tmp, to).map_err(|e| e.to_string())
}

pub fn get_text(url: &str, timeout: u64) -> Result<String, String> {
    agent(timeout).get(url).call().map_err(|e| format!("{url}: {e}"))?.body_mut().read_to_string().map_err(|e| e.to_string())
}

/// `tar -x` of `archive` into `dir` (gzip/xz/zstd by tar's own detection).
pub fn untar(archive: &Path, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let o = Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(dir).output().map_err(|e| format!("tar: {e} (is tar installed?)"))?;
    if !o.status.success() {
        return Err(format!("tar -xf {}: {}", archive.display(), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(())
}

/// Extracts a `.deb`'s data archive into `dir` (an ar archive holding data.tar.*).
pub fn extract_deb(deb: &Path, dir: &Path) -> Result<(), String> {
    let bytes = std::fs::read(deb).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"!<arch>\n") {
        return Err(format!("{} is not a .deb", deb.display()));
    }
    let mut i = 8;
    while i + 60 <= bytes.len() {
        let header = &bytes[i..i + 60];
        let name = String::from_utf8_lossy(&header[..16]).trim().trim_end_matches('/').to_string();
        let size: usize = String::from_utf8_lossy(&header[48..58]).trim().parse().map_err(|_| "bad ar header")?;
        let start = i + 60;
        if start + size > bytes.len() {
            return Err("truncated .deb".into());
        }
        if name.starts_with("data.tar") {
            let tmp = dir.join(&name);
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            std::fs::write(&tmp, &bytes[start..start + size]).map_err(|e| e.to_string())?;
            let r = untar(&tmp, dir);
            let _ = std::fs::remove_file(&tmp);
            return r;
        }
        i = start + size + (size % 2);
    }
    Err(format!("{}: no data.tar inside", deb.display()))
}

/// The system can run 32-bit programs by itself.
pub fn system_i386() -> bool {
    ["/lib/ld-linux.so.2", "/lib32/ld-linux.so.2", "/usr/lib32/ld-linux.so.2"].iter().any(|p| Path::new(p).exists())
}

fn private_loader(dir: &Path) -> PathBuf {
    dir.join("linux32/ld-linux.so.2")
}

/// Installs SteamCMD into `home.steamcmd` (once).
pub fn install(home: &Home, log: &mut dyn FnMut(&str)) -> Result<(), String> {
    let dir = &home.steamcmd;
    let cfg = &home.cfg.steamcmd;
    if !dir.join("linux32/steamcmd").exists() {
        log(&format!("downloading SteamCMD from {}", cfg.download));
        let tgz = dir.join("steamcmd_linux.tar.gz");
        download(&cfg.download, &tgz)?;
        untar(&tgz, dir)?;
        let _ = std::fs::remove_file(&tgz);
    }
    if !system_i386() && !private_loader(dir).exists() {
        log("no 32-bit C library on this system: setting up a private one for SteamCMD (no root needed)");
        let root = dir.join("lib32/root");
        for url in &cfg.i386_debs {
            let name = url.rsplit('/').next().unwrap_or("x.deb");
            let deb = dir.join("lib32/debs").join(name.replace("%2B", "+"));
            if !deb.exists() {
                log(&format!("  {url}"));
                download(url, &deb)?;
            }
            extract_deb(&deb, &root)?;
        }
        let ld = root.join("usr/lib/i386-linux-gnu/ld-linux.so.2");
        let ld = if ld.exists() { ld } else { root.join("lib/ld-linux.so.2") };
        // SteamCMD finds its folder from the running executable, which is the loader.
        std::fs::copy(&ld, private_loader(dir)).map_err(|e| format!("{}: {e} (did the libc6 i386 package unpack?)", ld.display()))?;
        crate::home::set_mode(&private_loader(dir), 0o755);
    }
    Ok(())
}

/// The game server loads Steam's client library from `~/.steam/sdk64` (and
/// sdk32): links to SteamCMD's copies when they aren't there.
pub fn ensure_sdk_links(home: &Home) {
    let Ok(user_home) = std::env::var("HOME") else { return };
    for (sdk, dir) in [("sdk64", "linux64"), ("sdk32", "linux32")] {
        let target = home.steamcmd.join(dir).join("steamclient.so");
        let link = Path::new(&user_home).join(".steam").join(sdk).join("steamclient.so");
        if link.exists() || !target.exists() {
            continue;
        }
        let _ = std::fs::create_dir_all(link.parent().unwrap());
        let _ = std::fs::remove_file(&link);
        let _ = std::os::unix::fs::symlink(&target, &link);
    }
}

/// Runs SteamCMD with `args`, streaming its output to `line`. Repeats when it
/// updated itself (exit code 42, as Valve's steamcmd.sh does).
pub fn run(home: &Home, args: &[String], line: &mut dyn FnMut(&str)) -> Result<i32, String> {
    let dir = &home.steamcmd;
    loop {
        let mut cmd = if system_i386() || !private_loader(dir).exists() {
            let mut c = Command::new(dir.join("linux32/steamcmd"));
            c.env("LD_LIBRARY_PATH", dir.join("linux32"));
            c
        } else {
            let libs = format!("{}:{}", dir.join("lib32/root/usr/lib/i386-linux-gnu").display(), dir.join("linux32").display());
            let mut c = Command::new(private_loader(dir));
            c.arg("--library-path").arg(&libs).arg(dir.join("linux32/steamcmd"));
            c.env("LD_LIBRARY_PATH", &libs);
            c
        };
        cmd.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("steamcmd: {e}"))?;
        let err = child.stderr.take().unwrap();
        let errs = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(err).read_to_string(&mut s);
            s
        });
        let out = child.stdout.take().unwrap();
        // SteamCMD prints progress with \r; split on both.
        let mut buf = Vec::new();
        for b in BufReader::new(out).bytes().map_while(Result::ok) {
            if b == b'\n' || b == b'\r' {
                if !buf.is_empty() {
                    line(&crate::util::strip_ansi(&String::from_utf8_lossy(&buf)));
                }
                buf.clear();
            } else {
                buf.push(b);
            }
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        for l in errs.join().unwrap_or_default().lines() {
            line(l);
        }
        let code = status.code().unwrap_or(-1);
        if code != 42 {
            ensure_sdk_links(home);
            return Ok(code);
        }
    }
}

/// `app_update` of CS2 into the install folder.
pub fn app_update(home: &Home, validate: bool, line: &mut dyn FnMut(&str)) -> Result<(), String> {
    let c = &home.cfg.steamcmd;
    std::fs::create_dir_all(&home.install).map_err(|e| e.to_string())?;
    let mut args: Vec<String> = vec!["+force_install_dir".into(), home.install.display().to_string(), "+login".into(), "anonymous".into(), "+app_update".into(), c.app.to_string()];
    if !c.beta.is_empty() {
        args.extend(["-beta".into(), c.beta.clone()]);
    }
    if validate {
        args.push("validate".into());
    }
    args.push("+quit".into());
    let mut ok = false;
    let mut last = Vec::new();
    let code = run(home, &args, &mut |l| {
        if l.contains("Success! App") && l.contains("fully installed") || l.contains("already up to date") {
            ok = true;
        }
        last.push(l.to_string());
        if last.len() > 20 {
            last.remove(0);
        }
        line(l);
    })?;
    if ok && code == 0 {
        Ok(())
    } else {
        Err(format!("SteamCMD failed (exit code {code}):\n{}", last.join("\n")))
    }
}

/// Steam's answer for this `PatchVersion`: `Ok(None)` = up to date, `Ok(Some(required))` = outdated.
pub fn outdated(app: u32, patch_version: &str) -> Result<Option<String>, String> {
    let url = format!("https://api.steampowered.com/ISteamApps/UpToDateCheck/v1/?appid={app}&version={}", csrs_ipc::url::encode(patch_version));
    let text = get_text(&url, 20)?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("UpToDateCheck: {e}"))?;
    let r = &v["response"];
    if r["success"] != true {
        return Err(format!("UpToDateCheck: {text}"));
    }
    if r["up_to_date"] == true {
        return Ok(None);
    }
    let required = r["message"].as_str().and_then(|m| m.rsplit(' ').next()).map(str::to_string).or_else(|| r["required_version"].as_u64().map(|n| n.to_string())).unwrap_or_else(|| "newer".into());
    Ok(Some(required))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deb_extraction() {
        // A tiny ar archive with a data.tar.gz holding one file.
        let dir = std::env::temp_dir().join(format!("csrs-deb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/usr/lib")).unwrap();
        std::fs::write(dir.join("src/usr/lib/libx.so"), "x").unwrap();
        let tgz = dir.join("data.tar.gz");
        assert!(Command::new("tar").arg("-czf").arg(&tgz).arg("-C").arg(dir.join("src")).arg("usr").status().unwrap().success());
        let data = std::fs::read(&tgz).unwrap();
        let mut ar = b"!<arch>\n".to_vec();
        let member = |name: &str, body: &[u8]| {
            let mut h = format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", name, 0, 0, 0, 100644, body.len()).into_bytes();
            h.extend_from_slice(body);
            if body.len() % 2 == 1 {
                h.push(b'\n');
            }
            h
        };
        ar.extend(member("debian-binary", b"2.0\n"));
        ar.extend(member("data.tar.gz", &data));
        let deb = dir.join("x.deb");
        std::fs::write(&deb, ar).unwrap();
        extract_deb(&deb, &dir.join("out")).unwrap();
        assert!(dir.join("out/usr/lib/libx.so").exists());
        assert!(extract_deb(&tgz, &dir.join("bad")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
