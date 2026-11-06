//! Players' languages. CS2 names them (`cl_language`: `portuguese`,
//! `brazilian`); translation files use either that name or the ISO code.
//! The core translates its own words with these rules, the SDK a plugin's.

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
    }
}
