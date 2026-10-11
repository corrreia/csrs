//! Signatures against the game's binaries on disk ([`check`]), and the
//! preparation the supervisor runs before every launch ([`prepare`]).
//!
//! Each signature must match exactly once in the executable code of its
//! library: none means a CS2 update moved or changed the function (the feature
//! using it is off until the gamedata is fixed); more than one means the
//! pattern is too short and may hit the wrong function. Offsets (vtable
//! indices, struct offsets) can't be checked from the files; `cr_selftest` on a
//! running server checks those.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::feed::{self, Feed};
use crate::{GamedataFile, Library, Pattern, library_file};

/// Counting stops here: "3+" places is as bad as 3.
const LIMIT: usize = 3;

/// What our own pattern did on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Exactly once.
    Found,
    Missing,
    /// Matches this many places (3 means 3 or more).
    Ambiguous(usize),
    BadPattern(String),
    /// The library isn't in the game folder.
    NoLibrary,
}

/// Where the pattern to use comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    File,
    Feed,
    Missing,
}

/// One signature of one file.
#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub library: String,
    /// The pattern to use (the feed's when it was fixed from the feed).
    pub pattern: String,
    pub status: Status,
    pub source: Source,
    /// Why the feeds couldn't fix it (empty otherwise).
    pub feed_note: String,
    /// The feed it was fixed from (empty unless `source` is `Feed`).
    pub fixed_from: String,
}

/// One gamedata file's results.
#[derive(Clone, Debug, Default)]
pub struct FileResult {
    pub path: PathBuf,
    /// `core` for the core's `gamedata/gamedata.json`, else the plugin folder's name.
    pub label: String,
    /// The file couldn't be read.
    pub error: Option<String>,
    /// The file's own feeds (tried before the global one).
    pub feeds: Vec<String>,
    pub offsets: BTreeMap<String, i32>,
    pub entries: Vec<Entry>,
    /// Offsets where the feed differs: (name, ours, the feed's).
    pub offset_differences: Vec<(String, i32, i32)>,
}

/// The result of [`check`] (or the check part of [`prepare`]).
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub files: Vec<FileResult>,
    /// One line per file and per signature, for people.
    pub lines: Vec<String>,
    /// Signatures (and files) that can't be used.
    pub problems: usize,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.problems == 0
    }

    pub fn text(&self) -> String {
        let summary = if self.problems == 0 { "all signatures found exactly once".to_string() } else { format!("{} problem(s)", self.problems) };
        format!("{}\n\n{summary}", self.lines.join("\n"))
    }
}

/// The result of [`prepare`].
#[derive(Clone, Debug, Default)]
pub struct Prepared {
    pub build: String,
    pub feed: String,
    /// Feeds that were needed but couldn't be read: (url, why).
    pub feed_errors: Vec<(String, String)>,
    pub report: Report,
    /// Signatures found exactly once with our own pattern.
    pub found: usize,
    /// Signatures fixed from the feed.
    pub fixed: usize,
    /// Signatures still unusable (and unreadable files).
    pub missing: usize,
    /// Writing the prepared file failed.
    pub write_error: Option<String>,
}

impl Prepared {
    pub fn text(&self) -> String {
        let mut out = self.report.lines.join("\n");
        out.push_str(&format!("\n\n{} found, {} fixed from the feed, {} missing", self.found, self.fixed, self.missing));
        for (url, e) in &self.feed_errors {
            out.push_str(&format!("\nfeed {url}: couldn't be read: {e}"));
        }
        if let Some(e) = &self.write_error {
            out.push_str(&format!("\nprepared gamedata not written: {e}"));
        }
        out
    }
}

/// What [`prepare`] writes and the core reads at startup.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreparedFile {
    /// The CS2 build it was made for ([`crate::build_id`]).
    pub build: String,
    pub feed: String,
    /// Unix time.
    pub created: u64,
    /// By label (`core`, or a plugin's folder name).
    pub files: BTreeMap<String, PreparedGamedata>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreparedGamedata {
    pub path: String,
    pub signatures: BTreeMap<String, PreparedSignature>,
    /// name -> (ours, the feed's).
    pub offset_differences: BTreeMap<String, (i32, i32)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreparedSignature {
    pub library: String,
    pub pattern: String,
    pub source: Source,
    /// Why it is missing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// The feed a fix came from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
}

impl PreparedFile {
    pub fn load(path: &Path) -> Option<PreparedFile> {
        serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    /// The prepared file, only if it was made for `build`.
    pub fn for_build(path: &Path, build: &str) -> Option<PreparedFile> {
        Self::load(path).filter(|p| p.build == build)
    }
}

/// `core` for `.../gamedata/gamedata.json`, else the folder holding the file (the plugin).
fn label(path: &Path) -> String {
    let dir = path.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if dir == "gamedata" || dir.is_empty() { "core".into() } else { dir }
}

/// Opens each library once.
#[derive(Default)]
struct Libraries {
    open: HashMap<PathBuf, Result<Library, String>>,
}

impl Libraries {
    fn get(&mut self, path: &Path) -> &Result<Library, String> {
        self.open.entry(path.to_path_buf()).or_insert_with(|| Library::open(path))
    }
}

/// Counts every (library, pattern) job on all cores.
fn count_all(libs: &Libraries, jobs: &[(PathBuf, Pattern)]) -> Vec<usize> {
    let results: Vec<AtomicUsize> = jobs.iter().map(|_| AtomicUsize::new(0)).collect();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(jobs.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((path, pattern)) = jobs.get(i) else { break };
                    if let Some(Ok(lib)) = libs.open.get(path) {
                        results[i].store(lib.count(pattern, LIMIT), Ordering::Relaxed);
                    }
                }
            });
        }
    });
    results.into_iter().map(AtomicUsize::into_inner).collect()
}

/// Our own pattern of every signature of every file, on disk.
fn scan(game: &Path, files: &[PathBuf], libs: &mut Libraries) -> Vec<FileResult> {
    let mut results = Vec::new();
    let mut labels: HashMap<String, usize> = HashMap::new();
    // (file index, entry index) for each job.
    let mut jobs: Vec<(PathBuf, Pattern)> = Vec::new();
    let mut job_of: Vec<(usize, usize)> = Vec::new();
    for path in files {
        let mut label = label(path);
        let n = labels.entry(label.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            label = format!("{label}#{n}");
        }
        let mut r = FileResult { path: path.clone(), label, ..Default::default() };
        let file = match GamedataFile::load(path) {
            Ok(f) => f,
            Err(e) => {
                r.error = Some(e);
                results.push(r);
                continue;
            }
        };
        r.offsets = file.offsets;
        r.feeds = file.feeds;
        for (name, sig) in file.signatures {
            let mut status = Status::Missing;
            match (library_file(game, &sig.library), Pattern::parse(&sig.pattern)) {
                (None, _) => status = Status::NoLibrary,
                (_, Err(e)) => status = Status::BadPattern(e),
                (Some(lib), Ok(p)) => match libs.get(&lib) {
                    Err(e) => status = Status::BadPattern(e.clone()),
                    Ok(_) => {
                        job_of.push((results.len(), r.entries.len()));
                        jobs.push((lib, p));
                    }
                },
            }
            r.entries.push(Entry { name, library: sig.library, pattern: sig.pattern, status, source: Source::File, feed_note: String::new(), fixed_from: String::new() });
        }
        results.push(r);
    }
    for ((fi, ei), n) in job_of.into_iter().zip(count_all(libs, &jobs)) {
        results[fi].entries[ei].status = match n {
            0 => Status::Missing,
            1 => Status::Found,
            n => Status::Ambiguous(n),
        };
    }
    for r in &mut results {
        for e in &mut r.entries {
            if e.status != Status::Found {
                e.source = Source::Missing;
            }
        }
    }
    results
}

/// Takes same-named signatures from the feed at `url` where ours can't be
/// used (in the files `applies` picks), if the feed's pattern matches exactly
/// once on disk.
fn apply_feed(game: &Path, url: &str, feed: &Feed, results: &mut [FileResult], libs: &mut Libraries, applies: impl Fn(&FileResult) -> bool) {
    let mut jobs: Vec<(PathBuf, Pattern)> = Vec::new();
    let mut job_of: Vec<(usize, usize, String, String)> = Vec::new();
    for (fi, r) in results.iter_mut().enumerate() {
        if r.error.is_some() || !applies(r) {
            continue;
        }
        if r.offset_differences.is_empty() {
            r.offset_differences = feed.offset_differences(&r.offsets);
        }
        for (ei, e) in r.entries.iter_mut().enumerate() {
            if e.source != Source::Missing {
                continue;
            }
            let sig = match feed.signature(&e.name, &e.library) {
                Ok(s) => s,
                Err(why) => {
                    e.feed_note = why.into();
                    continue;
                }
            };
            let Some(lib) = library_file(game, &sig.library) else {
                e.feed_note = format!("the feed's library '{}' isn't in the game", sig.library);
                continue;
            };
            let Ok(p) = Pattern::parse(&sig.pattern) else {
                e.feed_note = "the feed's pattern can't be read".into();
                continue;
            };
            if libs.get(&lib).is_err() {
                e.feed_note = "the feed's library can't be read".into();
                continue;
            }
            job_of.push((fi, ei, sig.library, sig.pattern));
            jobs.push((lib, p));
        }
    }
    for ((fi, ei, library, pattern), n) in job_of.into_iter().zip(count_all(libs, &jobs)) {
        let e = &mut results[fi].entries[ei];
        match n {
            1 => {
                e.library = library;
                e.pattern = pattern;
                e.source = Source::Feed;
                e.fixed_from = url.to_string();
                e.feed_note.clear();
            }
            0 => e.feed_note = "the feed's pattern isn't in this game either".into(),
            _ => e.feed_note = "the feed's pattern matches several places".into(),
        }
    }
}

/// Report lines and the number of unusable signatures (and unreadable files).
fn describe(game: &Path, results: &[FileResult]) -> (Vec<String>, usize) {
    let mut lines = Vec::new();
    let mut problems = 0;
    for r in results {
        if let Some(e) = &r.error {
            lines.push(format!("{}: unreadable ({e})", r.path.display()));
            problems += 1;
            continue;
        }
        lines.push(format!("{}: {} signature(s), {} offset(s) (offsets: checked live by cr_selftest)", r.path.display(), r.entries.len(), r.offsets.len()));
        for e in &r.entries {
            let feed = if e.feed_note.is_empty() { String::new() } else { format!("; feed: {}", e.feed_note) };
            let line = match (&e.status, e.source) {
                (Status::Found, _) => format!("  ok       {}", e.name),
                (_, Source::Feed) => format!("  FIXED    {} ({}): ours no longer matches once; the pattern from {} matches exactly once", e.name, e.library, e.fixed_from),
                (Status::NoLibrary, _) => format!("  MISSING  {}: library '{}' not found in {}{feed}", e.name, e.library, game.display()),
                (Status::BadPattern(why), _) => format!("  BAD      {}: {why}{feed}", e.name),
                (Status::Missing, _) => format!("  MISSING  {} ({}): not found; the function changed or moved{feed}", e.name, e.library),
                (Status::Ambiguous(n), _) => {
                    let n = if *n >= LIMIT { "3+".to_string() } else { n.to_string() };
                    format!("  AMBIGUOUS {} ({}): matches {n} places; make the pattern longer{feed}", e.name, e.library)
                }
            };
            if e.source == Source::Missing {
                problems += 1;
            }
            lines.push(line);
        }
        for (n, ours, feed) in &r.offset_differences {
            lines.push(format!("  offset {n}: ours {ours}, the feed has {feed} (not applied: check, then fix the file)"));
        }
    }
    (lines, problems)
}

/// Checks every signature of `files` against the game folder `game` (the one
/// holding `bin/` and `csgo/`), without running it and without the feed.
pub fn check(game: &Path, files: &[PathBuf]) -> Report {
    let mut libs = Libraries::default();
    let files_result = scan(game, files, &mut libs);
    let (lines, problems) = describe(game, &files_result);
    Report { files: files_result, lines, problems }
}

/// Before launching the game: [`check`], then for signatures that can't be used,
/// the same-named entry from the file's own `feeds`, then from the feed at
/// `feed_url` ("" = never), if it matches exactly once on disk. Writes the
/// result to `cache` ([`PreparedFile`]) for the core, made for CS2 build `build`.
pub fn prepare(game: &Path, files: &[PathBuf], feed_url: &str, cache: &Path, build: &str) -> Prepared {
    prepare_with(game, files, feed_url, cache, build, feed::fetch)
}

fn prepare_with(game: &Path, files: &[PathBuf], feed_url: &str, cache: &Path, build: &str, fetch: impl Fn(&str) -> Result<Feed, String>) -> Prepared {
    let mut libs = Libraries::default();
    let mut results = scan(game, files, &mut libs);
    let missing = |r: &FileResult| r.entries.iter().any(|e| e.source == Source::Missing);
    // Each file's own feeds first (each fetched once), then the global one for all.
    let mut urls: Vec<String> = Vec::new();
    for r in results.iter().filter(|r| missing(r)) {
        for u in &r.feeds {
            if !u.is_empty() && !urls.contains(u) {
                urls.push(u.clone());
            }
        }
    }
    let mut feed_errors = Vec::new();
    for url in &urls {
        if !results.iter().any(|r| missing(r) && r.feeds.contains(url)) {
            continue;
        }
        match fetch(url) {
            Ok(feed) => apply_feed(game, url, &feed, &mut results, &mut libs, |r| r.feeds.contains(url)),
            Err(e) => feed_errors.push((url.clone(), e)),
        }
    }
    if !feed_url.is_empty() && results.iter().any(missing) {
        match fetch(feed_url) {
            Ok(feed) => apply_feed(game, feed_url, &feed, &mut results, &mut libs, |_| true),
            Err(e) => feed_errors.push((feed_url.to_string(), e)),
        }
    }
    let (lines, problems) = describe(game, &results);
    let count = |s: Source| results.iter().flat_map(|r| &r.entries).filter(|e| e.source == s).count();
    let (found, fixed) = (count(Source::File), count(Source::Feed));
    let file = PreparedFile {
        build: build.to_string(),
        feed: feed_url.to_string(),
        created: crate::unix_now(),
        files: results
            .iter()
            .filter(|r| r.error.is_none())
            .map(|r| {
                let signatures = r
                    .entries
                    .iter()
                    .map(|e| {
                        let detail = match (&e.status, e.source) {
                            (_, Source::File | Source::Feed) => String::new(),
                            (Status::NoLibrary, _) => format!("library '{}' not in the game", e.library),
                            (Status::BadPattern(why), _) => why.clone(),
                            (Status::Ambiguous(_), _) => "matches several places".into(),
                            _ => "not found".into(),
                        };
                        (e.name.clone(), PreparedSignature { library: e.library.clone(), pattern: e.pattern.clone(), source: e.source, detail, from: e.fixed_from.clone() })
                    })
                    .collect();
                let offset_differences = r.offset_differences.iter().map(|(n, a, b)| (n.clone(), (*a, *b))).collect();
                (r.label.clone(), PreparedGamedata { path: r.path.display().to_string(), signatures, offset_differences })
            })
            .collect(),
    };
    let write_error = write(cache, &file).err();
    Prepared { build: build.to_string(), feed: feed_url.to_string(), feed_errors, report: Report { files: results, lines, problems }, found, fixed, missing: problems, write_error }
}

/// Writes through a temporary file, so the core never reads half a file.
fn write(path: &Path, file: &PreparedFile) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elf::tests::elf;

    struct Game {
        root: PathBuf,
    }

    impl Game {
        fn new(name: &str) -> Game {
            let root = std::env::temp_dir().join(format!("csrs-gd-{name}-{}", std::process::id()));
            let lib = root.join("csgo/bin/linuxsteamrt64");
            std::fs::create_dir_all(&lib).unwrap();
            let mut code = vec![0x90u8; 16];
            code.extend([0x55, 0x48, 0x89, 0xe5, 0x41, 0x57]);
            code.extend([0x90u8; 8]);
            code.extend([0xaa, 0xbb, 0xaa, 0xbb]);
            // The same bytes in the data segment must not count: only code is scanned.
            std::fs::write(lib.join("libserver.so"), elf(&code, &[0x55, 0x48, 0x89, 0xe5, 0x41, 0x57])).unwrap();
            Game { root }
        }

        fn gamedata(&self, rel: &str, sigs: serde_json::Value) -> PathBuf {
            let f = self.root.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, serde_json::json!({"signatures": sigs, "offsets": {"X": {"linux": 1}}}).to_string()).unwrap();
            f
        }
    }

    impl Drop for Game {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn found_missing_ambiguous() {
        let g = Game::new("check");
        let f = g.gamedata(
            "gd.json",
            serde_json::json!({
                "Good": {"library": "server", "linux": "55 48 ? E5 41"},
                "Gone": {"library": "server", "linux": "55 48 89 E5 41 58"},
                "Twice": {"library": "server", "linux": "AA BB"},
                "NoLib": {"library": "nope", "linux": "90"},
            }),
        );
        let r = check(&g.root, &[f, g.root.join("missing.json")]);
        let text = r.text();
        assert!(text.contains("ok       Good"), "{text}");
        assert!(text.contains("MISSING  Gone"), "{text}");
        assert!(text.contains("AMBIGUOUS Twice (server): matches 2 places"), "{text}");
        assert!(text.contains("library 'nope' not found"), "{text}");
        assert!(text.contains("missing.json: unreadable"), "{text}");
        assert_eq!(r.problems, 4);
        assert!(!r.ok());
    }

    #[test]
    fn labels() {
        assert_eq!(label(Path::new("/x/addons/csrs/gamedata/gamedata.json")), "core");
        assert_eq!(label(Path::new("/x/plugins/inventory/gamedata.json")), "inventory");
    }

    #[test]
    fn prepare_without_a_feed_writes_what_it_found() {
        let g = Game::new("prepare");
        let core = g.gamedata("gamedata/gamedata.json", serde_json::json!({"Good": {"linux": "55 48 ? E5 41"}, "Gone": {"linux": "55 48 89 E5 41 58"}}));
        let plugin = g.gamedata("plugins/inv/gamedata.json", serde_json::json!({"Twice": {"linux": "AA BB"}}));
        let cache = g.root.join("cache").join(crate::PREPARED_FILE);
        let p = prepare(&g.root, &[core, plugin], "", &cache, "123");
        assert_eq!((p.found, p.fixed, p.missing), (1, 0, 2), "{}", p.text());
        assert!(p.write_error.is_none());
        let file = PreparedFile::for_build(&cache, "123").unwrap();
        assert!(PreparedFile::for_build(&cache, "124").is_none());
        let core = &file.files["core"].signatures;
        assert_eq!(core["Good"].source, Source::File);
        assert_eq!(core["Gone"].source, Source::Missing);
        assert_eq!(core["Gone"].detail, "not found");
        assert_eq!(file.files["inv"].signatures["Twice"].detail, "matches several places");
    }

    #[test]
    fn the_feed_fixes_only_what_matches_once() {
        let g = Game::new("feed");
        let f = g.gamedata(
            "gamedata/gamedata.json",
            serde_json::json!({"Gone": {"linux": "55 48 89 E5 41 58"}, "Twice": {"linux": "AA BB"}, "NotInFeed": {"linux": "01 02 03"}}),
        );
        let feed = Feed::parse(r#"{"Gone": {"signatures": {"library": "server", "linux": "55 48 89 E5 41 57"}}, "Twice": {"signatures": {"linux": "AA"}}, "X": {"offsets": {"linux": 2}}}"#).unwrap();
        let mut libs = Libraries::default();
        let mut results = scan(&g.root, &[f], &mut libs);
        apply_feed(&g.root, "F", &feed, &mut results, &mut libs, |_| true);
        let e = |n: &str| results[0].entries.iter().find(|e| e.name == n).unwrap().clone();
        assert_eq!(e("Gone").source, Source::Feed);
        assert_eq!(e("Gone").pattern, "55 48 89 E5 41 57");
        assert_eq!(e("Gone").fixed_from, "F");
        assert_eq!(e("Twice").source, Source::Missing);
        assert_eq!(e("Twice").feed_note, "the feed's pattern matches several places");
        assert_eq!(e("NotInFeed").feed_note, "not in the feed");
        assert_eq!(results[0].offset_differences, vec![("X".to_string(), 1, 2)]);
        let (lines, problems) = describe(&g.root, &results);
        assert_eq!(problems, 2);
        assert!(lines.iter().any(|l| l.starts_with("  FIXED    Gone")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("offset X: ours 1, the feed has 2")), "{lines:?}");
    }

    #[test]
    fn a_files_own_feed_comes_first_and_the_core_reads_where_from() {
        let g = Game::new("ownfeed");
        let gone = serde_json::json!({"Gone": {"linux": "55 48 89 E5 41 58"}});
        let core = g.gamedata("gamedata/gamedata.json", gone.clone());
        let plugin = g.root.join("plugins/inv/gamedata.json");
        std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
        std::fs::write(&plugin, serde_json::json!({"feeds": ["up", "down"], "signatures": gone}).to_string()).unwrap();
        let fetched = std::cell::RefCell::new(Vec::new());
        let fetch = |url: &str| -> Result<Feed, String> {
            fetched.borrow_mut().push(url.to_string());
            match url {
                "down" => Err("offline".into()),
                // Upstream's pattern; the global feed has one that matches nowhere.
                "up" => Feed::parse(r#"{"Gone": {"signatures": {"linux": "55 48 89 E5 41 57"}}}"#),
                _ => Feed::parse(r#"{"Gone": {"signatures": {"linux": "01 02 03"}}}"#),
            }
        };
        let cache = g.root.join("cache").join(crate::PREPARED_FILE);
        let p = prepare_with(&g.root, &[core, plugin], "global", &cache, "1", fetch);
        assert_eq!(*fetched.borrow(), ["up", "global"], "'down' isn't needed once 'up' fixed it");
        assert_eq!((p.fixed, p.missing), (1, 1), "{}", p.text());
        let file = PreparedFile::for_build(&cache, "1").unwrap();
        let inv = &file.files["inv"].signatures["Gone"];
        assert_eq!((inv.source, inv.from.as_str(), inv.pattern.as_str()), (Source::Feed, "up", "55 48 89 E5 41 57"));
        assert_eq!(file.files["core"].signatures["Gone"].source, Source::Missing, "the core's file doesn't list 'up'");
        assert!(p.text().contains("the pattern from up matches exactly once"), "{}", p.text());
    }
}
