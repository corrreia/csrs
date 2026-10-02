//! Players' preferences and the leaderboard, and the admins' arena tools.

use csrs::action::{Link, Row, View};
use csrs::prelude::*;

use crate::arenas::{self, Source};
use crate::config;
use crate::ladder::RoundType;
use crate::loadout;
use crate::rating;
use crate::round::{self, pid};
use crate::spawnsets;

fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

fn caller_player(ctx: &Ctx) -> std::result::Result<Player, String> {
    ctx.caller().player().ok_or_else(|| tr(ctx, "only_players", &[]))
}

fn type_label(ctx: &Ctx, kind: RoundType) -> String {
    tr(ctx, &format!("type_{}", kind.as_str()), &[])
}

// ---------------------------------------------------------------------------
// Preferences
// ---------------------------------------------------------------------------

/// Accept or refuse a round type (both players in an arena must accept it).
#[action(group = "prefs", permission = "arena.use", image = "w-awp", order = 1, player_only, title = "Round type")]
fn arenatype(ctx: &mut Ctx, #[param(choices = "rifle,pistol,awp,knife")] kind: String, on: Option<bool>) -> Result<String> {
    let p = caller_player(ctx)?;
    let Some(kind) = RoundType::parse(&kind) else { return Err(tr(ctx, "bad_type", &[("type", &kind)]).into()) };
    let cfg = config::get(ctx);
    if !cfg.allowed_types().contains(&kind) {
        return Err(tr(ctx, "type_not_allowed", &[("type", &type_label(ctx, kind))]).into());
    }
    let id = pid(p);
    let mut pr = round::prefs(ctx, id);
    let mut types = round::types_of(&cfg, &pr);
    let now_on = on.unwrap_or(!types.contains(&kind));
    types.retain(|t| *t != kind);
    if now_on {
        types.push(kind);
    }
    types.sort();
    pr.types = Some(types);
    round::save_prefs(ctx, id, &pr)?;
    let key = if now_on { "type_on" } else { "type_off" };
    Ok(tr(ctx, key, &[("type", &type_label(ctx, kind))]))
}

fn pick_weapon(ctx: &Ctx, weapon: &str, kind: loadout::Kind, rifle: bool) -> Result<String> {
    let p = caller_player(ctx)?;
    let Some(w) = loadout::normalize(weapon).filter(|w| loadout::kind_of(w) == Some(kind)) else {
        return Err(tr(ctx, "bad_weapon", &[("weapon", weapon)]).into());
    };
    let id = pid(p);
    let mut pr = round::prefs(ctx, id);
    if rifle {
        pr.rifle = Some(w.to_string());
    } else {
        pr.pistol = Some(w.to_string());
    }
    round::save_prefs(ctx, id, &pr)?;
    Ok(tr(ctx, "weapon_set", &[("weapon", &loadout::display(w))]))
}

/// Your rifle for rifle rounds.
#[action(group = "prefs", permission = "arena.use", image = "w-ak47", order = 2, player_only, title = "Rifle")]
fn arenarifle(ctx: &mut Ctx, #[param(choices = "ak47,m4a1,m4a1_silencer,galilar,famas,aug,sg556")] weapon: String) -> Result<String> {
    pick_weapon(ctx, &weapon, loadout::Kind::Rifle, true)
}

/// Your pistol for pistol rounds (and next to your rifle or AWP).
#[action(group = "prefs", permission = "arena.use", image = "w-deagle", order = 3, player_only, title = "Pistol")]
fn arenapistol(ctx: &mut Ctx, #[param(choices = "usp_silencer,hkp2000,glock,p250,fiveseven,tec9,cz75a,deagle,revolver,elite")] weapon: String) -> Result<String> {
    pick_weapon(ctx, &weapon, loadout::Kind::Pistol, false)
}

/// Your arena, rating, round types and weapons.
#[view(group = "prefs", permission = "arena.use", image = "i-settings_sliders", order = 0, title = "Arena preferences")]
fn arenaprefs(ctx: &mut Ctx) -> View {
    let mut v = View::new(tr(ctx, "view_prefs_title", &[]));
    let Some(p) = ctx.caller().player() else { return v.text(tr(ctx, "only_players", &[])) };
    let cfg = config::get(ctx);
    let id = pid(p);
    let all = round::board(ctx, &cfg);
    let rec = match all.get(&id) {
        Some(r) => r.clone(),
        None => round::book(&cfg).get(ctx, id, &p.name()),
    };
    let place = rating::position(&all, id).map(|n| format!("#{n}")).unwrap_or_else(|| "-".into());
    v = v.row(
        Row::new(tr(ctx, "view_me", &[]))
            .subtitle(tr(ctx, "view_me_sub", &[("rating", &format!("{:.0}", rec.rating)), ("place", &place), ("wins", &rec.wins.to_string()), ("losses", &rec.losses.to_string())]))
            .image("i-trophy")
            .link(Link::new(tr(ctx, "view_top", &[]), "arenatop", &[])),
    );
    let st = round::load(ctx);
    if st.active {
        let row = match st.fights.iter().position(|f| f.a == id || f.b == id) {
            Some(i) => {
                let f = &st.fights[i];
                let other = round::name_of(ctx, if f.a == id { f.b } else { f.a });
                Row::new(tr(ctx, "view_arena", &[("arena", &(i + 1).to_string()), ("total", &st.fights.len().to_string())]))
                    .subtitle(tr(ctx, "view_arena_sub", &[("name", &other), ("type", &type_label(ctx, f.kind))]))
            }
            None => Row::new(tr(ctx, "view_waiting", &[])),
        };
        v = v.row(row.image("i-competitive_teams"));
    }
    let mine = round::prefs(ctx, id);
    let types = round::types_of(&cfg, &mine);
    for kind in cfg.allowed_types() {
        let on = types.contains(&kind);
        let (state, label, arg) = if on { ("view_on", "view_turn_off", "off") } else { ("view_off", "view_turn_on", "on") };
        v = v.row(
            Row::new(tr(ctx, "view_type", &[("type", &type_label(ctx, kind))]))
                .subtitle(tr(ctx, state, &[]))
                .link(Link::new(tr(ctx, label, &[]), "arenatype", &[kind.as_str(), arg])),
        );
    }
    let rifle = round::rifle_of(&cfg, &mine);
    let pistol = round::pistol_of(&cfg, &mine);
    v.row(
        Row::new(tr(ctx, "view_rifle", &[]))
            .subtitle(loadout::display(rifle))
            .image(format!("w-{}", loadout::short(rifle)))
            .link(Link::new(tr(ctx, "view_change", &[]), "arenarifle", &[])),
    )
    .row(
        Row::new(tr(ctx, "view_pistol", &[]))
            .subtitle(loadout::display(pistol))
            .image(format!("w-{}", loadout::short(pistol)))
            .link(Link::new(tr(ctx, "view_change", &[]), "arenapistol", &[])),
    )
}

/// The best rated players.
#[view(group = "prefs", permission = "arena.use", image = "i-trophy", order = 4, title = "Top players")]
fn arenatop(ctx: &mut Ctx, #[param(default = "1", min = 1)] page: u32) -> View {
    let cfg = config::get(ctx);
    let all = round::board(ctx, &cfg);
    let board = rating::leaderboard(&all);
    let per = cfg.top_page_size.clamp(1, 50) as usize;
    let pages = board.len().div_ceil(per).max(1);
    let page = (page as usize).clamp(1, pages);
    let me = ctx.caller().player().map(pid);
    let mut v = View::new(tr(ctx, "view_top_title", &[("page", &page.to_string()), ("pages", &pages.to_string())])).empty(tr(ctx, "view_top_empty", &[]));
    for (i, (id, r)) in board.iter().enumerate().skip((page - 1) * per).take(per) {
        let mut row = Row::new(format!("#{} {}", i + 1, r.name))
            .subtitle(tr(ctx, "view_top_row", &[("rating", &format!("{:.0}", r.rating)), ("wins", &r.wins.to_string()), ("losses", &r.losses.to_string())]));
        if Some(*id) == me {
            row = row.tone(csrs::ui::Tone::Good);
        }
        v = v.row(row);
    }
    if page < pages {
        let next = (page + 1).to_string();
        v = v.row(Row::new(tr(ctx, "view_more", &[])).link(Link::new(tr(ctx, "view_next", &[]), "arenatop", &[&next])));
    }
    v
}

// ---------------------------------------------------------------------------
// Admin
// ---------------------------------------------------------------------------

/// The arenas of this map and where they come from.
#[view(group = "manage", permission = "arena.admin", image = "i-info", order = 10, title = "Arenas on this map")]
fn arenalist(ctx: &mut Ctx) -> View {
    let found = arenas::current(ctx);
    let source = match found.source {
        Source::Custom => "view_source_custom",
        Source::Detected => "view_source_detected",
        Source::None => "view_source_none",
    };
    let mut v = View::new(tr(ctx, "view_arenas_title", &[("map", &found.map)]))
        .text(tr(ctx, source, &[("count", &found.arenas.len().to_string())]))
        .empty(tr(ctx, "view_arenas_empty", &[]));
    for (i, a) in found.arenas.iter().enumerate() {
        let c = a.center();
        v = v.row(Row::new(tr(ctx, "view_arena_n", &[("arena", &(i + 1).to_string())])).subtitle(tr(
            ctx,
            "view_arena_spawns",
            &[("t", &a.t.len().to_string()), ("ct", &a.ct.len().to_string()), ("pos", &format!("{:.0} {:.0} {:.0}", c[0], c[1], c[2]))],
        )));
    }
    v.row(Row::new(tr(ctx, "view_redetect", &[])).link(Link::new(tr(ctx, "view_redetect_btn", &[]), "arenadetect", &[])))
}

/// Find the arenas of this map again (custom ones if any, else from the spawns).
#[action(group = "manage", permission = "arena.admin", image = "i-refresh", order = 11, title = "Find arenas")]
fn arenadetect(ctx: &mut Ctx) -> Result<String> {
    let cfg = config::get(ctx);
    let found = arenas::refresh(ctx, &cfg);
    let key = match found.source {
        Source::Custom => "detect_custom",
        Source::Detected => "detect_found",
        Source::None => "detect_none",
    };
    Ok(tr(ctx, key, &[("count", &found.arenas.len().to_string()), ("map", &found.map)]))
}

/// Add where you stand as a spawn of an arena (custom arenas replace the detected ones on this map).
#[action(group = "manage", permission = "arena.admin", image = "i-addplayer", order = 12, player_only, title = "Add arena spawn")]
fn arenaspawn(ctx: &mut Ctx, #[param(min = 1, max = 64)] arena: u32, #[param(choices = "t,ct")] side: String) -> Result<String> {
    let p = caller_player(ctx)?;
    let ct = match side.to_ascii_lowercase().as_str() {
        "ct" => true,
        "t" => false,
        _ => return Err(tr(ctx, "bad_side", &[]).into()),
    };
    let Some(here) = spawnsets::here(p) else { return Err(tr(ctx, "must_be_alive", &[]).into()) };
    let map = ctx.map_name();
    let n = arenas::SETS.add(ctx, &map, &arenas::set_name(arena, ct), here)?;
    let cfg = config::get(ctx);
    let found = arenas::refresh(ctx, &cfg);
    Ok(tr(ctx, "spawn_added", &[("arena", &arena.to_string()), ("side", if ct { "CT" } else { "T" }), ("count", &n.to_string()), ("arenas", &found.arenas.len().to_string())]))
}

/// Forget this map's custom arenas (detection from the spawns takes over again).
#[action(group = "manage", permission = "arena.admin", image = "i-remove", order = 13, danger, title = "Clear custom arenas", confirm = "Delete the custom arenas of this map?")]
fn arenaclear(ctx: &mut Ctx) -> Result<String> {
    let map = ctx.map_name();
    let n = arenas::SETS.clear(ctx, &map);
    let cfg = config::get(ctx);
    let found = arenas::refresh(ctx, &cfg);
    Ok(tr(ctx, "cleared", &[("sets", &n.to_string()), ("count", &found.arenas.len().to_string())]))
}

/// Reset every player's rating and record.
#[action(group = "manage", permission = "arena.admin", image = "i-voterestartmatch", order = 14, danger, title = "Reset ratings", confirm = "Reset every player's arena rating?")]
fn arenareset(ctx: &mut Ctx) -> Result<String> {
    let cfg = config::get(ctx);
    let n = round::book(&cfg).reset(ctx);
    Ok(tr(ctx, "ratings_reset", &[("count", &n.to_string())]))
}
