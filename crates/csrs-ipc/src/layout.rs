//! Files the supervisor and the core both know: the instance folder, where a
//! plugin keeps its files, the backup names, the csrs package, and the crash
//! report the core writes and the supervisor reads. The supervisor's
//! `home.rs` and the core's paths are both built from these, so moving a file
//! here moves it on both sides.

use std::path::{Path, PathBuf};

use csrs_abi::manifest::folder;

/// The instance folder (`instances/<name>/`, `$CSRS_DATA` in the game).
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub root: PathBuf,
}

impl Instance {
    pub fn new(root: impl Into<PathBuf>) -> Instance {
        Instance { root: root.into() }
    }
    /// The plugins (`<key>.rs`, `<key>.so`, `<key>/`).
    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }
    /// `permissions.toml`, [`CORE_CONFIGS`], `plugins/<key>.toml`.
    pub fn configs(&self) -> PathBuf {
        self.root.join("configs")
    }
    /// The data of plugins that have no folder of their own (`data/<key>/`).
    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }
    /// Builds, loaded copies of plugin libraries, the prepared gamedata.
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }
    /// Logs and crash reports.
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// `<YYYYMMDD>/` folders of daily backups.
    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }
    pub fn permissions(&self) -> PathBuf {
        self.configs().join(PERMISSIONS)
    }
    /// Where the core copies the plugin libraries it loads ([`crash::LOADED`]).
    pub fn loaded(&self) -> PathBuf {
        self.root.join(crash::LOADED)
    }
    /// Where a plugin keeps its data: its own folder's `data/` (`folder` is
    /// the plugin's folder, for folder plugins), else `data/<key>/`.
    pub fn plugin_data(&self, key: &str, folder: Option<&Path>) -> PathBuf {
        match folder {
            Some(dir) => dir.join(folder::DATA),
            None => self.data().join(key),
        }
    }
    /// A plugin's persistent store.
    pub fn plugin_store(&self, key: &str, folder: Option<&Path>) -> PathBuf {
        self.plugin_data(key, folder).join(STORE)
    }
    /// A plugin's settings: its own folder's `config.toml`, else `configs/plugins/<key>.toml`.
    pub fn plugin_config(&self, key: &str, folder: Option<&Path>) -> PathBuf {
        match folder {
            Some(dir) => dir.join(folder::CONFIG),
            None => self.plugin_configs().join(format!("{key}.toml")),
        }
    }
    /// The settings of the plugins that aren't folders (`<key>.toml`).
    pub fn plugin_configs(&self) -> PathBuf {
        self.configs().join("plugins")
    }
}

pub const PERMISSIONS: &str = "permissions.toml";
pub const CORE_TOML: &str = "core.toml";
pub const MENU_TOML: &str = "menu.toml";
/// The game mode to come back to.
pub const MODES_TOML: &str = "modes.toml";
pub const COMMAND_OVERRIDES: &str = "command_overrides.toml";
/// Which plugin gets a command name several have.
pub const COMMANDS: &str = "commands.toml";
/// The core's own settings files in `configs/`.
pub const CORE_CONFIGS: &[&str] = &[CORE_TOML, MENU_TOML, MODES_TOML, COMMAND_OVERRIDES];
/// A plugin's persistent store, in its data folder.
pub const STORE: &str = "store.json";

/// The core's log, one file per day in [`Instance::logs`]
/// (`csrs-YYYYMMDD.log`); the supervisor prunes them with its own.
pub mod core_log {
    pub const PREFIX: &str = "csrs-";
    pub const SUFFIX: &str = ".log";

    /// The file of `day` (`YYYYMMDD`).
    pub fn file_name(day: &str) -> String {
        format!("{PREFIX}{day}{SUFFIX}")
    }
}

/// Names inside a day's backup folder (`backups/<YYYYMMDD>/`).
pub mod backup {
    /// A plugin's store.
    pub fn store(key: &str) -> String {
        format!("{key}.store.json")
    }
    /// A plugin's SQLite database (the whole copy the plugin makes of it).
    pub fn db(key: &str) -> String {
        format!("{key}.data.db")
    }
    /// A plugin's settings.
    pub fn config(key: &str) -> String {
        format!("{key}.config.toml")
    }
}

/// A csrs package (`make package`, `packages/csrs/<version>/`).
pub mod package {
    use std::path::{Path, PathBuf};

    /// The core's folder, linked into the game as [`CORE_IN_GAME`].
    pub const CORE: &str = "addons/csrs";
    /// csrs.so, in [`CORE`] (the shim and core in one library Metamod loads).
    pub const LIBRARY: &str = "bin/linuxsteamrt64/csrs.so";
    /// The core's gamedata, in [`CORE`].
    pub const GAMEDATA: &str = "gamedata/gamedata.json";
    /// The SDK crates plugins build against, in [`CORE`].
    pub const SDK: &str = "sdk";
    /// Tells Metamod to load csrs.so; copied into the game's [`METAMOD`].
    pub const METAMOD_VDF: &str = "addons/metamod/csrs.vdf";
    /// Metamod's folder in [`MOD`] (where its installer puts `bin/`).
    pub const METAMOD: &str = "addons/metamod";
    /// The package's version, one line.
    pub const VERSION: &str = "VERSION";
    /// The supervisor binary built with this csrs.so (the bundle).
    pub const SUPERVISOR: &str = "csrs";
    /// Where [`CORE`] is linked in the game folder (the one holding `bin/` and [`MOD`]).
    pub const CORE_IN_GAME: &str = "csgo/addons/csrs";
    /// The game's mod folder in the game folder (`addons/`, `cfg/`, `maps/`...).
    pub const MOD: &str = "csgo";

    pub fn core(pkg: &Path) -> PathBuf {
        pkg.join(CORE)
    }
    pub fn library(pkg: &Path) -> PathBuf {
        core(pkg).join(LIBRARY)
    }
    pub fn gamedata(pkg: &Path) -> PathBuf {
        core(pkg).join(GAMEDATA)
    }
    pub fn sdk(pkg: &Path) -> PathBuf {
        core(pkg).join(SDK)
    }
    /// The core's folder from the path of csrs.so.
    pub fn core_of_library(lib: &Path) -> Option<&Path> {
        lib.ancestors().nth(Path::new(LIBRARY).components().count())
    }
    /// The game folder from the core's folder (as linked into the game).
    pub fn game_of_core(core: &Path) -> Option<&Path> {
        core.ancestors().nth(Path::new(CORE_IN_GAME).components().count())
    }
    /// The game's [`MOD`] folder from the core's folder.
    pub fn mod_of_core(core: &Path) -> Option<PathBuf> {
        game_of_core(core).map(|g| g.join(MOD))
    }
}

/// Crash reports: `logs/crash-<unix time>.txt`, written by the core's signal
/// handler, read by the core (`cr_crashes`) and the supervisor (the crash
/// history, quarantines, symbolized backtraces).
///
/// ```text
/// csrs crash report
///
/// <header lines>
/// signal:  SIGSEGV (invalid memory access)
/// address: 0x0000000000000000
/// plugin running on this thread: match
///
/// backtrace (plugin libraries are cache/loaded/<plugin>-<stamp>-<n>.so):
/// /path/to/lib.so(+0x1234)[0x7f...]
/// ...
/// ```
pub mod crash {
    pub const PREFIX: &str = "crash-";
    pub const SUFFIX: &str = ".txt";
    pub const TITLE: &str = "csrs crash report";
    pub const SIGNAL: &str = "signal:";
    pub const ADDRESS: &str = "address:";
    pub const PLUGIN: &str = "plugin running on this thread:";
    /// [`PLUGIN`]'s value when no plugin code was running.
    pub const NO_PLUGIN: &str = "none (the core, the game, or a plugin's own thread)";
    /// Where the core copies the plugin libraries it loads (in the instance folder).
    pub const LOADED: &str = "cache/loaded";
    pub const BACKTRACE: &str = "backtrace (plugin libraries are cache/loaded/<plugin>-<stamp>-<n>.so):";
    /// Added by the supervisor after the crash.
    pub const SYMBOLIZED: &str = "symbolized backtrace (function, then file:line; inlined calls indented):";

    pub fn file_name(unix: u64) -> String {
        format!("{PREFIX}{unix}{SUFFIX}")
    }

    /// The Unix time in a report's file name.
    pub fn time_of(name: &str) -> Option<u64> {
        name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?.parse().ok()
    }

    const SEEN_SUFFIX: &str = ".seen";

    /// The empty file the core writes next to report `unix` once it has told
    /// about it; it goes with its report.
    pub fn seen_name(unix: u64) -> String {
        format!("{PREFIX}{unix}{SEEN_SUFFIX}")
    }

    /// The Unix time in a [`seen_name`].
    pub fn seen_time_of(name: &str) -> Option<u64> {
        name.strip_prefix(PREFIX)?.strip_suffix(SEEN_SUFFIX)?.parse().ok()
    }

    /// What a report says.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Summary {
        pub signal: String,
        /// The plugin that was running ("" = none).
        pub plugin: String,
    }

    pub fn parse(text: &str) -> Summary {
        let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).unwrap_or("").to_string();
        let mut plugin = field(PLUGIN);
        // NO_PLUGIN, also as older cores worded it ("none (...)").
        if plugin.starts_with("none (") {
            plugin.clear();
        }
        Summary { signal: field(SIGNAL), plugin }
    }

    /// The frames of the backtrace: (library path, offset in it) for each
    /// `path(+0x1234)[...]` line.
    pub fn frames(text: &str) -> Vec<(&str, &str)> {
        text.lines()
            .skip_while(|l| !l.starts_with(BACKTRACE))
            .skip(1)
            .take_while(|l| !l.trim().is_empty())
            .filter_map(|l| {
                let (path, rest) = l.split_once("(+")?;
                Some((path, rest.split(')').next()?))
            })
            .collect()
    }

    /// Is a frame's library one of csrs's own (csrs.so or a loaded plugin)?
    pub fn ours(path: &str) -> bool {
        path.ends_with(&format!("/{}", super::package::LIBRARY.rsplit('/').next().unwrap_or_default())) || path.contains(&format!("/{LOADED}/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_files() {
        let i = Instance::new("/i");
        assert_eq!(i.plugin_store("m", Some(Path::new("/i/plugins/m"))), Path::new("/i/plugins/m/data/store.json"));
        assert_eq!(i.plugin_store("m", None), Path::new("/i/data/m/store.json"));
        assert_eq!(i.plugin_config("m", None), Path::new("/i/configs/plugins/m.toml"));
        assert_eq!(i.plugin_config("m", Some(Path::new("/p/m"))), Path::new("/p/m/config.toml"));
        assert_eq!(backup::store("m"), "m.store.json");
        assert_eq!(core_log::file_name("20240102"), "csrs-20240102.log");
    }

    #[test]
    fn package_paths() {
        let lib = package::library(Path::new("/pkg"));
        assert_eq!(lib, Path::new("/pkg/addons/csrs/bin/linuxsteamrt64/csrs.so"));
        assert_eq!(package::core_of_library(&lib), Some(Path::new("/pkg/addons/csrs")));
        assert_eq!(package::game_of_core(Path::new("/cs2/game/csgo/addons/csrs")), Some(Path::new("/cs2/game")));
        assert_eq!(package::mod_of_core(Path::new("/cs2/game/csgo/addons/csrs")), Some(PathBuf::from("/cs2/game/csgo")));
        assert!(package::CORE_IN_GAME.starts_with(&format!("{}/", package::MOD)));
        assert_eq!(Path::new(package::METAMOD_VDF).parent(), Some(Path::new(package::METAMOD)));
        assert_eq!(Instance::new("/i").loaded(), Path::new("/i/cache/loaded"));
    }

    #[test]
    fn crash_reports() {
        let text = format!(
            "{}\n\n{} SIGSEGV (invalid memory access)\n{} 0x0\n{} match\n\n{}\n/x/game/csgo/addons/csrs/bin/linuxsteamrt64/csrs.so(+0x10)[0x1]\n/lib/libc.so.6(+0x20)[0x2]\n/i/cache/loaded/match-1-0.so(+0x30)[0x3]\n\nloaded plugins:\n",
            crash::TITLE,
            crash::SIGNAL,
            crash::ADDRESS,
            crash::PLUGIN,
            crash::BACKTRACE
        );
        assert_eq!(crash::parse(&text), crash::Summary { signal: "SIGSEGV (invalid memory access)".into(), plugin: "match".into() });
        assert_eq!(crash::parse(&format!("{} {}\n", crash::PLUGIN, crash::NO_PLUGIN)).plugin, "");
        assert_eq!(crash::parse(&format!("{} nonesuch\n", crash::PLUGIN)).plugin, "nonesuch", "a plugin whose name starts with 'none'");
        let ours: Vec<&str> = crash::frames(&text).into_iter().filter(|(p, _)| crash::ours(p)).map(|(_, o)| o).collect();
        assert_eq!(ours, ["0x10", "0x30"]);
        assert_eq!(crash::time_of(&crash::file_name(17)), Some(17));
        assert_eq!(crash::time_of("crash-x.txt"), None);
        assert_eq!(crash::seen_time_of(&crash::seen_name(17)), Some(17));
        assert_eq!(crash::time_of(&crash::seen_name(17)), None, "a marker is not a report");
    }
}
