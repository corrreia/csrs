//! Server administration for csrs: players (kick, slay, respawn, team, mute, gag,
//! ban, groups), persistent bans/mutes/gags with expiry, maps and map votes,
//! server controls and announcements, plugin reloads, permission groups and an
//! audit log.
//!
//! Everything is a csrs action (`commands.rs`) or view (`views.rs`), so each
//! exists as a console command (`cr_kick`), a chat command (`!kick`), a page flow
//! in the Admin tab of `!menu` and an HTTP endpoint (`POST /api/admin/kick`).
//! The only custom screens are the map grid and the map vote (`maps.rs`, drawn
//! by `csrs::vote`), used when the rtv plugin isn't loaded (with rtv,
//! `!mapvote` is rtv's vote).
//!
//! Every action needs its own permission node (below; `admin.*` grants all) and
//! respects immunity (permission meta `immunity`): an admin can't act on someone
//! with a higher immunity. The console (and the HTTP API) can do anything.

use csrs::prelude::*;
use csrs::ui::MenuEntry;

mod actions;
mod commands;
mod config;
mod enforce;
mod groups;
mod maps;
mod params;
mod server;
mod store;
mod util;
mod views;

plugin! {
    name: "Admin",
    author: "csrs",
    description: "Server administration: players, bans/mutes/gags, maps and map votes, server controls, plugins, permission groups, audit log",
}

permissions! {
    "admin.players" => { default: op, description: "See the players list and player pages (!players)" },
    "admin.kick" => { default: op, description: "Kick players (!kick)" },
    "admin.slay" => { default: op, description: "Slay players (!slay)" },
    "admin.respawn" => { default: op, description: "Respawn players (!respawn)" },
    "admin.team" => { default: op, description: "Move players to CT/T/spectators (!team)" },
    "admin.mute" => { default: op, description: "Mute/unmute voice chat (!mute, !unmute, !silence, !unsilence)" },
    "admin.gag" => { default: op, description: "Gag/ungag text chat (!gag, !ungag, !silence, !unsilence)" },
    "admin.ban" => { default: op, description: "Ban connected players (!ban)" },
    "admin.ban.offline" => { default: op, description: "Ban by SteamID, also players who are not connected (!banid)" },
    "admin.unban" => { default: op, description: "Lift bans (!unban)" },
    "admin.bans" => { default: op, description: "See bans, mutes and gags (!bans)" },
    "admin.log" => { default: op, description: "See the audit log (!adminlog)" },
    "admin.map" => { default: op, description: "Change the map (!map)" },
    "admin.mapvote" => { default: op, description: "Start and cancel map votes (!mapvote, !cancelvote)" },
    "admin.vote" => { default: true, description: "Vote in map votes (!vote)" },
    "admin.server" => { default: op, description: "Server controls: !restartgame, !reloadmap, !warmup, !endwarmup, !pausematch, !unpausematch, !addbot, !kickbots" },
    "admin.cheats" => { default: false, description: "Turn sv_cheats on/off (!cheats on|off)" },
    "admin.announce" => { default: op, description: "Announce to everyone (!announce)" },
    "admin.plugins" => { default: op, description: "List, load, reload and unload plugins (!pluginlist, !reloadplugin...; also needs csrs.plugins)" },
    "admin.perms" => { default: op, description: "Add/remove permission groups up to your own heaviest group (!setgroup, !groups)" },
    "admin.perms.any" => { default: false, description: "Add/remove any permission group, and your own" },
}

#[on_load]
fn loaded(ctx: &mut Ctx) {
    colors::set_prefix("{red}[Admin]{default}");
    enforce::start_timers(ctx);
    old_settings(ctx);
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, _changed: Vec<String>) {
    old_settings(ctx);
}

/// Settings an older admin had that the server decides now (said once per server run).
fn old_settings(ctx: &Ctx) {
    const WARNED: &str = "warned_chat_triggers";
    if let Some(old) = config::get(ctx).chat_triggers {
        let (public, silent) = ctx.chat_triggers();
        if old != [public.clone(), silent.clone()] && ctx.kv().get::<bool>(WARNED).is_none() {
            // Not kept: said again on the next load.
            ctx.kv().set(WARNED, &true).ok();
            warn!("admin: chat_triggers in config.toml is no longer used: gagged players keep the server's chat triggers ('{public}', '{silent}', core.toml chat_trigger / silent_chat_trigger)");
        }
    }
}

/// The admin's part of `!menu`: one tile per area in the Admin section, and a
/// "Map vote" tile for everyone while a vote runs.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |k: &str| ctx.t(Some(p), k, &[]);
    // What an admin looks for, by area. Acting on a player is the menu's own
    // "Players" page (every action that takes a player shows up there); the
    // tiles only show to whoever may run something in them.
    let area = |key: &str, group: &str, icon: &str, order: i32| MenuEntry::group(t(key), group).subtitle(t(&format!("{key}_sub"))).section("admin").icon(icon).order(order);
    let mut v = vec![
        area("hub_punishments", "punishments", "account_locked", 10),
        area("hub_maps", "maps", "votechangelevel", 20),
        area("hub_server", "server", "settings_sliders", 30),
        area("hub_plugins", "plugins", "refresh", 40),
        area("hub_permissions", "permissions", "key", 50),
    ];
    // The map is a thing to do, not only an admin area: one tile in Play, with
    // the current map, for whoever may change it.
    let map = ctx.map_name();
    let pic = csrs::maps::picture(&map);
    let tile = MenuEntry::new(t("hub_map"), csrs::ui::act("admin_map_grid", &0usize))
        .id("map")
        .subtitle(maps::title(ctx, Some(p), &map))
        .permission("admin.map")
        .order(12);
    v.push(match pic {
        Some(pic) => tile.map(pic),
        None => tile.icon("votechangelevel"),
    });
    // A running map vote is for everyone, and it is what matters right now.
    if let Some(vote) = maps::active(ctx) {
        let voted = vote.ballot.choice(p).is_some();
        v.push(
            MenuEntry::action(t("hub_vote"), "vote")
                .subtitle(t(if voted { "hub_vote_sub_voted" } else { "hub_vote_sub" }))
                .icon("votechangelevel")
                .order(-10)
                .highlight(!voted),
        );
    }
    v
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    #[test]
    fn translations() {
        let t = TestServer::start();
        let sources = [
            include_str!("actions.rs"),
            include_str!("commands.rs"),
            include_str!("enforce.rs"),
            include_str!("groups.rs"),
            include_str!("maps.rs"),
            include_str!("params.rs"),
            include_str!("plugin.rs"),
            include_str!("server.rs"),
            include_str!("views.rs"),
        ];
        // Not "vote_" or "admin_": audit-log actions ("vote_cancel") and handlers start so too.
        let prefixes = [
            "ui_", "ok_", "hub_", "not_", "did_", "you_", "srv_", "log_", "bad_", "team_", "view_", "choice_", "kind_", "admin_commands", "vote_keep", "vote_yes", "vote_no",
            "vote_running", "vote_started", "vote_options", "vote_menu_title", "vote_bad_option", "vote_won", "vote_kept", "vote_cancelled",
        ];
        csrs::testing::lang::check(&t, &sources, &prefixes);
    }
}
