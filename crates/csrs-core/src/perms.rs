//! permissions.toml: read at start, read again when it changes
//! (`auto_reload`) or on `cr_perms reload`, written after changes made in
//! the game. A file that couldn't be read may hold edits the engine doesn't
//! have, so it is not written over until it reads again.

use csrs_perms::{Data, PermissionEngine};
use csrs_util::fs::Watched;

use crate::state::{Config, Core, paths};

const DEFAULT_PERMISSIONS: &str = r#"# csrs permissions (LuckPerms-style). Edited by `cr_perms` and reloaded on change.
#
# Nodes are dotted (plugin.category.action). "plugin.*" and "*" are wildcards,
# "-node" negates, and exact nodes beat wildcards. Users inherit groups; groups
# inherit groups (higher weight wins). Entries can be tables for contexts and
# expiry: { key = "fun.fly", context = { map = "de_dust2" }, expires = 1790000000 }

[groups.default]
weight = 0
permissions = []

[groups.admin]
weight = 100
permissions = ["*"]
meta = { immunity = "100" }

# [users.76561198000000000]
# name = "someone"
# parents = ["admin"]
# permissions = ["-slay.all"]
"#;

/// At start: the engine, the file it watches, and why the file couldn't be read.
pub fn load(config: &Config) -> (PermissionEngine, Watched, Option<String>) {
    let path = paths().permissions();
    crate::write_default(&path, DEFAULT_PERMISSIONS);
    let file = Watched::new(path);
    match Data::load(file.path()) {
        Ok(d) => (PermissionEngine::new(d), file, None),
        Err(e) => {
            crate::log::error(&format!(
                "permissions.toml: {e}; starting with no permissions, and the file is not written until it reads again (fix it, then {})",
                config.console_command("perms reload")
            ));
            (PermissionEngine::default(), file, Some(e.to_string()))
        }
    }
}

/// Reads the file again; when it can't be read the permissions stay as they were.
pub fn reload(c: &mut Core) -> Result<(), String> {
    c.perms_file.seen();
    match Data::load(c.perms_file.path()) {
        Ok(d) => {
            c.perms.replace_data(d);
            c.perms_unreadable = None;
            crate::log::info("permissions.toml reloaded");
            Ok(())
        }
        Err(e) => {
            crate::log::error(&format!("permissions.toml: {e} (keeping the previous permissions; the file is not written until it reads again)"));
            c.perms_unreadable = Some(e.to_string());
            Err(e.to_string())
        }
    }
}

/// Every second: an edited file applies.
pub fn watch(c: &mut Core) {
    if c.config.auto_reload && c.perms_file.changed() {
        let _ = reload(c);
    }
}

/// Writes the engine's data to the file, unless the file couldn't be read.
pub fn save(c: &mut Core) -> Result<(), String> {
    if let Some(e) = &c.perms_unreadable {
        return Err(format!("permissions.toml was not saved: it couldn't be read ({e}); fix it, then {}", c.config.console_command("perms reload")));
    }
    c.perms.data().save(c.perms_file.path()).map_err(|e| format!("failed to save permissions: {e}"))?;
    c.perms_file.seen();
    Ok(())
}
