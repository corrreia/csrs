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
//! Stateless: each player's view (tab, page, filter) is in their [`PracticeScreen`];
//! the HUD is redrawn from the game state on every click and once a second.

use csrs::action::Outcome;
use csrs::grenades::GrenadeKind;
use csrs::modes;
use csrs::prelude::*;
use csrs::ui::{self, Accent, Cell, MenuEntry, Position, Row, Status, Toast, Tone, Window, act};

use crate::nades::Lineup;
use crate::util::kind_name;
use crate::{extras, history, nades, tools, util};

/// Lineups/throws per page (the kit shows up to 10 rows).
pub const ROWS: usize = 10;
const K_TICK: &str = "redraw_timer";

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
}

/// The practice window. A dry run is played without it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PracticeScreen {
    pub tab: Tab,
    pub page: usize,
    pub filter: Option<GrenadeKind>,
}

/// What a click in the window does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Click {
    Tab(Tab),
    Filter(Option<GrenadeKind>),
    Page(usize),
    /// Run one of the plugin's actions with these arguments ([`run_here`]).
    Run(String, Vec<String>),
}

#[screen(permission = "practice.use", when = "shown")]
impl Screen for PracticeScreen {
    type Click = Click;

    fn draw(&mut self, ctx: &Ctx, p: Player) -> Window {
        window(ctx, p, self, &history::history(ctx, p))
    }

    fn click(&mut self, ctx: &mut Ctx, p: Player, a: Click) -> Next {
        match a {
            Click::Tab(tab) => {
                self.tab = tab;
                self.page = 0;
            }
            Click::Filter(f) => {
                self.filter = f;
                self.page = 0;
            }
            Click::Page(n) => self.page = n,
            Click::Run(name, args) => {
                let out = run_here(ctx, &name, &args);
                if !out.message().is_empty() {
                    let tone = if out.is_ok() { Tone::Good } else { Tone::Bad };
                    Toast::new(csrs::action::title(ctx, p, &name)).text(colors::strip(out.message())).tone(tone).show(p);
                }
                render(ctx, p);
                // Some effects show up a frame later (team changes, entities): redraw again then.
                if let Err(e) = ctx.schedule_in(Duration::from_millis(200), "redraw_player", &p.slot) {
                    warn!("practice: redrawing the window: {}", e.message());
                }
                if out.is_ok() && CLOSING.contains(&name.as_str()) {
                    return Next::Close;
                }
            }
        }
        Next::Redraw
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Lineups shown for a filter, in list order.
pub fn filtered(all: &[Lineup], filter: Option<GrenadeKind>) -> Vec<&Lineup> {
    all.iter().filter(|l| filter.is_none_or(|k| l.grenade == Some(k))).collect()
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

/// A click that runs action `name` in place.
fn run(name: &str, args: &[&str]) -> ui::Action {
    PracticeScreen::act(Click::Run(name.to_string(), args.iter().map(|a| a.to_string()).collect()))
}

fn shown(ctx: &Ctx) -> bool {
    util::config(ctx).ui_enabled && modes::is_on(ctx) && !util::dryrun(ctx)
}

/// Redraws one player's status strip and (if open) window.
pub fn render(ctx: &Ctx, p: Player) {
    if !ui::enabled(p) {
        return;
    }
    match status(ctx, p).filter(|_| shown(ctx) && util::config(ctx).ui_status) {
        Some(s) => s.show(p),
        None => ui::clear_status(p),
    };
    PracticeScreen::redraw(ctx, p);
}

/// Opens the window where the player left it.
fn open(ctx: &Ctx, p: Player) {
    // The redraw timer isn't running if the window was switched on in the settings after the mode started.
    start(ctx);
    PracticeScreen::open(ctx, p);
}

/// The strip at the top of the screen. It only exists while it has something
/// to tell that is easy to forget or needed at a glance: a toggle that is on
/// (noclip, god mode, no flash) or a running stopwatch. Otherwise there is none.
fn status(ctx: &Ctx, p: Player) -> Option<Status> {
    let flags: Vec<String> = ["noclip", "god", "noflash"].iter().filter(|k| toggle_on(ctx, p, k)).map(|k| csrs::action::title(ctx, p, k)).collect();
    let watch = tools::stopwatch(ctx, p).unwrap_or_default();
    if flags.is_empty() && watch.is_empty() {
        return None;
    }
    Some(Status::new().accent(Accent::Teal).segment(flags.join(" · "), Some(Tone::Warn)).segment(watch, Some(Tone::Info)))
}

fn window(ctx: &Ctx, p: Player, v: &mut PracticeScreen, h: &history::History) -> Window {
    let map = ctx.map_name();
    let lineups = nades::load_all(ctx, &map);
    let mut w = Window::new(ctx.t(Some(p), "ui_title", &[]))
        .subtitle(ctx.t(Some(p), "ui_subtitle", &[("map", &map), ("lineups", &lineups.len().to_string()), ("throws", &h.throws.len().to_string())]))
        .accent(Accent::Teal)
        .position(Position::Right);
    for tab in Tab::ALL {
        w = w.tab(ctx.t(Some(p), tab.key(), &[]), tab == v.tab, PracticeScreen::act(Click::Tab(tab)));
    }
    match v.tab {
        Tab::Nades => nades_page(ctx, p, w, v, &lineups),
        Tab::Throws => throws_page(ctx, p, w, h),
        Tab::Tools => {
            let toggles = |keys: &[&str]| -> Vec<Cell> {
                keys.iter()
                    .map(|k| {
                        let on = toggle_on(ctx, p, k);
                        let label = if *k == "spawns" { ctx.t(Some(p), "ui_l_spawns", &[]) } else { csrs::action::title(ctx, p, k) };
                        Cell::new(label).active(on).on_click(run(&toggle_action(k, on), &[]))
                    })
                    .collect()
            };
            w.grid(ctx.t(Some(p), "ui_toggles", &[]), toggles(&TOGGLES[..4]))
                .grid("", toggles(&TOGGLES[4..]))
                .grid(ctx.t(Some(p), "ui_actions", &[]), cells(ctx, p, &TOOLS[..4]))
                .grid("", cells(ctx, p, &TOOLS[4..]))
        }
        Tab::Bots => w
            .grid(ctx.t(Some(p), "ui_bots", &[]), cells(ctx, p, &BOTS[..3]))
            .grid("", cells(ctx, p, &BOTS[3..]))
            .grid(ctx.t(Some(p), "ui_mode", &[]), cells(ctx, p, &MODE[..3]))
            .grid("", cells(ctx, p, &MODE[3..])),
    }
}

/// Cells running the actions of the same names, labelled with their titles.
fn cells(ctx: &Ctx, p: Player, keys: &[&str]) -> Vec<Cell> {
    keys.iter()
        .map(|k| {
            let c = Cell::new(csrs::action::title(ctx, p, k)).on_click(run(k, &[]));
            if *k == "exitprac" || *k == "nobots" { c.danger() } else { c }
        })
        .collect()
}

fn nades_page(ctx: &Ctx, p: Player, mut w: Window, v: &mut PracticeScreen, all: &[Lineup]) -> Window {
    for (key, kind) in FILTERS {
        w = w.chip(ctx.t(Some(p), key, &[]), kind == v.filter, PracticeScreen::act(Click::Filter(kind)));
    }
    let list = filtered(all, v.filter);
    let (rows, page, pages) = ui::page(&list, v.page, ROWS);
    v.page = page;
    let team = p.team();
    for l in rows {
        let desc = if l.description.is_empty() { kind_name(ctx, Some(p), l.grenade) } else { l.description.clone() };
        let mut meta = Vec::new();
        if l.crouch {
            meta.push(ctx.t(Some(p), "ui_crouch", &[]));
        }
        if !l.author.is_empty() {
            meta.push(l.author.clone());
        }
        let mut row = Row::new(&l.name).subtitle(desc).meta(meta.join(" · ")).on_click(run("loadnade", &[&l.name]));
        if let Some(wpn) = l.grenade.map(|k| k.item_name(team)) {
            row = row.weapon(wpn);
        }
        if nades::may_delete(Some(p), l) {
            // Confirmed on the generated page, like everywhere else.
            row = row.danger_button(ctx.t(Some(p), "ui_l_delete", &[]), ui::run_action("delnade", &[&l.name]));
        }
        w = w.row(row);
    }
    if list.is_empty() {
        w = w.text(ctx.t(Some(p), if all.is_empty() { "ui_no_lineups" } else { "ui_no_lineups_filter" }, &[]));
    }
    // Asks for the name (and notes) on the generated page.
    w = w.grid("", [Cell::new(csrs::action::title(ctx, p, "savenade")).on_click(ui::run_action("savenade", &[]))]);
    let to = |n: usize| PracticeScreen::act(Click::Page(n));
    w.pager(format!("{} / {pages}", page + 1), (page > 0).then(|| to(page - 1)), (page + 1 < pages).then(|| to(page + 1))).footer(ctx.t(Some(p), "ui_nades_hint", &[]))
}

fn throws_page(ctx: &Ctx, p: Player, mut w: Window, h: &history::History) -> Window {
    let now = ctx.curtime();
    let team = p.team();
    for i in 0..ROWS {
        let Some(n) = throw_number(h.throws.len(), i) else { break };
        let th = &h.throws[n - 1];
        let mut meta = ctx.t(Some(p), "ui_ago", &[("ago", &ago(now - th.at))]);
        if th.delay > 0.0 {
            meta = format!("{meta} · {}", ctx.t(Some(p), "ui_delay", &[("secs", &format!("{:.1}", th.delay))]));
        }
        let mut row = Row::new(format!("#{n} {}", kind_name(ctx, Some(p), th.kind)))
            .subtitle(meta)
            .active(h.cursor == Some(n - 1))
            .button(ctx.t(Some(p), "ui_l_goto", &[]), run("back", &[&n.to_string()]))
            .primary_button(csrs::action::title(ctx, p, "rethrow"), run("throwindex", &[&n.to_string()]));
        if let Some(wpn) = th.kind.map(|k| k.item_name_of(th.projectile.map_or(0, |pr| pr.item_def), team)) {
            row = row.weapon(wpn);
        }
        w = w.row(row);
    }
    if h.throws.is_empty() {
        w = w.text(ctx.t(Some(p), "ui_no_throws", &[]));
    }
    let nav = ["back", "last", "forward"].map(|k| Cell::new(ctx.t(Some(p), &format!("ui_l_{k}"), &[])).on_click(run(k, &[])));
    w.grid("", nav).footer(ctx.t(Some(p), "ui_throws_hint", &[]))
}

fn toggle_on(ctx: &Ctx, p: Player, key: &str) -> bool {
    match key {
        "noclip" => tools::noclip_on(p),
        "god" => tools::god_on(p),
        "noflash" => extras::noflash_on(p),
        "impacts" => extras::impacts_on(ctx),
        "traj" => extras::trajectory_on(ctx),
        "solid" => extras::ghosts_on(ctx),
        "spawns" => tools::spawns_shown(ctx),
        "timer" => tools::stopwatch(ctx, p).is_some(),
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
    if !util::config(ctx).ui_enabled {
        return;
    }
    if let Err(e) = ctx.ensure_timer(K_TICK, || ctx.schedule_every(Duration::from_secs(1), "redraw_tick", &())) {
        warn!("practice: the window and strip won't refresh: {}", e.message());
    }
    render_all(ctx);
}

/// Hides everything and stops the redraw (practice end).
pub fn stop(ctx: &Ctx) {
    ctx.cancel_kept_timer(K_TICK);
    for p in ctx.players().filter(|p| !p.is_bot()) {
        ui::clear_status(p);
    }
    PracticeScreen::close_all(ctx);
}

#[handler]
fn redraw_tick(ctx: &mut Ctx) {
    if !modes::is_on(ctx) {
        stop(ctx);
        return;
    }
    render_all(ctx);
}

#[handler]
fn redraw_player(ctx: &mut Ctx, slot: i32) {
    render(ctx, Player::from_slot(slot));
}

#[on_player_connect]
fn ui_player_connect(ctx: &mut Ctx, p: Player) -> Result<()> {
    // The client may apply the layout after its first state arrives: draw again shortly.
    ctx.schedule_in(Duration::from_secs(2), "redraw_player", &p.slot)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

/// Runs one of this plugin's actions as `p`, the way every surface runs it (the
/// same argument parsing, permission node and function), but in place: the
/// generated flow (`ui::run_action`) would show its result by going back to the
/// hub, which would close this window.
pub fn run_here(ctx: &mut Ctx, name: &str, args: &[String]) -> Outcome {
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
    if PracticeScreen::is_open(p) {
        PracticeScreen::close(p);
    } else {
        open(ctx, p);
    }
    Ok(String::new())
}

// ---------------------------------------------------------------------------
// !menu: one tile. Practice has one home, its own window; the tile opens it
// (or starts practice mode when it is off). Everything else is a command.
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let title = ctx.t(Some(p), "ui_hub_practice", &[]);
    if !modes::is_on(ctx) {
        // A game mode, for whoever may start it (the `prac` action's permission).
        // Lit for someone alone on the server.
        let alone = ctx.players().filter(|q| !q.is_bot()).count() == 1;
        return vec![
            MenuEntry::action(title, "prac").id("practice").subtitle(ctx.t(Some(p), "ui_hub_practice_off", &[])).weapon("smokegrenade").mode().highlight(alone).order(10),
        ];
    }
    if util::dryrun(ctx) || !util::config(ctx).ui_enabled {
        return Vec::new();
    }
    // Drawn every time the menu opens: no counting lineups from disk here.
    vec![
        MenuEntry::new(title, act("open_window", &()))
            .id("practice")
            .subtitle(ctx.t(Some(p), "ui_hub_practice_on", &[]))
            .weapon("smokegrenade")
            .permission("practice.use")
            .highlight(true)
            .order(10),
    ]
}

/// The hub tile: the window where the player left it (in the hub's frame, with a back arrow).
#[handler]
fn open_window(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    if modes::is_on(ctx) {
        open(ctx, p);
    }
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
    fn times() {
        assert_eq!(ago(4.9), "4s");
        assert_eq!(ago(125.0), "2m 05s");
        assert_eq!(ago(3720.0), "1h 02m");
    }

    /// Every button of the window runs an action that exists.
    #[test]
    fn window_buttons_are_actions() {
        let t = csrs::testing::TestServer::start();
        let exists = |a: &str| t.run(|ctx| csrs::action::spec(ctx, a).is_some());
        let toggles = TOGGLES.iter().flat_map(|k| [toggle_action(k, true), toggle_action(k, false)]);
        let fixed = [&TOOLS[..], &BOTS[..], &MODE[..], &["back", "last", "forward", "loadnade", "delnade", "savenade", "throwindex"][..]].concat();
        for a in toggles.chain(fixed.iter().map(|s| s.to_string())) {
            assert!(exists(&a), "no action {a}");
        }
        for a in CLOSING {
            assert!(exists(a), "no action {a}");
        }
    }

    #[test]
    fn the_window_works() {
        let t = csrs::testing::TestServer::start();
        let ana = t.player_with_ui("Ana");
        t.op(ana);
        assert!(t.action(ana, "prac", &[]).ok);
        t.chat(ana, "!pracmenu");
        for (tab, shows) in [("Throws", "Last"), ("Tools", "Spawns"), ("Bots / Mode", "Boost"), ("Lineups", "All")] {
            t.window(ana).click(tab);
            assert!(t.window(ana).active(tab) && t.window(ana).has(shows), "{tab}: {:?}", t.window(ana).labels());
        }
        t.window(ana).click("Smoke");
        assert!(t.window(ana).active("Smoke") && !t.window(ana).active("All"));
        t.chat(ana, "!pracmenu");
        assert!(!t.window_open(ana), "the command closes it");
        t.chat(ana, "!pracmenu");
        assert!(t.window(ana).active("Smoke"), "it opens where they left it");
        t.window(ana).click("Save lineup");
        assert_eq!(t.opened_form(ana).map(|f| f.0).as_deref(), Some("savenade"));
        assert!(!t.window_open(ana), "the form took its place");
        t.advance(1.5);
        assert!(!t.window_open(ana), "the redraw timer doesn't draw over it");
    }

    #[test]
    fn a_toggle_draws_once_and_shows_in_the_strip() {
        let t = csrs::testing::TestServer::start();
        let ana = t.player_with_ui("Ana");
        t.op(ana);
        assert!(t.action(ana, "prac", &[]).ok);
        t.chat(ana, "!pracmenu");
        t.window(ana).click("Tools");
        assert!(t.status(ana).is_none());
        let title = t.run(|ctx| csrs::action::title(ctx, ana, "noflash"));
        let drawn = t.windows_drawn(ana);
        t.window(ana).click(&title);
        assert_eq!(t.windows_drawn(ana), drawn + 1);
        assert!(t.window(ana).active(&title));
        assert!(t.status(ana).is_some_and(|s| s.segments[0].text.contains(&title)));
        assert!(t.action(ana, "exitprac", &[]).ok);
        assert!(!t.window_open(ana) && t.status(ana).is_none());
    }
}
