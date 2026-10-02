//! Everything the admin plugin can do, declared once as `#[action]`s: each one
//! is a console command (`cr_<name>`), a chat command (`!<name>`), a page flow in
//! the plugin's tab of `!menu`, and `POST /api/admin/<name>`. The read-only lists
//! (players, bans, groups, audit log, plugins) are `#[view]`s in `views.rs`.
//!
//! The permission node of each action is checked by csrs before it runs; the
//! functions in `actions.rs` re-check it (and any extra node) plus immunity, so
//! every surface behaves the same.

use csrs::action::{Outcome, Rest, Span, SteamId};
use csrs::prelude::*;

use crate::actions::{self, Subject, combine, out, s, tr};
use crate::params::{One, Subjects, Targets, record_sids};
use crate::server::{self, PluginOp, ServerOp};
use crate::store::Kind;
use crate::{config, groups, maps, util};

/// Seconds of a `Span` (`None` = permanent).
fn secs(span: Span) -> Option<u64> {
    span.0.map(|d| d.as_secs())
}

fn reason_of(reason: Option<Rest>) -> String {
    util::clean(reason.as_deref().unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------

/// Kick players from the server.
#[action(group = "players", permission = "admin.kick", image = "i-votekick", title = "Kick", confirm = "Kick {targets}? Reason: {reason}", danger, order = 1)]
fn kick(
    ctx: &mut Ctx,
    #[param(title = "Players")] targets: Targets,
    #[param(title = "Reason", presets_from = "crate::params::reasons")] reason: Option<Rest>,
) -> Outcome {
    let ctx: &Ctx = ctx;
    let reason = reason_of(reason);
    combine(ctx, targets.0.into_iter().map(|p| actions::kick(ctx, p, &reason)).collect())
}

/// Kill players.
#[action(group = "players", permission = "admin.slay", image = "i-kill", title = "Slay", order = 2)]
fn slay(ctx: &mut Ctx, #[param(title = "Players")] targets: Targets) -> Outcome {
    let ctx: &Ctx = ctx;
    combine(ctx, targets.0.into_iter().map(|p| actions::slay(ctx, p)).collect())
}

/// Bring players back to life (CT or T).
#[action(group = "players", permission = "admin.respawn", image = "i-replay", title = "Respawn", order = 3)]
fn respawn(ctx: &mut Ctx, #[param(title = "Players")] targets: Targets) -> Outcome {
    let ctx: &Ctx = ctx;
    combine(ctx, targets.0.into_iter().map(|p| actions::respawn(ctx, p)).collect())
}

/// Move players to CT, T or spectators.
#[action(group = "players", permission = "admin.team", image = "i-voteteamswitch", title = "Move to team", order = 4)]
fn team(
    ctx: &mut Ctx,
    #[param(title = "Players")] targets: Targets,
    #[param(title = "Team", choices_from = "crate::params::teams")] team: String,
) -> Outcome {
    let ctx: &Ctx = ctx;
    let Some(t) = actions::parse_team(&team) else { return out(Err(tr(ctx, "bad_team", &[]))) };
    combine(ctx, targets.0.into_iter().map(|p| actions::set_team(ctx, p, t)).collect())
}

// ---------------------------------------------------------------------------
// Bans, mutes, gags
// ---------------------------------------------------------------------------

/// Ban a player (or a SteamID) for a while or for good.
#[action(
    group = "punishments",
    permission = "admin.ban",
    image = "i-ban_global",
    title = "Ban",
    confirm = "Ban {target} for {length}? Reason: {reason}",
    danger,
    order = 11
)]
fn ban(
    ctx: &mut Ctx,
    #[param(title = "Player")] target: One,
    #[param(title = "Length", presets_from = "crate::params::ban_lengths")] length: Span,
    #[param(title = "Reason", presets_from = "crate::params::reasons")] reason: Option<Rest>,
) -> Outcome {
    out(actions::punish(ctx, Kind::Ban, target.0, secs(length), &reason_of(reason)))
}

/// Ban a SteamID, also someone who is not connected.
#[action(
    group = "punishments",
    permission = "admin.ban.offline",
    image = "i-global_ban",
    title = "Ban a SteamID",
    confirm = "Ban {steamid} for {length}? Reason: {reason}",
    danger,
    order = 12
)]
fn banid(
    ctx: &mut Ctx,
    #[param(title = "SteamID")] steamid: SteamId,
    #[param(title = "Length", presets_from = "crate::params::ban_lengths")] length: Span,
    #[param(title = "Reason", presets_from = "crate::params::reasons")] reason: Option<Rest>,
) -> Outcome {
    out(actions::punish(ctx, Kind::Ban, Subject::Offline(steamid.0), secs(length), &reason_of(reason)))
}

/// Lift a ban (SteamID or the banned player's name).
#[action(group = "punishments", permission = "admin.unban", image = "i-unlocked", title = "Unban", order = 13)]
fn unban(ctx: &mut Ctx, #[param(title = "Banned player", presets_from = "crate::params::banned")] target: Rest) -> Outcome {
    lift(ctx, &target, &[Kind::Ban])
}

/// Mutes/gags subjects for `length` (config default when left out).
fn comm(ctx: &Ctx, who: Subjects, length: Option<Span>, reason: Option<Rest>, kinds: &[Kind]) -> Outcome {
    let dur = match length {
        Some(l) => secs(l),
        None => util::parse_duration(&config::get(ctx).default_comm_duration).unwrap_or(Some(3600)),
    };
    let reason = reason_of(reason);
    let results = who.0.iter().flat_map(|w| kinds.iter().map(move |k| (*w, *k))).map(|(w, k)| actions::punish(ctx, k, w, dur, &reason)).collect();
    combine(ctx, results)
}

/// Lifts records of `kinds` for a SteamID, connected players or a record's name.
fn lift(ctx: &Ctx, target: &str, kinds: &[Kind]) -> Outcome {
    match record_sids(ctx, kinds[0], target) {
        Ok(sids) => combine(ctx, sids.into_iter().flat_map(|sid| kinds.iter().map(move |k| (sid, *k))).map(|(sid, k)| actions::lift(ctx, k, sid)).collect()),
        Err(e) => out(Err(e)),
    }
}

/// Block voice chat (default length from the config).
#[action(group = "punishments", permission = "admin.mute", image = "i-muted", title = "Mute", order = 14)]
fn mute(
    ctx: &mut Ctx,
    #[param(title = "Players")] targets: Subjects,
    #[param(title = "Length", presets_from = "crate::params::comm_lengths")] length: Option<Span>,
    #[param(title = "Reason", presets_from = "crate::params::reasons")] reason: Option<Rest>,
) -> Outcome {
    comm(ctx, targets, length, reason, &[Kind::Mute])
}

/// Allow voice chat again.
#[action(group = "punishments", permission = "admin.mute", image = "i-unmuted", title = "Unmute", order = 15)]
fn unmute(ctx: &mut Ctx, #[param(title = "Muted player", presets_from = "crate::params::muted")] target: Rest) -> Outcome {
    lift(ctx, &target, &[Kind::Mute])
}

/// Block text chat (chat commands keep working).
#[action(group = "punishments", permission = "admin.gag", image = "i-chatwheel_negative", title = "Gag", order = 16)]
fn gag(
    ctx: &mut Ctx,
    #[param(title = "Players")] targets: Subjects,
    #[param(title = "Length", presets_from = "crate::params::comm_lengths")] length: Option<Span>,
    #[param(title = "Reason", presets_from = "crate::params::reasons")] reason: Option<Rest>,
) -> Outcome {
    comm(ctx, targets, length, reason, &[Kind::Gag])
}

/// Allow text chat again.
#[action(group = "punishments", permission = "admin.gag", image = "i-chatwheel_affirmative", title = "Ungag", order = 17)]
fn ungag(ctx: &mut Ctx, #[param(title = "Gagged player", presets_from = "crate::params::gagged")] target: Rest) -> Outcome {
    lift(ctx, &target, &[Kind::Gag])
}

/// Mute and gag at once (needs admin.mute and admin.gag).
#[action(group = "punishments", permission = "admin.mute", image = "i-account_locked", title = "Silence", order = 18)]
fn silence(
    ctx: &mut Ctx,
    #[param(title = "Players")] targets: Subjects,
    #[param(title = "Length", presets_from = "crate::params::comm_lengths")] length: Option<Span>,
    #[param(title = "Reason", presets_from = "crate::params::reasons")] reason: Option<Rest>,
) -> Outcome {
    comm(ctx, targets, length, reason, &[Kind::Mute, Kind::Gag])
}

/// Unmute and ungag at once.
#[action(group = "punishments", permission = "admin.mute", image = "i-check", title = "Unsilence", order = 19)]
fn unsilence(ctx: &mut Ctx, #[param(title = "Silenced player", presets_from = "crate::params::silenced")] target: Rest) -> Outcome {
    lift(ctx, &target, &[Kind::Mute, Kind::Gag])
}

// ---------------------------------------------------------------------------
// Maps
// ---------------------------------------------------------------------------

/// Change the map (a map of the pool, an installed map or a Workshop id).
#[action(group = "maps", permission = "admin.map", image = "i-votechangelevel", title = "Change map", confirm = "Change the map to {map}?", order = 30)]
fn map(ctx: &mut Ctx, #[param(title = "Map", presets_from = "crate::params::map_pool")] map: String) -> Outcome {
    out(maps::change(ctx, &map))
}

/// Load a map from the Steam Workshop: paste its link (or id). The server downloads it, then changes to it.
#[action(group = "maps", permission = "admin.map", image = "i-steam_logo_white", title = "Workshop map", order = 34)]
fn workshop(ctx: &mut Ctx, #[param(title = "Workshop link or id")] link: Rest) -> Outcome {
    match csrs::maps::workshop_id(&link) {
        Some(id) => out(maps::change(ctx, &id)),
        None => Outcome::err(tr(ctx, "bad_workshop", &[("text", s(link.0.clone()))])),
    }
}

/// Start a map vote: one map is a yes/no vote, several maps a choice, none the pool.
#[action(group = "maps", permission = "admin.mapvote", image = "i-votenextmap", title = "Start a map vote", order = 31)]
fn mapvote(ctx: &mut Ctx, #[param(title = "Maps", presets_from = "crate::params::map_pool")] maps: Option<Rest>) -> Outcome {
    let list: Vec<String> = maps.as_deref().map(util::words).unwrap_or_default();
    out(maps::start(ctx, &list))
}

/// Vote in the running map vote (without an option: show the vote again).
#[action(group = "maps", permission = "admin.vote", image = "i-vote_check", title = "Vote", player_only, order = 32, when = "vote_running")]
fn vote(ctx: &mut Ctx, #[param(title = "Option", choices_from = "crate::params::vote_options")] option: Option<u32>) -> Outcome {
    let Some(p) = ctx.caller().player() else { return out(Err(tr(ctx, "failed", &[]))) };
    out(match option {
        Some(n) if n >= 1 => maps::cast(ctx, p, n as usize - 1),
        Some(_) => Err(tr(ctx, "vote_bad_option", &[("n", s(maps::MAX_OPTIONS.to_string()))])),
        None => maps::reopen(ctx, p).map(|_| tr(ctx, "ok_vote_shown", &[])),
    })
}

/// Stop the running map vote.
#[action(group = "maps", permission = "admin.mapvote", image = "i-cancel", title = "Cancel the map vote", order = 33)]
fn cancelvote(ctx: &mut Ctx) -> Outcome {
    out(maps::cancel(ctx))
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

fn srv(ctx: &Ctx, op: ServerOp) -> Outcome {
    out(server::run(ctx, op))
}

/// Restart the game (mp_restartgame 1).
#[action(group = "server", permission = "admin.server", image = "i-voterestartmatch", title = "Restart game", confirm = "Restart the game?", danger, order = 40)]
fn restartgame(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::Restart)
}

/// Load the current map again.
#[action(group = "server", permission = "admin.server", image = "i-refresh", title = "Reload map", confirm = "Reload the map?", danger, order = 41)]
fn reloadmap(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::RestartMap)
}

/// Start the warmup (mp_warmup_start).
#[action(group = "server", permission = "admin.server", image = "i-timer", title = "Start warmup", order = 42)]
fn warmup(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::WarmupStart)
}

/// End the warmup (mp_warmup_end).
#[action(group = "server", permission = "admin.server", image = "i-play", title = "End warmup", order = 43)]
fn endwarmup(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::WarmupEnd)
}

/// Pause the match (mp_pause_match).
#[action(group = "server", permission = "admin.server", image = "i-votepausematch", title = "Pause match", order = 44)]
fn pausematch(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::Pause)
}

/// Resume the match (mp_unpause_match).
#[action(group = "server", permission = "admin.server", image = "i-voteunpausematch", title = "Unpause match", order = 45)]
fn unpausematch(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::Unpause)
}

/// Add a bot to CT or T.
#[action(group = "server", permission = "admin.server", image = "i-bot", title = "Add a bot", order = 46)]
fn addbot(ctx: &mut Ctx, #[param(title = "Team", choices_from = "crate::params::bot_teams")] team: String) -> Outcome {
    srv(ctx, if team == "ct" { ServerOp::BotCt } else { ServerOp::BotT })
}

/// Kick every bot (bot_kick).
#[action(group = "server", permission = "admin.server", image = "i-disconnect", title = "Kick bots", order = 47)]
fn kickbots(ctx: &mut Ctx) -> Outcome {
    srv(ctx, ServerOp::KickBots)
}

/// Turn sv_cheats on or off.
#[action(group = "server", permission = "admin.cheats", image = "i-warning", title = "Cheats", confirm = "Turn cheats {state}?", order = 48)]
fn cheats(ctx: &mut Ctx, #[param(title = "Cheats", choices_from = "crate::params::on_off")] state: String) -> Outcome {
    srv(ctx, if state == "on" { ServerOp::CheatsOn } else { ServerOp::CheatsOff })
}

/// Announce something to everyone (chat and banner).
#[action(group = "server", permission = "admin.announce", image = "i-alert", title = "Announce", order = 49)]
fn announce(ctx: &mut Ctx, #[param(title = "Text", presets_from = "crate::params::announcements")] text: Rest) -> Outcome {
    out(server::announce(ctx, util::unquote(&text)))
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

/// Load an installed plugin (also needs csrs.plugins).
#[action(group = "plugins", permission = "admin.plugins", image = "i-play_circle", title = "Load plugin", order = 61)]
fn loadplugin(ctx: &mut Ctx, #[param(title = "Plugin", presets_from = "crate::params::installed_plugins")] plugin: String) -> Outcome {
    out(server::plugin_op(ctx, &plugin, PluginOp::Load))
}

/// Reload a plugin (also needs csrs.plugins).
#[action(group = "plugins", permission = "admin.plugins", image = "i-refresh_skinny", title = "Reload plugin", order = 62)]
fn reloadplugin(ctx: &mut Ctx, #[param(title = "Plugin", presets_from = "crate::params::loaded_plugins")] plugin: String) -> Outcome {
    out(server::plugin_op(ctx, &plugin, PluginOp::Reload))
}

/// Unload a plugin (also needs csrs.plugins).
#[action(
    group = "plugins",
    permission = "admin.plugins",
    image = "i-power",
    title = "Unload plugin",
    confirm = "Unload the plugin {plugin}?",
    danger,
    order = 63
)]
fn unloadplugin(ctx: &mut Ctx, #[param(title = "Plugin", presets_from = "crate::params::unloadable_plugins")] plugin: String) -> Outcome {
    out(server::plugin_op(ctx, &plugin, PluginOp::Unload))
}

// ---------------------------------------------------------------------------
// Permissions
// ---------------------------------------------------------------------------

/// Add a player (or SteamID) to a permission group, or remove them from it.
#[action(group = "permissions", permission = "admin.perms", image = "i-key", title = "Set group", confirm = "{state}: {target} → {group}?", order = 71)]
fn setgroup(
    ctx: &mut Ctx,
    #[param(title = "Player")] target: One,
    #[param(title = "Group", choices_from = "crate::params::group_names")] group: String,
    #[param(title = "Add or remove", choices_from = "crate::params::add_remove")] state: String,
) -> Outcome {
    out(groups::set(ctx, target.steamid(), &group, state == "on"))
}

// ---------------------------------------------------------------------------
// SteamIDs typed in the console
// ---------------------------------------------------------------------------

/// The arguments with `STEAM_X:Y:Z` / `[U:1:N]` turned into SteamID64s, or `None`
/// if there are none.
pub fn steamids_as_64(raw: &str) -> Option<String> {
    let words = util::words(util::unquote(raw));
    let mut changed = false;
    let fixed: Vec<String> = words
        .into_iter()
        .map(|w| match util::parse_steamid(&w) {
            Some(sid) if w.contains(':') => {
                changed = true;
                sid.to_string()
            }
            _ if w.contains(char::is_whitespace) => format!("\"{w}\""),
            _ => w,
        })
        .collect();
    changed.then(|| fixed.join(" "))
}

/// The engine's console tokenizer splits `STEAM_1:0:123` and `[U:1:246]` at the
/// colons, so a console command would see a broken SteamID (chat commands are
/// split by csrs and are fine). These listeners run such a command again with
/// SteamID64s.
fn rerun_with_steamid64(ctx: &Ctx, name: &str, args: &Args) -> HookResult {
    let Some(fixed) = steamids_as_64(args.raw()) else { return HookResult::Continue };
    match ctx.caller().player() {
        Some(p) => p.run_command(&format!("{name} {fixed}")),
        None => ctx.server_command(format!("cr_{name} {fixed}")),
    }
    HookResult::Handled
}

macro_rules! steamid_listeners {
    ($($f:ident: $cmd:literal => $name:literal),* $(,)?) => {$(
        #[command_listener($cmd)]
        fn $f(ctx: &mut Ctx, args: Args) -> HookResult {
            rerun_with_steamid64(ctx, $name, &args)
        }
    )*};
}

steamid_listeners! {
    sid_kick: "cr_kick" => "kick",
    sid_slay: "cr_slay" => "slay",
    sid_respawn: "cr_respawn" => "respawn",
    sid_team: "cr_team" => "team",
    sid_ban: "cr_ban" => "ban",
    sid_banid: "cr_banid" => "banid",
    sid_unban: "cr_unban" => "unban",
    sid_mute: "cr_mute" => "mute",
    sid_unmute: "cr_unmute" => "unmute",
    sid_gag: "cr_gag" => "gag",
    sid_ungag: "cr_ungag" => "ungag",
    sid_silence: "cr_silence" => "silence",
    sid_unsilence: "cr_unsilence" => "unsilence",
    sid_setgroup: "cr_setgroup" => "setgroup",
    sid_groups: "cr_groups" => "groups",
    sid_players: "cr_players" => "players",
}

// ---------------------------------------------------------------------------
// Opening the menu
// ---------------------------------------------------------------------------

/// `!admin`: the admin tools live in the Admin tab of `!menu`.
#[command("admin", who = "player", description = "Open the menu (admin tools are in its Admin tab)")]
fn cmd_admin(ctx: &mut Ctx, p: Player) {
    if csrs::ui::enabled(p) {
        csrs::ui::open_hub(p);
    } else {
        p.print_chat(ctx.t(Some(p), "admin_commands", &[]));
    }
}

#[cfg(test)]
mod tests {
    use super::steamids_as_64;

    #[test]
    fn console_steamids() {
        assert_eq!(steamids_as_64("STEAM_1:0:1234567 1d cheating").as_deref(), Some("76561197962734862 1d cheating"));
        assert_eq!(steamids_as_64("[U:1:2469134] perm \"very rude\"").as_deref(), Some("76561197962734862 perm \"very rude\""));
        assert_eq!(steamids_as_64("76561197962734862 1d"), None);
        assert_eq!(steamids_as_64("bob 1h"), None);
    }
}

/// Voting only shows in the menu while a map vote runs (everyone has `admin.vote`,
/// so otherwise every player would see an Admin tab with just "Vote").
fn vote_running(ctx: &Ctx) -> bool {
    crate::maps::active(ctx).is_some()
}
