//! Plugin settings as console variables: `crs_<plugin>_<setting>`.
//!
//! `config.toml` holds a plugin's starting values (the SDK makes and documents
//! it, see `csrs::config`). The core owns the console variables:
//!
//! - **At server start** it makes them from every plugin's `config.toml`,
//!   before `autoexec.cfg` / `server.cfg` run, so those can set them (plugins
//!   are compiled and loaded a while later).
//! - **When a plugin loads** it asks the plugin which settings are console
//!   variables and of which type (`__csrs_settings`), and fixes what it guessed
//!   from the file: secrets are removed, types corrected, new settings added.
//! - **Every second** it looks at the variables and the files: a variable set by
//!   a cfg file, the console or RCON is the current value until the server
//!   restarts (the file isn't changed); an edit of the file applies the edited
//!   settings. Either way the plugin's `#[on_config_change]` handlers run.
//! - `cr_settings` lists them; `cr_settings <plugin> save` writes the current
//!   values to the file, `reset` goes back to the file's.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use csrs_abi::manifest::{CONFIG_CHANGE_PREFIX, SECRET_MARK, SETTINGS_EXPORT, SettingSpec, looks_secret, setting_convar};
use csrs_abi::{Bytes, CONVAR_BOOL, CONVAR_FLOAT, CONVAR_INT, CONVAR_STRING, HandlerKind, Str};

use crate::state::{Core, PluginConVar, with_core};

/// One setting that is a console variable.
pub struct Var {
    pub convar: String,
    pub kind: u32,
    pub help: String,
    /// Its value at the last look (console text).
    pub last: String,
}

/// A plugin's settings.
pub struct PluginSettings {
    pub file: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    /// Plain values in the file (console text), by key.
    pub file_values: BTreeMap<String, String>,
    pub vars: BTreeMap<String, Var>,
    /// Secrets the plugin declared (file only).
    pub secrets: Vec<String>,
    /// The file couldn't be read as TOML.
    pub error: Option<String>,
    /// The plugin told us its settings (types, secrets).
    pub adopted: bool,
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// A plain setting read from a file: (key, kind guessed from the value, console text, comment).
#[derive(Debug, PartialEq)]
pub struct FileSetting {
    pub key: String,
    pub kind: u32,
    pub value: String,
    pub comment: String,
}

pub fn as_text(v: &toml::Value) -> Option<(u32, String)> {
    Some(match v {
        toml::Value::Boolean(b) => (CONVAR_BOOL, (if *b { "1" } else { "0" }).to_string()),
        toml::Value::Integer(i) => {
            // Console integers are 32-bit; bigger ones are kept whole as text.
            let kind = if i32::try_from(*i).is_ok() { CONVAR_INT } else { CONVAR_STRING };
            (kind, i.to_string())
        }
        toml::Value::Float(f) => (CONVAR_FLOAT, f.to_string()),
        toml::Value::String(s) => (CONVAR_STRING, s.clone()),
        _ => return None,
    })
}

/// The top-level plain settings of a `config.toml`, with the comment above each.
pub fn read_file(text: &str) -> Result<Vec<FileSetting>, String> {
    let table: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut comments = HashMap::new();
    let mut pending: Vec<String> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            break;
        }
        if let Some(c) = t.strip_prefix('#') {
            pending.push(c.trim().to_string());
        } else if let Some((k, _)) = t.split_once('=') {
            comments.insert(k.trim().trim_matches('"').to_string(), pending.iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>().join("\n"));
            pending.clear();
        } else if t.is_empty() {
            pending.clear();
        }
    }
    let mut out: Vec<FileSetting> = table
        .iter()
        .filter_map(|(k, v)| {
            let (kind, value) = as_text(v)?;
            Some(FileSetting { key: k.clone(), kind, value, comment: comments.get(k).cloned().unwrap_or_default() })
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// Normalizes console text for comparing (`true` vs `1`, `20` vs `20.000000`).
fn norm(kind: u32, text: &str) -> String {
    let t = text.trim();
    match kind {
        CONVAR_BOOL => (if matches!(t, "1" | "true" | "True" | "TRUE") { "1" } else { "0" }).into(),
        CONVAR_INT | CONVAR_FLOAT => t.parse::<f64>().map(|f| format!("{:.6}", f)).unwrap_or_else(|_| t.to_string()),
        _ => text.to_string(),
    }
}

fn config_file(core: &Core, key: &str, source: &Path) -> PathBuf {
    if source.is_dir() { source.join("config.toml") } else { core.paths.configs.join("plugins").join(format!("{key}.toml")) }
}

fn create(core: &mut Core, key: &str, name: &str, kind: u32, value: &str, help: &str) -> bool {
    // A hot reload keeps the value the variable had.
    let value = core.saved_convars.remove(name).unwrap_or_else(|| value.to_string());
    let help = if help.is_empty() { format!("{key} setting (config.toml)") } else { help.to_string() };
    let (n, h, d) = (crate::ffi::cstring(name), crate::ffi::cstring(&help), crate::ffi::cstring(&value));
    let handle = unsafe { crate::ffi::shim_convar_create(n.as_ptr(), h.as_ptr(), 0, kind as i32, d.as_ptr()) };
    if handle.is_null() {
        return false;
    }
    core.convars.insert(name.to_string(), PluginConVar { plugin_key: key.to_string(), handle });
    true
}

fn destroy(core: &mut Core, name: &str) {
    if let Some(cv) = core.convars.remove(name) {
        unsafe { crate::ffi::shim_convar_destroy(cv.handle) };
    }
}

/// Builds (or rebuilds) a plugin's settings from its file and, when known, its specs.
fn register(core: &mut Core, key: &str, file: PathBuf, specs: Option<Vec<SettingSpec>>) {
    let text = std::fs::read_to_string(&file).ok();
    let read = text.as_deref().map(read_file);
    let (settings, error) = match read {
        Some(Ok(s)) => (s, None),
        Some(Err(e)) => (Vec::new(), Some(e)),
        None => (Vec::new(), None),
    };
    let adopted = specs.is_some();
    let specs: HashMap<String, SettingSpec> = specs.unwrap_or_default().into_iter().map(|s| (s.key.clone(), s)).collect();
    let mut entry = core.settings.remove(key).unwrap_or(PluginSettings {
        file: file.clone(),
        stamp: None,
        file_values: BTreeMap::new(),
        vars: BTreeMap::new(),
        secrets: Vec::new(),
        error: None,
        adopted: false,
    });
    entry.file = file.clone();
    entry.stamp = stamp(&file);
    entry.error = error;
    entry.adopted = adopted;
    entry.file_values = settings.iter().map(|s| (s.key.clone(), s.value.clone())).collect();
    entry.secrets = specs.values().filter(|s| s.secret).map(|s| s.key.clone()).collect();
    let mut wanted: BTreeMap<String, (u32, String, String)> = BTreeMap::new();
    for s in &settings {
        let spec = specs.get(&s.key);
        let secret = spec.map(|x| x.secret).unwrap_or(false) || s.comment.contains(SECRET_MARK) || looks_secret(&s.key);
        if secret || (adopted && spec.is_none()) {
            continue;
        }
        let kind = spec.map(|x| x.kind).unwrap_or(s.kind);
        let help = spec.map(|x| x.help.clone()).filter(|h| !h.is_empty()).unwrap_or_else(|| s.comment.lines().next().unwrap_or("").to_string());
        wanted.insert(s.key.clone(), (kind, s.value.clone(), help));
    }
    // Remove what is no longer a console variable (secrets, settings gone), fix types.
    let old: Vec<(String, String, u32)> = entry.vars.iter().map(|(k, v)| (k.clone(), v.convar.clone(), v.kind)).collect();
    for (k, name, kind) in old {
        match wanted.get(&k) {
            Some((want, _, _)) if *want == kind => {}
            Some(_) => {
                // Another type: make it again with its current value.
                if let Some(cur) = crate::ffi::convar_get(&name) {
                    core.saved_convars.insert(name.clone(), cur);
                }
                destroy(core, &name);
                entry.vars.remove(&k);
            }
            None => {
                destroy(core, &name);
                entry.vars.remove(&k);
            }
        }
    }
    for (k, (kind, value, help)) in wanted {
        let name = setting_convar(key, &k);
        let exists = entry.vars.contains_key(&k) && crate::ffi::convar_get(&name).is_some();
        if !exists {
            if core.convars.get(&name).is_some_and(|c| c.plugin_key != key) || (!core.convars.contains_key(&name) && crate::ffi::convar_get(&name).is_some()) {
                crate::log::warn(&format!("settings: console variable {name} already exists (another plugin or the game); {key}'s setting '{k}' is file-only"));
                continue;
            }
            if core.convars.contains_key(&name) {
                destroy(core, &name);
            }
            if !create(core, key, &name, kind, &value, &help) {
                continue;
            }
        }
        let last = crate::ffi::convar_get(&name).map(|v| norm(kind, &v)).unwrap_or_default();
        entry.vars.insert(k, Var { convar: name, kind, help, last });
    }
    core.settings.insert(key.to_string(), entry);
}

/// At server start: every installed plugin's settings, from the files.
pub fn preload(core: &mut Core) {
    let mut n = 0;
    for (key, (source, _)) in csrs_build::package::discover(&core.paths.plugins) {
        let file = config_file(core, &key, &source);
        if !file.exists() {
            continue;
        }
        register(core, &key, file, None);
        n += core.settings.get(&key).map(|s| s.vars.len()).unwrap_or(0);
    }
    if n > 0 {
        crate::log::info(&format!("settings: {n} crs_<plugin>_<setting> console variables from the plugins' config.toml"));
    }
}

/// After a plugin loaded: its own word on its settings.
pub fn adopt(key: &str) {
    let specs = crate::dispatch::call_export(key, SETTINGS_EXPORT, &[], -1).and_then(|b| rmp_serde::from_slice::<Vec<SettingSpec>>(&b).ok());
    let Some(specs) = specs else { return };
    with_core(|core| {
        let Some(p) = core.plugins.get(key) else { return };
        let file = core.paths.plugin_config(&p.key);
        if !file.exists() && specs.is_empty() {
            return;
        }
        register(core, key, file, Some(specs));
    });
}

/// After a plugin was unloaded for good: its variables are gone with it.
pub fn forget(key: &str) {
    with_core(|core| {
        if let Some(s) = core.settings.get_mut(key) {
            s.vars.clear();
            s.adopted = false;
        }
    });
}

/// Every second: edited files and changed variables. Runs the plugins' change handlers.
pub fn watch() {
    let changes: Vec<(String, Vec<String>)> = with_core(|core| {
        let mut out = Vec::new();
        let keys: Vec<String> = core.settings.keys().cloned().collect();
        for key in keys {
            let loaded = core.plugins.get(&key).is_some();
            let mut changed = Vec::new();
            let Some(s) = core.settings.get_mut(&key) else { continue };
            // The file was edited: the edited settings apply.
            if stamp(&s.file) != s.stamp {
                s.stamp = stamp(&s.file);
                match std::fs::read_to_string(&s.file).map_err(|e| e.to_string()).and_then(|t| read_file(&t)) {
                    Ok(settings) => {
                        s.error = None;
                        let new: BTreeMap<String, String> = settings.into_iter().map(|x| (x.key, x.value)).collect();
                        for (k, var) in s.vars.iter_mut() {
                            let (Some(v), old) = (new.get(k), s.file_values.get(k)) else { continue };
                            if old.is_some_and(|o| norm(var.kind, o) == norm(var.kind, v)) {
                                continue;
                            }
                            let current = crate::ffi::convar_get(&var.convar).map(|c| norm(var.kind, &c));
                            if current.as_deref() != Some(norm(var.kind, v).as_str()) {
                                crate::ffi::convar_set(&var.convar, v);
                                var.last = norm(var.kind, v);
                                changed.push(k.clone());
                            }
                        }
                        s.file_values = new;
                    }
                    Err(e) => {
                        if s.error.as_deref() != Some(e.as_str()) {
                            crate::log::error(&format!("settings: {}: {e} (keeping the current values)", s.file.display()));
                        }
                        s.error = Some(e);
                    }
                }
            }
            // A variable was set (cfg file, console, RCON).
            for (k, var) in s.vars.iter_mut() {
                let Some(now) = crate::ffi::convar_get(&var.convar).map(|c| norm(var.kind, &c)) else { continue };
                if now != var.last {
                    var.last = now;
                    if !changed.contains(k) {
                        changed.push(k.clone());
                    }
                }
            }
            if loaded && !changed.is_empty() {
                out.push((key.clone(), changed));
            }
        }
        out
    })
    .unwrap_or_default();
    for (key, changed) in changes {
        notify(&key, &changed);
    }
}

fn notify(key: &str, changed: &[String]) {
    let targets: Vec<(crate::state::Target, String)> = with_core(|c| {
        c.plugins
            .get(key)
            .map(|p| {
                p.handlers
                    .iter()
                    .filter(|h| h.kind == HandlerKind::Named && h.name.starts_with(CONFIG_CHANGE_PREFIX))
                    .map(|h| (crate::state::Target { plugin: p.id, plugin_key: p.key.clone(), func: h.func }, h.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    })
    .unwrap_or_default();
    let payload = rmp_serde::to_vec_named(&changed).unwrap_or_default();
    for (t, name) in targets {
        let mut call = crate::dispatch::raw_call(HandlerKind::Named);
        call.payload = Bytes::new(&payload);
        call.event_name = Str::new(&name);
        crate::dispatch::invoke(&t, &mut call, "on_config_change");
    }
}

/// `cr_settings [plugin] [save|reset]`.
pub fn command(args: &[String]) -> String {
    let plugin = args.first().map(|s| s.to_ascii_lowercase());
    let op = args.get(1).map(|s| s.to_ascii_lowercase());
    let out = with_core(|core| match (plugin, op.as_deref()) {
        (None, _) => {
            let mut out = String::from("[csrs] plugin settings (cr_settings <plugin> to see them):");
            for (k, s) in &core.settings {
                let temp = s.vars.iter().filter(|(key, v)| s.file_values.get(*key).is_some_and(|f| norm(v.kind, f) != v.last)).count();
                out.push_str(&format!(
                    "\n  {k:<16} {} console variable(s){}{}",
                    s.vars.len(),
                    if temp > 0 { format!(", {temp} changed since start (not saved)") } else { String::new() },
                    if s.error.is_some() { ", config.toml has an error" } else { "" }
                ));
            }
            out
        }
        (Some(p), None) => describe(core, &p),
        (Some(p), Some("save")) => save(core, &p),
        (Some(p), Some("reset")) => reset(core, &p),
        (Some(_), Some(other)) => format!("[csrs] unknown '{other}': cr_settings [plugin] [save|reset]"),
    });
    out.unwrap_or_default()
}

fn describe(core: &Core, key: &str) -> String {
    let Some(s) = core.settings.get(key) else { return format!("[csrs] no settings for '{key}' (plugin without settings, or no config.toml yet)") };
    let mut out = format!("[csrs] {key} settings ({}):", s.file.display());
    if let Some(e) = &s.error {
        out.push_str(&format!("\n  config.toml has an error, the plugin uses its defaults for it: {e}"));
    }
    for (k, v) in &s.vars {
        let file = s.file_values.get(k).map(|f| norm(v.kind, f));
        let note = match file {
            Some(f) if f != v.last => format!("   (config.toml: {}; changed since start, not saved)", s.file_values[k]),
            _ => String::new(),
        };
        let shown = crate::ffi::convar_get(&v.convar).unwrap_or_default();
        out.push_str(&format!("\n  {:<40} {shown}{note}", v.convar));
        if !v.help.is_empty() {
            out.push_str(&format!("\n      {}", v.help));
        }
    }
    for secret in &s.secrets {
        out.push_str(&format!("\n  {:<40} (secret: in config.toml only)", secret));
    }
    if s.vars.is_empty() {
        out.push_str("\n  (no console variables: lists, tables and secrets stay in config.toml)");
    }
    out
}

/// Writes the current values into config.toml, keeping everything else in it.
fn save(core: &mut Core, key: &str) -> String {
    let Some(s) = core.settings.get_mut(key) else { return format!("[csrs] no settings for '{key}'") };
    let text = match std::fs::read_to_string(&s.file) {
        Ok(t) => t,
        Err(e) => return format!("[csrs] {}: {e}", s.file.display()),
    };
    let mut doc: toml_edit::DocumentMut = match text.parse() {
        Ok(d) => d,
        Err(e) => return format!("[csrs] {}: {e}", s.file.display()),
    };
    let mut saved = Vec::new();
    for (k, v) in &s.vars {
        let Some(current) = crate::ffi::convar_get(&v.convar) else { continue };
        let Some(old) = doc.get(k).and_then(|i| i.as_value()).cloned() else { continue };
        if s.file_values.get(k).is_some_and(|f| norm(v.kind, f) == norm(v.kind, &current)) {
            continue;
        }
        let t = current.trim();
        let new: toml_edit::Value = match &old {
            toml_edit::Value::Boolean(_) => matches!(t, "1" | "true" | "True" | "TRUE").into(),
            toml_edit::Value::Integer(_) => match t.parse::<i64>() {
                Ok(i) => i.into(),
                Err(_) => continue,
            },
            toml_edit::Value::Float(_) => match t.parse::<f64>() {
                Ok(f) => f.into(),
                Err(_) => continue,
            },
            _ => current.as_str().into(),
        };
        let decor = old.decor().clone();
        doc[k.as_str()] = toml_edit::Item::Value(new);
        if let Some(val) = doc.get_mut(k).and_then(|i| i.as_value_mut()) {
            *val.decor_mut() = decor;
        }
        saved.push(format!("{k} = {current}"));
    }
    if saved.is_empty() {
        return format!("[csrs] {key}: nothing to save, config.toml already has the current values");
    }
    let tmp = s.file.with_extension("toml.csrs-tmp");
    if let Err(e) = std::fs::write(&tmp, doc.to_string()).and_then(|_| std::fs::rename(&tmp, &s.file)) {
        return format!("[csrs] {}: {e}", s.file.display());
    }
    if let Ok(settings) = read_file(&doc.to_string()) {
        s.file_values = settings.into_iter().map(|x| (x.key, x.value)).collect();
    }
    s.stamp = stamp(&s.file);
    format!("[csrs] {key}: saved to config.toml: {}", saved.join(", "))
}

/// Sets every variable back to the file's value.
fn reset(core: &mut Core, key: &str) -> String {
    let Some(s) = core.settings.get(key) else { return format!("[csrs] no settings for '{key}'") };
    let mut n = 0;
    for (k, v) in &s.vars {
        if let Some(f) = s.file_values.get(k)
            && crate::ffi::convar_get(&v.convar).is_none_or(|c| norm(v.kind, &c) != norm(v.kind, f))
        {
            crate::ffi::convar_set(&v.convar, f);
            n += 1;
        }
    }
    format!("[csrs] {key}: {n} setting(s) back to config.toml's values")
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(s[5].comment.contains(SECRET_MARK));
        assert!(read_file("not toml [").is_err());
    }

    #[test]
    fn values_compare_by_meaning() {
        assert_eq!(norm(CONVAR_BOOL, "true"), norm(CONVAR_BOOL, "1"));
        assert_eq!(norm(CONVAR_FLOAT, "20"), norm(CONVAR_FLOAT, "20.000000"));
        assert_ne!(norm(CONVAR_INT, "20"), norm(CONVAR_INT, "21"));
    }
}
