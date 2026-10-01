//! The read-only lists (`#[view]`s): players (and one player's page with what
//! you may do to them), bans/mutes/gags, permission groups, the audit log and
//! plugins. Each is a command that prints the rows, a page in the admin tab of
//! `!menu` whose buttons run the actions with the player filled in, and
//! `GET /api/admin/<name>` (rows carry machine-readable fields).

use csrs::action::{Link, Rest, Row, View};
use csrs::prelude::*;
use csrs::ui::Tone;

use crate::actions::{self, Subject};
use crate::params::One;
use crate::store::{self, Kind, LogEntry};
use crate::{groups, server, util};

fn t(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// An action's (translated) title, for buttons that run it.
fn title_of(ctx: &Ctx, action: &str) -> String {
    t(ctx, &format!("action.{action}"), &[])
}

fn can(ctx: &Ctx, node: &str) -> bool {
    ctx.caller().has_permission(node)
}

/// Order of the players list: CT, T, spectators, unassigned; then by name.
pub fn team_rank(t: Team) -> u8 {
    match t {
        Team::CounterTerrorist => 0,
        Team::Terrorist => 1,
        Team::Spectator => 2,
        Team::None => 3,
    }
}

/// Whether the caller may act on `q` (immunity; `allow_self` for slay/respawn/team).
fn may_touch(ctx: &Ctx, q: Player, allow_self: bool) -> bool {
    match ctx.caller().player() {
        None => true,
        Some(me) if me == q => allow_self,
        Some(me) => util::immunity_allows(Some(me.immunity()), q.immunity()),
    }
}

/// "muted · gagged · dead".
fn flags(ctx: &Ctx, q: Player) -> String {
    let sid = q.steamid();
    let mut f = Vec::new();
    if store::get(ctx, Kind::Mute, sid).is_some() {
        f.push(t(ctx, "ui_flag_muted", &[]));
    }
    if store::get(ctx, Kind::Gag, sid).is_some() {
        f.push(t(ctx, "ui_flag_gagged", &[]));
    }
    if !q.is_alive() && matches!(q.team(), Team::Terrorist | Team::CounterTerrorist) {
        f.push(t(ctx, "ui_flag_dead", &[]));
    }
    f.join(" · ")
}

fn id_text(ctx: &Ctx, q: Player) -> String {
    if q.is_bot() { t(ctx, "ui_bot", &[]) } else { util::steam2(q.steamid()) }
}

fn team_text(ctx: &Ctx, team: Team) -> String {
    t(ctx, actions::team_key(team), &[])
}

/// A connected player by `#slot`, SteamID or unique name (immunity doesn't hide
/// anyone here: the page says who is protected).
fn find(ctx: &Ctx, raw: &str) -> Option<Player> {
    let raw = raw.trim();
    if let Some(sid) = util::parse_steamid(raw) {
        return actions::online(ctx, sid);
    }
    if let Some(slot) = raw.strip_prefix('#').and_then(|n| n.parse::<i32>().ok()) {
        return ctx.players().find(|p| p.slot == slot);
    }
    let needle = raw.to_lowercase();
    let exact: Vec<Player> = ctx.players().filter(|p| p.name().to_lowercase() == needle).collect();
    let found: Vec<Player> = if exact.is_empty() { ctx.players().filter(|p| p.name().to_lowercase().contains(&needle)).collect() } else { exact };
    (found.len() == 1).then(|| found[0])
}

// ---------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------

/// Everyone on the server; open a player to see what you can do to them.
#[view(group = "players", permission = "admin.players", image = "i-player", title = "Players", order = 0)]
fn players(ctx: &mut Ctx, #[param(title = "Player")] target: Option<Rest>) -> View {
    let ctx: &Ctx = ctx;
    if let Some(q) = target.as_deref().and_then(|raw| find(ctx, raw)) {
        return player_page(ctx, q);
    }
    let mut all: Vec<Player> = ctx.players().collect();
    all.sort_by_key(|q| (team_rank(q.team()), q.name().to_lowercase()));
    let (humans, bots) = server::counts(ctx);
    let rows = all.into_iter().map(|q| {
        let slot = format!("#{}", q.slot);
        let other = may_touch(ctx, q, false);
        let mut row = Row::new(q.name())
            .subtitle(format!("{} · {}", team_text(ctx, q.team()), id_text(ctx, q)))
            .meta(flags(ctx, q))
            .image(if q.is_bot() { "i-bot" } else { "i-player" })
            .field("slot", q.slot)
            .field("steamid", q.steamid())
            .field("team", q.team().short_name())
            .field("bot", q.is_bot())
            .field("alive", q.is_alive())
            .open(Link::new(t(ctx, "ui_manage", &[]), "players", &[&slot]));
        let mut links: Vec<Link> = Vec::new();
        if can(ctx, "admin.kick") && other {
            links.push(Link::new(title_of(ctx, "kick"), "kick", &[&slot]));
        }
        if can(ctx, "admin.ban") && other && !q.is_bot() {
            links.push(Link::new(title_of(ctx, "ban"), "ban", &[&slot]).danger());
        }
        if can(ctx, "admin.mute") && other && !q.is_bot() {
            links.push(Link::new(title_of(ctx, "mute"), "mute", &[&slot]));
        }
        if can(ctx, "admin.team") && may_touch(ctx, q, true) {
            links.push(Link::new(title_of(ctx, "team"), "team", &[&slot]));
        }
        for l in links {
            row = row.link(l);
        }
        row
    });
    View::new(t(ctx, "view_players", &[("humans", &humans.to_string()), ("bots", &bots.to_string())])).empty(t(ctx, "ui_no_players", &[])).rows(rows)
}

/// One player's page: who they are, then a row per action you may take on them.
fn player_page(ctx: &Ctx, q: Player) -> View {
    let slot = format!("#{}", q.slot);
    let sid = q.steamid();
    let bot = q.is_bot();
    let other = may_touch(ctx, q, false);
    let any = may_touch(ctx, q, true);
    let alive = q.is_alive();
    let playing = matches!(q.team(), Team::Terrorist | Team::CounterTerrorist);
    let muted = store::get(ctx, Kind::Mute, sid);
    let gagged = store::get(ctx, Kind::Gag, sid);
    let reader = ctx.caller().player();

    let mut info = Row::new(format!("{} · {}", team_text(ctx, q.team()), id_text(ctx, q)))
        .subtitle(t(ctx, "ui_immunity", &[("n", &q.immunity().to_string())]))
        .meta(flags(ctx, q))
        .image(if bot { "i-bot" } else { "i-player" })
        .field("slot", q.slot)
        .field("steamid", sid)
        .field("team", q.team().short_name())
        .field("immunity", q.immunity());
    if !other && reader != Some(q) {
        info = info.subtitle(t(ctx, "ui_protected", &[])).tone(Tone::Warn);
    }
    let mut rows = vec![info];
    for (rec, key) in [(&muted, "ui_status_muted"), (&gagged, "ui_status_gagged")] {
        if let Some(r) = rec {
            let line = t(ctx, key, &[("time", &actions::left_text(ctx, reader, r)), ("reason", &actions::reason_text(ctx, reader, &r.reason)), ("admin", &r.admin)]);
            rows.push(Row::new(line).tone(Tone::Warn).image("i-alert"));
        }
    }

    // (action, image, allowed, danger, argument)
    let sid_arg = sid.to_string();
    let (slot, sid_arg) = (slot.as_str(), sid_arg.as_str());
    let candidates: [(&str, &str, bool, bool, &str); 11] = [
        ("slay", "i-kill", can(ctx, "admin.slay") && any && alive, false, slot),
        ("respawn", "i-replay", can(ctx, "admin.respawn") && any && playing, false, slot),
        ("team", "i-voteteamswitch", can(ctx, "admin.team") && any, false, slot),
        ("kick", "i-votekick", can(ctx, "admin.kick") && other, true, slot),
        ("ban", "i-ban_global", can(ctx, "admin.ban") && other && !bot, true, slot),
        ("mute", "i-muted", can(ctx, "admin.mute") && other && !bot && muted.is_none(), false, slot),
        ("unmute", "i-unmuted", can(ctx, "admin.mute") && muted.is_some(), false, sid_arg),
        ("gag", "i-chatwheel_negative", can(ctx, "admin.gag") && other && !bot && gagged.is_none(), false, slot),
        ("ungag", "i-chatwheel_affirmative", can(ctx, "admin.gag") && gagged.is_some(), false, sid_arg),
        ("silence", "i-account_locked", can(ctx, "admin.mute") && can(ctx, "admin.gag") && other && !bot, false, slot),
        ("groups", "i-key", can(ctx, "admin.perms") && !bot, false, sid_arg),
    ];
    for (action, image, allowed, danger, arg) in candidates {
        if !allowed {
            continue;
        }
        let title = title_of(ctx, action);
        let link = Link::new(&title, action, &[arg]);
        let mut row = Row::new(&title)
            .subtitle(t(ctx, &format!("action.{action}.summary"), &[]))
            .meta(format!("!{action} {arg}"))
            .image(image)
            .open(if danger { link.danger() } else { link.primary() });
        if danger {
            row = row.tone(Tone::Bad);
        }
        rows.push(row);
    }
    View::new(q.name()).rows(rows)
}

// ---------------------------------------------------------------------------
// Bans, mutes, gags
// ---------------------------------------------------------------------------

/// Active bans, mutes and gags, with buttons to lift them.
#[view(group = "punishments", permission = "admin.bans", image = "i-ban_competitive", title = "Bans, mutes and gags", order = 10)]
fn bans(ctx: &mut Ctx, #[param(title = "Kind", choices = "bans,mutes,gags")] kind: Option<String>) -> View {
    let ctx: &Ctx = ctx;
    let reader = ctx.caller().player();
    let kinds: Vec<Kind> = match kind.as_deref() {
        Some("bans") => vec![Kind::Ban],
        Some("mutes") => vec![Kind::Mute],
        Some("gags") => vec![Kind::Gag],
        _ => Kind::ALL.to_vec(),
    };
    let counts: Vec<String> = Kind::ALL.iter().map(|k| store::load(ctx, *k).len().to_string()).collect();
    let mut rows = Vec::new();
    for k in kinds {
        let lift = match k {
            Kind::Ban => ("unban", "admin.unban"),
            Kind::Mute => ("unmute", "admin.mute"),
            Kind::Gag => ("ungag", "admin.gag"),
        };
        for (sid, r) in store::load(ctx, k) {
            let sub = t(
                ctx,
                "ui_record_sub",
                &[("kind", &t(ctx, &format!("kind_{}", k.name()), &[])), ("reason", &actions::reason_text(ctx, reader, &r.reason)), ("admin", &r.admin), ("date", &util::utc(r.created))],
            );
            let mut row = Row::new(actions::label(&r.name, sid))
                .subtitle(sub)
                .meta(actions::left_text(ctx, reader, &r))
                .image(match k {
                    Kind::Ban => "i-ban_global",
                    Kind::Mute => "i-muted",
                    Kind::Gag => "i-chatwheel_negative",
                })
                .tone(if r.expires.is_none() { Tone::Bad } else { Tone::Warn })
                .field("kind", k.name())
                .field("steamid", sid)
                .field("name", &r.name)
                .field("reason", &r.reason)
                .field("admin", &r.admin)
                .field("created", r.created)
                .field("expires", r.expires.map(|e| e.to_string()).unwrap_or_default());
            if can(ctx, lift.1) {
                row = row.link(Link::new(title_of(ctx, lift.0), lift.0, &[&sid.to_string()]).primary());
            }
            rows.push(row);
        }
    }
    View::new(t(ctx, "view_bans", &[("bans", &counts[0]), ("mutes", &counts[1]), ("gags", &counts[2])])).empty(t(ctx, "ui_no_records", &[])).rows(rows)
}

// ---------------------------------------------------------------------------
// Permission groups
// ---------------------------------------------------------------------------

/// Permission groups: everyone's here, or one player's with buttons to change them.
#[view(group = "permissions", permission = "admin.perms", image = "i-spidergraph_key", title = "Groups", order = 70)]
fn groups(ctx: &mut Ctx, #[param(title = "Player")] target: Option<One>) -> View {
    let ctx: &Ctx = ctx;
    let reader = ctx.caller().player();
    let all = groups::groups(ctx);
    let defs: Vec<String> = all.iter().map(|(n, w)| format!("{n} ({w})")).collect();
    let Some(target) = target else {
        let mut humans: Vec<Player> = ctx.players().filter(|p| !p.is_bot()).collect();
        humans.sort_by_key(|q| q.name().to_lowercase());
        let rows = humans.into_iter().map(|q| {
            Row::new(q.name())
                .subtitle(groups::describe(ctx, reader, q.steamid()))
                .meta(t(ctx, "ui_immunity", &[("n", &q.immunity().to_string())]))
                .image("i-key")
                .field("steamid", q.steamid())
                .field("groups", ctx.user_groups(q.steamid()).join(","))
                .open(Link::new(title_of(ctx, "groups"), "groups", &[&q.steamid().to_string()]))
        });
        return View::new(t(ctx, "groups_all", &[("groups", &defs.join(", "))])).empty(t(ctx, "ui_no_players", &[])).rows(rows);
    };
    let sid = target.steamid();
    if sid == 0 {
        return View::new(t(ctx, "not_for_bots", &[]));
    }
    let name = match target.0 {
        Subject::Online(p) => p.name(),
        Subject::Offline(_) => actions::online(ctx, sid).map(|p| p.name()).unwrap_or_else(|| sid.to_string()),
    };
    let mine = ctx.user_groups(sid);
    let is_self = reader.is_some_and(|me| me.steamid() == sid);
    let touchable = if is_self {
        can(ctx, "admin.perms.any")
    } else {
        match actions::online(ctx, sid) {
            Some(p) => may_touch(ctx, p, false),
            None => actions::touch_offline(ctx, sid).is_ok(),
        }
    };
    let rows = all.into_iter().map(|(g, weight)| {
        let member = mine.iter().any(|m| m.eq_ignore_ascii_case(&g));
        let mut row = Row::new(&g)
            .subtitle(t(ctx, if member { "ui_group_member" } else { "ui_group_not_member" }, &[("weight", &weight.to_string())]))
            .image("i-key")
            .tone(if member { Tone::Good } else { Tone::Muted })
            .field("group", &g)
            .field("weight", weight)
            .field("member", member);
        if touchable && groups::may_set(ctx, weight) {
            let (label, state) = if member { (t(ctx, "choice_remove", &[]), "off") } else { (t(ctx, "choice_add", &[]), "on") };
            let link = Link::new(label, "setgroup", &[&sid.to_string(), &g, state]);
            row = row.link(if member { link.danger() } else { link.primary() });
        }
        row
    });
    View::new(t(ctx, "groups_of", &[("id", &name), ("groups", &groups::describe(ctx, reader, sid))])).empty(t(ctx, "ui_no_group_defs", &[])).rows(rows)
}

// ---------------------------------------------------------------------------
// Audit log
// ---------------------------------------------------------------------------

/// "Ann banned Bob".
pub fn log_title(ctx: &Ctx, reader: Option<Player>, e: &LogEntry) -> String {
    let target = actions::label(&e.target, e.target_sid);
    let what = match e.action.as_str() {
        "team" => ctx.t(reader, actions::team_key(actions::parse_team(&e.extra).unwrap_or(Team::None)), &[]),
        "server" => ctx.t(reader, &format!("srv_{}", e.extra), &[]),
        _ => e.extra.clone(),
    };
    let key = format!("log_{}", e.action);
    let text = ctx.t(reader, &key, &[("admin", &e.admin), ("target", &target), ("extra", &what)]);
    if text == key { format!("{} · {} · {}", e.admin, e.action, target) } else { text }
}

/// "1d · Cheating · 7656...".
pub fn log_detail(ctx: &Ctx, reader: Option<Player>, e: &LogEntry) -> String {
    let mut parts = Vec::new();
    if let Some(d) = e.duration {
        parts.push(actions::duration_text(ctx, reader, d));
    }
    if !e.reason.is_empty() || matches!(e.action.as_str(), "kick" | "ban" | "mute" | "gag") {
        parts.push(actions::reason_text(ctx, reader, &e.reason));
    }
    if e.target_sid != 0 && !e.target.is_empty() {
        parts.push(e.target_sid.to_string());
    }
    parts.join(" · ")
}

/// Recent admin actions, newest first.
#[view(group = "permissions", permission = "admin.log", image = "i-recent", title = "Audit log", order = 72)]
fn adminlog(ctx: &mut Ctx, #[param(title = "How many", default = "20", min = 1, max = 200)] count: u32) -> View {
    let ctx: &Ctx = ctx;
    let reader = ctx.caller().player();
    let log = store::log(ctx);
    let now = util::now();
    let n = (count.clamp(1, 200) as usize).min(log.len());
    let rows = log.iter().take(n).map(|e| {
        Row::new(log_title(ctx, reader, e))
            .subtitle(log_detail(ctx, reader, e))
            .meta(format!("{} UTC · {}", util::utc(e.at), t(ctx, "ui_ago", &[("time", &util::fmt_duration(now.saturating_sub(e.at)))])))
            .field("at", e.at)
            .field("admin", &e.admin)
            .field("admin_steamid", e.admin_sid)
            .field("action", &e.action)
            .field("target", &e.target)
            .field("target_steamid", e.target_sid)
            .field("reason", &e.reason)
            .field("extra", &e.extra)
    });
    View::new(t(ctx, "log_title", &[("n", &n.to_string())])).empty(t(ctx, "ui_log_empty", &[])).rows(rows)
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

/// Installed and loaded plugins, with buttons to load, reload or unload them.
#[view(group = "plugins", permission = "admin.plugins", image = "i-settings", title = "Plugins", order = 60)]
fn pluginlist(ctx: &mut Ctx) -> View {
    let ctx: &Ctx = ctx;
    let list = server::list(ctx);
    let own = server::own_key(ctx);
    let loaded = list.iter().filter(|p| server::is_loaded(p)).count();
    let n = list.len();
    let rows = list.into_iter().map(|info| {
        let loaded = server::is_loaded(&info);
        let state = t(ctx, &format!("ui_plugin_{}", info.state), &[]);
        let mut sub = if info.version.is_empty() { state } else { format!("{} · {state}", info.version) };
        if !info.reason.is_empty() {
            sub = format!("{sub}: {}", info.reason);
        }
        let tone = match info.state.as_str() {
            _ if loaded && info.reason.is_empty() => Tone::Good,
            csrs::manifest::STATE_BLOCKED | csrs::manifest::STATE_ERROR => Tone::Bad,
            _ if loaded => Tone::Warn,
            _ => Tone::Muted,
        };
        let mut row = Row::new(if info.name.is_empty() || info.name == info.key { info.key.clone() } else { format!("{} ({})", info.name, info.key) })
            .subtitle(sub)
            .image("i-settings")
            .tone(tone)
            .open(Link::new(title_of(ctx, "plugininfo"), "plugininfo", &[&info.key]))
            .field("plugin", &info.key)
            .field("state", &info.state)
            .field("version", &info.version)
            .field("reason", &info.reason);
        if loaded {
            row = row.link(Link::new(t(ctx, "ui_reload", &[]), "reloadplugin", &[&info.key]).primary());
            if info.key != own && info.required_by.is_empty() {
                row = row.link(Link::new(t(ctx, "ui_unload", &[]), "unloadplugin", &[&info.key]).danger());
            }
        } else if info.state != csrs::manifest::STATE_COMPILING {
            row = row.link(Link::new(t(ctx, "ui_load", &[]), "loadplugin", &[&info.key]).primary());
        }
        row
    });
    let mut title = t(ctx, "ui_plugins_sub", &[("loaded", &loaded.to_string()), ("n", &n.to_string())]);
    if !can(ctx, "csrs.plugins") {
        title = format!("{title} · {}", t(ctx, "ui_plugins_need_csrs", &[]));
    }
    View::new(title).rows(rows)
}

/// One plugin: who made it, what it may do, what it needs and what needs it.
#[view(group = "plugins", permission = "admin.plugins", image = "i-info", title = "Plugin details", order = 64)]
fn plugininfo(ctx: &mut Ctx, #[param(title = "Plugin", presets_from = "crate::params::all_plugins")] plugin: String) -> View {
    let ctx: &Ctx = ctx;
    let Some(p) = server::list(ctx).into_iter().find(|p| p.key == plugin) else {
        return View::new(t(ctx, "ui_plugin_unknown", &[("name", &plugin)]));
    };
    let mut rows = Vec::new();
    let state = t(ctx, &format!("ui_plugin_{}", p.state), &[]);
    let mut head = Row::new(if p.version.is_empty() { p.name.clone() } else { format!("{} {}", p.name, p.version) })
        .subtitle(if p.reason.is_empty() { state } else { format!("{state}: {}", p.reason) })
        .image("i-settings")
        .field("plugin", &p.key)
        .field("state", &p.state);
    if !p.authors.is_empty() {
        head = head.meta(t(ctx, "ui_plugin_by", &[("authors", &p.authors)]));
    }
    rows.push(head);
    if !p.description.is_empty() {
        rows.push(Row::new(&p.description).image("i-info"));
    }
    let built = if p.sdk.is_empty() {
        t(ctx, "ui_plugin_built_unknown", &[])
    } else {
        let rustc = p.rustc.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        t(ctx, "ui_plugin_built", &[("sdk", &p.sdk), ("api", &p.api.to_string()), ("rustc", &rustc)])
    };
    rows.push(
        Row::new(t(ctx, if p.binary { "ui_plugin_binary" } else { "ui_plugin_source" }, &[]))
            .subtitle(built)
            .image("i-settings")
            .field("binary", p.binary)
            .field("sdk", &p.sdk)
            .field("api", p.api),
    );
    for (label, value) in [("ui_plugin_license", &p.license), ("ui_plugin_repository", &p.repository)] {
        if !value.is_empty() {
            rows.push(Row::new(value).subtitle(t(ctx, label, &[])).image("i-info"));
        }
    }
    match &p.capabilities {
        None => rows.push(Row::new(t(ctx, "ui_plugin_caps_undeclared", &[])).image("i-alert").tone(Tone::Warn)),
        Some(caps) if caps.is_empty() => rows.push(Row::new(t(ctx, "ui_plugin_caps_none", &[])).image("i-check").tone(Tone::Good)),
        Some(caps) => {
            for c in caps {
                rows.push(
                    Row::new(t(ctx, "ui_plugin_cap", &[("cap", c)]))
                        .subtitle(csrs::manifest::capability(c).unwrap_or(""))
                        .image("i-lock")
                        .field("capability", c),
                );
            }
        }
    }
    for d in &p.dependencies {
        let key = if d.optional { "ui_plugin_dep_optional" } else { "ui_plugin_dep" };
        // "*" = any version: nothing to say.
        let version = if d.version == "*" { String::new() } else { format!(" {}", d.version) };
        rows.push(
            Row::new(t(ctx, key, &[("name", &d.id), ("version", &version)]))
                .subtitle(t(ctx, if d.satisfied { "ui_plugin_dep_ok" } else { "ui_plugin_dep_missing" }, &[]))
                .image("i-link")
                .tone(if d.satisfied { Tone::Good } else if d.optional { Tone::Muted } else { Tone::Bad })
                .open(Link::new(title_of(ctx, "plugininfo"), "plugininfo", &[&d.id]))
                .field("dependency", &d.id),
        );
    }
    if !p.required_by.is_empty() {
        rows.push(Row::new(t(ctx, "ui_plugin_required_by", &[("names", &p.required_by.join(", "))])).image("i-link"));
    }
    View::new(t(ctx, "ui_plugin_title", &[("name", &p.key)])).rows(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks() {
        assert!(team_rank(Team::CounterTerrorist) < team_rank(Team::Terrorist));
        assert!(team_rank(Team::Terrorist) < team_rank(Team::Spectator));
        assert!(team_rank(Team::Spectator) < team_rank(Team::None));
    }
}
