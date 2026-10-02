//! Deathmatch on screen: the weapon window (primary, secondary, options),
//! its chat-menu fallback, the info panel (preset, your K/D and streak, the
//! leaderboard, time to the next preset) and the `!menu` tiles.

use csrs::prelude::*;
use csrs::ui::{self, Accent, Cell, Info, MenuEntry, Tile, Tone, Toast, Window, act};

use crate::loadout::{self, Category, Prefs, RANDOM};
use crate::rules::{self, Preset};
use crate::{K_STATS, NS, preset, preset_name, settings, stats};

/// Picture tiles per page (the kit shows 8).
const TILES: usize = 8;
const K_VIEW: &str = "dm.window";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WTab {
    #[default]
    Primary,
    Secondary,
    Options,
}

/// One player's window state.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WView {
    pub open: bool,
    pub tab: WTab,
    pub cat: Option<Category>,
    pub page: usize,
}

/// What a click does (payload of `dm_ui`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiAct {
    Tab(WTab),
    Cat(Category),
    Page(usize),
    /// (primary?, weapon or "random")
    Pick(bool, String),
    Auto,
    Closed,
}

fn view(p: Player) -> WView {
    p.data().get(K_VIEW).unwrap_or_default()
}

fn save_view(p: Player, v: &WView) {
    let _ = p.data().set(K_VIEW, v);
}

fn t(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(Some(p), key, args)
}

fn click(a: UiAct) -> ui::Action {
    act("dm_ui", &a)
}

fn kit(ctx: &Ctx, p: Player) -> bool {
    settings(ctx).ui_enabled && ui::enabled(p)
}

/// A weapon's name ("AK-47"), or "Random" / "-" in the player's language.
pub fn weapon_title(ctx: &Ctx, p: Player, name: &str) -> String {
    if name == RANDOM {
        return t(ctx, p, "ui_random", &[]);
    }
    loadout::info(name).map(|w| w.title.to_string()).unwrap_or_else(|| t(ctx, p, "ui_none", &[]))
}

/// Categories with weapons in `pool`, in menu order.
pub fn categories(pool: &[String]) -> Vec<Category> {
    Category::PRIMARY.into_iter().filter(|c| !loadout::in_category(pool, *c).is_empty()).collect()
}

/// The tab to show: the asked one if the preset has it.
pub fn tab_for(preset: Preset, has_primaries: bool, asked: WTab) -> WTab {
    match asked {
        _ if !preset.choice() => WTab::Options,
        WTab::Primary if !has_primaries => WTab::Secondary,
        t => t,
    }
}

// ---------------------------------------------------------------------------
// The weapon window
// ---------------------------------------------------------------------------

/// Opens the weapon window (or the chat menu without the UI kit).
pub fn open_weapons(ctx: &Ctx, p: Player) {
    if !kit(ctx, p) {
        chat_menu(ctx, p, true);
        return;
    }
    let mut v = view(p);
    v.open = true;
    save_view(p, &v);
    draw_window(ctx, p, true);
}

fn draw_window(ctx: &Ctx, p: Player, opening: bool) {
    let mut v = view(p);
    if !v.open || !crate::active(ctx) {
        return;
    }
    if !opening && !ui::is_open(p) {
        // Something else took the screen: don't draw over it.
        v.open = false;
        save_view(p, &v);
        return;
    }
    let s = settings(ctx);
    let pr = preset(ctx);
    let prefs = loadout::load_prefs(ctx, NS, p);
    let prim = pr.primaries(&s);
    let sec = pr.secondaries(&s);
    v.tab = tab_for(pr, !prim.is_empty(), v.tab);
    let mut w = Window::new(t(ctx, p, "ui_title", &[]))
        .subtitle(t(
            ctx,
            p,
            "ui_subtitle",
            &[("preset", &preset_name(ctx, Some(p), pr)), ("primary", &weapon_title(ctx, p, &prefs.primary)), ("secondary", &weapon_title(ctx, p, &prefs.secondary))],
        ))
        .accent(Accent::Red)
        .on_close(click(UiAct::Closed));
    if pr.choice() {
        if !prim.is_empty() {
            w = w.tab(t(ctx, p, "ui_tab_primary", &[]), v.tab == WTab::Primary, click(UiAct::Tab(WTab::Primary)));
        }
        w = w.tab(t(ctx, p, "ui_tab_secondary", &[]), v.tab == WTab::Secondary, click(UiAct::Tab(WTab::Secondary)));
    }
    w = w.tab(t(ctx, p, "ui_tab_options", &[]), v.tab == WTab::Options, click(UiAct::Tab(WTab::Options)));
    w = match v.tab {
        WTab::Primary => {
            let cats = categories(&prim);
            let cat = v.cat.filter(|c| cats.contains(c)).or_else(|| loadout::info(&prefs.primary).map(|i| i.category).filter(|c| cats.contains(c))).or(cats.first().copied());
            if cat != v.cat {
                v.cat = cat;
                v.page = 0;
            }
            for c in &cats {
                w = w.chip(t(ctx, p, &format!("cat_{}", c.key()), &[]), Some(*c) == cat, click(UiAct::Cat(*c)));
            }
            let list = cat.map(|c| loadout::in_category(&prim, c)).unwrap_or_default();
            weapon_tiles(ctx, p, w, &mut v, &list, &prefs.primary, true)
        }
        WTab::Secondary => weapon_tiles(ctx, p, w, &mut v, &sec, &prefs.secondary, false),
        WTab::Options => {
            let mut w = w;
            if !pr.choice() {
                w = w.text(t(ctx, p, "ui_random_preset", &[]));
            }
            w.grid(t(ctx, p, "ui_options", &[]), [Cell::new(t(ctx, p, "ui_auto", &[])).active(prefs.auto).on_click(click(UiAct::Auto))]).text(t(ctx, p, "ui_auto_help", &[]))
        }
    };
    save_view(p, &v);
    w.footer(t(ctx, p, "ui_footer", &[])).show(p);
}

fn weapon_tiles(ctx: &Ctx, p: Player, mut w: Window, v: &mut WView, list: &[String], chosen: &str, primary: bool) -> Window {
    let (rows, page, pages) = ui::page(list, v.page, TILES);
    v.page = page;
    for name in rows {
        let title = weapon_title(ctx, p, name);
        w = w.tile(Tile::new(title).weapon(name).active(chosen == name).on_click(click(UiAct::Pick(primary, name.clone()))));
    }
    w = w.grid("", [Cell::new(t(ctx, p, "ui_random", &[])).active(chosen == RANDOM).on_click(click(UiAct::Pick(primary, RANDOM.to_string())))]);
    if pages > 1 {
        let prev = (page > 0).then(|| click(UiAct::Page(page - 1)));
        let next = (page + 1 < pages).then(|| click(UiAct::Page(page + 1)));
        w = w.pager(format!("{} / {pages}", page + 1), prev, next);
    }
    w
}

/// Saves a choice; applies it now while the player is still spawn-protected.
pub(crate) fn choose(ctx: &Ctx, p: Player, primary: bool, name: &str) -> Prefs {
    let mut prefs = loadout::load_prefs(ctx, NS, p);
    if primary {
        prefs.primary = name.to_string();
    } else {
        prefs.secondary = name.to_string();
    }
    loadout::save_prefs(ctx, NS, p, &prefs);
    if p.is_alive() && crate::protected(p) {
        crate::equip(ctx, p, &settings(ctx));
    }
    prefs
}

#[handler]
fn dm_ui(ctx: &mut Ctx, a: UiAct) -> Result<()> {
    let Some(p) = ctx.caller().player() else { return Ok(()) };
    let mut v = view(p);
    if !crate::active(ctx) || !p.has_permission("deathmatch.use") {
        v.open = false;
        save_view(p, &v);
        ui::close(p);
        return Ok(());
    }
    match a {
        UiAct::Closed => v.open = false,
        UiAct::Tab(tab) => {
            v.tab = tab;
            v.page = 0;
        }
        UiAct::Cat(c) => {
            v.cat = Some(c);
            v.page = 0;
        }
        UiAct::Page(n) => v.page = n,
        UiAct::Auto => {
            let mut prefs = loadout::load_prefs(ctx, NS, p);
            prefs.auto = !prefs.auto;
            loadout::save_prefs(ctx, NS, p, &prefs);
        }
        UiAct::Pick(primary, name) => {
            choose(ctx, p, primary, &name);
            let when = t(ctx, p, if crate::protected(p) { "weapon_now" } else { "weapon_next" }, &[]);
            Toast::new(weapon_title(ctx, p, &name)).text(when).tone(Tone::Good).show(p);
            // Primary chosen: on to the pistol.
            if primary && v.tab == WTab::Primary {
                v.tab = WTab::Secondary;
                v.page = 0;
            }
        }
    }
    save_view(p, &v);
    if v.open {
        draw_window(ctx, p, false);
    } else {
        ui::close(p);
    }
    Ok(())
}

/// The hub's Weapons tile.
#[handler]
fn dm_weapons_tile(ctx: &mut Ctx) {
    if let Some(p) = ctx.caller().player()
        && crate::active(ctx)
    {
        open_weapons(ctx, p);
    }
}

// ---------------------------------------------------------------------------
// Chat menu (players without the UI kit)
// ---------------------------------------------------------------------------

fn chat_menu(ctx: &Ctx, p: Player, primary: bool) {
    let s = settings(ctx);
    let pr = preset(ctx);
    if !pr.choice() {
        tell_random(ctx, p);
        return;
    }
    let pool = if primary { pr.primaries(&s) } else { pr.secondaries(&s) };
    if pool.is_empty() {
        if primary {
            chat_menu(ctx, p, false);
        }
        return;
    }
    let title = t(ctx, p, if primary { "ui_tab_primary" } else { "ui_tab_secondary" }, &[]);
    let mut menu = Menu::new(title);
    let mut items = vec![(t(ctx, p, "ui_random", &[]), RANDOM.to_string())];
    items.extend(pool.iter().map(|n| (weapon_title(ctx, p, n), n.clone())));
    for (label, name) in items {
        match menu.item(label, "dm_menu_pick", &(primary, name)) {
            Ok(m) => menu = m,
            Err(_) => return,
        }
    }
    let _ = menu.show(p);
}

fn tell_random(ctx: &Ctx, p: Player) {
    crate::tell(ctx, p, "ui_random_preset", &[]);
}

#[handler]
fn dm_menu_pick(ctx: &mut Ctx, data: (bool, String)) {
    let Some(p) = ctx.caller().player() else { return };
    if !crate::active(ctx) {
        return;
    }
    let (primary, name) = data;
    choose(ctx, p, primary, &name);
    let key = if crate::protected(p) { "weapon_set_now" } else { "weapon_set_next" };
    crate::tell(ctx, p, key, &[("weapon", &weapon_title(ctx, p, &name))]);
    if primary {
        chat_menu(ctx, p, false);
    }
}

// ---------------------------------------------------------------------------
// Info panel
// ---------------------------------------------------------------------------

fn info(ctx: &Ctx, p: Player) {
    let s = settings(ctx);
    if !s.info_panel || !kit(ctx, p) || !crate::active(ctx) {
        return;
    }
    let session = stats::Session::load(ctx, K_STATS);
    let me = session.get(stats::key(p)).cloned().unwrap_or_default();
    let pr = preset(ctx);
    let mut i = Info::new(t(ctx, p, "info_title", &[("preset", &preset_name(ctx, Some(p), pr))]))
        .accent(Accent::Red)
        .line(t(ctx, p, "info_mode", &[]), crate::mode_name(ctx, Some(p), crate::mode(ctx)))
        .line(t(ctx, p, "info_you", &[]), t(ctx, p, "info_kd", &[("rank", &session.rank(stats::key(p)).map(|r| r.to_string()).unwrap_or_else(|| "-".into())), ("kills", &me.kills.to_string()), ("deaths", &me.deaths.to_string()), ("hs", &me.hs_percent().to_string())]))
        .line(t(ctx, p, "info_streak", &[]), t(ctx, p, "info_streak_value", &[("streak", &me.streak.to_string()), ("best", &me.best_streak.to_string())]));
    if crate::protected(p) {
        i = i.line_tone(t(ctx, p, "info_protected", &[]), t(ctx, p, "info_protected_value", &[]), Some(Tone::Good));
    }
    let mine = stats::key(p);
    for (n, (k, st)) in session.top(s.info_top).into_iter().enumerate() {
        let tone = (k == mine).then_some(Tone::Info);
        i = i.line_tone(format!("{}. {}", n + 1, st.name), st.kills.to_string(), tone);
    }
    if let Some((left, total)) = crate::rotation_left(ctx) {
        let pct = left as f32 * 100.0 / total.max(1) as f32;
        let next = preset_name(ctx, Some(p), crate::upcoming(ctx));
        i = i.bar(pct, t(ctx, p, "info_next", &[("preset", &next), ("time", &rules::clock(left))]));
    }
    i.show(p);
}

/// Redraws one player's panel (and window, if open).
pub fn render(ctx: &Ctx, p: Player) {
    if p.is_bot() || !kit(ctx, p) {
        return;
    }
    info(ctx, p);
    draw_window(ctx, p, false);
}

pub fn render_all(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        render(ctx, p);
    }
}

/// Deathmatch started (or the map changed): draw everyone's panel.
pub fn start(ctx: &Ctx) {
    render_all(ctx);
}

/// Deathmatch ended: panels and windows away.
pub fn stop(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::clear_info(p);
        let mut v = view(p);
        if v.open {
            v.open = false;
            save_view(p, &v);
            ui::close(p);
        }
    }
}

// ---------------------------------------------------------------------------
// !menu
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    if !crate::active(ctx) {
        // A game mode, not while a match is being played.
        let state: Result<String> = ctx.call("match", "state", &());
        if state.as_deref().is_ok_and(|s| crate::MATCH_IN_PROGRESS.contains(&s)) {
            return Vec::new();
        }
        return vec![MenuEntry::action(t(ctx, p, "hub_dm", &[]), "dm").id("deathmatch").subtitle(t(ctx, p, "hub_dm_off", &[])).icon("deathmatch").mode().order(20)];
    }
    let pr = preset(ctx);
    let prefs = loadout::load_prefs(ctx, NS, p);
    let pic = if loadout::info(&prefs.primary).is_some() && pr != Preset::Pistols { prefs.primary.clone() } else if pr == Preset::Pistols { "deagle".to_string() } else { "ak47".to_string() };
    let mode = crate::mode_name(ctx, Some(p), crate::mode(ctx));
    vec![
        MenuEntry::new(t(ctx, p, "hub_weapons", &[]), act("dm_weapons_tile", &()))
            .id("weapons")
            .subtitle(preset_name(ctx, Some(p), pr))
            .weapon(&pic)
            .permission("deathmatch.use")
            .highlight(true)
            .order(20),
        MenuEntry::group(t(ctx, p, "hub_admin", &[]), "dm").id("admin").section("admin").subtitle(format!("{mode} · {}", preset_name(ctx, Some(p), pr))).icon("deathmatch").order(20),
        MenuEntry::group(t(ctx, p, "hub_spawns", &[]), "dmspawns").id("spawns").section("admin").subtitle(t(ctx, p, "hub_spawns_sub", &[])).icon("map_onmap").order(21),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_follow_the_preset() {
        assert_eq!(tab_for(Preset::Normal, true, WTab::Primary), WTab::Primary);
        assert_eq!(tab_for(Preset::Pistols, false, WTab::Primary), WTab::Secondary);
        assert_eq!(tab_for(Preset::Random, true, WTab::Secondary), WTab::Options);
        assert_eq!(tab_for(Preset::Normal, true, WTab::Options), WTab::Options);
    }

    #[test]
    fn category_chips() {
        let s = crate::config::Settings::default();
        assert_eq!(categories(&Preset::Normal.primaries(&s)), Category::PRIMARY.to_vec());
        assert_eq!(categories(&Preset::Rifles.primaries(&s)), vec![Category::Rifle]);
        assert!(categories(&[]).is_empty());
        // Every category fits on one page of tiles with the default lists.
        for c in Category::PRIMARY {
            assert!(loadout::in_category(&Preset::Normal.primaries(&s), c).len() <= TILES, "{c:?}");
        }
    }

    #[test]
    fn payloads_round_trip() {
        for a in [UiAct::Tab(WTab::Options), UiAct::Cat(Category::Smg), UiAct::Pick(true, "ak47".into()), UiAct::Page(1), UiAct::Auto, UiAct::Closed] {
            let bytes = rmp_serde::to_vec(&a).unwrap();
            assert_eq!(rmp_serde::from_slice::<UiAct>(&bytes).unwrap(), a);
        }
    }
}
