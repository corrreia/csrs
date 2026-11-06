//! uitest: fixtures for testing csrs itself. One action per shape of form, a
//! view, every kind of menu tile and a window with every kit component, all
//! without side effects on the game. `tools/uitest.py` drives them through the
//! server console (it opens the menu for an empty player slot, clicks, and
//! reads back what the HUD entity shows) and through the HTTP API, and checks
//! each result; a person can click through the same things in `!menu`.
//!
//! The plugin is inert until it is armed (`cr_uitest on`, which the runner
//! does): nothing of it is on anyone's menu or in the "Commands" page before
//! that, so it can stay installed on a real server.
//!
//! Every action records its name and arguments (`uitest::calls`, also the
//! `t_calls` view), so the runner can tell that the UI ran the right thing with
//! the right values, not just that a window changed.
//!
//! ```cargo
//! [package]
//! version = "1.0.0"
//! authors = ["csrs"]
//! [package.metadata.csrs]
//! capabilities = []
//! ```

use csrs::action::{Choice, Link, Outcome, Players, Rest, Row, Span, View};
use csrs::prelude::*;
use csrs::teams::Side;
use csrs::ui::{self, Accent, Banner, Cell, Column, Image, Info, MenuEntry, Prompt, Status, Tile, Toast, Tone, Window, act, act0};

plugin! { name: "UI test", author: "csrs", description: "Fixtures for testing the menu, forms and UI kit" }

permissions! {
    "uitest.admin" => { default: op, description: "The permission-gated fixtures" },
}

const K_ARMED: &str = "armed";
const K_FLAG: &str = "flag";
const K_CALLS: &str = "calls";

/// The fixtures are only there while a test runs.
fn armed(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ARMED).unwrap_or(false)
}

/// `t_when` only exists while the flag (`t_toggle`) is on.
fn flag_on(ctx: &Ctx) -> bool {
    armed(ctx) && ctx.kv().get::<bool>(K_FLAG).unwrap_or(false)
}

/// Remembers a call and answers with it: "t_inline 1d Toxic".
fn called(ctx: &Ctx, name: &str, args: &[String]) -> Outcome {
    let line = std::iter::once(name.to_string()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
    let _ = ctx.kv().update(K_CALLS, |v: &mut Vec<String>| {
        v.push(line.clone());
        if v.len() > 50 {
            v.remove(0);
        }
    });
    Outcome::ok(line)
}

/// `cr_uitest on|off|reset`: arm the fixtures, or forget the recorded calls.
#[command("uitest", usage = "on|off|reset", who = "console", min_args = 1)]
fn uitest(ctx: &mut Ctx, args: Args) -> CmdResult {
    match args.req(0, "on|off|reset")? {
        "on" => ctx.kv().set(K_ARMED, &true)?,
        "off" => {
            ctx.kv().set(K_ARMED, &false)?;
            ctx.kv().remove(K_FLAG);
            ctx.kv().remove(K_CALLS);
        }
        "reset" => {
            ctx.kv().remove(K_FLAG);
            ctx.kv().remove(K_CALLS);
        }
        other => return Err(format!("unknown '{other}': on, off or reset").into()),
    }
    ctx.reply(format!("uitest armed: {}", armed(ctx)));
    Ok(())
}

// ---------------------------------------------------------------------------
// Forms: one action per shape
// ---------------------------------------------------------------------------

/// One required choice: a single page of buttons, runs on the click.
#[action(group = "forms", title = "One choice", image = "i-check", order = 1, when = "armed")]
fn t_choice(ctx: &mut Ctx, #[param(title = "State", choices = "on,off")] state: String) -> Outcome {
    called(ctx, "t_choice", &[state])
}

/// Two small parameters and a confirmation: one screen, nothing runs before the button.
#[action(group = "forms", title = "One screen", image = "i-settings_sliders", confirm = "Apply {length}, reason: {reason}?", order = 2, when = "armed")]
fn t_inline(ctx: &mut Ctx, #[param(title = "Length", presets = "30m,1d,perm")] length: Span, #[param(title = "Reason", presets = "Alpha,Beta")] reason: Option<Rest>) -> Outcome {
    let secs = length.0.map(|d| d.as_secs().to_string()).unwrap_or_else(|| "perm".into());
    called(ctx, "t_inline", &[secs, reason.map(|r| r.0).unwrap_or_else(|| "-".into())])
}

/// A player list first, then a number with presets and limits.
#[action(group = "forms", title = "Player then number", image = "i-player", order = 3, when = "armed")]
fn t_player(ctx: &mut Ctx, target: Player, #[param(title = "Amount", presets = "1,50,100", min = 1, max = 1000)] amount: i32) -> Outcome {
    called(ctx, "t_player", &[format!("#{}", target.slot), amount.to_string()])
}

/// Several players: the list with the @all / @ct / ... chips.
#[action(group = "forms", title = "Several players", image = "i-teamplayer", order = 4, when = "armed")]
fn t_players(ctx: &mut Ctx, targets: Players) -> Outcome {
    called(ctx, "t_players", &[targets.len().to_string()])
}

/// Yes or no.
#[action(group = "forms", title = "Yes or no", image = "i-vote_check", order = 5, when = "armed")]
fn t_bool(ctx: &mut Ctx, #[param(title = "Flag")] flag: bool) -> Outcome {
    called(ctx, "t_bool", &[flag.to_string()])
}

/// Free text with nothing to pick from: it has to be typed in chat.
#[action(group = "forms", title = "Typed text", image = "i-info", order = 6, when = "armed")]
fn t_text(ctx: &mut Ctx, #[param(title = "Text")] text: Rest) -> Outcome {
    called(ctx, "t_text", &[text.0])
}

/// Choices with pictures: a page of tiles.
#[action(group = "forms", title = "Picture tiles", image = "i-votechangelevel", order = 7, when = "armed")]
fn t_tiles(ctx: &mut Ctx, #[param(title = "Map", presets_from = "map_choices")] map: String) -> Outcome {
    called(ctx, "t_tiles", &[map])
}

/// Too many choices for one screen: pages of buttons.
#[action(group = "forms", title = "Many choices", image = "i-settings", order = 8, when = "armed")]
fn t_many(ctx: &mut Ctx, #[param(title = "Number", choices = "n1,n2,n3,n4,n5,n6,n7,n8,n9,n10")] n: String) -> Outcome {
    called(ctx, "t_many", &[n])
}

/// A default that is already chosen when the screen opens.
#[action(group = "forms", title = "With a default", image = "i-refresh", confirm = "Use mode {mode}?", order = 9, when = "armed")]
fn t_default(ctx: &mut Ctx, #[param(title = "Mode", choices = "a,b,c", default = "b")] mode: String) -> Outcome {
    called(ctx, "t_default", &[mode])
}

/// No parameters, a confirmation, destructive.
#[action(group = "forms", title = "Danger", image = "i-warning", confirm = "Really do the dangerous thing?", danger, order = 10, when = "armed")]
fn t_danger(ctx: &mut Ctx) -> Outcome {
    called(ctx, "t_danger", &[])
}

/// Closes the window when it is done.
#[action(group = "forms", title = "Run and close", image = "i-exit", close, order = 11, when = "armed")]
fn t_close(ctx: &mut Ctx) -> Outcome {
    called(ctx, "t_close", &[])
}

/// Opens the plugin's own window (like `!guns`): it stays up, with the
/// hub's back arrow, and no "Done" toast covers it.
#[action(group = "forms", title = "Own window", image = "i-menu", order = 14, when = "armed")]
fn t_window(ctx: &mut Ctx) -> Outcome {
    let _ = called(ctx, "t_window", &[]);
    if let Some(p) = ctx.caller().player() {
        Window::new("UI test window").text("opened by an action").footer("uitest window").show(p);
    }
    Outcome::ok("")
}

/// Always fails: a red toast, and the page stays.
#[action(group = "forms", title = "Fails", image = "i-cancel", order = 12, when = "armed")]
fn t_fail(ctx: &mut Ctx) -> Outcome {
    let _ = called(ctx, "t_fail", &[]);
    Outcome::err("uitest: this one always fails")
}

/// Choices the plugin computes: only there when this action's form is opened.
#[action(group = "forms", title = "Computed choices", image = "i-spidergraph_key", order = 13, when = "armed")]
fn t_dynamic(ctx: &mut Ctx, #[param(title = "Item", choices_from = "dynamic_choices")] item: String) -> Outcome {
    called(ctx, "t_dynamic", &[item])
}

// ---------------------------------------------------------------------------
// Visibility: when, hidden, permission
// ---------------------------------------------------------------------------

/// Flips the flag `t_when` depends on.
#[action(group = "visibility", title = "Toggle the flag", image = "i-refresh", order = 20, when = "armed")]
fn t_toggle(ctx: &mut Ctx) -> Outcome {
    let now = !ctx.kv().get::<bool>(K_FLAG).unwrap_or(false);
    let _ = ctx.kv().set(K_FLAG, &now);
    called(ctx, "t_toggle", &[now.to_string()])
}

/// Only in the UI and API while the flag is on.
#[action(group = "visibility", title = "Only while the flag is on", image = "i-check", order = 21, when = "flag_on")]
fn t_when(ctx: &mut Ctx) -> Outcome {
    called(ctx, "t_when", &[])
}

/// A command only: never in the UI.
#[action(group = "visibility", title = "Not in the UI", order = 22, hidden = "ui", when = "armed")]
fn t_hidden(ctx: &mut Ctx) -> Outcome {
    called(ctx, "t_hidden", &[])
}

/// Needs a permission an ordinary player doesn't have.
#[action(group = "visibility", title = "Admins only", image = "i-key", permission = "uitest.admin", order = 23, when = "armed")]
fn t_perm(ctx: &mut Ctx) -> Outcome {
    called(ctx, "t_perm", &[])
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

/// Rows with buttons that start other actions with the first argument filled in.
#[view(group = "views", title = "Rows with buttons", image = "i-info", order = 30, when = "armed")]
fn t_view(_ctx: &mut Ctx) -> View {
    View::new("Rows with buttons")
        .text("Each button starts \"One screen\" with the length filled in.")
        .row(Row::new("Short").subtitle("thirty minutes").meta("30m").image(Image::icon("timer")).link(Link::new("Apply", "t_inline", &["30m"]).primary()))
        .row(Row::new("Long").subtitle("for good").meta("perm").tone(Tone::Bad).link(Link::new("Apply", "t_inline", &["perm"]).danger()))
        .row(Row::new("Just a row").subtitle("nothing behind it"))
}

/// Nothing to show.
#[view(group = "views", title = "Empty list", image = "i-info", order = 31, when = "armed")]
fn t_empty(_ctx: &mut Ctx) -> View {
    View::new("Empty list").empty("uitest: nothing here")
}

/// What the fixtures were called with, newest last.
#[view(group = "views", title = "Recorded calls", image = "i-recent", order = 32, when = "armed")]
fn t_calls(ctx: &mut Ctx) -> View {
    let calls: Vec<String> = ctx.kv().get(K_CALLS).unwrap_or_default();
    View::new("Recorded calls").empty("no calls yet").rows(calls.into_iter().map(|c| Row::new(c.clone()).field("call", c)))
}

// ---------------------------------------------------------------------------
// Lists for the forms
// ---------------------------------------------------------------------------

fn map_choices(_ctx: &Ctx) -> Vec<Choice> {
    ["de_mirage", "de_inferno", "de_nuke"].iter().map(|m| Choice { value: m.to_string(), label: m[3..].to_string(), image: Image::map(m) }).collect()
}

fn dynamic_choices(_ctx: &Ctx) -> Vec<Choice> {
    ["red", "green", "blue"].iter().map(|c| Choice { value: c.to_string(), label: c.to_uppercase(), image: String::new() }).collect()
}

// ---------------------------------------------------------------------------
// The menu: every kind of tile
// ---------------------------------------------------------------------------

#[menu_entries]
fn hub_entries(ctx: &mut Ctx, _p: Player) -> Vec<MenuEntry> {
    if !armed(ctx) {
        return Vec::new();
    }
    let on = ctx.kv().get::<bool>(K_FLAG).unwrap_or(false);
    vec![
        // A page of actions.
        MenuEntry::group("UI test: forms", "forms").subtitle("one action per shape of form").image(Image::custom_fit("csrs_sample")).order(900),
        MenuEntry::group("UI test: views", "views").subtitle("lists and buttons").icon("info").order(901),
        // One action; lit and first while its flag is on.
        MenuEntry::action("UI test: flag", "t_toggle").subtitle(if on { "on" } else { "off" }).icon("refresh").highlight(on).order(902),
        // The plugin's own window.
        MenuEntry::new("UI test: gallery", act0("t_gallery")).id("gallery").subtitle("every kit component").image(Image::custom("csrs_sample")).order(903),
        // Only while the flag is on (the action hides itself).
        MenuEntry::action("UI test: when", "t_when").icon("check").order(904),
        // Needs a permission: not for an ordinary player.
        MenuEntry::action("UI test: admin", "t_perm").icon("key").order(905),
        MenuEntry::new("UI test: gated tile", act0("t_gallery")).id("gated").permission("uitest.admin").order(906),
        // Other sections; an unknown one lands in the first.
        MenuEntry::action("UI test: me", "t_choice").id("me").section("me").icon("check").order(907),
        MenuEntry::action("UI test: elsewhere", "t_bool").id("elsewhere").section("no-such-section").icon("check").order(908),
    ]
}

/// The gallery: a window with tabs, chips, text, tiles, rows, a button grid, a
/// pager and a footer, plus the status strip, info panel, a toast, a banner and
/// a vote card. Opened from the hub it takes the hub's frame and a back arrow.
#[handler]
fn t_gallery(ctx: &mut Ctx) {
    let Some(p) = ctx.caller().player() else { return };
    let _ = called(ctx, "t_gallery", &[]);
    gallery(p);
}

/// `cr_uitest_gallery <slot>`: the gallery on any slot (the runner uses an empty one).
#[command("uitest_gallery", usage = "<slot>", who = "console", min_args = 1)]
fn uitest_gallery(_ctx: &mut Ctx, args: Args) -> CmdResult {
    gallery(Player::from_slot(args.parse(0, "slot")?));
    Ok(())
}

fn gallery(p: Player) {
    let click = |what: &str| act("t_click", &what.to_string());
    Window::new("UI test gallery")
        .subtitle("every kit component")
        .accent(Accent::Blue)
        .tab("First", true, click("tab first"))
        .tab("Second", false, click("tab second"))
        .chip("All", true, click("chip all"))
        .chip("Some", false, click("chip some"))
        .text("Click anything: the call is recorded.")
        .tile(Tile::new("Custom").image(Image::custom("csrs_sample")).on_click(click("tile custom")))
        .tile(Tile::new("Whole").image(Image::custom_fit("csrs_sample")).on_click(click("tile whole")))
        .tile(Tile::new("Video").image(Image::video("speed_lines")).on_click(click("tile video")))
        .tile(Tile::new("Inert").image(Image::map("de_mirage")))
        .row(ui::Row::new("A row").subtitle("with two buttons").meta("#1").button("One", click("row one")).danger_button("Two", click("row two")))
        .row(ui::Row::new("An inert row").subtitle("nothing behind it"))
        .grid("Buttons", [Cell::new("Plain").on_click(click("cell plain")), Cell::new("Danger").danger().on_click(click("cell danger"))])
        .pager("1 / 3", None, Some(click("page next")))
        .footer("uitest gallery")
        .show(p);
    Status::new().badge("TEST").accent(Accent::Blue).segment("status segment", Some(Tone::Info)).show(p);
    Info::new("UI test").line("Key", "value").bar(40.0, "40%").show(p);
    Toast::new("UI test").text("a toast").tone(Tone::Good).show(p);
    Banner::new("UI TEST").subtitle("a banner").secs(8.0).show(p);
    Prompt::new("A vote card?").option("Yes", click("vote yes")).option("No", click("vote no")).footer("uitest").show(p);
}

/// `cr_uitest_themes <slot>`: the newer parts: a side's look, the header
/// switch, weapon cards, the board, two big buttons, a themed banner and a
/// two-option prompt. The window has no tabs or rows of its own, so it also
/// carries what older copies of the addon show instead (tabs, rows).
#[command("uitest_themes", usage = "<slot>", who = "console", min_args = 1)]
fn uitest_themes(_ctx: &mut Ctx, args: Args) -> CmdResult {
    themes(Player::from_slot(args.parse(0, "slot")?));
    Ok(())
}

fn themes(p: Player) {
    let click = |what: &str| act("t_click", &what.to_string());
    Window::new("UI test themes")
        .subtitle("sides, cards, the board")
        .accent(Accent::Blue)
        .team(Side::Ct)
        .switch("T", false, click("switch t"))
        .switch("CT", true, click("switch ct"))
        .cards()
        .tile(Tile::new("AK-47").subtitle("$2700 · Rifle").weapon("ak47").active(true).on_click(click("card ak")))
        .tile(Tile::new("M4A4").subtitle("$3100 · Rifle").weapon("m4a1").on_click(click("card m4")))
        .column(Column::new("Pistol round").subtitle("Kevlar").item(Tile::new("USP-S").subtitle("Pistol · always").weapon("usp_silencer")))
        .column(
            Column::new("Full buy")
                .badge("This round")
                .active(true)
                .item(Tile::new("M4A4").subtitle("Primary").weapon("m4a1").on_click(click("col m4")))
                .item(Tile::new("Desert Eagle").subtitle("Pistol").weapon("deagle").on_click(click("col deagle"))),
        )
        .duo(Cell::new("Do it").primary().on_click(click("duo go")), Cell::new("Cancel").on_click(click("duo cancel")))
        .footer("uitest themes")
        .show(p);
    Banner::new("RETAKE B").subtitle("a themed banner").accent(Accent::Blue).team(Side::Ct).secs(8.0).show(p);
    Prompt::new("Stay or switch?").team(Side::T).side_option(Side::T, "Stay", click("prompt stay")).side_option(Side::Ct, "Switch", click("prompt switch")).show(p);
}

/// `cr_uitest_blocks <slot>`: a window of blocks (a heading, cards with a
/// half-width row, a bar, utility classes) and an overlay at the top right.
#[command("uitest_blocks", usage = "<slot>", who = "console", min_args = 1)]
fn uitest_blocks(_ctx: &mut Ctx, args: Args) -> CmdResult {
    use csrs::ui::{Block, Overlay, Place};
    let p = Player::from_slot(args.parse(0, "slot")?);
    let click = |what: &str| act("t_click", &what.to_string());
    Window::new("UI test blocks")
        .team(Side::T)
        .blocks("", [Block::heading("Rifles")])
        .blocks("gap-3", [
            Block::card("AK-47").weapon("ak47").subtitle("$2700").active(true).class("hover:bg-t-700").on_click(click("block ak")),
            Block::card("Galil AR").weapon("galilar").subtitle("$1800").class("bg-black/50 rounded-xl").on_click(click("block galil")),
        ])
        // An unknown class on purpose (built at run time: the core's test of
        // the code's classes skips it).
        .blocks("", [Block::button("Half").class(&format!("w-1/2 {}", "nonsense")).on_click(click("block half"))])
        .blocks("justify-center", [Block::bar("Ready", "3 / 5", 60.0), Block::spacer()])
        .show(p);
    Overlay::new().place(Place::TopRight).panel().team(Side::Ct).blocks("gap-2", [Block::stat("1:12", "Bomb").class("text-amber-300").on_click(click("overlay bomb"))]).show(p);
    // A second one of the same plugin, by name: its own slot, a dial.
    Overlay::named("timer").place(Place::Left).width(csrs::ui::Width::Small).blocks("", [Block::dial("0:35", "Defuse", 60.0)]).show(p);
    Ok(())
}

#[handler]
fn t_click(ctx: &mut Ctx, what: String) {
    let _ = called(ctx, "t_click", &[what]);
}

// ---------------------------------------------------------------------------
// For the runner
// ---------------------------------------------------------------------------

/// `cr_uitest_clear <slot>`: takes the gallery's pieces off a slot again.
#[command("uitest_clear", usage = "<slot>", who = "console", min_args = 1)]
fn uitest_clear(_ctx: &mut Ctx, args: Args) -> CmdResult {
    let p = Player::from_slot(args.parse(0, "slot")?);
    ui::close(p);
    ui::clear_status(p);
    ui::clear_info(p);
    ui::close_prompt(p);
    ui::close_overlay(p);
    Ok(())
}

/// `cr_uitest_caps`: what the manifest (`capabilities = []`) lets this plugin
/// do. The runner checks that every call here but the last is refused.
#[command("uitest_caps", who = "console")]
fn uitest_caps(ctx: &mut Ctx) -> CmdResult {
    // Refused: server_commands. If it ran, the console would print this.
    ctx.server_command("echo uitest-caps-leaked"); // csrs-check: ignore
    // Refused: convars (the value is today's, so nothing changes either way).
    let current = ctx.convar("mp_friendlyfire").unwrap_or_default();
    let engine = ctx.set_convar("mp_friendlyfire", &current); // csrs-check: ignore
    // Allowed without the capability: a convar the plugin created.
    let _ = ctx.create_convar("uitest_caps_own", ConVarKind::Int, 0, "uitest: capability check");
    let own = ctx.set_convar("uitest_caps_own", 7); // csrs-check: ignore (its own convar)
    ctx.reply(format!("uitest-caps engine_convar={engine} own_convar={own} done"));
    Ok(())
}

/// `cr_uitest_crash i-mean-it`: crashes the server (a write through a null
/// pointer inside this plugin), to test crash reports. Console only.
#[command("uitest_crash", usage = "i-mean-it", who = "console", min_args = 1)]
fn uitest_crash(ctx: &mut Ctx, args: Args) -> CmdResult {
    if args.req(0, "confirmation")? != "i-mean-it" {
        return Err("this crashes the server: cr_uitest_crash i-mean-it".into());
    }
    ctx.reply("uitest: crashing the server on purpose");
    unsafe { std::ptr::null_mut::<u32>().write_volatile(1) };
    Ok(())
}

/// Settings, for the runner's settings checks.
#[derive(Serialize, Deserialize, csrs::Config)]
#[serde(default)]
struct Settings {
    /// A number the runner changes from the console (crs_uitest_level).
    level: u32,
    /// A secret: never a console variable.
    #[config(secret)]
    passphrase: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { level: 1, passphrase: "do-not-show".into() }
    }
}

const K_SETTING_CHANGES: &str = "setting_changes";

#[on_config_change]
fn settings_changed(ctx: &mut Ctx, settings: Vec<String>) {
    let level = ctx.config::<Settings>().map(|s| s.level).unwrap_or(0);
    let mut seen: Vec<String> = ctx.kv().get(K_SETTING_CHANGES).unwrap_or_default();
    seen.push(format!("{}={level}", settings.join(",")));
    let _ = ctx.kv().set(K_SETTING_CHANGES, &seen);
}

/// `cr_uitest_settings`: the current `level` and the changes the plugin was told about.
#[command("uitest_settings", who = "console")]
fn uitest_settings(ctx: &mut Ctx) -> CmdResult {
    let level = ctx.config::<Settings>()?.level;
    let seen: Vec<String> = ctx.kv().get(K_SETTING_CHANGES).unwrap_or_default();
    ctx.reply(format!("uitest-settings level={level} changes=[{}]", seen.join(" ")));
    ctx.kv().remove(K_SETTING_CHANGES);
    Ok(())
}

/// `cr_uitest_read <slot>`: what the kit's HUD entity holds for a slot, read
/// back from the entity itself (the networked state a client would get): the
/// classes that are on (`#panel.class`) and the texts (`var name = "value"`),
/// as the HUD dump `tools/panorama/preview.py` parses (`parse_dump`; the demo
/// plugin's `cr_hudread` writes the same).
#[command("uitest_read", usage = "<slot>", who = "console", min_args = 1)]
fn uitest_read(ctx: &mut Ctx, args: Args) -> CmdResult {
    use csrs::hud::Hud;
    use csrs::schema::*;
    let slot: usize = args.parse(0, "slot")?;
    let hud = Hud::find("panorama/layout/custom_game/csrs_ui.xml").ok_or("the UI kit's entity doesn't exist (no map loaded, or the kit is off)")?;
    let e = unsafe { CCSCustomHudLayout::from_entity(hud.entity()) };
    let panels: Vec<String> = e.panel_ids().iter().collect();
    let classes: Vec<String> = e.class_names().iter().collect();
    let vars: Vec<String> = e.dialog_variable_names().iter().collect();
    let name = |v: &[String], i: u16| v.get(i as usize).cloned().unwrap_or_else(|| format!("?{i}"));
    // The entity has a state per player slot the server can have: a slot past
    // that doesn't exist, and nothing can be drawn for it.
    ctx.reply(format!("hud slot {slot} begin (slots: {})", e.player_layout_states().iter().count()));
    if let Some(s) = e.player_layout_states().iter().nth(slot) {
        ctx.reply(format!("capture = {}", s.input_capture_enabled()));
        // A few per line: console lines are cut when they get long.
        let on: Vec<String> = s
            .has_classes()
            .iter()
            .filter(|c| c.class_status().0 == 1)
            .map(|c| format!("#{}.{}", name(&panels, c.panel_id_index()), name(&classes, c.class_name_index())))
            .collect();
        for chunk in on.chunks(8) {
            ctx.reply(format!("on: {}", chunk.join(" ")));
        }
        for d in s.dialog_variable_strings().iter().filter(|d| d.is_set()) {
            ctx.reply(format!("var {} = {:?}", name(&vars, d.dialog_variable_index()), d.value()));
        }
    }
    ctx.reply(format!("hud slot {slot} end"));
    Ok(())
}

/// uitest::calls(()) -> the recorded calls.
#[export]
fn calls(ctx: &mut Ctx, _req: ()) -> Result<Vec<String>> {
    Ok(ctx.kv().get(K_CALLS).unwrap_or_default())
}
