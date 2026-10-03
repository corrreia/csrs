//! Server controls (restart, warmup, pause, bots, cheats), announcements and
//! plugin management: the logic behind the server and plugin actions.

use csrs::manifest::{PluginStatus, STATE_LOADED};
use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner};

use crate::actions::{A, Done, need, s, tell_all, tr};
use crate::config;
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
                ServerOp::RestartMap => return csrs::maps::change_command(map),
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
    LogEntry::new(ctx, "server").extra(op.name()).write(ctx);
    let scheduled = matches!(op, ServerOp::Restart | ServerOp::RestartMap | ServerOp::WarmupEnd);
    if scheduled {
        let delay = config::get(ctx).disruptive_action_delay_secs.clamp(3, 30);
        tell_all(
            ctx,
            "server_pending",
            &[("admin", s(ctx.caller().name())), ("what", A::Key(op.key())), ("secs", s(delay.to_string()))],
        );
        ctx.schedule_in_map(Duration::from_secs(u64::from(delay)), "admin_run_server_op", &op).map_err(|e| e.message().to_string())?;
    } else {
        execute(ctx, op)?;
        if !matches!(op, ServerOp::BotCt | ServerOp::BotT) {
            tell_all(ctx, "did_server", &[("admin", s(ctx.caller().name())), ("what", A::Key(op.key()))]);
        }
    }
    Ok(tr(ctx, if scheduled { "ok_server_scheduled" } else { "ok_server" }, &[("what", A::Key(op.key()))]))
}

fn execute(ctx: &Ctx, op: ServerOp) -> Done {
    let Some(cmd) = op.command(&ctx.map_name()) else { return Err(tr(ctx, "failed", &[])) };
    ctx.server_command(&cmd);
    Ok(String::new())
}

#[handler]
fn admin_run_server_op(ctx: &mut Ctx, op: ServerOp) {
    if let Err(e) = execute(ctx, op) {
        warn!("delayed server control: {e}");
    }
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
            let secs = config::get(ctx).announcement_secs.clamp(3, 30);
            Banner::new(csrs::colors::strip(&msg)).subtitle(ctx.t(Some(p), "ui_announce_by", &[("admin", &admin)])).accent(Accent::Red).secs(secs as f32).show(p);
        }
    }
    LogEntry::new(ctx, "announce").extra(&raw).write(ctx);
    Ok(tr(ctx, "ok_announce", &[]))
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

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

/// Every plugin csrs knows (installed, loaded, waiting, blocked...), with its manifest.
pub fn list(ctx: &Ctx) -> Vec<PluginStatus> {
    ctx.plugins()
}

pub fn is_loaded(p: &PluginStatus) -> bool {
    p.state == STATE_LOADED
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
    // csrs refuses too; checking here gives the admin the reason instead of "Unloading...".
    if op == PluginOp::Unload
        && let Some(p) = list(ctx).into_iter().find(|p| p.key == key)
        && !p.required_by.is_empty()
    {
        return Err(tr(ctx, "plugin_required_by", &[("name", s(key)), ("by", s(&p.required_by.join(", ")))]));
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
