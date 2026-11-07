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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Table = HashMap<String, String>;

/// Parsed files by `<lang dir>|<name>` (None: no such file). Shared, never copied:
/// lookups happen for every key of every action each time a menu is drawn.
static CACHE: Mutex<Option<HashMap<String, Option<Arc<Table>>>>> = Mutex::new(None);

pub use csrs_abi::lang::{DEFAULT_LANGUAGE, language_code};

/// The extensions of translation files; a language with both reads the first.
pub(crate) const FILE_EXTENSIONS: [&str; 2] = ["toml", "json"];

/// The translation file of language `name` in `dir`, if there is one.
pub(crate) fn lang_file(dir: &Path, name: &str) -> Option<PathBuf> {
    FILE_EXTENSIONS.iter().map(|ext| dir.join(format!("{name}.{ext}"))).find(|p| p.is_file())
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
    let key = format!("{}|{name}", lang_dir.display());
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    cache.entry(key).or_insert_with(|| load(lang_dir, name).map(Arc::new)).clone()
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

/// The language `reader` reads (their `cl_language`), English for the console
/// or when the game hasn't said.
pub(crate) fn language_of(reader: Option<crate::Player>) -> String {
    reader.map(|p| p.language()).filter(|l| !l.is_empty()).unwrap_or_else(|| DEFAULT_LANGUAGE.into())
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

    #[test]
    fn formats() {
        assert_eq!(super::format("hi {name}, {n}", &[("name", "bob"), ("n", "3")]), "hi bob, 3");
        assert_eq!(super::language_code("brazilian"), "pt-br");
    }
}
