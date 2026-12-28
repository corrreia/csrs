//! Per-map files: data the admins make in game for each map (spawn points,
//! zones, scenarios), kept as `<folder>/<map>.toml` in the plugin's data
//! folder, and the files a plugin ships for maps it knows (the same name in
//! the plugin's own folder: "bundled").
//!
//! - [`file_name`], [`load_as`], [`to_toml`], [`save`], [`save_in_background`],
//!   [`delete`]: one map's file. Every save of a file goes through one queue,
//!   so the newest save wins even when an older one is still being written, and
//!   a value that can't be serialised is an error: the file on disk stays.
//! - [`MapData`]: a map's data from the admins' file, or the bundled one when
//!   there is none, cached in `ctx.kv()` and read again when either file
//!   changes on disk ([`Loaded`] says which one it came from).
//!
//! ```ignore
//! use csrs::mapfile::MapData;
//!
//! const SCENARIOS: MapData = MapData::new("scenarios", "scenarios_cache")
//!     .note("The plugin ships scenarios for this map; this file replaces them.\nDelete it (or !exreset) to use them again.");
//!
//! let loaded = SCENARIOS.get::<MapScenarios>(ctx);   // map start, an action...
//! SCENARIOS.save(ctx, &edited, "Scenarios, made in game")?;
//! SCENARIOS.reset::<MapScenarios>(ctx)?;            // back to the bundled file
//! ```

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::Ctx;
use crate::files::Files;

/// `<folder>/<safe map>.toml`, relative to the plugin's data folder (folder
/// "" = the data folder itself).
pub fn file_name(folder: &str, map: &str) -> String {
    let folder = folder.trim_matches('/');
    let map = crate::maps::safe_name(map);
    if folder.is_empty() { format!("{map}.toml") } else { format!("{folder}/{map}.toml") }
}

/// A map file's text as a value (`T::default()` when there is no file yet).
/// The error says what is wrong with a broken file; leave that file alone
/// (don't save over it) so the admin's work isn't lost. A small read: fine on
/// the game thread on map start or from an admin action, not per tick.
pub fn load_as<T: MapFile>(files: &Files, folder: &str, map: &str) -> Result<T, String> {
    let name = file_name(folder, map);
    match files.read_string(&name) {
        Ok(None) => Ok(T::default()),
        Ok(Some(text)) => T::from_toml(&text, map).map_err(|e| format!("{name}: {e}")),
        Err(e) => Err(e.message().to_string()),
    }
}

/// The TOML text of `value`, `header` as `#` comment lines at the top.
pub fn to_toml<T: Serialize + ?Sized>(value: &T, header: &str) -> Result<String, String> {
    let mut out: String = header.lines().map(|l| format!("# {l}\n")).collect();
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&toml::to_string(value).map_err(|e| e.to_string())?);
    Ok(out)
}

/// Writes `value` as `map`'s file now, atomically. Blocks on the disk: fine
/// for a small file from an admin action; bigger data goes through
/// [`save_in_background`].
pub fn save<T: Serialize + ?Sized>(files: &Files, folder: &str, map: &str, value: &T, header: &str) -> Result<(), String> {
    let name = file_name(folder, map);
    let text = to_toml(value, header)?;
    let key = queue_key(files, &name)?;
    let seq = begin_write(&key);
    write_if_latest(&key, seq, || files.write(&name, text.as_bytes())).unwrap_or(Ok(())).map_err(|e| e.message().to_string())
}

/// Like [`save`], but only the serialising happens now: the file is written
/// on a background thread. A failed write is posted to
/// `#[handler] fn <report>(ctx, why: String)` (`"<file>: <error>"`).
pub fn save_in_background<T: Serialize + ?Sized>(ctx: &Ctx, folder: &str, map: &str, value: &T, header: &str, report: &str) -> Result<(), String> {
    let name = file_name(folder, map);
    let text = to_toml(value, header)?;
    let files = ctx.files();
    let key = queue_key(&files, &name)?;
    let seq = begin_write(&key);
    let queued = Queued::new(&key);
    let poster = ctx.poster();
    let report = report.to_string();
    ctx.spawn(move || {
        let _queued = queued;
        if let Some(Err(e)) = write_if_latest(&key, seq, || files.write(&name, text.as_bytes())) {
            // Posting a String only fails to encode it, which it can't.
            poster.post(&report, &e.message().to_string()).ok();
        }
    });
    Ok(())
}

/// Deletes `map`'s file (after any save of it still being written). True if there was one.
pub fn delete(files: &Files, folder: &str, map: &str) -> Result<bool, String> {
    let name = file_name(folder, map);
    let key = queue_key(files, &name)?;
    let seq = begin_write(&key);
    write_if_latest(&key, seq, || files.remove(&name)).unwrap_or(Ok(false)).map_err(|e| e.message().to_string())
}

fn queue_key(files: &Files, name: &str) -> Result<String, String> {
    files.path(name).map(|p| p.display().to_string()).map_err(|e| e.message().to_string())
}

/// Number of the newest save of each file (by full path).
static LATEST: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());
/// Held while a save writes, so two never overlap.
static WRITING: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(0);

/// How many background saves of each file (by full path) haven't finished.
static QUEUED: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());

/// One background save of a file, from its registration until its thread is
/// done with it (written, skipped for a newer one, or never run).
struct Queued(String);

impl Queued {
    fn new(key: &str) -> Queued {
        *QUEUED.lock().unwrap_or_else(|p| p.into_inner()).entry(key.to_string()).or_insert(0) += 1;
        Queued(key.to_string())
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        let mut queued = QUEUED.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = queued.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                queued.remove(&self.0);
            }
        }
    }
}

/// True while a background save of `key` hasn't finished.
fn save_queued(key: &str) -> bool {
    QUEUED.lock().unwrap_or_else(|p| p.into_inner()).contains_key(key)
}

/// Registers a save of `key` (on the game thread: a short lock, no disk).
fn begin_write(key: &str) -> u64 {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    LATEST.lock().unwrap_or_else(|p| p.into_inner()).insert(key.to_string(), seq);
    seq
}

/// Runs `write` unless a newer save of `key` was registered (None then).
fn write_if_latest<R>(key: &str, seq: u64, write: impl FnOnce() -> R) -> Option<R> {
    let _writing = WRITING.lock().unwrap_or_else(|p| p.into_inner());
    let latest = LATEST.lock().unwrap_or_else(|p| p.into_inner()).get(key).copied();
    (latest == Some(seq)).then(write)
}

/// A value kept in a per-map file. The default reading is plain TOML; types
/// that fix things up after reading (ids, the map name) say how.
pub trait MapFile: DeserializeOwned + Default {
    /// Reads a file's text for `map`.
    fn from_toml(text: &str, map: &str) -> Result<Self, String> {
        let _ = map;
        toml::from_str(text).map_err(|e| e.message().to_string())
    }
}

// ---------------------------------------------------------------------------
// Admin files over bundled ones
// ---------------------------------------------------------------------------

/// Which file a map's data came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Source {
    /// Neither the data folder nor the plugin has a file for this map.
    #[default]
    None,
    /// The plugin's own file, shipped with it.
    Bundled,
    /// The data folder's file: made or changed on this server. It wins over
    /// the bundled one, even when it is empty.
    Edited,
}

/// Modified time and size of the admins' and the bundled file as they were read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamps {
    data: Option<(u64, u64)>,
    bundled: Option<(u64, u64)>,
}

fn stamp_of(path: Option<std::path::PathBuf>) -> Option<(u64, u64)> {
    path.and_then(|p| csrs_util::fs::stamp(&p)).map(|s| (s.modified_ns as u64, s.len))
}

/// The current map's data as last read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Loaded<T> {
    pub map: String,
    pub data: T,
    /// Why the file couldn't be read (it is then never saved over; tell admins).
    pub error: Option<String>,
    pub source: Source,
    /// The plugin ships a file for this map ([`MapData::reset`] goes back to it).
    pub has_bundled: bool,
    /// The files it was read from, as they were then: a change on disk (a
    /// hand edit, bundled files added by an update) is read again.
    pub stamps: Stamps,
}

/// One kind of per-map data: the admins' `<folder>/<map>.toml` in the data
/// folder over the plugin's bundled `<bundled>/<map>.toml`, cached in kv
/// under `cache_key` (it survives hot reloads).
#[derive(Debug, Clone, Copy)]
pub struct MapData<'a> {
    pub folder: &'a str,
    /// The bundled files' folder inside the plugin's folder (usually `folder`).
    pub bundled: &'a str,
    pub cache_key: &'a str,
    /// Added to the header of an admin file that replaces a bundled one
    /// (where the bundled data came from, how to go back to it).
    pub bundled_note: &'a str,
}

impl<'a> MapData<'a> {
    pub const fn new(folder: &'a str, cache_key: &'a str) -> MapData<'a> {
        MapData { folder, bundled: folder, cache_key, bundled_note: "" }
    }

    /// The bundled files are in another folder of the plugin.
    pub const fn bundled_in(mut self, folder: &'a str) -> MapData<'a> {
        self.bundled = folder;
        self
    }

    /// See [`MapData::bundled_note`].
    pub const fn note(mut self, note: &'a str) -> MapData<'a> {
        self.bundled_note = note;
        self
    }

    fn stamps(&self, ctx: &Ctx, map: &str) -> Stamps {
        Stamps { data: stamp_of(ctx.files().path(&file_name(self.folder, map)).ok()), bundled: stamp_of(Some(ctx.plugin_dir().join(file_name(self.bundled, map)))) }
    }

    /// The current map's data: from the cache while it is for this map and
    /// its files haven't changed (two file stats), else read now. While a
    /// background save of the file is still being written the cache is the
    /// newest data: the disk may hold an older save that has just landed.
    pub fn get<T: MapFile + Serialize + Clone>(&self, ctx: &Ctx) -> Loaded<T> {
        let map = ctx.map_name();
        let saving = || queue_key(&ctx.files(), &file_name(self.folder, &map)).is_ok_and(|key| save_queued(&key));
        match ctx.kv().get::<Loaded<T>>(self.cache_key) {
            Some(l) if l.map == map && (saving() || l.stamps == self.stamps(ctx, &map)) => l,
            _ => self.reload(ctx),
        }
    }

    /// Reads the current map's data now: the admins' file, or if there is
    /// none the bundled one.
    pub fn reload<T: MapFile + Serialize + Clone>(&self, ctx: &Ctx) -> Loaded<T> {
        let map = ctx.map_name();
        let stamps = self.stamps(ctx, &map);
        let bundled = self.bundled_for(ctx, &map);
        let has_bundled = matches!(bundled, Ok(Some(_)));
        let read = if self.edited(ctx, &map) {
            load_as::<T>(&ctx.files(), self.folder, &map).map(|d| (d, Source::Edited))
        } else {
            bundled.map(|b| b.map_or_else(|| (T::default(), Source::None), |d| (d, Source::Bundled)))
        };
        let l = match read {
            Ok((data, source)) => Loaded { map, data, error: None, source, has_bundled, stamps },
            Err(e) => {
                crate::warn!("{e}");
                Loaded { map, data: T::default(), error: Some(e), source: Source::None, has_bundled, stamps }
            }
        };
        self.cache(ctx, &l);
        l
    }

    fn cache<T: Serialize>(&self, ctx: &Ctx, l: &Loaded<T>) {
        if let Err(e) = ctx.kv().set(self.cache_key, l) {
            crate::warn!("{}: not cached: {}", self.folder, e.message());
        }
    }

    /// Forgets the cache: the next [`MapData::get`] reads the files.
    pub fn forget(&self, ctx: &Ctx) {
        ctx.kv().remove(self.cache_key);
    }

    /// The bundled data for `map` in a plugin folder, None if it ships none.
    pub fn bundled_from<T: MapFile>(&self, plugin_dir: &std::path::Path, map: &str) -> Result<Option<T>, String> {
        let name = file_name(self.bundled, map);
        match std::fs::read_to_string(plugin_dir.join(&name)) {
            Ok(text) => T::from_toml(&text, map).map(Some).map_err(|e| format!("{name} (bundled): {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{name} (bundled): {e}")),
        }
    }

    /// The maps a plugin folder ships a file for, sorted.
    pub fn bundled_maps(&self, plugin_dir: &std::path::Path) -> Result<Vec<String>, String> {
        let dir = plugin_dir.join(self.bundled);
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut maps: Vec<String> = entries.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".toml").map(str::to_string)).collect();
        maps.sort();
        Ok(maps)
    }

    /// This plugin's bundled data for `map`, None if it ships none.
    pub fn bundled_for<T: MapFile>(&self, ctx: &Ctx, map: &str) -> Result<Option<T>, String> {
        self.bundled_from(&ctx.plugin_dir(), map)
    }

    /// Whether the data folder has a file for `map` (an admin's, even an empty one).
    pub fn edited(&self, ctx: &Ctx, map: &str) -> bool {
        ctx.files().exists(&file_name(self.folder, map))
    }

    /// Whether there is data for `map`: an admin's file or a bundled one.
    pub fn has(&self, ctx: &Ctx, map: &str) -> bool {
        self.edited(ctx, map) || ctx.plugin_dir().join(file_name(self.bundled, map)).is_file()
    }

    /// The header of the admins' file: `header`, and the bundled note when it replaces one.
    fn header(&self, has_bundled: bool, header: &str) -> String {
        match (has_bundled && !self.bundled_note.is_empty(), header.is_empty()) {
            (false, _) => header.to_string(),
            (true, true) => self.bundled_note.to_string(),
            (true, false) => format!("{header}\n{}", self.bundled_note),
        }
    }

    /// Writes `data` as the current map's admin file now (also when it is
    /// empty: a map whose bundled data was all deleted stays without it) and
    /// caches it. Refused while the file on disk can't be read.
    pub fn save<T: MapFile + Serialize + Clone>(&self, ctx: &Ctx, data: &T, header: &str) -> Result<(), String> {
        let l = self.get::<T>(ctx);
        if let Some(e) = l.error {
            return Err(e);
        }
        save(&ctx.files(), self.folder, &l.map, data, &self.header(l.has_bundled, header))?;
        let stamps = self.stamps(ctx, &l.map);
        self.cache(ctx, &Loaded { map: l.map, data: data.clone(), error: None, source: Source::Edited, has_bundled: l.has_bundled, stamps });
        Ok(())
    }

    /// Like [`MapData::save`], with the file written on a background thread
    /// (see [`save_in_background`]; failures go to `#[handler] fn <report>`).
    pub fn save_in_background<T: MapFile + Serialize + Clone>(&self, ctx: &Ctx, data: &T, header: &str, report: &str) -> Result<(), String> {
        let l = self.get::<T>(ctx);
        if let Some(e) = l.error {
            return Err(e);
        }
        save_in_background(ctx, self.folder, &l.map, data, &self.header(l.has_bundled, header), report)?;
        // The stamps of the files before the write: once it lands, the next
        // lookup reads the new file (the same data) once.
        self.cache(ctx, &Loaded { map: l.map, data: data.clone(), error: None, source: Source::Edited, has_bundled: l.has_bundled, stamps: l.stamps });
        Ok(())
    }

    /// Deletes the current map's admin file (back to the bundled data, or none). True if there was one.
    pub fn delete(&self, ctx: &Ctx) -> Result<bool, String> {
        let removed = delete(&ctx.files(), self.folder, &ctx.map_name())?;
        self.forget(ctx);
        Ok(removed)
    }

    /// Goes back to the bundled data of the current map: deletes the admins'
    /// file and reads the bundled one. None (and nothing deleted) if the
    /// plugin ships none for this map.
    pub fn reset<T: MapFile + Serialize + Clone>(&self, ctx: &Ctx) -> Result<Option<Loaded<T>>, String> {
        if self.bundled_for::<T>(ctx, &ctx.map_name())?.is_none() {
            return Ok(None);
        }
        self.delete(ctx)?;
        Ok(Some(self.reload(ctx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_file_names() {
        assert_eq!(file_name("spawns", "de_dust2"), "spawns/de_dust2.toml");
        assert_eq!(file_name("/spawns/", "workshop/123/De_X"), "spawns/de_x.toml");
        assert_eq!(file_name("", "de_dust2"), "de_dust2.toml");
        assert_eq!(file_name("s", ".."), "s/__.toml");
    }

    #[derive(Serialize)]
    struct Unwritable {
        // A map with non-text keys can't be TOML.
        bad: std::collections::HashMap<(u8, u8), u8>,
    }

    /// A value that can't be serialised never replaces the file with its header.
    #[test]
    fn unserialisable_values_leave_the_file() {
        let dir = std::env::temp_dir().join(format!("csrs-mapfile-{}", std::process::id()));
        let files = Files::new(dir.clone());
        files.write("zones/de_x.toml", "kept = true\n").unwrap();
        let bad = Unwritable { bad: [((1, 2), 3)].into_iter().collect() };
        assert!(save(&files, "zones", "de_x", &bad, "header").is_err());
        assert_eq!(files.read_string("zones/de_x.toml").unwrap().as_deref(), Some("kept = true\n"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn bundled_maps_are_the_toml_files() {
        let dir = std::env::temp_dir().join(format!("csrs-mapfile-bundled-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("spawns")).unwrap();
        for name in ["de_mirage.toml", "de_dust2.toml", "SOURCES.md"] {
            std::fs::write(dir.join("spawns").join(name), "").unwrap();
        }
        let data = MapData::new("edited", "cache").bundled_in("spawns");
        assert_eq!(data.bundled_maps(&dir).unwrap(), ["de_dust2", "de_mirage"]);
        assert!(MapData::new("none", "cache").bundled_maps(&dir).is_err(), "no folder: an error");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Saves on background threads against the fake server.
#[cfg(all(test, feature = "testing"))]
mod background {
    use super::*;
    use crate::testing::TestServer;

    #[derive(Serialize, Deserialize, Default, Clone)]
    struct Count {
        n: u32,
    }

    impl MapFile for Count {}

    /// An older save landing on disk while a newer one is still queued
    /// doesn't bring the older data back.
    #[test]
    fn the_cache_wins_while_a_save_is_queued() {
        const COUNTS: MapData = MapData::new("queued", "queued_cache");
        let t = TestServer::start();
        let writing = WRITING.lock().unwrap_or_else(|p| p.into_inner());
        t.run(|ctx| {
            COUNTS.save_in_background(ctx, &Count { n: 2 }, "", "save_failed").unwrap();
            // What an older save's thread would have written just now.
            ctx.files().write(&file_name("queued", &ctx.map_name()), b"n = 1\n").unwrap();
            assert_eq!(COUNTS.get::<Count>(ctx).data.n, 2, "the save is still queued");
        });
        drop(writing);
        t.wait_for_jobs();
        t.run(|ctx| {
            assert_eq!(COUNTS.get::<Count>(ctx).data.n, 2, "written");
            ctx.files().write(&file_name("queued", &ctx.map_name()), b"n = 300\n").unwrap();
            assert_eq!(COUNTS.get::<Count>(ctx).data.n, 300, "an edit by hand is read again");
        });
    }

    fn on_disk(t: &TestServer) -> Option<u32> {
        let text = t.run(|ctx| ctx.files().read_string(&file_name("counts", "de_x")).unwrap())?;
        Some(toml::from_str::<Count>(&text).unwrap().n)
    }

    /// Whatever order the writer threads run in, the newest save is what
    /// stays on disk, and a delete wins over saves still being written.
    #[test]
    fn the_newest_save_lands_and_a_delete_wins() {
        let t = TestServer::start();
        for round in 0..20 {
            t.run(|ctx| {
                for n in 0..5 {
                    save_in_background(ctx, "counts", "de_x", &Count { n: round * 10 + n }, "", "save_failed").unwrap();
                }
            });
            t.wait_for_jobs();
            assert_eq!(on_disk(&t), Some(round * 10 + 4), "round {round}");
            t.run(|ctx| {
                save_in_background(ctx, "counts", "de_x", &Count { n: 999 }, "", "save_failed").unwrap();
                delete(&ctx.files(), "counts", "de_x").unwrap();
            });
            t.wait_for_jobs();
            assert_eq!(on_disk(&t), None, "round {round}: deleted");
        }
        assert!(!t.logs().iter().any(|l| l.contains("save_failed")), "{:?}", t.logs());
    }
}
