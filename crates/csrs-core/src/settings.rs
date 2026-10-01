//! Plugin settings as console variables from the moment the server starts.
//!
//! A plugin's plain settings are console variables `crs_<plugin>_<setting>`
//! (the SDK's `csrs::config`). Plugins are compiled and loaded a while after
//! the server starts, but `autoexec.cfg` / `server.cfg` run right away; so the
//! core creates the variables itself, from each plugin's `config.toml`, when it
//! loads. The plugin adopts them when it loads (they are registered as its own),
//! and a value a cfg file set in the meantime wins and is saved to the file.

use std::path::{Path, PathBuf};

use crate::state::{Core, PluginConVar};

/// Console variable of a setting. Must match `csrs::config::convar_name`.
pub fn convar_name(plugin: &str, setting: &str) -> String {
    format!("crs_{}_{}", plugin.to_ascii_lowercase().replace('-', "_"), setting.to_ascii_lowercase().replace('-', "_"))
}

/// A plain setting of a config file: (name, kind, value as console text, help).
#[derive(Debug, PartialEq)]
pub struct Setting {
    pub name: String,
    pub kind: u32,
    pub value: String,
    pub help: String,
}

/// The top-level true/false, number and text settings of a `config.toml`, with
/// the comment above each as help text.
pub fn plain_settings(text: &str) -> Vec<Setting> {
    let Ok(table) = toml::from_str::<toml::Table>(text) else { return Vec::new() };
    // Comments: the `#` lines right above `key = ...`, before the first [table].
    let mut help = std::collections::HashMap::new();
    let mut pending: Vec<String> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            break;
        }
        if let Some(c) = t.strip_prefix('#') {
            pending.push(c.trim().to_string());
        } else if let Some((k, _)) = t.split_once('=') {
            let k = k.trim().trim_matches('"').to_string();
            help.insert(k, pending.iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>().join(" "));
            pending.clear();
        } else if t.is_empty() {
            pending.clear();
        }
    }
    let mut out: Vec<Setting> = table
        .iter()
        .filter_map(|(k, v)| {
            let (kind, value) = match v {
                toml::Value::Boolean(b) => (csrs_abi::CONVAR_BOOL, (if *b { "1" } else { "0" }).to_string()),
                toml::Value::Integer(i) => (csrs_abi::CONVAR_INT, i.to_string()),
                toml::Value::Float(f) => (csrs_abi::CONVAR_FLOAT, f.to_string()),
                toml::Value::String(s) => (csrs_abi::CONVAR_STRING, s.clone()),
                _ => return None,
            };
            Some(Setting { name: k.clone(), kind, value, help: help.get(k).cloned().unwrap_or_default() })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Where a plugin's config file is, without it being loaded (same as `Paths::plugin_config`).
fn config_file(core: &Core, key: &str, source: &Path) -> PathBuf {
    if source.is_dir() { source.join("config.toml") } else { core.paths.configs.join("plugins").join(format!("{key}.toml")) }
}

/// Creates the settings' console variables of every installed plugin.
pub fn preload(core: &mut Core) {
    let mut created = 0;
    let mut plugins = 0;
    for (key, (source, _kind)) in crate::plugins::discover(&core.paths.plugins) {
        let Ok(text) = std::fs::read_to_string(config_file(core, &key, &source)) else { continue };
        let mut any = false;
        for s in plain_settings(&text) {
            let name = convar_name(&key, &s.name);
            if core.convars.contains_key(&name) || crate::ffi::convar_get(&name).is_some() {
                continue;
            }
            let help = if s.help.is_empty() { format!("{key} setting (config.toml)") } else { s.help.clone() };
            let (n, h, d) = (crate::ffi::cstring(&name), crate::ffi::cstring(&help), crate::ffi::cstring(&s.value));
            let handle = unsafe { crate::ffi::shim_convar_create(n.as_ptr(), h.as_ptr(), 0, s.kind as i32, d.as_ptr()) };
            if handle.is_null() {
                continue;
            }
            core.convars.insert(name, PluginConVar { plugin_key: key.clone(), handle });
            created += 1;
            any = true;
        }
        plugins += any as usize;
    }
    if created > 0 {
        crate::log::info(&format!("settings: {created} crs_<plugin>_<setting> console variables from {plugins} plugins' config.toml"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_settings_and_their_comments() {
        let text = "# Match settings.\n# Plain settings are also console variables.\n\n# Play a knife round.\nknife_round = true\n\n# Players per team.\n# (both teams)\nplayers_per_team = 5\nratio = 0.5\nprefix = \"[M]\"\nmaps = [\"a\"]\n\n[nested]\nx = 1\n";
        let s = plain_settings(text);
        assert_eq!(s.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["knife_round", "players_per_team", "prefix", "ratio"]);
        assert_eq!(s[0], Setting { name: "knife_round".into(), kind: csrs_abi::CONVAR_BOOL, value: "1".into(), help: "Play a knife round.".into() });
        assert_eq!(s[1].help, "Players per team. (both teams)");
        assert_eq!((s[1].kind, s[1].value.as_str()), (csrs_abi::CONVAR_INT, "5"));
        assert_eq!(s[3].kind, csrs_abi::CONVAR_FLOAT);
        assert!(plain_settings("not toml [").is_empty());
        assert_eq!(convar_name("my-plugin", "Knife_Round"), "crs_my_plugin_knife_round");
    }
}
