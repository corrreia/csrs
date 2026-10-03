//! Server administration for csrs: players (kick, slay, respawn, team, mute, gag,
//! ban, groups), persistent bans/mutes/gags with expiry, maps and map votes,
//! server controls and announcements, plugin reloads, permission groups and an
//! audit log.
//!
//! Everything is a csrs action (`commands.rs`) or view (`views.rs`), so each
//! exists as a console command (`cr_kick`), a chat command (`!kick`), a page flow
//! in the Admin tab of `!menu` and an HTTP endpoint (`POST /api/admin/kick`).
//! The only custom screen is the server-wide map-vote card (`maps.rs`), used
//! when the rtv plugin isn't loaded (with rtv, `!mapvote` is rtv's vote).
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
    // Creates config.toml on first load.
    let _ = config::get(ctx);
    enforce::start_timers(ctx);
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
        let voted = vote.votes.contains_key(&p.slot);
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
    use std::collections::BTreeSet;

    /// `key = "value"` pairs of a flat translation file (keys may be quoted).
    fn entries(text: &str) -> Vec<(String, String)> {
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let (k, v) = l.split_once(" = ").unwrap_or_else(|| panic!("bad line: {l}"));
                assert!(v.starts_with('"') && v.ends_with('"'), "unquoted value: {l}");
                let k = k.trim();
                if k.contains('.') {
                    assert!(k.starts_with('"') && k.ends_with('"'), "dotted keys must be quoted (flat file): {l}");
                }
                (k.trim_matches('"').to_string(), v.to_string())
            })
            .collect()
    }

    fn placeholders(v: &str) -> BTreeSet<String> {
        const COLOURS: [&str; 17] =
            ["default", "white", "red", "green", "blue", "yellow", "orange", "purple", "grey", "gray", "lightred", "lightgreen", "lightblue", "darkblue", "darkred", "gold", "olive"];
        v.split('{').skip(1).filter_map(|s| s.split_once('}')).map(|(p, _)| p.to_string()).filter(|p| !COLOURS.contains(&p.as_str())).collect()
    }

    fn en_keys() -> BTreeSet<String> {
        entries(include_str!("lang/en.toml")).into_iter().map(|e| e.0).collect()
    }

    #[test]
    fn translations_match() {
        let en = entries(include_str!("lang/en.toml"));
        let pt = entries(include_str!("lang/pt.toml"));
        let keys = |v: &[(String, String)]| v.iter().map(|e| e.0.clone()).collect::<BTreeSet<_>>();
        assert_eq!(keys(&en), keys(&pt));
        assert_eq!(keys(&en).len(), en.len(), "duplicate keys");
        assert_eq!(keys(&pt).len(), pt.len(), "duplicate keys (pt)");
        for (k, v) in &en {
            let other = &pt.iter().find(|e| &e.0 == k).unwrap().1;
            assert_eq!(placeholders(v), placeholders(other), "placeholders differ for {k}");
        }
        // Both files parse as TOML.
        let _: toml_like::Checked = toml_like::check(include_str!("lang/en.toml"));
        let _: toml_like::Checked = toml_like::check(include_str!("lang/pt.toml"));
    }

    /// Every key the code looks up exists in English.
    #[test]
    fn keys_used_exist() {
        let en = en_keys();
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
        let prefixes = ["ui_", "ok_", "hub_", "not_", "did_", "you_", "vote_", "srv_", "log_", "bad_", "team_", "view_", "choice_", "kind_", "admin_"];
        let mut missing = Vec::new();
        for src in sources {
            for (i, _) in src.match_indices('"') {
                let rest = &src[i + 1..];
                let Some(end) = rest.find('"') else { continue };
                let lit = &rest[..end];
                let is_key = lit.len() > 3 && lit.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && prefixes.iter().any(|p| lit.starts_with(p));
                if is_key && !en.contains(lit) && !lit.ends_with('_') {
                    missing.push(lit.to_string());
                }
            }
        }
        missing.sort();
        missing.dedup();
        // Literals that look like keys but aren't (audit log action names, handlers).
        missing.retain(|m| !["vote_cancel", "admin_steamid", "admin_vote", "admin_vote_tick", "admin_changelevel", "admin_change_after_vote", "admin_map_grid", "admin_run_server_op", "admin_expire", "admin_enforce_ban"].contains(&m.as_str()));
        assert!(missing.is_empty(), "keys missing from lang/en.toml: {missing:?}");
    }

    /// An `#[action]` / `#[view]` in the source: name, parameters, whether it confirms.
    struct Declared {
        name: String,
        params: Vec<String>,
        confirm: bool,
    }

    fn declared(src: &str) -> Vec<Declared> {
        let mut out = Vec::new();
        for (i, _) in src.match_indices("#[action(").chain(src.match_indices("#[view(")) {
            let rest = &src[i..];
            let attr_end = rest.find(")]").unwrap();
            let confirm = rest[..attr_end].contains("confirm =");
            let f = rest.find("\nfn ").unwrap() + 4;
            let open = f + rest[f..].find('(').unwrap();
            let name = rest[f..open].trim().to_string();
            // The parameter list: up to the matching `)`, split at top-level commas.
            let (mut depth, mut quoted, mut cur, mut parts) = (0i32, false, String::new(), Vec::new());
            for c in rest[open + 1..].chars() {
                match c {
                    '"' => quoted = !quoted,
                    '(' | '[' if !quoted => depth += 1,
                    ')' | ']' if !quoted && depth > 0 => depth -= 1,
                    ')' if !quoted => break,
                    ',' if !quoted && depth == 0 => {
                        parts.push(std::mem::take(&mut cur));
                        continue;
                    }
                    _ => {}
                }
                cur.push(c);
            }
            parts.push(cur);
            let params = parts
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty() && !p.starts_with("ctx"))
                .map(|p| {
                    let p = if p.starts_with("#[") { p[p.find(")]").unwrap() + 2..].trim() } else { p };
                    p.split(':').next().unwrap().trim().to_string()
                })
                .collect();
            out.push(Declared { name, params, confirm });
        }
        out
    }

    /// Every action has a translated title, summary, confirmation (if any) and
    /// parameter titles; confirmations only use its parameters.
    #[test]
    fn actions_translated() {
        let en = entries(include_str!("lang/en.toml"));
        let keys = en_keys();
        let all: Vec<Declared> = declared(include_str!("commands.rs")).into_iter().chain(declared(include_str!("views.rs"))).collect();
        assert_eq!(all.len(), 38, "actions + views found in the source");
        assert!(all.iter().any(|d| d.name == "ban" && d.params == ["target", "length", "reason"] && d.confirm));
        let mut missing = Vec::new();
        for d in &all {
            let mut want = vec![format!("action.{}", d.name), format!("action.{}.summary", d.name)];
            if d.confirm {
                want.push(format!("action.{}.confirm", d.name));
            }
            want.extend(d.params.iter().map(|p| format!("action.{}.{p}", d.name)));
            missing.extend(want.into_iter().filter(|k| !keys.contains(k)));
            if let Some((_, v)) = en.iter().find(|e| e.0 == format!("action.{}.confirm", d.name)) {
                for ph in placeholders(v) {
                    assert!(d.params.contains(&ph), "action.{}.confirm uses {{{ph}}}, not a parameter", d.name);
                }
            }
        }
        assert!(missing.is_empty(), "missing action translations: {missing:?}");
        // No stale action keys either.
        for k in keys.iter().filter(|k| k.starts_with("action.")) {
            let name = k.split('.').nth(1).unwrap();
            assert!(all.iter().any(|d| d.name == name), "translation for unknown action: {k}");
        }
    }

    /// Minimal check that each line is `key = "string"` with valid escapes.
    mod toml_like {
        pub struct Checked;
        pub fn check(text: &str) -> Checked {
            for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                let (_, v) = l.split_once(" = ").unwrap();
                let inner = &v[1..v.len() - 1];
                let mut chars = inner.chars();
                while let Some(c) = chars.next() {
                    if c == '\\' {
                        assert!(matches!(chars.next(), Some('n' | '"' | '\\' | 't')), "bad escape: {l}");
                    } else {
                        assert!(c != '"', "unescaped quote: {l}");
                    }
                }
            }
            Checked
        }
    }
}
