//! The server home: where everything lives.
//!
//! ```text
//! ~/csrs/                       the home ($CSRS_HOME or --home)
//!   csrs.toml
//!   cs2/                        CS2 (SteamCMD's install folder: game/bin, game/csgo)
//!   steamcmd/
//!   packages/csrs/<version>/    addons/csrs, addons/metamod/csrs.vdf; current -> <version>
//!   packages/metamod/<version>/, packages/multiaddonmanager/<version>/
//!   instances/<name>/           plugins/ configs/ data/ cache/ logs/ backups/ cfg/ events/ reports/ extensions/
//!   secrets/                    one file per secret (0600)
//!   run/                        sockets and heartbeat pages
//! ```

use std::path::{Path, PathBuf};

use crate::config::{self, Config};

#[derive(Debug, Clone)]
pub struct Home {
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub cfg: Config,
    /// SteamCMD's install folder for CS2.
    pub install: PathBuf,
    pub packages: PathBuf,
    pub instances: PathBuf,
    pub steamcmd: PathBuf,
    pub secrets: PathBuf,
    pub run: PathBuf,
    /// `instances/<name>`
    pub instance: PathBuf,
}

/// `--home`, then `$CSRS_HOME`, then `~/csrs`.
pub fn locate(explicit: Option<&str>) -> PathBuf {
    if let Some(h) = explicit {
        return absolute(Path::new(h));
    }
    if let Ok(h) = std::env::var(crate::ENV_HOME)
        && !h.is_empty()
    {
        return absolute(Path::new(&h));
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("csrs")
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) }
}

impl Home {
    pub fn load(root: &Path) -> Result<Home, String> {
        Self::load_instance(root, None)
    }

    /// Instance `name` of the home (None: the default one).
    pub fn load_instance(root: &Path, name: Option<&str>) -> Result<Home, String> {
        let config_file = root.join("csrs.toml");
        let cfg = Config::load_instance(&config_file, name)?;
        Ok(Home::with(root, config_file, cfg))
    }

    /// The other instances of this home that run from the same CS2 install
    /// (read from csrs.toml now: instances may have been added since).
    pub fn peers(&self) -> Vec<Home> {
        let names = Config::load(&self.config_file).map(|c| c.instance_names()).unwrap_or_else(|_| self.cfg.instance_names());
        names
            .into_iter()
            .filter(|n| n != self.name())
            .filter_map(|n| Home::load_instance(&self.root, Some(&n)).ok())
            .filter(|h| h.install == self.install)
            .collect()
    }

    pub fn with(root: &Path, config_file: PathBuf, cfg: Config) -> Home {
        let r = |p: &str| config::resolve(root, p);
        let instances = r(&cfg.paths.instances);
        Home {
            root: root.to_path_buf(),
            install: r(&cfg.paths.game),
            packages: r(&cfg.paths.packages),
            instance: instances.join(&cfg.server.name),
            instances,
            steamcmd: r(&cfg.paths.steamcmd),
            secrets: r(&cfg.paths.secrets),
            run: r(&cfg.paths.run),
            config_file,
            cfg,
        }
    }

    pub fn name(&self) -> &str {
        &self.cfg.server.name
    }
    /// The instance folder as the core sees it too.
    pub fn layout(&self) -> csrs_ipc::layout::Instance {
        csrs_ipc::layout::Instance::new(&self.instance)
    }
    /// The game folder (holding `bin/` and `csgo/`).
    pub fn game(&self) -> PathBuf {
        self.install.join("game")
    }
    pub fn csgo(&self) -> PathBuf {
        self.game().join(csrs_ipc::layout::package::MOD)
    }
    pub fn cs2_binary(&self) -> PathBuf {
        self.game().join("bin/linuxsteamrt64/cs2")
    }
    pub fn plugins(&self) -> PathBuf {
        self.layout().plugins()
    }
    pub fn configs(&self) -> PathBuf {
        self.layout().configs()
    }
    pub fn data(&self) -> PathBuf {
        self.layout().data()
    }
    pub fn cache(&self) -> PathBuf {
        self.layout().cache()
    }
    pub fn logs(&self) -> PathBuf {
        self.layout().logs()
    }
    pub fn backups(&self) -> PathBuf {
        self.layout().backups()
    }
    /// The instance's cfg folder, linked as `game/csgo/cfg/<cfg_link_name>`.
    pub fn cfg_dir(&self) -> PathBuf {
        self.instance.join("cfg")
    }
    /// The name of the link to [`cfg_dir`](Self::cfg_dir) in the game's `cfg/`.
    pub fn cfg_link_name(&self) -> String {
        format!("csrs-{}", self.name())
    }
    /// Writes a starting `server.cfg` unless the instance has one.
    pub fn default_server_cfg(&self, hostname: &str) -> std::io::Result<()> {
        let path = self.cfg_dir().join(SERVER_CFG);
        if path.exists() {
            return Ok(());
        }
        std::fs::write(path, format!("// Runs at every map start (CS2's server.cfg for this instance).\nhostname \"{hostname}\"\n"))
    }
    pub fn events_dir(&self) -> PathBuf {
        self.instance.join("events")
    }
    pub fn reports(&self) -> PathBuf {
        self.instance.join("reports")
    }
    pub fn ext_state(&self, name: &str) -> PathBuf {
        self.instance.join("extensions").join(name)
    }
    /// Links to the secrets each extension's `config` names, one folder per
    /// extension, made before it starts.
    pub fn ext_secrets(&self) -> PathBuf {
        self.run.join(format!("{}.secrets", self.name()))
    }
    /// Supervisor state that survives restarts (crash history, pending things).
    pub fn state_file(&self) -> PathBuf {
        self.instance.join("supervisor-state.json")
    }
    pub fn control_socket(&self) -> PathBuf {
        self.run.join(format!("{}.ctl", self.name()))
    }
    pub fn link_socket(&self) -> PathBuf {
        self.run.join(format!("{}.sock", self.name()))
    }
    pub fn beat_file(&self) -> PathBuf {
        self.run.join(format!("{}.beat", self.name()))
    }
    pub fn pid_file(&self) -> PathBuf {
        self.run.join(format!("{}.pid", self.name()))
    }
    /// Held by whoever updates the CS2 install (other instances on it wait).
    pub fn update_lock(&self) -> PathBuf {
        self.install.join(".csrs-update.lock")
    }
    /// The csrs versions, side by side, with links to the one in use and the one before.
    pub fn csrs_packages(&self) -> PathBuf {
        self.packages.join("csrs")
    }
    /// The csrs package in use.
    pub fn csrs_current(&self) -> PathBuf {
        self.csrs_packages().join(CURRENT_LINK)
    }

    /// A secret's contents (trimmed), if its file exists.
    pub fn secret(&self, name: &str) -> Option<String> {
        if name.is_empty() {
            return None;
        }
        let p = config::resolve(&self.secrets, name);
        std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// Every folder the supervisor needs.
    pub fn make_dirs(&self) -> std::io::Result<()> {
        for d in [
            self.root.clone(),
            self.packages.clone(),
            self.steamcmd.clone(),
            self.run.clone(),
            self.plugins(),
            self.configs(),
            self.data(),
            self.cache(),
            self.logs(),
            self.backups(),
            self.cfg_dir(),
            self.events_dir(),
            self.reports(),
        ] {
            std::fs::create_dir_all(&d)?;
        }
        std::fs::create_dir_all(&self.secrets)?;
        set_mode(&self.secrets, 0o700);
        set_mode(&self.run, 0o700);
        // Console lines run through exec (passwords too), events, backups and
        // reports: for the server's user only.
        for d in [self.logs(), self.events_dir(), self.backups(), self.reports()] {
            set_mode(&d, 0o700);
        }
        Ok(())
    }
}

pub fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
}

/// `csrs server init`: the layout and a csrs.toml of comments.
pub fn init(root: &Path, game: Option<&Path>, import: Option<&Path>) -> Result<String, String> {
    let mut out = String::new();
    std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let cfg_file = root.join("csrs.toml");
    if !cfg_file.exists() {
        let mut text = config::TEMPLATE.to_string();
        if let Some(g) = game {
            let g = absolute(g);
            if !g.join("game/csgo").is_dir() {
                return Err(format!("{} is not a CS2 install (no game/csgo inside)", g.display()));
            }
            text = format!("[paths]\ngame = \"{}\"\n\n{text}", g.display());
        }
        std::fs::write(&cfg_file, text).map_err(|e| e.to_string())?;
        out += &format!("wrote {}\n", cfg_file.display());
    } else {
        out += &format!("{} exists, kept\n", cfg_file.display());
    }
    let home = Home::load(root)?;
    home.make_dirs().map_err(|e| e.to_string())?;
    home.default_server_cfg("csrs server").map_err(|e| e.to_string())?;
    out += &format!("home: {}\ninstance: {}\n", home.root.display(), home.instance.display());
    if let Some(old) = import {
        out += &import_old(&home, old)?;
    }
    Ok(out)
}

/// In [`Home::csrs_packages`]: the links to the version in use and the one before.
pub const CURRENT_LINK: &str = "current";
pub const PREVIOUS_LINK: &str = "previous";

/// The instance's file CS2 runs at every map start, in its cfg folder.
pub const SERVER_CFG: &str = "server.cfg";

/// Moves plugins, configs, data and backups from an old `addons/csrs` install.
pub fn import_old(home: &Home, old: &Path) -> Result<String, String> {
    if !old.join("plugins").is_dir() && !old.join("configs").is_dir() {
        return Err(format!("{} doesn't look like an addons/csrs folder (no plugins/ or configs/)", old.display()));
    }
    let mut out = String::new();
    for (from, to) in [("plugins", home.plugins()), ("configs", home.configs()), ("data", home.data()), ("backups", home.backups())] {
        let src = old.join(from);
        if src.is_dir() {
            let n = crate::util::copy_dir(&src, &to).map_err(|e| format!("{}: {e}", src.display()))?;
            out += &format!("imported {n} file(s) from {}\n", src.display());
        }
    }
    // Old crash reports are still useful.
    if let Ok(rd) = std::fs::read_dir(old.join("logs")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if csrs_ipc::layout::crash::time_of(&name).is_some() {
                let _ = std::fs::copy(e.path(), home.logs().join(&name));
            }
        }
    }
    Ok(out)
}

/// A new empty folder for one test: its own name in this process, and
/// emptied first if an earlier run with the same process id left it behind.
#[cfg(test)]
pub fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("csrs-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
pub fn temp_home(tag: &str) -> Home {
    let root = temp_dir(&format!("home-{tag}"));
    init(&root, None, None).unwrap();
    Home::load(&root).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_and_paths() {
        let h = temp_home("init");
        assert!(h.config_file.exists() && h.plugins().is_dir() && h.cfg_dir().join("server.cfg").exists());
        assert_eq!(h.instance, h.root.join("instances/main"));
        assert_eq!(h.csgo(), h.root.join("cs2/game/csgo"));
        assert!(h.secret("gslt").is_none());
        std::fs::write(h.secrets.join("gslt"), " ABC \n").unwrap();
        assert_eq!(h.secret("gslt").as_deref(), Some("ABC"));
        // init twice keeps the file
        assert!(init(&h.root, None, None).unwrap().contains("kept"));
        std::fs::remove_dir_all(&h.root).ok();
    }

    /// logs/ (console lines run through exec), events/, backups/ and reports/
    /// are the server user's only, and so are the logs the supervisor writes,
    /// also ones from before.
    #[test]
    fn logs_and_records_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let h = temp_home("private");
        set_mode(&h.logs(), 0o755);
        let console_log = crate::util::CONSOLE_LOG.today(&h.logs());
        std::fs::write(&console_log, "").unwrap();
        set_mode(&console_log, 0o644);
        h.make_dirs().unwrap();
        for d in [h.logs(), h.events_dir(), h.backups(), h.reports()] {
            assert_eq!(mode(&d), 0o700, "{}", d.display());
        }
        crate::console::Console::new(h.logs()).push("> rcon_password x");
        assert_eq!(mode(&console_log), 0o600, "an older log is tightened");
        crate::events::Events::open(h.events_dir(), "main", 7).publish("x.y", serde_json::json!({}));
        assert_eq!(mode(&crate::util::EVENT_LOG.today(&h.events_dir())), 0o600);
        let supervisor_log = crate::util::SUPERVISOR_LOG.today(&h.logs());
        assert!(crate::util::open_private_log(&supervisor_log).is_some());
        assert_eq!(mode(&supervisor_log), 0o600);
        std::fs::remove_dir_all(&h.root).ok();
    }

    #[test]
    fn import() {
        let h = temp_home("import");
        let old = h.root.join("old");
        std::fs::create_dir_all(old.join("plugins/match/data")).unwrap();
        std::fs::write(old.join("plugins/match/plugin.rs"), "x").unwrap();
        std::fs::create_dir_all(old.join("plugins/match/target/release")).unwrap();
        std::fs::write(old.join("plugins/match/target/release/big"), "x").unwrap();
        std::fs::create_dir_all(old.join("configs")).unwrap();
        std::fs::write(old.join("configs/permissions.toml"), "x").unwrap();
        let out = import_old(&h, &old).unwrap();
        assert!(out.contains("imported"), "{out}");
        assert!(h.plugins().join("match/plugin.rs").exists());
        assert!(!h.plugins().join("match/target").exists());
        assert!(h.configs().join("permissions.toml").exists());
        std::fs::remove_dir_all(&h.root).ok();
    }
}
