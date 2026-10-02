//! Practice on the csrs UI kit: a status strip (last throw, toggles, stopwatch),
//! pop-time toasts, and the practice window (lineup browser with filters, throw
//! history with rethrow, tool toggles that show their state, bots), opened with
//! `!pm` or from the Practice tab of `!menu`.
//!
//! Everything the window does is one of the plugin's actions (the same code the
//! console, chat, generated `!menu` pages and HTTP API run): its buttons run
//! them in place with [`run_here`] (so the window stays open and redraws), and
//! the two that need input or a confirmation (save / delete a lineup) start the
//! generated flow with `ui::run_action`.
//!
//! Stateless: each player's view (tab, page, filter) lives in their player data;
//! the HUD is redrawn from the game state on every click and once a second.

use std::collections::BTreeMap;

use csrs::action::Outcome;
use csrs::prelude::*;
use csrs::schema::MoveType_t;
use csrs::ui::{self, Accent, Cell, MenuEntry, Position, Row, Status, Toast, Tone, Window, act};

use crate::grenade::{GrenadeKind, kind_name};
use crate::nades::Lineup;
use crate::{extras, history, nades, tools, util};

/// Lineups/throws per page (the kit shows up to 10 rows).
pub const ROWS: usize = 10;
const K_VIEW: &str = "ui_view";
const K_TICK: &str = "ui_tick_timer";

const FILTERS: [(&str, Option<GrenadeKind>); 6] = [
    ("ui_filter_all", None),
    ("kind_smoke", Some(GrenadeKind::Smoke)),
    ("kind_flash", Some(GrenadeKind::Flash)),
    ("kind_he", Some(GrenadeKind::He)),
    ("kind_molotov", Some(GrenadeKind::Molotov)),
    ("kind_decoy", Some(GrenadeKind::Decoy)),
];
const TOGGLES: [&str; 8] = ["noclip", "god", "noflash", "impacts", "traj", "solid", "spawns", "timer"];
const TOOLS: [&str; 8] = ["clear", "break", "savepos", "loadpos", "bestspawn", "worstspawn", "ff", "rethrow"];
const BOTS: [&str; 5] = ["bot", "crouchbot", "boost", "crouchboost", "nobots"];
const MODE: [&str; 5] = ["ct", "t", "spec", "dryrun", "exitprac"];
/// Actions that move the player or change the mode: the window closes so they can play.
const CLOSING: [&str; 14] = ["loadpos", "bestspawn", "worstspawn", "bot", "crouchbot", "boost", "crouchboost", "ct", "t", "spec", "dryrun", "exitprac", "back", "loadnade"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    #[default]
    Nades,
    Throws,
    Tools,
    Bots,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Nades, Tab::Throws, Tab::Tools, Tab::Bots];

    fn key(self) -> &'static str {
        match self {
            Tab::Nades => "ui_tab_nades",
            Tab::Throws => "ui_tab_throws",
            Tab::Tools => "ui_tab_tools",
            Tab::Bots => "ui_tab_bots",
        }
    }

    fn parse(s: &str) -> Option<Tab> {
        Some(match s {
            "nades" => Tab::Nades,
            "throws" => Tab::Throws,
            "tools" => Tab::Tools,
            "bots" => Tab::Bots,
            _ => return None,
        })
    }
}

/// One player's window state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub open: bool,
    pub tab: Tab,
    pub page: usize,
    pub filter: Option<GrenadeKind>,
}

fn view(p: Player) -> View {
    p.data().get(K_VIEW).unwrap_or_default()
}

fn save_view(p: Player, v: &View) {
    let _ = p.data().set(K_VIEW, v);
}

/// What a click does (the payload of `practice_ui`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiAct {
    Tab(Tab),
    Filter(Option<GrenadeKind>),
    Page(usize),
    /// Run one of the plugin's actions with these arguments ([`run_here`]).
    Run(String, Vec<String>),
    Closed,
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Lineups shown for a filter, in list order.
pub fn filtered(all: &[Lineup], filter: Option<GrenadeKind>) -> Vec<&Lineup> {
    all.iter().filter(|l| filter.is_none_or(|k| l.grenade == Some(k))).collect()
}

/// Weapon picture for a grenade (incendiary for CT molotovs).
pub fn weapon(kind: Option<GrenadeKind>, item_index: u16, team: Team) -> Option<&'static str> {
    Some(match kind? {
        GrenadeKind::Smoke => "smokegrenade",
        GrenadeKind::Flash => "flashbang",
        GrenadeKind::He => "hegrenade",
        GrenadeKind::Decoy => "decoy",
        GrenadeKind::Molotov if item_index == 48 || (item_index == 0 && team == Team::CounterTerrorist) => "incgrenade",
        GrenadeKind::Molotov => "molotov",
    })
}

/// "12s", "3m 05s", "1h 02m".
pub fn ago(secs: f32) -> String {
    let s = secs.max(0.0) as u64;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Throw number (1 = oldest) shown in row `row` of a history with `len` throws (newest first).
pub fn throw_number(len: usize, row: usize) -> Option<usize> {
    len.checked_sub(row).filter(|n| *n >= 1)
}

/// The action a toggle cell runs, given whether it is on.
pub fn toggle_action(key: &str, on: bool) -> String {
    match key {
        "spawns" if on => "hidespawns".into(),
        "spawns" => "showspawns".into(),
        k => k.into(),
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn t(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(Some(p), key, args)
}

fn click(a: UiAct) -> ui::Action {
    act("practice_ui", &a)
}

/// A click that runs action `name` in place.
fn run(name: &str, args: &[&str]) -> ui::Action {
    click(UiAct::Run(name.to_string(), args.iter().map(|a| a.to_string()).collect()))
}

/// An action's title in the player's language (`action.<name>` in lang/).
fn title(ctx: &Ctx, p: Player, name: &str) -> String {
    t(ctx, p, &format!("action.{name}"), &[])
}

fn shown(ctx: &Ctx) -> bool {
    util::config(ctx).ui_enabled && util::active(ctx) && !util::dryrun(ctx)
}

/// Redraws one player's status strip and (if open) window.
pub fn render(ctx: &Ctx, p: Player) {
    if !ui::enabled(p) {
        return;
    }
    draw(ctx, p, false);
}

/// Draws the HUD; `opening` shows the window even if it isn't on screen yet.
fn draw(ctx: &Ctx, p: Player, opening: bool) {
    let mut v = view(p);
    if !shown(ctx) {
        ui::clear_status(p);
        if v.open {
            v.open = false;
            save_view(p, &v);
            ui::close(p);
        }
        return;
    }
    let h = history::history(ctx, p);
    match status(ctx, p).filter(|_| util::config(ctx).ui_status) {
        Some(s) => {
            s.show(p);
        }
        None => {
            ui::clear_status(p);
        }
    }
    if !v.open {
        return;
    }
    if !opening && !ui::is_open(p) {
        // Another window (the hub, a generated form) took its place: don't draw over it.
        v.open = false;
        save_view(p, &v);
        return;
    }
    let w = window(ctx, p, &mut v, &h);
    save_view(p, &v);
    w.show(p);
}

/// Opens the window on `tab` (or the last one).
fn open(ctx: &Ctx, p: Player, tab: Option<Tab>) {
    // First: starting the redraw timer redraws everyone (which drops windows not on screen).
    start(ctx);
    let mut v = view(p);
    v.open = true;
    if let Some(tab) = tab {
        v.tab = tab;
        v.page = 0;
    }
    save_view(p, &v);
    draw(ctx, p, true);
}

/// The strip at the top of the screen. It only exists while it has something
/// to tell that is easy to forget or needed at a glance: a toggle that is on
/// (noclip, god mode, no flash) or a running stopwatch. Otherwise there is none.
fn status(ctx: &Ctx, p: Player) -> Option<Status> {
    let flags: Vec<String> = ["noclip", "god", "noflash"].iter().filter(|k| toggle_on(ctx, p, k)).map(|k| title(ctx, p, k)).collect();
    let watch = stopwatch(ctx, p).unwrap_or_default();
    if flags.is_empty() && watch.is_empty() {
        return None;
    }
    Some(Status::new().accent(Accent::Teal).segment(flags.join(" · "), Some(Tone::Warn)).segment(watch, Some(Tone::Info)))
}

fn window(ctx: &Ctx, p: Player, v: &mut View, h: &history::History) -> Window {
    let map = ctx.map_name();
    let lineups = nades::load_all(ctx, &map);
    let mut w = Window::new(t(ctx, p, "ui_title", &[]))
        .subtitle(t(ctx, p, "ui_subtitle", &[("map", &map), ("lineups", &lineups.len().to_string()), ("throws", &h.throws.len().to_string())]))
        .accent(Accent::Teal)
        .position(Position::Right)
        .on_close(click(UiAct::Closed));
    for tab in Tab::ALL {
        w = w.tab(t(ctx, p, tab.key(), &[]), tab == v.tab, click(UiAct::Tab(tab)));
    }
    match v.tab {
        Tab::Nades => nades_page(ctx, p, w, v, &lineups),
        Tab::Throws => throws_page(ctx, p, w, h),
        Tab::Tools => {
            let toggles = |keys: &[&str]| -> Vec<Cell> {
                keys.iter()
                    .map(|k| {
                        let on = toggle_on(ctx, p, k);
                        let label = if *k == "spawns" { t(ctx, p, "ui_l_spawns", &[]) } else { title(ctx, p, k) };
                        Cell::new(label).active(on).on_click(run(&toggle_action(k, on), &[]))
                    })
                    .collect()
            };
            w.grid(t(ctx, p, "ui_toggles", &[]), toggles(&TOGGLES[..4]))
                .grid("", toggles(&TOGGLES[4..]))
                .grid(t(ctx, p, "ui_actions", &[]), cells(ctx, p, &TOOLS[..4]))
                .grid("", cells(ctx, p, &TOOLS[4..]))
        }
        Tab::Bots => w
            .grid(t(ctx, p, "ui_bots", &[]), cells(ctx, p, &BOTS[..3]))
            .grid("", cells(ctx, p, &BOTS[3..]))
            .grid(t(ctx, p, "ui_mode", &[]), cells(ctx, p, &MODE[..3]))
            .grid("", cells(ctx, p, &MODE[3..])),
    }
}

/// Cells running the actions of the same names, labelled with their titles.
fn cells(ctx: &Ctx, p: Player, keys: &[&str]) -> Vec<Cell> {
    keys.iter()
        .map(|k| {
            let c = Cell::new(title(ctx, p, k)).on_click(run(k, &[]));
            if *k == "exitprac" || *k == "nobots" { c.danger() } else { c }
        })
        .collect()
}

fn nades_page(ctx: &Ctx, p: Player, mut w: Window, v: &mut View, all: &[Lineup]) -> Window {
    for (key, kind) in FILTERS {
        w = w.chip(t(ctx, p, key, &[]), kind == v.filter, click(UiAct::Filter(kind)));
    }
    let list = filtered(all, v.filter);
    let (rows, page, pages) = ui::page(&list, v.page, ROWS);
    v.page = page;
    let team = p.team();
    for l in rows {
        let desc = if l.description.is_empty() { kind_name(ctx, Some(p), l.grenade) } else { l.description.clone() };
        let mut meta = Vec::new();
        if l.crouch {
            meta.push(t(ctx, p, "ui_crouch", &[]));
        }
        if !l.author.is_empty() {
            meta.push(l.author.clone());
        }
        let mut row = Row::new(&l.name).subtitle(desc).meta(meta.join(" · ")).on_click(run("loadnade", &[&l.name]));
        if let Some(wpn) = weapon(l.grenade, 0, team) {
            row = row.weapon(wpn);
        }
        if nades::may_delete(Some(p), l) {
            // Confirmed on the generated page, like everywhere else.
            row = row.danger_button(t(ctx, p, "ui_l_delete", &[]), ui::run_action("delnade", &[&l.name]));
        }
        w = w.row(row);
    }
    if list.is_empty() {
        w = w.text(t(ctx, p, if all.is_empty() { "ui_no_lineups" } else { "ui_no_lineups_filter" }, &[]));
    }
    // Asks for the name (and notes) on the generated page.
    w = w.grid("", [Cell::new(title(ctx, p, "savenade")).on_click(ui::run_action("savenade", &[]))]);
    let prev = (page > 0).then(|| click(UiAct::Page(page - 1)));
    let next = (page + 1 < pages).then(|| click(UiAct::Page(page + 1)));
    w.pager(format!("{} / {pages}", page + 1), prev, next).footer(t(ctx, p, "ui_nades_hint", &[]))
}

fn throws_page(ctx: &Ctx, p: Player, mut w: Window, h: &history::History) -> Window {
    let now = ctx.curtime();
    let team = p.team();
    for i in 0..ROWS {
        let Some(n) = throw_number(h.throws.len(), i) else { break };
        let th = &h.throws[n - 1];
        let mut meta = t(ctx, p, "ui_ago", &[("ago", &ago(now - th.at))]);
        if th.delay > 0.0 {
            meta = format!("{meta} · {}", t(ctx, p, "ui_delay", &[("secs", &format!("{:.1}", th.delay))]));
        }
        let mut row = Row::new(format!("#{n} {}", kind_name(ctx, Some(p), th.kind)))
            .subtitle(meta)
            .active(h.cursor == Some(n - 1))
            .button(t(ctx, p, "ui_l_goto", &[]), run("back", &[&n.to_string()]))
            .primary_button(title(ctx, p, "rethrow"), run("throwindex", &[&n.to_string()]));
        if let Some(wpn) = weapon(th.kind, th.projectile.map(|pr| pr.item_index).unwrap_or(0), team) {
            row = row.weapon(wpn);
        }
        w = w.row(row);
    }
    if h.throws.is_empty() {
        w = w.text(t(ctx, p, "ui_no_throws", &[]));
    }
    let nav = ["back", "last", "forward"].map(|k| Cell::new(t(ctx, p, &format!("ui_l_{k}"), &[])).on_click(run(k, &[])));
    w.grid("", nav).footer(t(ctx, p, "ui_throws_hint", &[]))
}

fn flag(p: Player, key: &str) -> bool {
    p.data().get::<bool>(key).unwrap_or(false)
}

fn stopwatch(ctx: &Ctx, p: Player) -> Option<String> {
    let all: BTreeMap<i32, tools::Stopwatch> = ctx.kv().get(tools::K_WATCHES).unwrap_or_default();
    all.get(&p.slot).map(tools::elapsed)
}

fn toggle_on(ctx: &Ctx, p: Player, key: &str) -> bool {
    match key {
        "noclip" => util::live_pawn(p).is_some_and(|pawn| pawn.move_type() == MoveType_t::MOVETYPE_NOCLIP),
        "god" => flag(p, tools::K_GOD),
        "noflash" => flag(p, extras::K_NOFLASH),
        "impacts" => ctx.convar_as::<i32>("sv_showimpacts").unwrap_or(0) != 0,
        "traj" => ctx.convar_as::<i32>("sv_grenade_trajectory_prac_pipreview").unwrap_or(0) != 0,
        "solid" => ctx.convar_as::<i32>("mp_solid_teammates").unwrap_or(1) == 2,
        "spawns" => !ctx.kv().get::<Vec<u32>>(tools::K_BEAMS).unwrap_or_default().is_empty(),
        "timer" => stopwatch(ctx, p).is_some(),
        _ => false,
    }
}

/// Redraws every human player.
pub fn render_all(ctx: &Ctx) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        render(ctx, p);
    }
}

/// True if the player gets toasts (kit on) instead of chat notices.
pub fn toasts(ctx: &Ctx, p: Player) -> bool {
    util::config(ctx).ui_enabled && ui::enabled(p)
}

/// A practice notice as a toast.
pub fn toast(title: &str, text: &str, p: Player) {
    Toast::new(title).text(text).tone(Tone::Info).show(p);
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

/// Starts the once-a-second redraw (practice start, plugin load while active).
pub fn start(ctx: &Ctx) {
    if !util::config(ctx).ui_enabled || ctx.kv().get::<TimerId>(K_TICK).is_some() {
        return;
    }
    if let Ok(id) = ctx.schedule_every(Duration::from_secs(1), "ui_tick", &()) {
        let _ = ctx.kv().set(K_TICK, &id);
    }
    render_all(ctx);
}

/// Hides everything and stops the redraw (practice end).
pub fn stop(ctx: &Ctx) {
    if let Some(id) = ctx.kv().get::<TimerId>(K_TICK) {
        ctx.cancel(id);
        ctx.kv().remove(K_TICK);
    }
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::clear_status(p);
        ui::close(p);
        let mut v = view(p);
        v.open = false;
        save_view(p, &v);
    }
}

#[handler]
fn ui_tick(ctx: &mut Ctx) {
    if !util::active(ctx) {
        stop(ctx);
        return;
    }
    render_all(ctx);
}

#[handler]
fn ui_refresh(ctx: &mut Ctx, slot: i32) {
    render(ctx, Player::from_slot(slot));
}

#[on_player_connect]
fn ui_player_connect(ctx: &mut Ctx, p: Player) -> Result<()> {
    p.data().set(K_VIEW, &View::default())?;
    // The client may apply the layout after its first state arrives: draw again shortly.
    ctx.schedule_in(Duration::from_secs(2), "ui_refresh", &p.slot)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// Runs one of this plugin's actions as `p`, the way every surface runs it (the
/// same argument parsing, permission node and function), but in place: the
/// generated flow (`ui::run_action`) would show its result by going back to the
/// hub, which would close this window.
pub fn run_here(ctx: &mut Ctx, p: Player, name: &str, args: &[String]) -> Outcome {
    // Same parsing, defaults and permission check as every other surface.
    let _ = p;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    csrs::action::run_action(ctx, name, &args)
}

/// Open or close the practice window: lineups, throw history, tools and bots.
#[action(group = "mode", permission = "practice.use", image = "i-menu", order = 9, player_only, aliases = "pm",
         hidden = "ui,api", title = "Practice window")]
fn pracmenu(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    if !toasts(ctx, p) {
        // No kit for this player: the chat lineup menu is the next best thing.
        nades::open_menu(ctx, p)?;
        return Ok(String::new());
    }
    let v = view(p);
    if v.open && ui::is_open(p) {
        save_view(p, &View { open: false, ..v });
        ui::close(p);
    } else {
        open(ctx, p, None);
    }
    Ok(String::new())
}

// ---------------------------------------------------------------------------
// !menu: one tile. Practice has one home, its own window; the tile opens it
// (or starts practice mode when it is off). Everything else is a command.
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let title = t(ctx, p, "ui_hub_practice", &[]);
    if !util::active(ctx) {
        // A game mode, for whoever may start it (the `prac` action's permission);
        // not while a match is being played. Lit for someone alone on the server.
        let state: Result<String> = ctx.call("match", "state", &());
        if state.as_deref().is_ok_and(|s| crate::MATCH_IN_PROGRESS.contains(&s)) {
            return Vec::new();
        }
        let alone = ctx.players().filter(|q| !q.is_bot()).count() == 1;
        return vec![
            MenuEntry::action(title, "prac").id("practice").subtitle(t(ctx, p, "ui_hub_practice_off", &[])).weapon("smokegrenade").mode().highlight(alone).order(10),
        ];
    }
    if util::dryrun(ctx) || !util::config(ctx).ui_enabled {
        return Vec::new();
    }
    // Drawn every time the menu opens: no counting lineups from disk here.
    vec![
        MenuEntry::new(title, act("practice_window", &()))
            .id("practice")
            .subtitle(t(ctx, p, "ui_hub_practice_on", &[]))
            .weapon("smokegrenade")
            .permission("practice.use")
            .highlight(true)
            .order(10),
    ]
}

/// The hub tile: the window where the player left it (in the hub's frame, with a back arrow).
#[handler]
fn practice_window(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    if util::active(ctx) {
        open(ctx, p, None);
    }
}

/// Console-only test hook: draws the HUD for any slot (bots and empty slots included),
/// so the drawing code can be exercised without a client: `cr_pracui_debug 3 tools`.
/// (A plain command: actions can't be console-only yet.)
#[command("pracui_debug", permission = "practice.toggle", who = "console", usage = "<slot> [nades|throws|tools|bots] [closed]", min_args = 1)]
fn cmd_ui_debug(ctx: &mut Ctx, args: Args) -> CmdResult {
    let slot: i32 = args.parse(0, "slot")?;
    let p = Player::from_slot(slot);
    let mut v = view(p);
    if let Some(t) = args.get(1).and_then(Tab::parse) {
        v.tab = t;
    }
    v.open = args.get(2) != Some("closed");
    save_view(p, &v);
    if !v.open {
        ui::close(p);
    }
    draw(ctx, p, true);
    ctx.reply(format!("drew slot {slot}: {v:?}"));
    Ok(())
}

#[handler]
fn practice_ui(ctx: &mut Ctx, a: UiAct) -> Result<()> {
    let Some(p) = ctx.caller().player() else { return Ok(()) };
    let mut v = view(p);
    if !util::active(ctx) {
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
        UiAct::Filter(f) => {
            v.filter = f;
            v.page = 0;
        }
        UiAct::Page(n) => v.page = n,
        UiAct::Run(name, args) => {
            let out = run_here(ctx, p, &name, &args);
            if !out.message().is_empty() {
                let tone = if out.is_ok() { Tone::Good } else { Tone::Bad };
                Toast::new(title(ctx, p, &name)).text(colors::strip(out.message())).tone(tone).show(p);
            }
            if out.is_ok() && CLOSING.contains(&name.as_str()) {
                v.open = false;
            }
            // The action may have changed the view (e.g. !exitprac closed it).
            v = View { open: v.open && view(p).open, ..v };
        }
    }
    save_view(p, &v);
    if !v.open {
        ui::close(p);
    }
    render(ctx, p);
    // Some effects show up a frame later (team changes, entities): redraw again then.
    ctx.schedule_in(Duration::from_millis(200), "ui_refresh", &p.slot)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throw_rows() {
        assert_eq!(throw_number(3, 0), Some(3));
        assert_eq!(throw_number(3, 2), Some(1));
        assert_eq!(throw_number(3, 3), None);
        assert_eq!(throw_number(0, 0), None);
    }

    #[test]
    fn pictures_and_times() {
        assert_eq!(weapon(Some(GrenadeKind::Molotov), 48, Team::Terrorist), Some("incgrenade"));
        assert_eq!(weapon(Some(GrenadeKind::Molotov), 46, Team::CounterTerrorist), Some("molotov"));
        assert_eq!(weapon(Some(GrenadeKind::Molotov), 0, Team::CounterTerrorist), Some("incgrenade"));
        assert_eq!(weapon(Some(GrenadeKind::Smoke), 0, Team::Terrorist), Some("smokegrenade"));
        assert_eq!(weapon(None, 0, Team::Terrorist), None);
        assert_eq!(ago(4.9), "4s");
        assert_eq!(ago(125.0), "2m 05s");
        assert_eq!(ago(3720.0), "1h 02m");
    }

    #[test]
    fn toggles() {
        assert_eq!(toggle_action("spawns", true), "hidespawns");
        assert_eq!(toggle_action("spawns", false), "showspawns");
        assert_eq!(toggle_action("noclip", true), "noclip");
    }

    #[test]
    fn payloads_round_trip() {
        for a in [UiAct::Tab(Tab::Tools), UiAct::Filter(Some(GrenadeKind::He)), UiAct::Run("loadnade".into(), vec!["mid smoke".into()]), UiAct::Closed] {
            let bytes = rmp_serde::to_vec(&a).unwrap();
            assert_eq!(rmp_serde::from_slice::<UiAct>(&bytes).unwrap(), a);
        }
        let bytes = rmp_serde::to_vec(&Tab::Bots).unwrap();
        assert_eq!(rmp_serde::from_slice::<Tab>(&bytes).unwrap(), Tab::Bots);
    }

    /// Every button of the window runs an action that exists.
    #[test]
    fn window_buttons_are_actions() {
        let names: Vec<&str> = csrs::__private::ACTIONS.iter().map(|r| r.name).collect();
        let toggles = TOGGLES.iter().flat_map(|k| [toggle_action(k, true), toggle_action(k, false)]);
        let fixed = [&TOOLS[..], &BOTS[..], &MODE[..], &["back", "last", "forward", "loadnade", "delnade", "savenade", "throwindex"][..]].concat();
        for a in toggles.chain(fixed.iter().map(|s| s.to_string())) {
            assert!(names.contains(&a.as_str()), "no action {a}");
        }
        for a in CLOSING {
            assert!(names.contains(&a), "no action {a}");
        }
    }
}
