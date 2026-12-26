//! Translations. Put one file per language in the plugin's `lang/` folder
//! (`plugins/<name>/lang/en.toml`, `pt.toml`, ...; `.json` also works):
//!
//! ```toml
//! welcome = "{green}Welcome{default}, {name}!"
//! ```
//!
//! `ctx.t(player, "welcome", &[("name", &player.name())])` picks the player's
//! game language (`cl_language`), falling back to English, then to the SDK's
//! own texts ([`builtin`]: the guns menu, round types, what actions say), then
//! the key.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Table = HashMap<String, String>;

/// A `lang/` folder: the languages it has files for, and their parsed files
/// (None: unreadable) once read.
#[derive(Default)]
struct Folder {
    languages: HashSet<String>,
    tables: HashMap<String, Option<Arc<Table>>>,
}

/// `lang/` folders, each read once. Shared, never copied: lookups happen for
/// every key of every action each time a menu is drawn. Only the folder's own
/// files are kept: a language players ask for that has none adds nothing.
static CACHE: Mutex<Option<HashMap<PathBuf, Folder>>> = Mutex::new(None);

pub use csrs_abi::lang::{DEFAULT_LANGUAGE, is_language_name, language_code};

/// The extensions of translation files; a language with both reads the first.
pub(crate) const FILE_EXTENSIONS: [&str; 2] = ["toml", "json"];

/// The translation file of language `name` in `dir`, if there is one (only
/// for a language's name: a player's `cl_language` is no path).
pub(crate) fn lang_file(dir: &Path, name: &str) -> Option<PathBuf> {
    if !is_language_name(name) {
        return None;
    }
    FILE_EXTENSIONS.iter().map(|ext| dir.join(format!("{name}.{ext}"))).find(|p| p.is_file())
}

/// The languages `dir` has a translation file for.
fn languages_in(dir: &Path) -> HashSet<String> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    files
        .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| FILE_EXTENSIONS.contains(&x)))
        .filter_map(|p| p.file_stem().and_then(|n| n.to_str()).map(str::to_string))
        .filter(|n| is_language_name(n))
        .collect()
}

/// A translation file's texts (TOML, or JSON by its extension).
pub(crate) fn parse_file<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    match path.extension().and_then(|x| x.to_str()) {
        Some("json") => serde_json::from_str(&text).map_err(|e| e.to_string()),
        _ => toml::from_str(&text).map_err(|e| e.to_string()),
    }
}

fn load(dir: &Path, name: &str) -> Option<Table> {
    let path = lang_file(dir, name)?;
    let parsed = parse_file(&path);
    if parsed.is_err() {
        crate::__log(csrs_abi::LOG_WARN, &format!("could not parse {}", path.display()));
    }
    parsed.ok()
}

fn table(lang_dir: &Path, name: &str) -> Option<Arc<Table>> {
    if !is_language_name(name) {
        return None;
    }
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    let folders = cache.get_or_insert_with(HashMap::new);
    let folder = folders.entry(lang_dir.to_path_buf()).or_insert_with(|| Folder { languages: languages_in(lang_dir), tables: HashMap::new() });
    if !folder.languages.contains(name) {
        return None;
    }
    folder.tables.entry(name.to_string()).or_insert_with(|| load(lang_dir, name).map(Arc::new)).clone()
}

/// Reads every language of a `lang/` folder, when the plugin loads: the first
/// player to need one doesn't wait for the disk on the game thread.
pub(crate) fn preload(lang_dir: &Path) {
    for name in languages_in(lang_dir) {
        table(lang_dir, &name);
    }
    builtin_tables();
}

/// The tables to search for a language, most specific first, English last.
fn tables(lang_dir: &Path, language: &str) -> Vec<Arc<Table>> {
    csrs_abi::lang::fallbacks(language).into_iter().filter_map(|n| table(lang_dir, n)).collect()
}

/// The SDK's own texts by language code (`lang/` next to this file), on top
/// of the words the core says too (`csrs_abi::lang::SHARED`).
const BUILTIN: [(&str, &str); 2] = [("en", include_str!("lang/en.toml")), ("pt", include_str!("lang/pt.toml"))];

fn builtin_tables() -> &'static [(&'static str, Table)] {
    static TABLES: std::sync::OnceLock<Vec<(&'static str, Table)>> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        BUILTIN
            .iter()
            .map(|(code, text)| {
                let shared = csrs_abi::lang::SHARED.iter().find(|(c, _)| c == code).map_or("", |(_, t)| t);
                let mut table: Table = toml::from_str(shared).expect("the shared lang files parse");
                table.extend(toml::from_str::<Table>(text).expect("the SDK's lang files parse"));
                (*code, table)
            })
            .collect()
    })
}

/// The SDK's own tables for a language, most specific first, English last.
fn builtin_chain(language: &str) -> Vec<&'static Table> {
    csrs_abi::lang::fallbacks(language).into_iter().filter_map(|n| builtin_tables().iter().find(|(c, _)| *c == n).map(|(_, t)| t)).collect()
}

/// The SDK's own text for `key` in a language (a plugin's lang files come first: see [`lookup`]).
pub fn builtin(language: &str, key: &str) -> Option<String> {
    builtin_chain(language).into_iter().find_map(|t| t.get(key).cloned())
}

/// Every key of the SDK's own texts (the same in every language).
pub fn builtin_keys() -> impl Iterator<Item = &'static str> {
    builtin_tables()[0].1.keys().map(String::as_str)
}

/// The language `reader` reads (their `cl_language`), English for the console,
/// when the game hasn't said, or when it isn't a language's name.
pub(crate) fn language_of(reader: Option<crate::Player>) -> String {
    reader.map(|p| p.language()).filter(|l| is_language_name(l)).unwrap_or_else(|| DEFAULT_LANGUAGE.into())
}

/// The SDK's own text `key` in a language with `args` filled in (the key
/// itself if the SDK has no such text).
pub(crate) fn builtin_text(language: &str, key: &str, args: &[(&str, &str)]) -> String {
    format(&builtin(language, key).unwrap_or_else(|| key.to_string()), args)
}

/// The `lang/` folder of a plugin's folder.
pub(crate) fn lang_dir(plugin_dir: &Path) -> std::path::PathBuf {
    plugin_dir.join(csrs_abi::manifest::folder::LANG)
}

/// Drops cached files so edited translations are picked up.
pub fn reload() {
    *CACHE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Looks up `key` for a language (`cl_language` value or ISO code): the
/// plugin's files in `lang_dir`, then the SDK's own texts.
pub fn lookup(lang_dir: &Path, language: &str, key: &str) -> Option<String> {
    Lookup::new(lang_dir, language).get(key)
}

/// A language's tables resolved once, for looking up many keys.
pub struct Lookup {
    plugin: Vec<Arc<Table>>,
    builtin: Vec<&'static Table>,
}

impl Lookup {
    pub fn new(lang_dir: &Path, language: &str) -> Self {
        Lookup { plugin: tables(lang_dir, language), builtin: builtin_chain(language) }
    }
    pub fn get(&self, key: &str) -> Option<String> {
        self.plugin.iter().find_map(|t| t.get(key).cloned()).or_else(|| self.builtin.iter().find_map(|t| t.get(key).cloned()))
    }
    /// True if the plugin has no translation files at all.
    pub fn is_empty(&self) -> bool {
        self.plugin.is_empty()
    }
}

pub use csrs_abi::lang::fill as format;

#[cfg(test)]
mod tests {
    /// A language falls back to its base language, then to English.
    #[test]
    fn builtin_texts() {
        let (pt, en) = (super::builtin("portuguese", "guns_title"), super::builtin("english", "guns_title"));
        assert!(pt.is_some() && en.is_some() && pt != en, "{pt:?} {en:?}");
        assert_eq!(super::builtin("brazilian", "guns_title"), pt, "pt-br: Portuguese");
        assert_eq!(super::builtin("german", "guns_title"), en, "English otherwise");
        assert_eq!(super::builtin("english", "no_such_text"), None);
        let empty = std::env::temp_dir().join("csrs-i18n-no-such-dir");
        assert_eq!(super::lookup(&empty, "portuguese", "round_pistol"), super::builtin("portuguese", "round_pistol"), "the SDK's texts back a plugin's");
        assert!(super::Lookup::new(&empty, "english").is_empty(), "the SDK's texts aren't the plugin's files");
    }

    #[test]
    fn builtin_texts_filled_in() {
        assert_eq!(super::language_of(None), super::DEFAULT_LANGUAGE, "the console reads English");
        let pt = super::builtin_text("portuguese", "args_missing", &[("what", "n")]);
        assert!(!pt.contains("{what}") && pt != super::builtin_text("english", "args_missing", &[("what", "n")]), "{pt}");
        assert_eq!(super::builtin_text("", "args_missing", &[("what", "n")]), super::builtin_text("english", "args_missing", &[("what", "n")]), "no language: English");
        assert_eq!(super::builtin_text("english", "no_such_text", &[]), "no_such_text");
    }

    /// A player's `cl_language` names a language, never a file elsewhere, and
    /// languages the plugin has no file for keep nothing in memory.
    #[test]
    fn languages_are_names_not_paths() {
        let root = std::env::temp_dir().join(format!("csrs-i18n-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let lang = root.join("plugin/lang");
        std::fs::create_dir_all(&lang).unwrap();
        std::fs::create_dir_all(root.join("plugin/data")).unwrap();
        std::fs::write(lang.join("en.toml"), "greet = \"EN-TEXT\"\n").unwrap();
        std::fs::write(lang.join("pt.toml"), "greet = \"PT-TEXT\"\n").unwrap();
        std::fs::write(root.join("plugin/data/store.json"), r#"{"greet": "6869"}"#).unwrap();
        std::fs::write(root.join("outside.toml"), "greet = \"OUTSIDE\"\n").unwrap();
        let greet = |language: &str| super::lookup(&lang, language, "greet");

        assert_eq!(greet("portuguese").as_deref(), Some("PT-TEXT"));
        assert_eq!(greet("../data/store").as_deref(), Some("EN-TEXT"), "not the plugin's store");
        let outside = root.join("outside").display().to_string();
        assert_eq!(greet(&outside).as_deref(), Some("EN-TEXT"), "not a file anywhere");

        let kept = || {
            let cache = super::CACHE.lock().unwrap();
            let folder = &cache.as_ref().unwrap()[&lang];
            (folder.languages.len(), folder.tables.len())
        };
        let before = kept();
        assert_eq!(before, (2, 2), "en and pt, read");
        for i in 0..64 {
            greet(&format!("zz{i}"));
            greet(&format!("../data/{}store", "./".repeat(i)));
        }
        assert_eq!(kept(), before, "nothing new kept");
        assert!(super::is_language_name("pt-br") && super::is_language_name("schinese"));
        assert!(!super::is_language_name("../x") && !super::is_language_name("/x") && !super::is_language_name("") && !super::is_language_name(&"a".repeat(33)));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Every language is read when the plugin loads, not when a player first needs it.
    #[test]
    fn languages_are_read_ahead() {
        let lang = std::env::temp_dir().join(format!("csrs-i18n-ahead-{}", std::process::id())).join("lang");
        std::fs::create_dir_all(&lang).unwrap();
        std::fs::write(lang.join("en.toml"), "greet = \"EN-TEXT\"\n").unwrap();
        std::fs::write(lang.join("pt.toml"), "greet = \"PT-TEXT\"\n").unwrap();
        super::preload(&lang);
        std::fs::remove_dir_all(lang.parent().unwrap()).unwrap();
        assert_eq!(super::lookup(&lang, "portuguese", "greet").as_deref(), Some("PT-TEXT"));
        assert_eq!(super::lookup(&lang, "english", "greet").as_deref(), Some("EN-TEXT"));
    }

    /// The SDK's own texts have the same keys and placeholders in every language.
    #[test]
    fn builtin_languages_agree() {
        let tables = super::builtin_tables();
        let holes = |s| -> std::collections::BTreeSet<&str> { csrs_abi::lang::placeholders(s).into_iter().collect() };
        let (en, rest) = tables.split_first().unwrap();
        for (code, t) in rest {
            let mut a: Vec<&String> = en.1.keys().collect();
            let mut b: Vec<&String> = t.keys().collect();
            a.sort();
            b.sort();
            assert_eq!(a, b, "{code}: other keys than en");
            for (k, v) in &en.1 {
                assert_eq!(holes(v), holes(&t[k]), "{code}: placeholders differ for {k}");
            }
        }
    }
}
