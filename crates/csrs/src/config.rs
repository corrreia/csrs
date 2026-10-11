//! Plugin settings: `config.toml` for the starting values, console variables
//! `crs_<plugin>_<setting>` for changes while the server runs.
//!
//! ```ignore
//! /// Retakes settings.
//! #[derive(Serialize, Deserialize, Config)]
//! #[serde(default)]
//! struct Settings {
//!     /// Seconds before the bomb is planted automatically.
//!     plant_after: u32,
//!     /// Give the planter a defuse kit too.
//!     kit: bool,
//!     /// The stats service's token.
//!     #[config(secret)]
//!     stats_token: String,
//! }
//! impl Default for Settings { ... }
//!
//! let s = ctx.config::<Settings>()?;            // current values, cheap
//!
//! #[on_config_change]                            // a setting changed (file, cfg, console)
//! fn changed(ctx: &mut Ctx, settings: Vec<String>) { ... }
//! ```
//!
//! - **The file**: `plugins/<name>/config.toml` (a single-file plugin:
//!   `configs/plugins/<name>.toml`), made from `Default` when missing, with each
//!   field's `///` comment above it. Settings added by a newer version of the
//!   plugin are appended (and settings without a comment get theirs);
//!   everything else in it is left alone. The plugin never writes values to it.
//! - **The console**: every plain setting (true/false, number, text) is also a
//!   console variable `crs_<plugin>_<setting>`, made by the core from the file
//!   when the server starts, so `server.cfg` and map cfgs can set it. A value
//!   set there (or from the console, RCON) is the current value until the
//!   server restarts; it is **not** saved. `cr_settings <plugin> save` writes the
//!   current values to the file, `cr_settings <plugin> reset` goes back to it.
//!   Editing the file applies the edited settings right away.
//! - **Secrets** (`#[config(secret)]`, or names like `*token*`, `*password*`)
//!   stay in the file only.
//! - Lists and tables stay in the file only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use csrs_abi::manifest::{SECRET_MARK, SettingSpec, looks_secret, setting_convar};
use csrs_abi::{CONVAR_BOOL, CONVAR_FLOAT, CONVAR_INT, CONVAR_STRING};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Ctx, Error, Result};

/// One field of a settings type (filled in by `#[derive(Config)]`).
#[derive(Debug, Clone, Copy)]
pub struct FieldInfo {
    /// Its key in config.toml (after `#[serde(rename)]`).
    pub key: &'static str,
    /// Its doc comment.
    pub doc: &'static str,
    /// Console variable kind from the Rust type (`None`: from the default value).
    pub kind: Option<u32>,
    /// `#[config(secret)]`.
    pub secret: bool,
}

/// A plugin's settings type. `#[derive(Config)]` implements it from the struct:
/// doc comments become the file's comments, the field types the console
/// variables' types.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a csrs settings type",
    label = "add `csrs::Config` to its derives: #[derive(Serialize, Deserialize, csrs::Config)]"
)]
pub trait Config: Serialize + DeserializeOwned + Default + 'static {
    /// Its fields.
    fn fields() -> &'static [FieldInfo] {
        &[]
    }
    /// The type's doc comment: the file's first lines.
    fn header() -> &'static str {
        ""
    }
}

struct Cached {
    stamp: (SystemTime, u64),
    text: String,
}

/// Files read, by path: re-read only when their modification time or size changes.
static FILES: Mutex<Option<HashMap<PathBuf, Cached>>> = Mutex::new(None);
/// The settings of an unchanged file, parsed (defaults filled in), by (path, type):
/// plugins read their config often (in menus, per item), and parsing it each
/// time cost milliseconds on the game thread.
static PARSED: Mutex<Option<HashMap<(PathBuf, &'static str), ((SystemTime, u64), toml::Table)>>> = Mutex::new(None);
/// The same with the console variables applied, for the tick they were read in:
/// a menu reads the settings of every plugin many times in one tick.
type Current = HashMap<(PathBuf, &'static str), ((SystemTime, u64), i32, toml::Table)>;
static CURRENT: Mutex<Option<Current>> = Mutex::new(None);
/// Each settings type's console-variable settings (they never change).
static SPECS: Mutex<Option<HashMap<&'static str, Vec<SettingSpec>>>> = Mutex::new(None);

/// A console variable was set from this plugin: the next read looks again.
pub(crate) fn convars_changed() {
    *CURRENT.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The file's text, and its previous text if it changed since the last read.
fn read(path: &Path) -> Option<(String, Option<String>)> {
    let now = stamp(path)?;
    let mut files = FILES.lock().unwrap_or_else(|p| p.into_inner());
    let files = files.get_or_insert_with(HashMap::new);
    if let Some(c) = files.get(path)
        && c.stamp == now
    {
        return Some((c.text.clone(), None));
    }
    let text = std::fs::read_to_string(path).ok()?;
    let old = files.insert(path.to_path_buf(), Cached { stamp: now, text: text.clone() }).map(|c| c.text);
    Some((text, old))
}

fn write(path: &Path, text: &str) -> Result<()> {
    crate::files::write_atomic(path, text.as_bytes()).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    if let Some(now) = stamp(path) {
        FILES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), Cached { stamp: now, text: text.to_string() });
    }
    Ok(())
}

/// Forgets what was read (a fresh load; used by `csrs::testing`).
#[allow(dead_code)]
pub(crate) fn reset() {
    *FILES.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *PARSED.lock().unwrap_or_else(|p| p.into_inner()) = None;
    convars_changed();
}

/// `# ` comment lines for a doc comment.
fn comment(doc: &str) -> String {
    doc.lines().map(|l| if l.trim().is_empty() { "#\n".to_string() } else { format!("# {}\n", l.trim()) }).collect()
}

/// The doc comment written above a field, with the secret mark when it is one.
fn field_comment<T: Config>(key: &str) -> String {
    let f = T::fields().iter().find(|f| f.key == key);
    let doc = f.map(|f| f.doc).unwrap_or("");
    if f.is_some_and(|f| f.secret) || looks_secret(key) {
        if doc.is_empty() { SECRET_MARK.to_string() } else { format!("{doc}\n{SECRET_MARK}") }
    } else {
        doc.to_string()
    }
}

/// The TOML item for a value, as toml_edit wants it.
fn item(value: &toml::Value) -> Option<toml_edit::Item> {
    let mut t = toml::Table::new();
    t.insert("v".into(), value.clone());
    let doc: toml_edit::DocumentMut = toml::to_string(&t).ok()?.parse().ok()?;
    doc.get("v").cloned()
}

fn set_doc_comment(doc: &mut toml_edit::DocumentMut, key: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let prefix = format!("\n{}", comment(text));
    // A list of tables (`[[maps]]`): the comment belongs to its first table,
    // where reading the file puts it; the other tables get none (an older
    // version put it on the key, which is written before every table).
    if let Some(list) = doc.get_mut(key).and_then(|i| i.as_array_of_tables_mut()) {
        for (i, t) in list.iter_mut().enumerate() {
            t.decor_mut().set_prefix(if i == 0 { prefix.clone() } else { "\n".to_string() });
        }
        if let Some(mut k) = doc.key_mut(key) {
            k.leaf_decor_mut().set_prefix("");
        }
        return;
    }
    if let Some(mut k) = doc.key_mut(key) {
        k.leaf_decor_mut().set_prefix(prefix.clone());
    }
    if let Some(t) = doc.get_mut(key).and_then(|i| i.as_table_mut()) {
        t.decor_mut().set_prefix(prefix);
    }
}

/// A list of tables with comments before tables other than the first.
fn later_tables_commented(doc: &toml_edit::DocumentMut, key: &str) -> bool {
    doc.get(key).and_then(|i| i.as_array_of_tables()).is_some_and(|a| a.iter().skip(1).any(|t| t.decor().prefix().and_then(|p| p.as_str()).is_some_and(|p| p.contains('#'))))
}

fn comment_of(doc: &toml_edit::DocumentMut, key: &str) -> Option<String> {
    let text = |d: &toml_edit::Decor| d.prefix().and_then(|p| p.as_str()).filter(|p| p.contains('#')).map(str::to_string);
    doc.key(key)
        .and_then(|k| text(k.leaf_decor()))
        .or_else(|| doc.get(key).and_then(|i| i.as_table()).and_then(|t| text(t.decor())))
        .or_else(|| doc.get(key).and_then(|i| i.as_array_of_tables()).and_then(|a| a.get(0)).and_then(|t| text(t.decor())))
}

/// A fresh file for `T::default()`, with comments.
pub(crate) fn generate<T: Config>() -> Result<String> {
    let text = toml::to_string_pretty(&T::default())?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| Error(format!("{e}")))?;
    let keys: Vec<String> = doc.iter().map(|(k, _)| k.to_string()).collect();
    for key in keys {
        set_doc_comment(&mut doc, &key, &field_comment::<T>(&key));
    }
    let mut out = String::new();
    if !T::header().is_empty() {
        out.push_str(&comment(T::header()));
    }
    out.push_str(
        "# Starting values. Plain settings are also console variables, crs_<plugin>_<setting>,\n\
         # for server.cfg, map cfgs and the console; a value set there lasts until the\n\
         # server restarts (`cr_settings <plugin> save` writes it here).\n",
    );
    out.push_str(&doc.to_string());
    Ok(out)
}

/// The kind of console variable for a value, when the field's type didn't say.
fn kind_of(v: &toml::Value) -> Option<u32> {
    Some(match v {
        toml::Value::Boolean(_) => CONVAR_BOOL,
        toml::Value::Integer(_) => CONVAR_INT,
        toml::Value::Float(_) => CONVAR_FLOAT,
        toml::Value::String(_) => CONVAR_STRING,
        _ => return None,
    })
}

/// The settings of `T` that are console variables (secrets included, marked).
pub fn specs<T: Config>() -> Vec<SettingSpec> {
    let name = std::any::type_name::<T>();
    if let Some(v) = SPECS.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(name)) {
        return v.clone();
    }
    let v = specs_of::<T>();
    SPECS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(name, v.clone());
    v
}

fn specs_of<T: Config>() -> Vec<SettingSpec> {
    let table: toml::Table = toml::to_string(&T::default()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default();
    table
        .iter()
        .filter_map(|(key, v)| {
            let field = T::fields().iter().find(|f| f.key == key);
            let kind = kind_of(v)?;
            Some(SettingSpec {
                key: key.clone(),
                // The field's Rust type wins (64-bit numbers are text, `20` in a float field stays a float).
                kind: field.and_then(|f| f.kind).unwrap_or(kind),
                secret: field.is_some_and(|f| f.secret) || looks_secret(key),
                help: field.map(|f| f.doc.lines().next().unwrap_or("").to_string()).unwrap_or_default(),
            })
        })
        .collect()
}

/// A console variable's text as the value a setting has in the file.
fn parse_like(like: &toml::Value, text: &str) -> Option<toml::Value> {
    let t = text.trim();
    Some(match like {
        toml::Value::Boolean(_) => toml::Value::Boolean(match t {
            "1" | "true" | "True" | "TRUE" => true,
            "0" | "false" | "False" | "FALSE" | "" => false,
            _ => return None,
        }),
        toml::Value::Integer(_) => toml::Value::Integer(t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().filter(|f| f.fract() == 0.0).map(|f| f as i64))?),
        toml::Value::Float(_) => toml::Value::Float(t.parse().ok()?),
        _ => toml::Value::String(text.to_string()),
    })
}

/// A value as console text.
fn as_text(v: &toml::Value) -> String {
    match v {
        toml::Value::Boolean(b) => (if *b { "1" } else { "0" }).into(),
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Plugin id from its config path: `plugins/<id>/config.toml` or `configs/plugins/<id>.toml`.
fn plugin_key(path: &Path) -> String {
    let id = if path.file_name().is_some_and(|n| n == "config.toml") { path.parent().and_then(|p| p.file_name()) } else { path.file_stem() };
    id.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn same(a: &toml::Value, b: &toml::Value) -> bool {
    match (a, b) {
        // Console floats are 32-bit.
        (toml::Value::Float(x), toml::Value::Float(y)) => (x - y).abs() <= 1e-6 * x.abs().max(1.0),
        _ => a == b,
    }
}

pub(crate) fn load<T: Config>(ctx: &Ctx, path: &Path) -> Result<T> {
    // The file hasn't changed since it was parsed: only the console variables can differ.
    let key = (path.to_path_buf(), std::any::type_name::<T>());
    if let Some(now) = stamp(path) {
        let cached = PARSED.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&key).filter(|(s, _)| *s == now).map(|(_, full)| full.clone()));
        if let Some(full) = cached {
            let tick = ctx.tick();
            let current = CURRENT.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&key).filter(|(s, t, _)| *s == now && *t == tick).map(|(_, _, c)| c.clone()));
            let current = match current {
                Some(c) => c,
                None => {
                    let c = with_convars::<T>(ctx, &plugin_key(path), full);
                    CURRENT.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, (now, tick, c.clone()));
                    c
                }
            };
            return current.try_into().map_err(|e| Error(format!("{}: {e}", path.display())));
        }
    }
    let (text, before) = match read(path) {
        Some(t) => t,
        None => {
            let t = generate::<T>()?;
            write(path, &t)?;
            (t, None)
        }
    };
    let table: toml::Table = toml::from_str(&text).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    let value: T = table.clone().try_into().map_err(|e| Error(format!("{}: {e}", path.display())))?;
    // Every setting with its value from the file (defaults filled in).
    let full: toml::Table = toml::from_str(&toml::to_string(&value)?).map_err(|e| Error(e.to_string()))?;

    // Settings added by a newer version, comments for settings without one.
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| Error(format!("{}: {e}", path.display())))?;
    let mut dirty = false;
    for (key, v) in &full {
        let help = field_comment::<T>(key);
        if !doc.contains_key(key) {
            if let Some(it) = item(v) {
                doc.insert(key, it);
                set_doc_comment(&mut doc, key, &help);
                dirty = true;
            }
        } else {
            match comment_of(&doc, key) {
                None if !help.is_empty() => {
                    set_doc_comment(&mut doc, key, &help);
                    dirty = true;
                }
                // Earlier versions added a list of tables' comment again on
                // every load, before every table (a file grew to 180 KB): write it once.
                Some(c) if !help.is_empty() && (help.lines().next().is_some_and(|first| c.matches(first.trim()).count() > 1) || later_tables_commented(&doc, key)) => {
                    set_doc_comment(&mut doc, key, &help);
                    dirty = true;
                }
                // A secret keeps its mark: the core reads it before the plugin loads.
                Some(c) if help.contains(SECRET_MARK) && !c.contains(SECRET_MARK) => {
                    let existing: Vec<&str> = c.lines().map(|l| l.trim().trim_start_matches('#').trim()).filter(|l| !l.is_empty()).collect();
                    set_doc_comment(&mut doc, key, &format!("{}\n{SECRET_MARK}", existing.join("\n")));
                    dirty = true;
                }
                _ => {}
            }
        }
    }
    if dirty {
        write(path, &doc.to_string())?;
    }

    let plugin = plugin_key(path);
    // The file was edited since the last read: the edited settings apply now (the
    // core does the same within a second; this way a read in between sees them).
    if let Some(old) = before.and_then(|t| toml::from_str::<toml::Table>(&t).ok()) {
        for spec in specs::<T>().into_iter().filter(|s| !s.secret) {
            if let Some(v) = table.get(&spec.key)
                && old.get(&spec.key).is_none_or(|o| !same(o, v))
            {
                ctx.set_convar(&setting_convar(&plugin, &spec.key), as_text(v));
            }
        }
    }

    if let Some(now) = stamp(path) {
        PARSED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key, (now, full.clone()));
    }
    let _ = value;
    with_convars::<T>(ctx, &plugin, full).try_into().map_err(|e| Error(format!("{}: {e}", path.display())))
}

/// The file's settings with the console variables' current values (set by a cfg, the console...).
fn with_convars<T: Config>(ctx: &Ctx, plugin: &str, mut full: toml::Table) -> toml::Table {
    for spec in specs::<T>().into_iter().filter(|s| !s.secret) {
        let Some(file_value) = full.get(&spec.key).cloned() else { continue };
        if let Some(current) = ctx.convar(&setting_convar(plugin, &spec.key)).and_then(|t| parse_like(&file_value, &t))
            && !same(&current, &file_value)
        {
            full.insert(spec.key.clone(), current);
        }
    }
    full
}

/// A settings type registered by `#[derive(Config)]`.
pub struct ConfigReg {
    pub name: &'static str,
    /// Loads it once (makes the file) when the plugin loads.
    pub init: fn(&Ctx),
    /// Its console-variable settings.
    pub specs: fn() -> Vec<SettingSpec>,
}

/// Every settings type of the plugin, loaded when it loads.
pub(crate) fn load_all(ctx: &Ctx) {
    let regs: Vec<&ConfigReg> = crate::private::CONFIGS.iter().collect();
    if regs.len() > 1 {
        let names: Vec<&str> = regs.iter().map(|r| r.name).collect();
        crate::warn!("config: {} settings types ({}) share one config.toml; use one struct (nest the others in it)", regs.len(), names.join(", "));
    }
    for r in regs {
        (r.init)(ctx);
    }
}

/// Every console-variable setting of the plugin (the `__csrs_settings` export).
pub(crate) fn all_specs() -> Vec<SettingSpec> {
    crate::private::CONFIGS.iter().flat_map(|r| (r.specs)()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, serde::Deserialize)]
    #[serde(default)]
    struct S {
        speed: f32,
        name: String,
        on: bool,
        big: u64,
        api_token: String,
        list: Vec<String>,
    }
    impl Default for S {
        fn default() -> Self {
            S { speed: 1.5, name: "x".into(), on: true, big: 1, api_token: String::new(), list: vec!["a".into()] }
        }
    }
    impl Config for S {
        fn fields() -> &'static [FieldInfo] {
            &[
                FieldInfo { key: "speed", doc: "How fast.\nIn units.", kind: Some(CONVAR_FLOAT), secret: false },
                FieldInfo { key: "big", doc: "", kind: Some(CONVAR_STRING), secret: false },
                FieldInfo { key: "list", doc: "Things.", kind: None, secret: false },
            ]
        }
        fn header() -> &'static str {
            "Test settings."
        }
    }

    #[test]
    fn generated_file_has_comments() {
        let text = generate::<S>().unwrap();
        assert!(text.starts_with("# Test settings.\n# Starting values."), "{text}");
        assert!(text.contains("# How fast.\n# In units.\nspeed = 1.5"), "{text}");
        assert!(text.contains("# Things.\nlist = "), "{text}");
        assert!(text.contains(&format!("# {SECRET_MARK}\napi_token = ")), "a secret by its name: {text}");
        let back: S = toml::from_str(&text).unwrap();
        assert_eq!((back.speed, back.on), (1.5, true));
    }

    #[test]
    fn specs_follow_the_rust_types() {
        let s = specs::<S>();
        let get = |k: &str| s.iter().find(|x| x.key == k).cloned();
        assert_eq!(get("speed").unwrap().kind, CONVAR_FLOAT);
        assert_eq!(get("big").unwrap().kind, CONVAR_STRING, "64-bit numbers are text");
        assert_eq!(get("on").unwrap().kind, CONVAR_BOOL);
        assert!(get("api_token").unwrap().secret);
        assert!(get("list").is_none(), "lists stay in the file");
        assert_eq!(get("speed").unwrap().help, "How fast.");
    }

    #[test]
    fn console_values() {
        let b = toml::Value::Boolean(false);
        assert_eq!(parse_like(&b, "true"), Some(toml::Value::Boolean(true)));
        assert_eq!(parse_like(&b, "0"), Some(toml::Value::Boolean(false)));
        assert_eq!(parse_like(&toml::Value::Integer(0), "30"), Some(toml::Value::Integer(30)));
        assert_eq!(parse_like(&toml::Value::Integer(0), "76561198205470048"), Some(toml::Value::Integer(76561198205470048)));
        assert_eq!(parse_like(&toml::Value::Integer(0), "x"), None);
        assert!(same(&toml::Value::Float(0.1), &parse_like(&toml::Value::Float(0.0), "0.100000").unwrap()));
        assert_eq!(plugin_key(Path::new("/a/plugins/my-plug/config.toml")), "my-plug");
        assert_eq!(plugin_key(Path::new("/a/configs/plugins/hello.toml")), "hello");
        assert_eq!(setting_convar("match", "Knife_Round"), "crs_match_knife_round");
        let _ = CONVAR_INT;
    }
}
