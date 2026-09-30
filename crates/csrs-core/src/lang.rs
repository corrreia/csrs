//! The host's own words (the `!menu` hub and the generated pages), in each
//! player's game language. English and Portuguese are built in; the server
//! owner can change them or add languages with `configs/lang/<language>.toml`.
//! Plugins translate their own text with their `lang/` folder (the SDK).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::ffi;
use crate::state::with_core;

type Table = HashMap<String, String>;

const BUILT_IN: [(&str, &str); 2] = [("en", include_str!("../lang/en.toml")), ("pt", include_str!("../lang/pt.toml"))];

static TABLES: OnceLock<HashMap<String, Table>> = OnceLock::new();

fn tables() -> &'static HashMap<String, Table> {
    TABLES.get_or_init(|| {
        let mut all: HashMap<String, Table> = BUILT_IN.iter().map(|(code, text)| (code.to_string(), toml::from_str(text).unwrap_or_default())).collect();
        // The owner's files go on top, key by key.
        let dir = with_core(|c| c.paths.configs.join("lang"));
        for entry in dir.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
            let path = entry.path();
            let (Some(name), Some("toml")) = (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str())) else { continue };
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| toml::from_str::<Table>(&t).map_err(|e| e.to_string())) {
                Ok(t) => all.entry(code(&name.to_ascii_lowercase()).to_string()).or_default().extend(t),
                Err(e) => crate::log::error(&format!("{}: {e}", path.display())),
            }
        }
        all
    })
}

/// The game's name for a language (`cl_language`) as the code the files use.
fn code(language: &str) -> &str {
    match language {
        "english" | "" => "en",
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
        "swedish" => "sv",
        "norwegian" => "no",
        "hungarian" => "hu",
        "romanian" => "ro",
        "schinese" => "zh-cn",
        "tchinese" => "zh-tw",
        "japanese" => "ja",
        "koreana" => "ko",
        other => other,
    }
}

/// A player's language, looked up once for a whole page.
#[derive(Clone)]
pub struct Lang(Vec<&'static Table>);

/// The language of `slot` (-1, bots and unknown languages: English).
pub fn of(slot: i32) -> Lang {
    // Only a connected person has a language to ask the engine for.
    let human = slot >= 0 && with_core(|c| c.players.get(slot as usize).and_then(|p| p.as_ref()).is_some_and(|p| !p.bot)).unwrap_or(false);
    let language = if human {
        let name = ffi::cstring("cl_language");
        unsafe { ffi::from_cstr(ffi::shim_client_convar(slot, name.as_ptr())) }.to_ascii_lowercase()
    } else {
        String::new()
    };
    for_language(&language)
}

fn for_language(language: &str) -> Lang {
    let code = code(language);
    let all = tables();
    // pt-br falls back to pt, everything falls back to en.
    let mut v: Vec<&'static Table> = Vec::new();
    for c in [code, code.split('-').next().unwrap_or(code), "en"] {
        if let Some(t) = all.get(c)
            && !v.iter().any(|x| std::ptr::eq(*x, t))
        {
            v.push(t);
        }
    }
    Lang(v)
}

/// English from the built-in table only (tests have no server around them).
#[cfg(test)]
pub fn english() -> Lang {
    Lang(vec![Box::leak(Box::new(toml::from_str(BUILT_IN[0].1).unwrap()))])
}

impl Lang {
    pub fn t(&self, key: &str) -> String {
        self.0.iter().find_map(|t| t.get(key).cloned()).unwrap_or_else(|| key.to_string())
    }
    /// With `{name}` placeholders filled in.
    pub fn f(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut out = self.t(key);
        for (k, v) in args {
            out = out.replace(&format!("{{{k}}}"), v);
        }
        out
    }
    /// "1 command" / "3 commands".
    pub fn count(&self, n: usize) -> String {
        self.f(if n == 1 { "count_one" } else { "count_many" }, &[("n", &n.to_string())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn built_in_languages_match() {
        let en = table(BUILT_IN[0].1);
        for (code, text) in &BUILT_IN[1..] {
            let t = table(text);
            let mut missing: Vec<&String> = en.keys().filter(|k| !t.contains_key(*k)).collect();
            missing.extend(t.keys().filter(|k| !en.contains_key(*k)));
            assert!(missing.is_empty(), "{code}: keys differ from en: {missing:?}");
            for (k, v) in &en {
                // The same placeholders in every language.
                let holes = |s: &str| -> Vec<String> { s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n.to_string())).collect() };
                let (mut a, mut b) = (holes(v), holes(&t[k]));
                a.sort();
                b.sort();
                assert_eq!(a, b, "{code}: placeholders of {k}");
            }
        }
    }

    #[test]
    fn language_codes() {
        assert_eq!(code("portuguese"), "pt");
        assert_eq!(code("brazilian"), "pt-br");
        assert_eq!(code(""), "en");
        assert_eq!(code("klingon"), "klingon");
    }
}
