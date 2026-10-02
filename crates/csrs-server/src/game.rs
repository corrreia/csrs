//! The game's files: gameinfo.gi, steam.inf, the package links, and the
//! command line the game is started with.

use std::path::{Path, PathBuf};

use crate::home::Home;

const METAMOD_LINE: &str = "csgo/addons/metamod";

/// Puts Metamod's search path into gameinfo.gi (CS2 updates remove it).
/// Returns whether the file changed. Line endings are kept (the file is CRLF).
pub fn patch_gameinfo(csgo: &Path) -> Result<bool, String> {
    let path = csgo.join("gameinfo.gi");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match add_metamod(&text) {
        Some(new) => {
            crate::util::write_atomic(&path, new.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Takes Metamod out of gameinfo.gi (vanilla fallback). Returns whether it changed.
pub fn unpatch_gameinfo(csgo: &Path) -> Result<bool, String> {
    let path = csgo.join("gameinfo.gi");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let kept: Vec<&str> = text.split(nl).filter(|l| !(l.contains(METAMOD_LINE) && l.trim_start().starts_with("Game"))).collect();
    let new = kept.join(nl);
    if new == text {
        return Ok(false);
    }
    crate::util::write_atomic(&path, new.as_bytes()).map_err(|e| e.to_string())?;
    Ok(true)
}

fn add_metamod(text: &str) -> Option<String> {
    if text.lines().any(|l| l.contains(METAMOD_LINE) && l.trim_start().starts_with("Game")) {
        return None;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // Before the first `Game csgo` line of SearchPaths, with its indentation.
    let mut out = String::with_capacity(text.len() + 40);
    let mut done = false;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if !done && t.split_whitespace().collect::<Vec<_>>() == ["Game", "csgo"] {
            let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            out.push_str(&format!("{indent}Game\t{METAMOD_LINE}{nl}"));
            done = true;
        }
        out.push_str(line);
    }
    done.then_some(out)
}

/// `PatchVersion` from `game/csgo/steam.inf` (what Steam's UpToDateCheck takes).
pub fn patch_version(csgo: &Path) -> Option<String> {
    let text = std::fs::read_to_string(csgo.join("steam.inf")).ok()?;
    text.lines().find_map(|l| l.trim().strip_prefix("PatchVersion=")).map(|v| v.trim().to_string())
}

/// SteamCMD's build id of the install (`steamapps/appmanifest_730.acf`).
pub fn build_id(install: &Path, app: u32) -> Option<String> {
    let text = std::fs::read_to_string(install.join(format!("steamapps/appmanifest_{app}.acf"))).ok()?;
    text.lines().find_map(|l| {
        let l = l.trim();
        l.strip_prefix("\"buildid\"").map(|v| v.trim().trim_matches('"').to_string())
    })
}

/// The csrs package's version (its `VERSION` file).
pub fn package_version(pkg: &Path) -> Option<String> {
    std::fs::read_to_string(pkg.join("VERSION")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn relink(link: &Path, target: &Path) -> std::io::Result<()> {
    if let Ok(cur) = std::fs::read_link(link)
        && cur == target
    {
        return Ok(());
    }
    if link.symlink_metadata().is_ok() {
        if link.is_dir() && !link.symlink_metadata()?.file_type().is_symlink() {
            // An old manual install in the way: keep it aside.
            let aside = link.with_file_name(format!("{}.old-{}", link.file_name().unwrap().to_string_lossy(), crate::util::unix_now()));
            std::fs::rename(link, aside)?;
        } else {
            std::fs::remove_file(link)?;
        }
    }
    if let Some(p) = link.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::os::unix::fs::symlink(target, link)
}

/// Links the csrs package and the instance's cfg folder into the game.
pub fn link(home: &Home) -> Result<(), String> {
    let csgo = home.csgo();
    if !csgo.is_dir() {
        return Err(format!("CS2 is not installed at {} (run `csrs server install`)", home.install.display()));
    }
    let pkg = home.csrs_current();
    if !pkg.join("addons/csrs/bin/linuxsteamrt64/csrs.so").exists() {
        return Err(format!("no csrs package at {} (run `csrs server install` or `csrs server upgrade csrs --from <dir>`)", pkg.display()));
    }
    let e = |what: &str, err: std::io::Error| format!("{what}: {err}");
    relink(&csgo.join("addons/csrs"), &pkg.join("addons/csrs")).map_err(|x| e("addons/csrs", x))?;
    let vdf_dir = csgo.join("addons/metamod");
    std::fs::create_dir_all(&vdf_dir).map_err(|x| e("addons/metamod", x))?;
    std::fs::copy(pkg.join("addons/metamod/csrs.vdf"), vdf_dir.join("csrs.vdf")).map_err(|x| e("csrs.vdf", x))?;
    relink(&csgo.join("cfg").join(format!("csrs-{}", home.name())), &home.cfg_dir()).map_err(|x| e("cfg link", x))?;
    Ok(())
}

/// Writes MultiAddonManager's config from `[addons]`.
pub fn write_addons_cfg(home: &Home) -> Result<(), String> {
    let a = &home.cfg.addons;
    let mut text = String::from("// Written by the csrs supervisor from [addons] in csrs.toml: edit that instead.\n");
    text += &format!("mm_extra_addons \"{}\"\n", a.server.join(","));
    text += &format!("mm_client_extra_addons \"{}\"\n", a.client.join(","));
    for l in &a.extra {
        text += l;
        text.push('\n');
    }
    let dir = home.csgo().join("cfg/multiaddonmanager");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&dir.join("multiaddonmanager.cfg"), text.as_bytes()).map_err(|e| e.to_string())
}

/// How the game is started.
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    /// The arguments with secrets replaced, for logs.
    pub shown: String,
}

pub struct LaunchOptions {
    pub map: String,
    pub safe_mode: bool,
    pub vanilla: bool,
}

/// How to start on `map`: a Workshop map (its id, or the name of one already
/// downloaded) needs `host_workshop_map <id>`; anything else is `+map <name>`.
pub fn map_args(home: &Home, map: &str) -> [String; 2] {
    if !map.is_empty() && map.bytes().all(|b| b.is_ascii_digit()) {
        return ["+host_workshop_map".into(), map.into()];
    }
    if !home.csgo().join("maps").join(format!("{map}.vpk")).exists()
        && let Some(id) = workshop_id_of(home, map)
    {
        return ["+host_workshop_map".into(), id];
    }
    ["+map".into(), map.into()]
}

/// Can the game start on `map`: an installed map, a Workshop id, or a
/// downloaded Workshop map's name?
pub fn map_exists(home: &Home, map: &str) -> bool {
    map.bytes().all(|b| b.is_ascii_digit()) || home.csgo().join("maps").join(format!("{map}.vpk")).exists() || workshop_id_of(home, map).is_some()
}

/// The Workshop id of a downloaded map, from the `publish_data.txt` the game
/// writes next to it (`"source_folder" "fy_pool_day"`).
fn workshop_id_of(home: &Home, map: &str) -> Option<String> {
    let dir = home.game().join("bin/linuxsteamrt64/steamapps/workshop/content/730");
    std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let text = std::fs::read_to_string(e.path().join("publish_data.txt")).ok()?;
        let folder = text.lines().find_map(|l| {
            let mut q = l.trim().split('"').filter(|s| !s.trim().is_empty());
            (q.next()? == "source_folder").then(|| q.next().map(str::to_string)).flatten()
        })?;
        folder.eq_ignore_ascii_case(map).then(|| e.file_name().to_string_lossy().into_owned())
    })
}

pub fn command(home: &Home, o: &LaunchOptions) -> Launch {
    let s = &home.cfg.server;
    let mut args: Vec<String> = vec!["-dedicated".into(), "-ip".into(), s.ip.clone(), "-port".into(), s.port.to_string(), "-maxplayers".into(), s.maxplayers.to_string()];
    let mut shown = args.join(" ");
    if let Some(key) = home.secret(&s.web_api_key) {
        args.extend(["-authkey".into(), key]);
        shown += " -authkey <secret>";
    }
    if let Some(t) = home.secret(&s.gslt) {
        args.extend(["+sv_setsteamaccount".into(), t]);
        shown += " +sv_setsteamaccount <secret>";
    }
    let mut rest: Vec<String> = Vec::new();
    if s.no_hibernation {
        rest.extend(["+sv_hibernate_when_empty".into(), "0".into()]);
    }
    // CS2 runs it at every map start (instances/<name>/cfg/server.cfg).
    rest.extend(["+servercfgfile".into(), format!("csrs-{}/server.cfg", home.name())]);
    rest.extend(s.args.iter().cloned());
    if !o.map.is_empty() {
        rest.extend(map_args(home, &o.map));
    }
    shown += &format!(" {}", rest.join(" "));
    args.extend(rest);

    let bin_dir = home.game().join("bin/linuxsteamrt64");
    let mut env: Vec<(String, String)> = Vec::new();
    for k in ["HOME", "USER", "LOGNAME", "PATH", "LANG", "TZ"] {
        if let Ok(v) = std::env::var(k) {
            env.push((k.into(), v));
        }
    }
    env.push(("LD_LIBRARY_PATH".into(), format!("{}:", bin_dir.display())));
    env.push(("TERM".into(), "dumb".into()));
    if !o.vanilla {
        env.push((csrs_ipc::ENV_LINK.into(), home.link_socket().display().to_string()));
        env.push((csrs_ipc::ENV_BEAT.into(), home.beat_file().display().to_string()));
        env.push((csrs_ipc::ENV_DATA.into(), home.instance.display().to_string()));
        env.push((csrs_ipc::ENV_INSTANCE.into(), home.name().to_string()));
        if o.safe_mode {
            env.push((csrs_ipc::ENV_SAFE_MODE.into(), "1".into()));
        }
    }
    for (k, v) in &s.env {
        env.push((k.clone(), v.clone()));
    }
    Launch { program: home.cs2_binary(), args, env, cwd: home.game(), shown }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GI: &str = "\"GameInfo\"\r\n{\r\n\tFileSystem\r\n\t{\r\n\t\tSearchPaths\r\n\t\t{\r\n\t\t\tGame_LowViolence\tcsgo_lv\r\n\t\t\tGame\tcsgo\r\n\t\t\tGame\tcsgo_imported\r\n\t\t}\r\n\t}\r\n}\r\n";

    #[test]
    fn gameinfo() {
        let new = add_metamod(GI).unwrap();
        assert!(new.contains("\t\t\tGame\tcsgo/addons/metamod\r\n\t\t\tGame\tcsgo\r\n"), "{new:?}");
        assert!(add_metamod(&new).is_none(), "only once");
        let dir = std::env::temp_dir().join(format!("csrs-gi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gameinfo.gi"), GI).unwrap();
        assert!(patch_gameinfo(&dir).unwrap());
        assert!(!patch_gameinfo(&dir).unwrap());
        assert!(unpatch_gameinfo(&dir).unwrap());
        assert_eq!(std::fs::read_to_string(dir.join("gameinfo.gi")).unwrap(), GI);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn versions() {
        let dir = std::env::temp_dir().join(format!("csrs-inf-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("steamapps")).unwrap();
        std::fs::write(dir.join("steam.inf"), "ClientVersion=2000922\nPatchVersion=1.41.8.8\nProductName=cs2\n").unwrap();
        assert_eq!(patch_version(&dir).as_deref(), Some("1.41.8.8"));
        std::fs::write(dir.join("steamapps/appmanifest_730.acf"), "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"buildid\"\t\t\"20514393\"\n}\n").unwrap();
        assert_eq!(build_id(&dir, 730).as_deref(), Some("20514393"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn command_line_hides_secrets() {
        let h = crate::home::temp_home("cmd");
        std::fs::write(h.secrets.join("gslt"), "TOKEN123").unwrap();
        let l = command(&h, &LaunchOptions { map: "de_mirage".into(), safe_mode: true, vanilla: false });
        assert!(l.args.windows(2).any(|w| w[0] == "+sv_setsteamaccount" && w[1] == "TOKEN123"));
        assert!(!l.shown.contains("TOKEN123") && l.shown.contains("+map de_mirage"), "{}", l.shown);
        assert!(l.env.iter().any(|(k, _)| k == "CSRS_SAFE_MODE"));
        let v = command(&h, &LaunchOptions { map: String::new(), safe_mode: false, vanilla: true });
        assert!(!v.env.iter().any(|(k, _)| k == "CSRS_LINK"));
        std::fs::remove_dir_all(&h.root).ok();
    }

    /// A Workshop map can't start with `+map <name>` ("invalid map name": the
    /// server sat loading with no map): it starts with `host_workshop_map <id>`.
    #[test]
    fn workshop_maps_start_by_id() {
        let h = crate::home::temp_home("ws");
        std::fs::create_dir_all(h.csgo().join("maps")).unwrap();
        std::fs::write(h.csgo().join("maps/de_mirage.vpk"), "").unwrap();
        let ws = h.game().join("bin/linuxsteamrt64/steamapps/workshop/content/730/3070923343");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("publish_data.txt"), "\"publish_data\"\n{\n\t\"title\"\t\t\"Pool Day (Classic)\"\n\t\"source_folder\"\t\t\"fy_pool_day\"\n}\n").unwrap();
        assert_eq!(map_args(&h, "de_mirage"), ["+map", "de_mirage"]);
        assert_eq!(map_args(&h, "fy_pool_day"), ["+host_workshop_map", "3070923343"]);
        assert_eq!(map_args(&h, "3070923343"), ["+host_workshop_map", "3070923343"]);
        assert!(map_exists(&h, "de_mirage") && map_exists(&h, "fy_pool_day"));
        assert!(!map_exists(&h, "de_gone"), "a map that's gone falls back to the configured one");
        std::fs::remove_dir_all(&h.root).ok();
    }
}
