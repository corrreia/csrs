//! What people can do: `!rank`, the Ranks page, `!top`, `!stats <player>`,
//! the admin actions (reset a player, a scope or everyone, export, import) and the
//! `!menu` tile. Each action or view is also a console command and an HTTP
//! endpoint (`/api/ranks/<name>`).

use std::collections::HashSet;

use csrs::action::{Choice, Link, Outcome, Row, SteamId, View};
use csrs::prelude::*;
use csrs::ui::{Image, MenuEntry, Table, Tone};

use crate::config::cfg;
use crate::game;
use crate::screens;
use crate::stats::{self, Export, Placed};
use crate::api::{RankInfo, Stats};
use crate::text;

/// "#3 of 40" or "unranked".
fn place(ctx: &Ctx, info: &RankInfo) -> String {
    if info.position == 0 {
        ctx.tr("place_none", &[])
    } else {
        ctx.tr("place", &[("position", &info.position.to_string()), ("total", &info.ranked.to_string())])
    }
}

/// "50 points to Gold Nova I" ("" at the top).
fn next_text(ctx: &Ctx, info: &RankInfo) -> String {
    match text::next_of(info) {
        Some(next) if next.points > info.stats.points => {
            ctx.tr("next_rank", &[("points", &(next.points - info.stats.points).to_string()), ("rank", &text::rank_name(ctx, ctx.caller().player(), Some(&next)))])
        }
        Some(next) => ctx.tr("next_rank_kills", &[("kills", &cfg().min_kills.saturating_sub(info.stats.kills).to_string()), ("rank", &text::rank_name(ctx, ctx.caller().player(), Some(&next)))]),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Players
// ---------------------------------------------------------------------------

/// Your rank, place, points, K/D and headshots, in one line.
#[action(title = "My rank", image = "i-xp_rank", permission = "ranks.use", player_only, hidden = "ui,api", order = 1)]
fn rank(ctx: &mut Ctx) -> Outcome {
    let ctx: &Ctx = ctx;
    let p = ctx.caller().player_only();
    let scope = stats::current_scope(ctx);
    let info = text::info(ctx, &scope, p.steamid()).unwrap_or_else(|| {
        stats::touch(ctx, &scope, p.steamid(), &p.name());
        text::info(ctx, &scope, p.steamid()).expect("just made")
    });
    let mut line = ctx.tr("rank_line",
        &[
            ("rank", &text::rank_chat(ctx, Some(p), text::rank_of(&info).as_ref())),
            ("place", &place(ctx, &info)),
            ("points", &info.stats.points.to_string()),
            ("kd", &text::kd(&info.stats)),
            ("hs", &info.stats.hs_percent().to_string()),
        ],
    );
    let next = next_text(ctx, &info);
    if !next.is_empty() {
        line = format!("{line} · {next}");
    }
    Outcome::ok(line).data(&info)
}

/// Rows with a player's stats.
fn stat_rows(ctx: &Ctx, info: &RankInfo) -> Vec<Row> {
    let s = &info.stats;
    let rank = text::rank_of(info);
    let mut rows = vec![
        Row::new(text::rank_name(ctx, ctx.caller().player(), rank.as_ref()))
            .subtitle(place(ctx, info))
            .meta(ctx.tr("ui_points", &[("points", &s.points.to_string())]))
            .image("i-xp_rank")
            .tone(Tone::Info)
            .field("steamid", info.steamid)
            .field("rank", &info.rank_id)
            .field("level", info.level)
            .field("position", info.position)
            .field("points", s.points),
    ];
    let next = next_text(ctx, info);
    if !next.is_empty() {
        rows.push(Row::new(ctx.tr("ui_next", &[])).subtitle(next).image("i-icon_star_empty").field("next_rank", &info.next_rank_id).field("next_points", info.next_points));
    }
    rows.push(
        Row::new(ctx.tr("ui_combat", &[]))
            .subtitle(ctx.tr("ui_combat_sub",
                &[
                    ("kills", &s.kills.to_string()),
                    ("deaths", &s.deaths.to_string()),
                    ("assists", &s.assists.to_string()),
                    ("kd", &text::kd(s)),
                    ("hs", &s.hs_percent().to_string()),
                ],
            ))
            .image("i-stats")
            .field("kills", s.kills)
            .field("deaths", s.deaths)
            .field("assists", s.assists)
            .field("headshots", s.headshots),
    );
    rows.push(
        Row::new(ctx.tr("ui_objectives", &[]))
            .subtitle(ctx.tr("ui_objectives_sub",
                &[
                    ("mvps", &s.mvps.to_string()),
                    ("plants", &s.bomb_plants.to_string()),
                    ("defuses", &s.bomb_defuses.to_string()),
                    ("rescues", &s.hostages_rescued.to_string()),
                ],
            ))
            .image("i-map_bomb_below")
            .field("mvps", s.mvps)
            .field("bomb_plants", s.bomb_plants)
            .field("bomb_defuses", s.bomb_defuses)
            .field("hostages_rescued", s.hostages_rescued),
    );
    rows.push(
        Row::new(ctx.tr("ui_rounds", &[]))
            .subtitle(ctx.tr("ui_rounds_sub",
                &[("won", &s.rounds_won.to_string()), ("lost", &s.rounds_lost.to_string()), ("teamkills", &s.teamkills.to_string()), ("suicides", &s.suicides.to_string())],
            ))
            .image("i-trophy")
            .field("rounds_won", s.rounds_won)
            .field("rounds_lost", s.rounds_lost)
            .field("teamkills", s.teamkills)
            .field("suicides", s.suicides),
    );
    rows
}

/// One leaderboard line.
fn top_row(ctx: &Ctx, p: &Placed) -> Row {
    let c = cfg();
    let level = stats::level(&c.ranks, p.stats.points, p.stats.kills, c.min_kills);
    let rank = text::rank_name(ctx, ctx.caller().player(), level.map(|i| &c.ranks[i]));
    let me = ctx.caller().player().is_some_and(|v| v.steamid() == p.steamid);
    let sid = p.steamid.to_string();
    let mut row = Row::new(format!("#{} {}", p.position, p.stats.name))
        .subtitle(ctx.tr("ui_top_sub", &[("rank", &rank), ("kd", &text::kd(&p.stats)), ("hs", &p.stats.hs_percent().to_string()), ("kills", &p.stats.kills.to_string())]))
        .meta(ctx.tr("ui_points", &[("points", &p.stats.points.to_string())]))
        .image(if p.position <= 3 { "i-trophy" } else { "i-player" })
        .field("position", p.position)
        .field("steamid", &sid)
        .field("name", &p.stats.name)
        .field("points", p.stats.points)
        .field("kills", p.stats.kills)
        .field("deaths", p.stats.deaths)
        .open(Link::new(ctx.tr("ui_open_stats", &[]), "stats", &[&sid]));
    if me {
        row = row.tone(Tone::Good);
    }
    row
}

/// Your stats and the best players.
#[view(title = "Ranks", image = "i-xp_rank", permission = "ranks.use", order = 0)]
fn ranks(ctx: &mut Ctx) -> View {
    let ctx: &Ctx = ctx;
    let c = cfg();
    let scope = stats::current_scope(ctx);
    let mut view = View::new(ctx.tr("view_ranks", &[]));
    if let Some(p) = ctx.caller().player() {
        stats::touch(ctx, &scope, p.steamid(), &p.name());
        if let Some(info) = text::info(ctx, &scope, p.steamid()) {
            view = screens::profile(ctx, view.rows(stat_rows(ctx, &info)), &info, Some(("top", ctx.tr("ui_full_top", &[]))));
        }
    }
    let (best, total) = stats::top(ctx, &scope, 0, c.top_on_page.max(1) as usize, c.min_kills);
    view = view.row(Row::new(ctx.tr("ui_top_heading", &[("total", &total.to_string())])).image("i-leader").link(Link::new(ctx.tr("ui_full_top", &[]), "top", &["1"]).primary()));
    view.rows(best.iter().map(|b| top_row(ctx, b))).table(screens::board(ctx, &best))
}

/// The leaderboard, a page at a time.
#[view(title = "Top players", image = "i-leader", permission = "ranks.use", order = 2)]
fn top(ctx: &mut Ctx, #[param(title = "Page", default = "1", min = 1)] page: u32) -> View {
    let ctx: &Ctx = ctx;
    let c = cfg();
    let mut per = c.top_per_page.clamp(1, 50) as usize;
    if csrs::action::surface() == "ui" {
        per = per.min(Table::LINES);
    }
    let scope = stats::current_scope(ctx);
    let page = page.max(1) as usize;
    let (rows, total) = stats::top(ctx, &scope, (page - 1) * per, per, c.min_kills);
    let pages = (total as usize).div_ceil(per).max(1);
    let mut view = View::new(ctx.tr("view_top", &[("page", &page.to_string()), ("pages", &pages.to_string())])).empty(ctx.tr("ui_top_empty", &[]));
    if rows.is_empty() && page > 1 {
        return view;
    }
    view = view.rows(rows.iter().map(|r| top_row(ctx, r)));
    view = screens::dress(view).table(screens::board(ctx, &rows)).paged(page, pages, |n| Link::new("", "top", &[&n.to_string()]));
    if pages > 1 {
        let mut nav = Row::new(ctx.tr("ui_page", &[("page", &page.to_string()), ("pages", &pages.to_string())])).image("i-stats_row").field("page", page).field("pages", pages).field("total", total);
        if page > 1 {
            nav = nav.link(Link::new(ctx.tr("ui_prev", &[]), "top", &[&(page - 1).to_string()]));
        }
        if page < pages {
            nav = nav.link(Link::new(ctx.tr("ui_next_page", &[]), "top", &[&(page + 1).to_string()]).primary());
        }
        view = view.row(nav);
    }
    view
}

/// A player's stats (yours when nobody is named): online players by name, anyone by SteamID.
#[view(title = "Player stats", image = "i-stats", permission = "ranks.use", order = 3)]
fn stats(ctx: &mut Ctx, #[param(title = "Player")] player: Option<SteamId>) -> View {
    let ctx: &Ctx = ctx;
    let scope = stats::current_scope(ctx);
    let sid = match (player, ctx.caller().player()) {
        (Some(s), _) => s.0,
        (None, Some(p)) => p.steamid(),
        (None, None) => return View::new(ctx.tr("view_stats_nobody", &[])).empty(ctx.tr("ui_name_player", &[])),
    };
    match text::info(ctx, &scope, sid) {
        Some(info) => {
            let view = View::new(ctx.tr("view_stats", &[("name", &info.stats.name)])).rows(stat_rows(ctx, &info));
            screens::career(ctx, screens::profile(ctx, view, &info, None), &info.stats)
        }
        None => View::new(ctx.tr("view_stats_nobody", &[])).empty(ctx.tr("ui_no_stats", &[("id", &sid.to_string())])),
    }
}

/// Every rank, the points it needs and which one is yours.
#[view(title = "All ranks", image = "i-xp_rank", permission = "ranks.use", order = 4, aliases = "levels")]
fn ranklist(ctx: &mut Ctx) -> View {
    let ctx: &Ctx = ctx;
    let c = cfg();
    let reader = ctx.caller().player();
    let mine = reader.and_then(|p| stats::get(ctx, &stats::current_scope(ctx), p.steamid())).and_then(|s| stats::level(&c.ranks, s.points, s.kills, c.min_kills));
    let rows = c.ranks.iter().enumerate().map(|(i, r)| {
        let row = Row::new(text::rank_name(ctx, reader, Some(r))).subtitle(ctx.tr("ui_points", &[("points", &r.points.to_string())])).image(screens::emblem(r)).field("rank", &r.id).field("points", r.points);
        if mine == Some(i) { row.tone(Tone::Good) } else { row }
    });
    screens::ladder(ctx, View::new(ctx.tr("view_ranklist", &[])).rows(rows), mine)
}

/// The plugin's tile in the Me section of `!menu`: your rank and points, opening the Ranks page.
#[menu_entries]
fn ranks_menu(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    if p.is_bot() {
        return Vec::new();
    }
    let c = cfg();
    // Memory only (the record is loaded when the player joins).
    let scope = stats::current_scope(ctx);
    let s = stats::get(ctx, &scope, p.steamid());
    let points = s.as_ref().map(|s| s.points).unwrap_or(c.start_points_of(&scope));
    let level = s.as_ref().and_then(|s| stats::level(&c.ranks, s.points, s.kills, c.min_kills));
    let rank = text::rank_name(ctx, Some(p), level.map(|i| &c.ranks[i]));
    vec![
        MenuEntry::action(ctx.t(Some(p), "hub_ranks", &[]), "ranks")
            .subtitle(ctx.t(Some(p), "hub_ranks_sub", &[("rank", &rank), ("points", &points.to_string())]))
            .section("me")
            .image(level.map_or_else(|| Image::icon("xp_rank"), |i| screens::emblem(&c.ranks[i])))
            .permission("ranks.use")
            .order(20),
    ]
}

// ---------------------------------------------------------------------------
// Admin
// ---------------------------------------------------------------------------

/// Records removed per frame by a reset of everyone (the store writes a line per record).
const BATCH: usize = 500;

/// Delete one player's stats (every scope).
#[action(group = "admin", title = "Reset a player", image = "i-popout_reset", permission = "ranks.admin", confirm = "Reset all stats of {player}?", danger, order = 10)]
fn ranks_reset(ctx: &mut Ctx, #[param(title = "Player")] player: SteamId) -> Outcome {
    let ctx: &Ctx = ctx;
    let sid = player.0;
    let had = stats::remove_player(ctx, sid);
    game::forget_round(sid);
    if let Some(p) = ctx.player_by_steamid(sid) {
        stats::touch(ctx, &stats::current_scope(ctx), sid, &p.name());
        game::apply_tag(ctx, p);
        p.print_chat(ctx.t(Some(p), "you_were_reset", &[("admin", &ctx.caller().name())]));
    }
    info!("ranks: {} reset the stats of {sid}", ctx.caller().name());
    if had { Outcome::ok(ctx.tr("ok_reset", &[("id", &sid.to_string())])) } else { Outcome::err(ctx.tr("ui_no_stats", &[("id", &sid.to_string())])) }
}

/// Delete everyone's stats, in every scope. A backup export is written first.
#[action(group = "admin", title = "Reset everyone", image = "i-trash", permission = "ranks.admin", confirm = "Reset the stats of every player? A backup is exported first.", danger, order = 12)]
fn ranks_resetall(ctx: &mut Ctx) -> Outcome {
    let ctx: &Ctx = ctx;
    game::save(ctx);
    let scopes = stats::scopes(ctx);
    let mut files = Vec::new();
    for scope in &scopes {
        files.push(write_export(ctx, stats::export(ctx, scope), "backup"));
    }
    let online: HashSet<u64> = game::online(ctx);
    let (n, left) = stats::wipe(ctx, &online);
    for (scope, sids) in left {
        remove_later(ctx, scope, sids);
    }
    restart_online(ctx);
    warn!("ranks: {} reset everyone's stats ({} scopes; backups: {})", ctx.caller().name(), scopes.len(), files.join(", "));
    Outcome::ok(ctx.tr("ok_reset_all", &[("n", &n.to_string()), ("files", &files.join(", "))]))
}

/// Online players start again in the current scope (after a reset).
fn restart_online(ctx: &Ctx) {
    let scope = stats::current_scope(ctx);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        game::forget_round(p.steamid());
        stats::touch(ctx, &scope, p.steamid(), &p.name());
        game::apply_tag(ctx, p);
    }
}

/// Removes the records a reset left in the store, a batch per frame from the next one.
fn remove_later(ctx: &Ctx, scope: String, sids: Vec<u64>) {
    if !sids.is_empty() {
        post_removal(ctx, scope, sids);
    }
}

/// The next batch of [`ranks_remove_batch`], or all of it now if it can't be
/// posted (the reset must finish, or its records stay doomed in memory).
fn post_removal(ctx: &Ctx, scope: String, sids: Vec<u64>) {
    if let Err(e) = ctx.post("ranks_remove_batch", &(scope.clone(), sids.clone())) {
        warn!("ranks: removing records a batch at a time: {}; all at once instead", e.message());
        stats::remove_records(ctx, &scope, &sids, true);
    }
}

/// Removes old records a batch per frame, so a big reset never stalls the server.
#[handler]
fn ranks_remove_batch(ctx: &mut Ctx, job: (String, Vec<u64>)) {
    let (scope, mut sids) = job;
    let rest = sids.split_off(sids.len().min(BATCH));
    stats::remove_records(ctx, &scope, &sids, rest.is_empty());
    if !rest.is_empty() {
        post_removal(ctx, scope, rest);
    }
}

/// Deletes every player's stats in one scope, after writing a backup export of
/// it: the records the store still has go a batch per frame. Returns how many
/// players it had and the backup's file name. Used by `!ranks_resetscope` and
/// the `reset_scope` export.
pub fn reset_scope(ctx: &Ctx, scope: &str) -> (usize, String) {
    game::save(ctx);
    let file = write_export(ctx, stats::export(ctx, scope), "backup");
    let (n, left) = stats::wipe_scope(ctx, scope, &game::online(ctx));
    remove_later(ctx, scope.to_string(), left);
    if scope == stats::current_scope(ctx) {
        restart_online(ctx);
    }
    warn!("ranks: {} reset the stats of scope {scope} ({n} players; backup: {file})", ctx.caller().name());
    (n, file)
}

/// Delete every player's stats in one scope (a mode's table, a map...). A backup export is written first.
#[action(group = "admin", title = "Reset a scope", image = "i-voterestartmatch", permission = "ranks.admin", confirm = "Reset every player's stats in {scope}? A backup is exported first.", danger, order = 11)]
fn ranks_resetscope(ctx: &mut Ctx, #[param(title = "Scope", presets_from = "crate::actions::scope_choices")] scope: String) -> Outcome {
    let ctx: &Ctx = ctx;
    if scope.trim().is_empty() {
        return Outcome::err(ctx.tr("bad_scope", &[]));
    }
    let scope = stats::clean_scope(&scope);
    let (n, file) = reset_scope(ctx, &scope);
    Outcome::ok(ctx.tr("ok_reset_scope", &[("n", &n.to_string()), ("scope", &scope), ("file", &file)])).data(&serde_json::json!({ "scope": scope, "players": n, "backup": format!("exports/{file}") }))
}

/// Scopes with data, for the export form.
pub fn scope_choices(ctx: &Ctx) -> Vec<Choice> {
    let mut all = stats::scopes(ctx);
    let current = stats::current_scope(ctx);
    if !all.contains(&current) {
        all.insert(0, current);
    }
    all.into_iter().map(|s| Choice { value: s.clone(), label: s, image: String::new() }).collect()
}

/// Export files in data/exports, newest first, for the import form.
pub fn export_files(ctx: &Ctx) -> Vec<Choice> {
    let mut files: Vec<String> = ctx.files().list("exports").unwrap_or_default().into_iter().filter(|f| f.ends_with(".json")).collect();
    files.sort();
    files.reverse();
    files.into_iter().map(|f| Choice { value: f.clone(), label: f, image: String::new() }).collect()
}

/// Writes an export to data/exports/ in the background; returns its name.
fn write_export(ctx: &Ctx, export: Export, kind: &str) -> String {
    let name = format!("{}-{kind}-{}.json", export.scope, export.exported_at);
    let files = ctx.files();
    let path = format!("exports/{name}");
    ctx.spawn(move || match serde_json::to_vec_pretty(&export) {
        Ok(json) => {
            if let Err(e) = files.write(&path, json) {
                error!("ranks: could not write {path}: {}", e.message());
            }
        }
        Err(e) => error!("ranks: could not encode {path}: {e}"),
    });
    name
}

/// Save a scope's stats as JSON in the plugin's data/exports folder.
#[action(group = "admin", title = "Export stats", image = "i-downloaded", permission = "ranks.admin", order = 13)]
fn ranks_export(ctx: &mut Ctx, #[param(title = "Scope", presets_from = "crate::actions::scope_choices")] scope: Option<String>) -> Outcome {
    let ctx: &Ctx = ctx;
    game::save(ctx);
    let scope = scope.map(|s| stats::clean_scope(&s)).unwrap_or_else(|| stats::current_scope(ctx));
    let export = stats::export(ctx, &scope);
    let n = export.players.len();
    let file = write_export(ctx, export, "export");
    Outcome::ok(ctx.tr("ok_export", &[("n", &n.to_string()), ("scope", &scope), ("file", &file)])).data(&serde_json::json!({ "file": format!("exports/{file}"), "players": n, "scope": scope }))
}

/// Load stats from a JSON export in data/exports (replaces those players' stats).
#[action(group = "admin", title = "Import stats", image = "i-voteloadbackup", permission = "ranks.admin", confirm = "Import {file}? It replaces the stats of every player in it.", danger, order = 14)]
fn ranks_import(
    ctx: &mut Ctx,
    #[param(title = "File", presets_from = "crate::actions::export_files")] file: String,
    #[param(title = "Into scope", presets_from = "crate::actions::scope_choices")] scope: Option<String>,
) -> Outcome {
    let ctx: &Ctx = ctx;
    let name = file.trim().trim_start_matches("exports/").to_string();
    let path = format!("exports/{name}");
    if !ctx.files().exists(&path) {
        return Outcome::err(ctx.tr("bad_file", &[("file", &name)]));
    }
    game::save(ctx);
    let files = ctx.files();
    let poster = ctx.poster();
    let slot = ctx.caller().player().map(|p| p.slot).unwrap_or(-1);
    let into = scope.map(|s| stats::clean_scope(&s));
    // Read and parsed in the background; written a batch per frame.
    ctx.spawn(move || {
        let parsed = files.read_string(&path).map_err(|e| e.message().to_string()).and_then(|t| t.ok_or_else(|| "missing".to_string())).and_then(|t| serde_json::from_str::<Export>(&t).map_err(|e| e.to_string()));
        match parsed {
            Ok(export) => {
                let scope = into.unwrap_or_else(|| stats::clean_scope(&export.scope));
                let records = export.records();
                let n = records.len();
                for chunk in records.chunks(BATCH) {
                    if let Err(e) = poster.post("ranks_import_batch", &(scope.clone(), chunk.to_vec())) {
                        error!("ranks: import of {scope} stopped: {}", e.message());
                        return;
                    }
                }
                if let Err(e) = poster.post("ranks_import_done", &(slot, scope, n, String::new())) {
                    warn!("ranks: import done: {}", e.message());
                }
            }
            Err(e) => {
                if let Err(err) = poster.post("ranks_import_done", &(slot, String::new(), 0usize, e)) {
                    warn!("ranks: import failed: {}", err.message());
                }
            }
        }
    });
    Outcome::ok(ctx.tr("ok_import_started", &[("file", &name)]))
}

#[handler]
fn ranks_import_batch(ctx: &mut Ctx, batch: (String, Vec<(u64, Stats)>)) {
    let (scope, records) = batch;
    stats::put_records(ctx, &scope, records);
}

#[handler]
fn ranks_import_done(ctx: &mut Ctx, done: (i32, String, usize, String)) {
    let (slot, scope, n, error) = done;
    let to = ctx.player(slot);
    let msg = if error.is_empty() {
        info!("ranks: imported {n} players into {scope}");
        // Online players see their imported stats (and tags) right away.
        if scope == stats::current_scope(ctx) {
            for p in ctx.players().filter(|p| !p.is_bot()) {
                game::apply_tag(ctx, p);
            }
        }
        ctx.t(to, "ok_import", &[("n", &n.to_string()), ("scope", &scope)])
    } else {
        warn!("ranks: import failed: {error}");
        ctx.t(to, "import_failed", &[("error", &error)])
    };
    match to {
        Some(p) => p.print_chat(msg),
        None => info!("{}", csrs::colors::strip(&msg)),
    }
}
