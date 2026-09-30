//! Translations. Put one file per language in the plugin's `lang/` folder
//! (`plugins/<name>/lang/en.toml`, `pt.toml`, ...; `.json` also works):
//!
//! ```toml
//! welcome = "{green}Welcome{default}, {name}!"
//! ```
//!
//! `ctx.t(player, "welcome", &[("name", &player.name())])` picks the player's
//! game language (`cl_language`), falling back to English, then the key.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

type Table = HashMap<String, String>;

/// Parsed files by `<lang dir>|<name>` (None: no such file). Shared, never copied:
/// lookups happen for every key of every action each time a menu is drawn.
static CACHE: Mutex<Option<HashMap<String, Option<Arc<Table>>>>> = Mutex::new(None);

/// Maps CS2 `cl_language` values to ISO codes (files may use either).
pub fn language_code(cl_language: &str) -> &str {
    match cl_language {
        "english" => "en",
        "portuguese" => "pt",
        "brazilian" => "pt-br",
        "german" => "de",
        "french" => "fr",
        "spanish" => "es",
        "latam" => "es-419",
        "italian" => "it",
        "russian" => "ru",
        "polish" => "pl",
        "turkish" => "tr",
        "ukrainian" => "uk",
        "czech" => "cs",
        "danish" => "da",
        "dutch" => "nl",
        "finnish" => "fi",
        "greek" => "el",
        "hungarian" => "hu",
        "japanese" => "ja",
        "koreana" => "ko",
        "norwegian" => "no",
        "romanian" => "ro",
        "schinese" => "zh-cn",
        "tchinese" => "zh-tw",
        "swedish" => "sv",
        "thai" => "th",
        "bulgarian" => "bg",
        "vietnamese" => "vi",
        other => other,
    }
}

fn load(dir: &Path, name: &str) -> Option<Table> {
    for ext in ["toml", "json"] {
        let path = dir.join(format!("{name}.{ext}"));
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let parsed: Option<Table> = match ext {
            "toml" => toml::from_str(&text).ok(),
            _ => serde_json::from_str(&text).ok(),
        };
        if parsed.is_none() {
            crate::__log(csrs_abi::LOG_WARN, &format!("could not parse {}", path.display()));
        }
        return parsed;
    }
    None
}

fn table(lang_dir: &Path, name: &str) -> Option<Arc<Table>> {
    let key = format!("{}|{name}", lang_dir.display());
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    cache.entry(key).or_insert_with(|| load(lang_dir, name).map(Arc::new)).clone()
}

/// The tables to search for a language, most specific first, English last.
fn tables(lang_dir: &Path, language: &str) -> Vec<Arc<Table>> {
    let code = language_code(language);
    let mut names: Vec<&str> = Vec::with_capacity(5);
    for name in [language, code, code.split('-').next().unwrap_or(code), "en", "english"] {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.into_iter().filter_map(|n| table(lang_dir, n)).collect()
}

/// Drops cached files so edited translations are picked up.
pub fn reload() {
    *CACHE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Looks up `key` for a language (`cl_language` value or ISO code).
pub fn lookup(lang_dir: &Path, language: &str, key: &str) -> Option<String> {
    Lookup::new(lang_dir, language).get(key)
}

/// A language's tables resolved once, for looking up many keys.
pub struct Lookup(Vec<Arc<Table>>);

impl Lookup {
    pub fn new(lang_dir: &Path, language: &str) -> Self {
        Lookup(tables(lang_dir, language))
    }
    pub fn get(&self, key: &str) -> Option<String> {
        self.0.iter().find_map(|t| t.get(key).cloned())
    }
    /// True if there are no translation files at all.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Replaces `{name}` placeholders.
pub fn format(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in args {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn formats() {
        assert_eq!(super::format("hi {name}, {n}", &[("name", "bob"), ("n", "3")]), "hi bob, 3");
        assert_eq!(super::language_code("brazilian"), "pt-br");
    }
}
