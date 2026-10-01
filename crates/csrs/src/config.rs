//! Plugin settings: one file per plugin, also reachable from the console.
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
//! }
//! impl Default for Settings { ... }
//!
//! let s = ctx.config::<Settings>()?;
//! ```
//!
//! - **The file**: `plugins/<name>/config.toml` (a single-file plugin:
//!   `configs/plugins/<name>.toml`). Made from `Default` when missing, with each
//!   field's `///` comment above it. Settings added by a newer version of the
//!   plugin are added to the file; everything else in it (values, the admin's
//!   own comments, order) is left alone.
//! - **The console**: every plain setting (true/false, number, text) is also a
//!   console variable `crs_<plugin>_<setting>` (`crs_retakes_plant_after`),
//!   for `server.cfg`, map cfgs, the console and RCON.
//!   The core creates them from `config.toml` when the server starts, before
//!   `autoexec.cfg` / `server.cfg` run, so those files can set them.
//! - **One rule**: the latest change wins and `config.toml` always has it. A
//!   value set by a cfg file, the console or RCON is saved to the file; an edit
//!   of the file updates the console variable.
//! - Reading is cheap: the file is only read again when it changed on disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Ctx, Error, Result};

/// A plugin's settings type. `#[derive(Config)]` implements it and takes the
/// file's comments from the doc comments.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a csrs settings type",
    label = "add `csrs::Config` to its derives: #[derive(Serialize, Deserialize, csrs::Config)]"
)]
pub trait Config: Serialize + DeserializeOwned + Default + 'static {
    /// (field, doc comment) of each field, for the file's comments.
    fn docs() -> &'static [(&'static str, &'static str)] {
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
/// Console variable -> the value both it and the file had at the last sync.
static SYNCED: Mutex<Option<HashMap<String, toml::Value>>> = Mutex::new(None);

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

fn read(path: &Path) -> Option<String> {
    let now = stamp(path)?;
    let mut files = FILES.lock().unwrap_or_else(|p| p.into_inner());
    let files = files.get_or_insert_with(HashMap::new);
    if let Some(c) = files.get(path)
        && c.stamp == now
    {
        return Some(c.text.clone());
    }
    let text = std::fs::read_to_string(path).ok()?;
    files.insert(path.to_path_buf(), Cached { stamp: now, text: text.clone() });
    Some(text)
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    crate::files::write_atomic(path, text.as_bytes()).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    if let Some(now) = stamp(path) {
        FILES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), Cached { stamp: now, text: text.to_string() });
    }
    Ok(())
}

/// `# ` comment lines for a doc comment.
fn comment(doc: &str) -> String {
    doc.lines().map(|l| if l.trim().is_empty() { "#\n".to_string() } else { format!("# {}\n", l.trim()) }).collect()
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
    if let Some(mut k) = doc.key_mut(key) {
        k.leaf_decor_mut().set_prefix(prefix.clone());
    }
    if let Some(t) = doc.get_mut(key).and_then(|i| i.as_table_mut()) {
        t.decor_mut().set_prefix(prefix);
    }
}

/// Changes a setting's value in the file, keeping its comments.
fn set_value(doc: &mut toml_edit::DocumentMut, key: &str, value: &toml::Value) -> bool {
    let Some(it) = item(value) else { return false };
    let decor = doc.get(key).and_then(|i| i.as_value()).map(|v| v.decor().clone());
    doc[key] = it;
    if let (Some(decor), Some(v)) = (decor, doc.get_mut(key).and_then(|i| i.as_value_mut())) {
        *v.decor_mut() = decor;
    }
    true
}

/// Does a setting already have a comment above it (the admin's or ours)?
fn has_comment(doc: &toml_edit::DocumentMut, key: &str) -> bool {
    let prefix = |d: &toml_edit::Decor| d.prefix().and_then(|p| p.as_str()).is_some_and(|p| p.contains('#'));
    doc.key(key).is_some_and(|k| prefix(k.leaf_decor())) || doc.get(key).and_then(|i| i.as_table()).is_some_and(|t| prefix(t.decor()))
}

/// A fresh file for `T::default()`, with comments.
pub(crate) fn generate<T: Config>() -> Result<String> {
    let text = toml::to_string_pretty(&T::default())?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| Error(format!("{e}")))?;
    for (key, docs) in T::docs() {
        set_doc_comment(&mut doc, key, docs);
    }
    let mut out = String::new();
    if !T::header().is_empty() {
        out.push_str(&comment(T::header()));
    }
    out.push_str("# Plain settings are also console variables, crs_<plugin>_<setting>, for\n# server.cfg, map cfgs and the console; a value set there is saved here.\n");
    out.push_str(&doc.to_string());
    Ok(out)
}

fn is_plain(v: &toml::Value) -> bool {
    matches!(v, toml::Value::Boolean(_) | toml::Value::Integer(_) | toml::Value::Float(_) | toml::Value::String(_))
}

/// A console variable's text as a value of the setting's type.
fn parse_like(like: &toml::Value, text: &str) -> Option<toml::Value> {
    let t = text.trim();
    Some(match like {
        toml::Value::Boolean(_) => toml::Value::Boolean(match t {
            "1" | "true" | "True" | "TRUE" => true,
            "0" | "false" | "False" | "FALSE" | "" => false,
            _ => return None,
        }),
        toml::Value::Integer(_) => toml::Value::Integer(t.parse::<f64>().ok().filter(|f| f.fract() == 0.0).map(|f| f as i64)?),
        toml::Value::Float(_) => toml::Value::Float(t.parse().ok()?),
        _ => toml::Value::String(text.to_string()),
    })
}

fn same(a: &toml::Value, b: &toml::Value) -> bool {
    match (a, b) {
        // Console floats are 32-bit.
        (toml::Value::Float(x), toml::Value::Float(y)) => (x - y).abs() <= 1e-6 * x.abs().max(1.0),
        _ => a == b,
    }
}

fn as_text(v: &toml::Value) -> String {
    match v {
        toml::Value::Boolean(b) => (if *b { "1" } else { "0" }).into(),
        toml::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn kind(v: &toml::Value) -> crate::ConVarKind {
    match v {
        toml::Value::Boolean(_) => crate::ConVarKind::Bool,
        toml::Value::Integer(_) => crate::ConVarKind::Int,
        toml::Value::Float(_) => crate::ConVarKind::Float,
        _ => crate::ConVarKind::String,
    }
}

/// Plugin id from its config path: `plugins/<id>/config.toml` or `configs/plugins/<id>.toml`.
fn plugin_key(path: &Path) -> String {
    let id = if path.file_name().is_some_and(|n| n == "config.toml") { path.parent().and_then(|p| p.file_name()) } else { path.file_stem() };
    id.map(|s| s.to_string_lossy().to_ascii_lowercase().replace('-', "_")).unwrap_or_default()
}

/// Console variable name of a setting.
pub fn convar_name(plugin: &str, setting: &str) -> String {
    format!("crs_{}_{}", plugin.to_ascii_lowercase().replace('-', "_"), setting.to_ascii_lowercase().replace('-', "_"))
}

pub(crate) fn load<T: Config>(ctx: &Ctx, path: &Path) -> Result<T> {
    let text = match read(path) {
        Some(t) => t,
        None => {
            let t = generate::<T>()?;
            write(path, &t)?;
            t
        }
    };
    let value: T = toml::from_str(&text).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    // Every setting with its current value (defaults filled in).
    let full: toml::Table = toml::from_str(&toml::to_string(&value)?).map_err(|e| Error(e.to_string()))?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| Error(format!("{}: {e}", path.display())))?;
    let mut dirty = false;

    // Settings added by a newer version of the plugin.
    let docs: HashMap<&str, &str> = T::docs().iter().copied().collect();
    for (key, v) in &full {
        let help = docs.get(key.as_str()).copied().unwrap_or("");
        if !doc.contains_key(key)
            && let Some(it) = item(v)
        {
            doc.insert(key, it);
            set_doc_comment(&mut doc, key, help);
            dirty = true;
        } else if !help.is_empty() && !has_comment(&doc, key) {
            // Files made before the plugin documented its settings get the comments too.
            set_doc_comment(&mut doc, key, help);
            dirty = true;
        }
    }

    // Console variables: the latest change wins; console changes are saved here.
    let plugin = plugin_key(path);
    let mut from_console = false;
    {
        let mut synced = SYNCED.lock().unwrap_or_else(|p| p.into_inner());
        let synced = synced.get_or_insert_with(HashMap::new);
        for (key, file_value) in full.iter().filter(|(_, v)| is_plain(v)) {
            let name = convar_name(&plugin, key);
            match synced.get(&name).cloned() {
                None => {
                    let help = docs.get(key.as_str()).and_then(|d| d.lines().next()).unwrap_or("");
                    // The core may have made it already (from config.toml, at server start), and
                    // a cfg file may have set it since: then that value is the latest change.
                    let _ = ctx.create_convar(&name, kind(file_value), as_text(file_value), help);
                    match ctx.convar(&name).and_then(|t| parse_like(file_value, &t)) {
                        Some(c) if !same(&c, file_value) => {
                            if set_value(&mut doc, key, &c) {
                                dirty = true;
                                from_console = true;
                            }
                            synced.insert(name, c);
                        }
                        Some(_) => {
                            synced.insert(name, file_value.clone());
                        }
                        None => {
                            ctx.set_convar(&name, as_text(file_value));
                            synced.insert(name, file_value.clone());
                        }
                    }
                }
                Some(last) => {
                    let console = ctx.convar(&name).and_then(|t| parse_like(file_value, &t));
                    match console {
                        Some(c) if !same(&c, &last) => {
                            if set_value(&mut doc, key, &c) {
                                dirty = true;
                                from_console = true;
                            }
                            synced.insert(name, c);
                        }
                        _ if !same(file_value, &last) => {
                            ctx.set_convar(&name, as_text(file_value));
                            synced.insert(name, file_value.clone());
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    if dirty {
        let text = doc.to_string();
        write(path, &text)?;
        if from_console {
            return toml::from_str(&text).map_err(|e| Error(format!("{}: {e}", path.display())));
        }
    }
    Ok(value)
}

/// Forgets what was read and synced (a fresh load; used by `csrs::testing`).
#[allow(dead_code)]
pub(crate) fn reset() {
    *FILES.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *SYNCED.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Every `#[derive(Config)]` type of the plugin, loaded once when it loads so
/// the console variables exist right away.
pub(crate) fn load_all(ctx: &Ctx) {
    for init in crate::private::CONFIGS.iter() {
        init(ctx);
    }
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
        list: Vec<String>,
    }
    impl Default for S {
        fn default() -> Self {
            S { speed: 1.5, name: "x".into(), on: true, list: vec!["a".into()] }
        }
    }
    impl Config for S {
        fn docs() -> &'static [(&'static str, &'static str)] {
            &[("speed", "How fast.\nIn units."), ("list", "Things.")]
        }
        fn header() -> &'static str {
            "Test settings."
        }
    }

    #[test]
    fn generated_file_has_comments() {
        let text = generate::<S>().unwrap();
        assert!(text.starts_with("# Test settings.\n"), "{text}");
        assert!(text.contains("# How fast.\n# In units.\nspeed = 1.5"), "{text}");
        assert!(text.contains("# Things.\nlist = "), "{text}");
        let back: S = toml::from_str(&text).unwrap();
        assert_eq!((back.speed, back.on), (1.5, true));
    }

    #[test]
    fn console_values() {
        let b = toml::Value::Boolean(false);
        assert_eq!(parse_like(&b, "true"), Some(toml::Value::Boolean(true)));
        assert_eq!(parse_like(&b, "0"), Some(toml::Value::Boolean(false)));
        assert_eq!(parse_like(&toml::Value::Integer(0), "30"), Some(toml::Value::Integer(30)));
        assert_eq!(parse_like(&toml::Value::Integer(0), "x"), None);
        assert!(same(&toml::Value::Float(0.1), &parse_like(&toml::Value::Float(0.0), "0.100000").unwrap()));
        assert_eq!(as_text(&toml::Value::Boolean(true)), "1");
        assert_eq!(plugin_key(Path::new("/a/plugins/my-plug/config.toml")), "my_plug");
        assert_eq!(plugin_key(Path::new("/a/configs/plugins/hello.toml")), "hello");
        assert_eq!(convar_name("match", "Knife_Round"), "crs_match_knife_round");
    }
}
