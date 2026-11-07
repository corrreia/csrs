//! The host's own words (the `!menu` hub and the generated pages), in each
//! player's game language. English and Portuguese are built in; the server
//! owner can change them or add languages with `configs/lang/<language>.toml`.
//! Plugins translate their own text with their `lang/` folder (the SDK).

use std::collections::HashMap;
use std::sync::OnceLock;

use csrs_abi::lang::{fallbacks, fill, language_code};

use crate::ffi;
use crate::state::{paths, with_core};

type Table = HashMap<String, String>;

const BUILT_IN: [(&str, &str); 2] = [("en", include_str!("../lang/en.toml")), ("pt", include_str!("../lang/pt.toml"))];

static TABLES: OnceLock<HashMap<String, Table>> = OnceLock::new();

fn tables() -> &'static HashMap<String, Table> {
    TABLES.get_or_init(|| {
        let mut all: HashMap<String, Table> = HashMap::new();
        // The words the SDK says too, then the core's own, then the owner's files.
        for (code, text) in csrs_abi::lang::SHARED.iter().chain(&BUILT_IN) {
            all.entry(code.to_string()).or_default().extend(toml::from_str::<Table>(text).unwrap_or_default());
        }
        let dir = paths().instance.configs().join("lang");
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let (Some(name), Some("toml")) = (path.file_stem().and_then(|s| s.to_str()), path.extension().and_then(|e| e.to_str())) else { continue };
            match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| toml::from_str::<Table>(&t).map_err(|e| e.to_string())) {
                Ok(t) => all.entry(language_code(&name.to_ascii_lowercase()).to_string()).or_default().extend(t),
                Err(e) => crate::log::error(&format!("{}: {e}", path.display())),
            }
        }
        all
    })
}

/// A player's language, looked up once for a whole page.
#[derive(Clone)]
pub struct Lang(Vec<&'static Table>);

/// The language of `slot` (-1, bots and unknown languages: English).
pub fn of(slot: i32) -> Lang {
    // Only a connected person has a language to ask the engine for.
    let human = with_core(|c| c.is_human(slot)).unwrap_or(false);
    let language = if human {
        let name = ffi::cstring(csrs_abi::lang::LANGUAGE_CONVAR);
        unsafe { ffi::from_cstr(ffi::shim_client_convar(slot, name.as_ptr())) }.to_ascii_lowercase()
    } else {
        String::new()
    };
    for_language(&language)
}

fn for_language(language: &str) -> Lang {
    chain(tables(), language)
}

/// `language`'s table and its fallbacks', from `all`.
fn chain(all: &'static HashMap<String, Table>, language: &str) -> Lang {
    let mut v: Vec<&'static Table> = Vec::new();
    for name in fallbacks(language) {
        if let Some(t) = all.get(name)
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
    let mut t: Table = toml::from_str(csrs_abi::lang::SHARED[0].1).unwrap();
    t.extend(toml::from_str::<Table>(BUILT_IN[0].1).unwrap());
    Lang(vec![Box::leak(Box::new(t))])
}

impl Lang {
    pub fn t(&self, key: &str) -> String {
        self.0.iter().find_map(|t| t.get(key).cloned()).unwrap_or_else(|| key.to_string())
    }
    /// With `{name}` placeholders filled in.
    pub fn f(&self, key: &str, args: &[(&str, &str)]) -> String {
        fill(&self.t(key), args)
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
                let (mut a, mut b) = (csrs_abi::lang::placeholders(v), csrs_abi::lang::placeholders(&t[k]));
                a.sort();
                b.sort();
                assert_eq!(a, b, "{code}: placeholders of {k}");
            }
        }
    }

    #[test]
    fn languages_fall_back_to_english() {
        let all: &'static HashMap<String, Table> = Box::leak(Box::new(BUILT_IN.iter().map(|(code, text)| (code.to_string(), table(text))).collect()));
        assert_eq!(chain(all, "brazilian").t("count_one"), all["pt"]["count_one"], "pt-br falls back to pt");
        assert_eq!(chain(all, "klingon").t("count_one"), all["en"]["count_one"]);
        assert_eq!(chain(all, "").t("no_such_key"), "no_such_key");
    }

    /// Refused commands say the shared words (the test server says the same).
    #[test]
    fn command_refusals_have_texts() {
        use csrs_abi::command::Refusal;
        let en = english();
        for r in [Refusal::NoAccess { permission: "a.b" }, Refusal::PlayersOnly, Refusal::ConsoleOnly, Refusal::Usage { usage: "<x>" }] {
            assert_ne!(en.t(r.lang_key()), r.lang_key());
        }
        assert!(en.f("command_usage", &Refusal::Usage { usage: "<x>" }.args("slay")).contains("slay <x>"));
    }
}
