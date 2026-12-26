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
//! let s = ctx.config::<Settings>()?;            // current values, your own copy
//! let s = ctx.config_shared::<Settings>();      // the same, shared: for code that runs every tick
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
//! - Every plugin also has the SDK's `chat_prefix` setting (see `csrs::colors`).

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use csrs_abi::settings::{SECRET_MARK, SettingSpec, comment_of, console_text, from_console, kind_of, looks_secret, same, setting_convar};
use csrs_util::fs::{Stamp, stamp};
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
    /// One entry per field, filled in by `#[derive(Config)]`.
    fn fields() -> &'static [FieldInfo] {
        &[]
    }
    /// The type's doc comment: the file's first lines.
    fn header() -> &'static str {
        ""
    }
}

struct Cached {
    stamp: Stamp,
    text: String,
}

/// Files read, by path: re-read only when their modification time or size changes.
static FILES: Mutex<Option<HashMap<PathBuf, Cached>>> = Mutex::new(None);
/// A settings type read from a file.
type Key = (PathBuf, &'static str);
type Parsed = HashMap<Key, (Stamp, Result<toml::Table>)>;
/// The settings of an unchanged file, parsed (defaults filled in), or why they
/// can't be: plugins read their config often (in menus, per item), and parsing
/// it each time cost milliseconds on the game thread.
static PARSED: Mutex<Option<Parsed>> = Mutex::new(None);
/// The same with the console variables applied, made again only when the file
/// or one of the variables changed.
static CURRENT: Mutex<Option<HashMap<Key, Current>>> = Mutex::new(None);

/// Shared settings are looked at again after this many ticks (a quarter of a
/// second), or at once after a change this plugin made or was told about.
/// Reading every console variable from the game costs far more than the rest.
const LOOK_EVERY: i32 = 16;

struct Current {
    /// The file it was made from.
    stamp: Stamp,
    /// The tick the file and the console variables were last looked at in (`None`: look again).
    looked: Option<i32>,
    vars: Vec<Var>,
    /// Every setting with its current value.
    table: Arc<toml::Table>,
    /// `table` as the settings type (or why it isn't one), once `load_shared` made it.
    shared: Option<Result<Arc<dyn Any + Send + Sync>>>,
}

/// A setting's console variable, and its text at the last look.
struct Var {
    key: String,
    convar: String,
    text: Option<String>,
}

/// Each settings type's console-variable settings (they never change).
static SPECS: Mutex<Option<HashMap<&'static str, Vec<SettingSpec>>>> = Mutex::new(None);

/// A console variable was set: the next read looks at them again.
pub(crate) fn convars_changed() {
    for c in CURRENT.lock().unwrap_or_else(|p| p.into_inner()).iter_mut().flat_map(|m| m.values_mut()) {
        c.looked = None;
    }
}

/// What `stamp` said about each file in tick `.0`, first asked at `.1`.
type Looked = (i32, std::time::Instant, HashMap<PathBuf, Option<Stamp>>);
static LOOKED: Mutex<Option<Looked>> = Mutex::new(None);
/// A look is trusted this long at most, for when ticks don't advance (hibernation).
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(250);

/// The file's stamp, read from disk once per tick: a menu reads the settings
/// of every plugin many times in one tick, and each look was a system call
/// on the game thread. An edit is seen in the next tick.
fn stamp_in_tick(tick: i32, path: &Path) -> Option<Stamp> {
    look(&mut LOOKED.lock().unwrap_or_else(|p| p.into_inner()), tick, path)
}

fn look(looked: &mut Option<Looked>, tick: i32, path: &Path) -> Option<Stamp> {
    match looked.as_mut() {
        Some((t, since, seen)) if *t == tick && since.elapsed() < LOOK_AGAIN => {
            if let Some(s) = seen.get(path) {
                return *s;
            }
            let s = stamp(path);
            seen.insert(path.to_path_buf(), s);
            s
        }
        _ => {
            let s = stamp(path);
            *looked = Some((tick, std::time::Instant::now(), HashMap::from([(path.to_path_buf(), s)])));
            s
        }
    }
}

/// This plugin wrote a file: what was seen of the files this tick is out of date.
fn looked_again() {
    *LOOKED.lock().unwrap_or_else(|p| p.into_inner()) = None;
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
    csrs_util::fs::write_atomic(path, text.as_bytes()).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    looked_again();
    if let Some(now) = stamp(path) {
        FILES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), Cached { stamp: now, text: text.to_string() });
    }
    Ok(())
}

/// Forgets what was read: the fake server starts each test like a fresh load.
#[cfg(feature = "testing")]
pub(crate) fn reset() {
    *FILES.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *PARSED.lock().unwrap_or_else(|p| p.into_inner()) = None;
    *CURRENT.lock().unwrap_or_else(|p| p.into_inner()) = None;
    looked_again();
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

/// The current settings as a `T` of the caller's own.
pub(crate) fn load<T: Config>(ctx: &Ctx, path: &Path) -> Result<T> {
    let key = (path.to_path_buf(), std::any::type_name::<T>());
    let table = with_current::<T, _>(ctx, &key, |c| c.table.clone())?;
    parse(path, &table)
}

/// The current settings, looked at every [`LOOK_EVERY`] ticks and made into a
/// `T` only when one of them changed.
pub(crate) fn load_shared<T: Config + Send + Sync>(ctx: &Ctx, path: &Path) -> Result<Arc<T>> {
    let key = (path.to_path_buf(), std::any::type_name::<T>());
    let tick = ctx.tick();
    let recent = CURRENT.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(&key)).filter(|c| c.looked.is_some_and(|at| (0..LOOK_EVERY).contains(&(tick - at)))).and_then(|c| c.shared.clone());
    let shared = match recent {
        Some(s) => s?,
        None => with_current::<T, _>(ctx, &key, |c| {
            let table = &c.table;
            c.shared.get_or_insert_with(|| parse::<T>(path, table).map(|v| Arc::new(v) as Arc<dyn Any + Send + Sync>)).clone()
        })??,
    };
    shared.downcast().map_err(|_| Error(format!("{}: two settings types are called {}", path.display(), key.1)))
}

fn parse<T: Config>(path: &Path, table: &toml::Table) -> Result<T> {
    table.clone().try_into().map_err(|e| Error(format!("{}: {e}", path.display())))
}

/// Runs `f` on the current settings, brought up to date first: the file and
/// the console variables are looked at once per tick, and only a change makes
/// anything again.
fn with_current<T: Config, R>(ctx: &Ctx, key: &Key, f: impl FnOnce(&mut Current) -> R) -> Result<R> {
    let path = key.0.as_path();
    // Tests edit the file and read it again without a tick in between.
    let mut stamp_now = if cfg!(feature = "testing") { stamp(path) } else { stamp_in_tick(ctx.tick(), path) };
    let parsed = stamp_now.and_then(|now| PARSED.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(key)).filter(|(s, _)| *s == now).map(|(_, r)| r.as_ref().map(|_| ()).map_err(Error::clone)));
    match parsed {
        Some(r) => r?,
        None => {
            let full = read_settings::<T>(ctx, path);
            // Read again: the file may have been made or completed just now.
            stamp_now = stamp(path);
            if let Some(now) = stamp_now {
                PARSED.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key.clone(), (now, full.clone()));
            }
            full?;
        }
    }
    let Some(now) = stamp_now else { return Err(Error(format!("{}: the file is gone", path.display()))) };

    let tick = ctx.tick();
    // Taken out while the console variables are read: that calls the core.
    let kept = CURRENT.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|m| m.remove(key)).filter(|c| c.stamp == now);
    let mut current = match kept {
        Some(mut c) => {
            if c.looked != Some(tick) {
                let mut changed = false;
                for v in &mut c.vars {
                    let text = ctx.convar(&v.convar);
                    if text != v.text {
                        v.text = text;
                        changed = true;
                    }
                }
                c.looked = Some(tick);
                if changed {
                    c.table = Arc::new(with_convars(parsed_table(key), &c.vars));
                    c.shared = None;
                }
            }
            c
        }
        None => {
            let plugin = ctx.key();
            let vars: Vec<Var> = specs::<T>()
                .into_iter()
                .filter(|s| !s.secret)
                .map(|s| {
                    let convar = setting_convar(&plugin, &s.key);
                    Var { text: ctx.convar(&convar), convar, key: s.key }
                })
                .collect();
            let table = Arc::new(with_convars(parsed_table(key), &vars));
            Current { stamp: now, looked: Some(tick), vars, table, shared: None }
        }
    };
    let r = f(&mut current);
    CURRENT.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(key.clone(), current);
    Ok(r)
}

/// The file's settings, as `with_current` left them in [`PARSED`].
fn parsed_table(key: &Key) -> toml::Table {
    PARSED.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|m| m.get(key)).and_then(|(_, r)| r.as_ref().ok().cloned()).unwrap_or_default()
}

/// Reads the file (making or completing it): every setting with its value from
/// it, defaults filled in. Settings edited since the last read are applied to
/// their console variables.
fn read_settings<T: Config>(ctx: &Ctx, path: &Path) -> Result<toml::Table> {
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

    let plugin = ctx.key();
    // The file was edited since the last read: the edited settings apply now.
    // The core notices the edit within a second; a read before that sees it too.
    if let Some(old) = before.and_then(|t| toml::from_str::<toml::Table>(&t).ok()) {
        for spec in specs::<T>().into_iter().filter(|s| !s.secret) {
            if let Some(v) = table.get(&spec.key)
                && old.get(&spec.key).is_none_or(|o| !same(o, v))
            {
                ctx.set_convar(&setting_convar(&plugin, &spec.key), console_text(v).unwrap_or_default());
            }
        }
    }

    Ok(full)
}

/// The file's settings with the console variables' values (set by a cfg, the console...).
fn with_convars(mut full: toml::Table, vars: &[Var]) -> toml::Table {
    for v in vars {
        let Some(file_value) = full.get(&v.key) else { continue };
        if let Some(current) = v.text.as_deref().and_then(|t| from_console(file_value, t))
            && !same(&current, file_value)
        {
            full.insert(v.key.clone(), current);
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
    // After the plugin's own settings: a new config.toml starts with theirs.
    crate::colors::apply_setting(ctx);
}

/// Every console-variable setting of the plugin (the `__csrs_settings` export).
pub(crate) fn all_specs() -> Vec<SettingSpec> {
    crate::private::CONFIGS.iter().flat_map(|r| (r.specs)()).chain(specs::<crate::colors::ChatPrefix>()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs_abi::{CONVAR_BOOL, CONVAR_FLOAT, CONVAR_STRING};

    /// With its own memory of the looks: the fake server's tests, running at the
    /// same time, clear the shared one.
    #[test]
    fn a_file_is_looked_at_once_per_tick() {
        let dir = std::env::temp_dir().join(format!("csrs-looked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, "a = 1\n").unwrap();
        let mut looked = None;
        let first = look(&mut looked, 7, &file).unwrap();
        std::fs::write(&file, "a = 1\nb = 2\n").unwrap();
        assert_eq!(look(&mut looked, 7, &file), Some(first), "the same tick doesn't go to the disk again");
        assert_ne!(look(&mut looked, 8, &file), Some(first), "the next tick sees the edit");
        std::fs::write(&file, "a = 1\nb = 2\nc = 3\n").unwrap();
        looked = None;
        assert_eq!(look(&mut looked, 8, &file).map(|s| s.len), Some(18), "forgotten (as after the plugin's own write): seen at once");
        std::fs::remove_dir_all(&dir).ok();
    }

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
}
