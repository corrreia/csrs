//! Players' languages. CS2 names them (`cl_language`: `portuguese`,
//! `brazilian`); translation files use either that name or the ISO code.
//! The core translates its own words with these rules, the SDK a plugin's.

/// Texts the core and the SDK both use, by language code (`lang/` next to
/// this file); each side puts its own table on top.
pub const SHARED: [(&str, &str); 2] = [("en", include_str!("lang/en.toml")), ("pt", include_str!("lang/pt.toml"))];

/// The client convar that holds a player's game language.
pub const LANGUAGE_CONVAR: &str = "cl_language";

/// The language when a player's is unknown (and for the console).
pub const DEFAULT_LANGUAGE: &str = "english";

/// A `cl_language` value as an ISO code (`brazilian` → `pt-br`); other text is
/// returned as it is, nothing (`""`) is English.
pub fn language_code(cl_language: &str) -> &str {
    match cl_language {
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

/// The names of the tables to look a key up in for a language, most specific
/// first: the game's name, its code, the code without region (`pt-br` → `pt`),
/// then English.
pub fn fallbacks(language: &str) -> Vec<&str> {
    let code = language_code(language);
    let mut names: Vec<&str> = Vec::with_capacity(5);
    for name in [language, code, code.split('-').next().unwrap_or(code), "en", DEFAULT_LANGUAGE] {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// Fills `{name}` placeholders.
pub fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in args {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// The `{names}` a text fills in, colour tags left out, in order of appearance.
pub fn placeholders(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for name in text.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p) {
        if !crate::colors::is_tag(name) && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_and_fallbacks() {
        assert_eq!(language_code("brazilian"), "pt-br");
        assert_eq!(language_code(""), "en");
        assert_eq!(language_code("thai"), "th");
        assert_eq!(language_code("klingon"), "klingon");
        assert_eq!(fallbacks("brazilian"), ["brazilian", "pt-br", "pt", "en", "english"]);
        assert_eq!(fallbacks(""), ["en", "english"]);
        assert_eq!(fallbacks("en"), ["en", "english"]);
    }

    #[test]
    fn fills_placeholders() {
        assert_eq!(fill("hi {name}, {n}", &[("name", "bob"), ("n", "3")]), "hi bob, 3");
        assert_eq!(fill("{missing}", &[]), "{missing}");
        assert_eq!(placeholders("{green}{n} of {total}{default}, {n}"), ["n", "total"]);
    }

    #[test]
    fn shared_texts_agree() {
        let tables: Vec<(&str, std::collections::BTreeMap<String, String>)> = SHARED.iter().map(|(code, text)| (*code, toml::from_str(text).unwrap())).collect();
        let (en, rest) = tables.split_first().unwrap();
        for (code, t) in rest {
            assert_eq!(en.1.keys().collect::<Vec<_>>(), t.keys().collect::<Vec<_>>(), "{code}");
            for (k, v) in &en.1 {
                assert_eq!(placeholders(v), placeholders(&t[k]), "{code}: {k}");
            }
        }
        for key in [crate::actions::Refused::Unavailable.text_key(), crate::actions::Refused::Denied { permission: "" }.text_key()] {
            assert!(en.1.contains_key(key), "{key}");
        }
    }
}
