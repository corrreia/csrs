//! Plugin settings: the starting values in a plugin's `config.toml`, and the
//! plain ones (true/false, number, text) as console variables
//! `crs_<plugin>_<setting>`. The SDK writes the file and reads it with the
//! console's values applied, the core owns the console variables, and the
//! fake server (`csrs::testing`) plays the core: all three convert values and
//! read comments with the functions here.

use serde::{Deserialize, Serialize};

use crate::{CONVAR_BOOL, CONVAR_FLOAT, CONVAR_INT};

/// Export every plugin with settings has (the SDK adds it): reply =
/// `Vec<SettingSpec>`, its settings that are console variables.
pub const SETTINGS_EXPORT: &str = "__csrs_settings";
/// `#[on_config_change]` handlers are named handlers with this prefix; payload =
/// `Vec<String>`, the settings that changed.
pub const CONFIG_CHANGE_PREFIX: &str = "__csrs_on_config_change";
/// Marks a secret setting's comment in config.toml (never a console variable).
pub const SECRET_MARK: &str = "Secret: only in this file, never a console variable.";

/// A plain setting of a plugin (true/false, number, text).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingSpec {
    /// Key in config.toml.
    pub key: String,
    /// `CONVAR_BOOL` / `_INT` / `_FLOAT` / `_STRING` (64-bit numbers are text).
    pub kind: u32,
    /// Kept out of the console (tokens, passwords).
    pub secret: bool,
    /// First line of its doc comment.
    pub help: String,
}

/// Console variable of a plugin setting: `crs_<plugin>_<setting>`.
pub fn setting_convar(plugin: &str, key: &str) -> String {
    format!("crs_{}_{}", plugin.to_ascii_lowercase().replace('-', "_"), key.to_ascii_lowercase().replace('-', "_"))
}

/// Setting names that are secret even when not marked so.
pub fn looks_secret(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    ["token", "password", "passwd", "secret", "api_key", "apikey", "private_key", "webhook"].iter().any(|w| k.contains(w))
}

/// The console variable kind for a value from the file; `None` for what
/// stays in the file (lists, tables). Console integers are 32-bit, so bigger
/// ones are kept whole as text.
#[cfg(feature = "serde")]
pub fn kind_of(v: &toml::Value) -> Option<u32> {
    Some(match v {
        toml::Value::Boolean(_) => CONVAR_BOOL,
        toml::Value::Integer(i) if i32::try_from(*i).is_ok() => CONVAR_INT,
        toml::Value::Integer(_) => crate::CONVAR_STRING,
        toml::Value::Float(_) => CONVAR_FLOAT,
        toml::Value::String(_) => crate::CONVAR_STRING,
        _ => return None,
    })
}

/// A value from the file as console text (`true` is `1`); `None` for lists and tables.
#[cfg(feature = "serde")]
pub fn console_text(v: &toml::Value) -> Option<String> {
    Some(match v {
        toml::Value::Boolean(b) => (if *b { "1" } else { "0" }).to_string(),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => f.to_string(),
        toml::Value::String(s) => s.clone(),
        _ => return None,
    })
}

/// What the console writes for a true boolean.
fn console_true(text: &str) -> bool {
    matches!(text, "1" | "true" | "True" | "TRUE")
}

/// Console text as a value of the same type as `like` (the value in the
/// file); `None` if it doesn't read as one.
#[cfg(feature = "serde")]
pub fn from_console(like: &toml::Value, text: &str) -> Option<toml::Value> {
    let t = text.trim();
    Some(match like {
        toml::Value::Boolean(_) => toml::Value::Boolean(match t {
            t if console_true(t) => true,
            "0" | "false" | "False" | "FALSE" | "" => false,
            _ => return None,
        }),
        toml::Value::Integer(_) => toml::Value::Integer(t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().filter(|f| f.fract() == 0.0).map(|f| f as i64))?),
        toml::Value::Float(_) => toml::Value::Float(t.parse().ok()?),
        _ => toml::Value::String(text.to_string()),
    })
}

/// Console text in a form that compares by meaning (`true` and `1`, `20`
/// and `20.000000` are the same).
pub fn normalize(kind: u32, text: &str) -> String {
    let t = text.trim();
    match kind {
        CONVAR_BOOL => (if console_true(t) { "1" } else { "0" }).into(),
        CONVAR_INT | CONVAR_FLOAT => t.parse::<f64>().map(|f| format!("{f:.6}")).unwrap_or_else(|_| t.to_string()),
        _ => text.to_string(),
    }
}

/// Two values of a setting are the same as far as the console can tell
/// (console floats are 32-bit).
#[cfg(feature = "serde")]
pub fn same(a: &toml::Value, b: &toml::Value) -> bool {
    match (a, b) {
        (toml::Value::Float(x), toml::Value::Float(y)) => (x - y).abs() <= 1e-6 * x.abs().max(1.0),
        _ => a == b,
    }
}

/// The `#` lines written before `key` in a config.toml (on the key, or on a
/// table / the first table of a list of tables), as written; `None` if there are none.
#[cfg(feature = "serde")]
pub fn comment_of(doc: &toml_edit::DocumentMut, key: &str) -> Option<String> {
    let text = |d: &toml_edit::Decor| d.prefix().and_then(|p| p.as_str()).filter(|p| p.contains('#')).map(str::to_string);
    doc.key(key)
        .and_then(|k| text(k.leaf_decor()))
        .or_else(|| doc.get(key).and_then(|i| i.as_table()).and_then(|t| text(t.decor())))
        .or_else(|| doc.get(key).and_then(|i| i.as_array_of_tables()).and_then(|a| a.get(0)).and_then(|t| text(t.decor())))
}

/// The comment directly above a key: the last run of `#` lines before it,
/// without the `#`s (a blank line ends a comment, so the file's header isn't
/// the first setting's comment).
#[cfg(feature = "serde")]
fn last_comment(prefix: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    for line in prefix.lines().map(str::trim) {
        match line.strip_prefix('#') {
            Some(c) => lines.push(c.trim()),
            None if line.is_empty() => lines.clear(),
            None => {}
        }
    }
    lines.retain(|l| !l.is_empty());
    lines.join("\n")
}

/// A plain setting read from a config.toml.
#[cfg(feature = "serde")]
#[derive(Debug, Clone, PartialEq)]
pub struct FileSetting {
    pub key: String,
    /// Console variable kind, from the value ([`kind_of`]).
    pub kind: u32,
    /// Console text ([`console_text`]).
    pub value: String,
    /// The comment above it (`#`s removed).
    pub comment: String,
}

#[cfg(feature = "serde")]
impl FileSetting {
    /// Marked secret in the file, or named like one.
    pub fn secret(&self) -> bool {
        self.comment.contains(SECRET_MARK) || looks_secret(&self.key)
    }
}

/// The top-level plain settings of a config.toml, by key.
#[cfg(feature = "serde")]
pub fn read_file(text: &str) -> Result<Vec<FileSetting>, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let mut out: Vec<FileSetting> = table
        .iter()
        .filter_map(|(k, v)| {
            Some(FileSetting { key: k.clone(), kind: kind_of(v)?, value: console_text(v)?, comment: comment_of(&doc, k).map(|c| last_comment(&c)).unwrap_or_default() })
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// Writes console values into a config.toml's text, keeping everything else
/// (comments, layout, other settings). Values equal to the file's, settings
/// not in the file and text that doesn't read as the setting's type are
/// skipped. Returns the new text and what changed (`key = value`).
#[cfg(feature = "serde")]
pub fn save_values<'a>(text: &str, values: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<(String, Vec<String>), String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.to_string())?;
    let mut saved = Vec::new();
    for (key, current) in values {
        let (Some(file), Some(old)) = (table.get(key), doc.get(key).and_then(|i| i.as_value()).cloned()) else { continue };
        let (Some(kind), Some(file_text)) = (kind_of(file), console_text(file)) else { continue };
        if normalize(kind, &file_text) == normalize(kind, current) {
            continue;
        }
        let new: toml_edit::Value = match from_console(file, current) {
            Some(toml::Value::Boolean(b)) => b.into(),
            Some(toml::Value::Integer(i)) => i.into(),
            Some(toml::Value::Float(f)) => f.into(),
            Some(toml::Value::String(s)) => s.into(),
            _ => continue,
        };
        let decor = old.decor().clone();
        doc[key] = toml_edit::Item::Value(new);
        if let Some(v) = doc.get_mut(key).and_then(|i| i.as_value_mut()) {
            *v.decor_mut() = decor;
        }
        saved.push(format!("{key} = {current}"));
    }
    Ok((doc.to_string(), saved))
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;
    use crate::CONVAR_STRING;

    #[test]
    fn reads_plain_settings_and_their_comments() {
        let text = "# Match settings.\n# Starting values.\n\n# Play a knife round.\nknife_round = true\n\n# Players per team.\n# (both teams)\nplayers_per_team = 5\nratio = 0.5\nprefix = \"[M]\"\nowner = 76561197960287930\nmaps = [\"a\"]\n\n# The key.\n# Secret: only in this file, never a console variable.\ntoken = \"x\"\n\n[nested]\nx = 1\n";
        let s = read_file(text).unwrap();
        assert_eq!(s.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(), ["knife_round", "owner", "players_per_team", "prefix", "ratio", "token"]);
        assert_eq!(s[0], FileSetting { key: "knife_round".into(), kind: CONVAR_BOOL, value: "1".into(), comment: "Play a knife round.".into() });
        assert_eq!(s[2].comment, "Players per team.\n(both teams)");
        assert_eq!((s[2].kind, s[2].value.as_str()), (CONVAR_INT, "5"));
        assert_eq!(s[1].kind, CONVAR_STRING, "a 64-bit number stays whole as text");
        assert_eq!(s[4].kind, CONVAR_FLOAT);
        assert_eq!(s[3].comment, "", "no comment of its own");
        assert!(s[5].secret() && !s[0].secret());
        assert!(read_file("not toml [").is_err());
    }

    #[test]
    fn console_text_both_ways() {
        let b = toml::Value::Boolean(false);
        assert_eq!(from_console(&b, "true"), Some(toml::Value::Boolean(true)));
        assert_eq!(from_console(&b, "0"), Some(toml::Value::Boolean(false)));
        assert_eq!(from_console(&b, "maybe"), None);
        assert_eq!(from_console(&toml::Value::Integer(0), "30"), Some(toml::Value::Integer(30)));
        assert_eq!(from_console(&toml::Value::Integer(0), "20.000000"), Some(toml::Value::Integer(20)), "the console writes numbers as floats");
        assert_eq!(from_console(&toml::Value::Integer(0), "76561197960287930"), Some(toml::Value::Integer(76561197960287930)));
        assert_eq!(from_console(&toml::Value::Integer(0), "x"), None);
        assert!(same(&toml::Value::Float(0.1), &from_console(&toml::Value::Float(0.0), "0.100000").unwrap()));
        assert_eq!(console_text(&toml::Value::Float(20.0)).as_deref(), Some("20"));
        assert_eq!(console_text(&toml::Value::Boolean(true)).as_deref(), Some("1"));
        assert_eq!(console_text(&toml::Value::Array(vec![])), None);
        assert_eq!(kind_of(&toml::Value::Integer(5)), Some(CONVAR_INT));
        assert_eq!(kind_of(&toml::Value::Integer(1 << 40)), Some(CONVAR_STRING));
        assert_eq!(setting_convar("match", "Knife_Round"), "crs_match_knife_round");
    }

    #[test]
    fn values_compare_by_meaning() {
        assert_eq!(normalize(CONVAR_BOOL, "true"), normalize(CONVAR_BOOL, "1"));
        assert_eq!(normalize(CONVAR_FLOAT, "20"), normalize(CONVAR_FLOAT, "20.000000"));
        assert_ne!(normalize(CONVAR_INT, "20"), normalize(CONVAR_INT, "21"));
    }

    #[test]
    fn saving_keeps_the_file() {
        let text = "# Header.\n\n# Seconds.\ndelay = 5\n# On?\nenabled = true\nname = \"x\"\nlist = [1]\n";
        let (out, saved) = save_values(text, [("delay", "30"), ("enabled", "1"), ("name", "y"), ("list", "2"), ("gone", "1")]).unwrap();
        assert_eq!(out, "# Header.\n\n# Seconds.\ndelay = 30\n# On?\nenabled = true\nname = \"y\"\nlist = [1]\n");
        assert_eq!(saved, ["delay = 30", "name = y"]);
        let (_, saved) = save_values(text, [("delay", "soon")]).unwrap();
        assert!(saved.is_empty(), "not a number");
    }
}
