//! Server controls (restart, warmup, pause, bots, cheats), announcements and
//! plugin management: the logic behind the server and plugin actions.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner};

use crate::actions::{Done, need, s, tell_all, tr};
use crate::store::LogEntry;
use crate::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerOp {
    Restart,
    RestartMap,
    WarmupStart,
    WarmupEnd,
    Pause,
    Unpause,
    BotCt,
    BotT,
    KickBots,
    CheatsOn,
    CheatsOff,
}

impl ServerOp {
    #[cfg(test)]
    pub const ALL: [ServerOp; 11] = [
        ServerOp::Restart,
        ServerOp::RestartMap,
        ServerOp::WarmupStart,
        ServerOp::WarmupEnd,
        ServerOp::Pause,
        ServerOp::Unpause,
        ServerOp::BotCt,
        ServerOp::BotT,
        ServerOp::KickBots,
        ServerOp::CheatsOn,
        ServerOp::CheatsOff,
    ];

    /// Name in the audit log (`srv_<name>` is its translated label).
    pub fn name(self) -> &'static str {
        match self {
            ServerOp::Restart => "restart",
            ServerOp::RestartMap => "restartmap",
            ServerOp::WarmupStart => "warmup",
            ServerOp::WarmupEnd => "endwarmup",
            ServerOp::Pause => "pause",
            ServerOp::Unpause => "unpause",
            ServerOp::BotCt => "botct",
            ServerOp::BotT => "bott",
            ServerOp::KickBots => "kickbots",
            ServerOp::CheatsOn => "cheatson",
            ServerOp::CheatsOff => "cheatsoff",
        }
    }

    #[cfg(test)]
    pub fn parse(s: &str) -> Option<ServerOp> {
        let s = s.to_ascii_lowercase();
        ServerOp::ALL.into_iter().find(|o| o.name() == s)
    }

    pub fn node(self) -> &'static str {
        match self {
            ServerOp::CheatsOn | ServerOp::CheatsOff => "admin.cheats",
            _ => "admin.server",
        }
    }

    /// Translation key of its label (`srv_<name>`).
    pub fn key(self) -> String {
        format!("srv_{}", self.name())
    }

    fn command(self, map: &str) -> Option<String> {
        Some(
            match self {
                ServerOp::Restart => "mp_restartgame 1",
                ServerOp::RestartMap => return util::map_command(map),
                ServerOp::WarmupStart => "mp_warmup_start",
                ServerOp::WarmupEnd => "mp_warmup_end",
                ServerOp::Pause => "mp_pause_match",
                ServerOp::Unpause => "mp_unpause_match",
                ServerOp::BotCt => "bot_add_ct",
                ServerOp::BotT => "bot_add_t",
                ServerOp::KickBots => "bot_kick",
                ServerOp::CheatsOn => "sv_cheats 1",
                ServerOp::CheatsOff => "sv_cheats 0",
            }
            .to_string(),
        )
    }
}

/// Humans and bots connected.
pub fn counts(ctx: &Ctx) -> (usize, usize) {
    let all: Vec<Player> = ctx.players().collect();
    let bots = all.iter().filter(|p| p.is_bot()).count();
    (all.len() - bots, bots)
}

pub fn run(ctx: &Ctx, op: ServerOp) -> Done {
    need(ctx, op.node())?;
    let Some(cmd) = op.command(&ctx.map_name()) else { return Err(tr(ctx, "failed", &[])) };
    ctx.server_command(&cmd);
    LogEntry::new(ctx, "server").extra(op.name()).write(ctx);
    if !matches!(op, ServerOp::BotCt | ServerOp::BotT) {
        tell_all(ctx, "did_server", &[("admin", s(ctx.caller().name())), ("what", crate::actions::A::Key(op.key()))]);
    }
    Ok(tr(ctx, "ok_server", &[("what", crate::actions::A::Key(op.key()))]))
}

// ---------------------------------------------------------------------------
// Announcements
// ---------------------------------------------------------------------------

/// A preset (`announce_<id>` translation) or free text, as a reader sees it.
pub fn announcement_text(ctx: &Ctx, reader: Option<Player>, raw: &str) -> String {
    if !raw.contains(char::is_whitespace) {
        let key = format!("announce_{}", raw.to_ascii_lowercase());
        let t = ctx.t(reader, &key, &[]);
        if t != key {
            return t;
        }
    }
    raw.to_string()
}

/// Chat line + banner to everyone.
pub fn announce(ctx: &Ctx, raw: &str) -> Done {
    need(ctx, "admin.announce")?;
    let raw: String = raw.chars().filter(|c| !c.is_control()).take(200).collect::<String>().trim().to_string();
    if raw.is_empty() {
        return Err(tr(ctx, "announce_empty", &[]));
    }
    let admin = ctx.caller().name();
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let msg = announcement_text(ctx, Some(p), &raw);
        p.print_chat(ctx.t(Some(p), "announce_chat", &[("admin", &admin), ("text", &msg)]));
        if ui::enabled(p) {
            Banner::new(csrs::colors::strip(&msg)).subtitle(ctx.t(Some(p), "ui_announce_by", &[("admin", &admin)])).accent(Accent::Red).secs(6.0).show(p);
        }
    }
    LogEntry::new(ctx, "announce").extra(&raw).write(ctx);
    Ok(tr(ctx, "ok_announce", &[]))
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    pub key: String,
    pub loaded: bool,
    pub installed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginOp {
    Load,
    Reload,
    Unload,
}

impl PluginOp {
    fn verb(self) -> &'static str {
        match self {
            PluginOp::Load => "load",
            PluginOp::Reload => "reload",
            PluginOp::Unload => "unload",
        }
    }
}

/// This plugin's key (its folder name).
pub fn own_key(ctx: &Ctx) -> String {
    ctx.plugin_dir().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "admin".into())
}

/// Plugins installed in `plugins/` and loaded ones (a loaded copy of each plugin
/// is mapped from `cache/loaded/`, which is how csrs itself counts them).
pub fn list(ctx: &Ctx) -> Vec<PluginInfo> {
    let mut all: BTreeMap<String, PluginInfo> = BTreeMap::new();
    if let Some(dir) = ctx.plugin_dir().parent()
        && let Ok(rd) = std::fs::read_dir(dir)
    {
        for e in rd.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let key = if path.is_dir() {
                let is_plugin = ["plugin.rs", "lib.rs", "src/lib.rs", "Cargo.toml"].iter().any(|f| path.join(f).exists())
                    || std::fs::read_dir(&path).map(|r| r.flatten().any(|f| f.path().extension().is_some_and(|x| x == "so"))).unwrap_or(false);
                is_plugin.then_some(name)
            } else {
                name.strip_suffix(".rs").or_else(|| name.strip_suffix(".so")).map(str::to_string)
            };
            if let Some(k) = key.filter(|k| util::valid_plugin_key(k)) {
                all.insert(k.clone(), PluginInfo { key: k, loaded: false, installed: true });
            }
        }
    }
    if let Ok(maps) = std::fs::read_to_string("/proc/self/maps") {
        for k in maps.lines().filter_map(util::loaded_key) {
            all.entry(k.clone()).or_insert(PluginInfo { key: k, loaded: false, installed: false }).loaded = true;
        }
    }
    all.into_values().collect()
}

/// Loads, reloads or unloads a plugin through csrs's own `plugins` command (run as
/// the admin, so it also needs `csrs.plugins`).
pub fn plugin_op(ctx: &Ctx, key: &str, op: PluginOp) -> Done {
    need(ctx, "admin.plugins")?;
    need(ctx, "csrs.plugins")?;
    if !util::valid_plugin_key(key) {
        return Err(tr(ctx, "failed", &[]));
    }
    if op == PluginOp::Unload && key == own_key(ctx) && ctx.caller().player().is_some() {
        return Err(tr(ctx, "plugin_self_unload", &[]));
    }
    let line = format!("plugins {} {key}", op.verb());
    match ctx.caller().player() {
        Some(p) => p.run_command(&line),
        None => ctx.server_command(format!("cr_{line}")),
    }
    LogEntry::new(ctx, "plugin").extra(format!("{} {key}", op.verb())).write(ctx);
    Ok(tr(ctx, &format!("ok_plugin_{}", op.verb()), &[("name", s(key))]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops() {
        for op in ServerOp::ALL {
            assert_eq!(ServerOp::parse(op.name()), Some(op));
        }
        assert_eq!(ServerOp::parse("RESTART"), Some(ServerOp::Restart));
        assert_eq!(ServerOp::parse("nope"), None);
        assert_eq!(ServerOp::CheatsOn.node(), "admin.cheats");
        assert_eq!(ServerOp::Pause.node(), "admin.server");
        assert_eq!(ServerOp::RestartMap.command("de_nuke").as_deref(), Some("changelevel de_nuke"));
        assert_eq!(ServerOp::RestartMap.command("x;quit"), None);
        assert_eq!(ServerOp::Restart.command("").as_deref(), Some("mp_restartgame 1"));
    }
}
