//! UI tour: what only a person in the game can check.
//!
//! `!uitour` shows the parts of the UI kit one at a time and says in chat what
//! should be on screen. The player answers in chat ("good", or "bad" and what
//! is wrong; `skip`, `stop`) or with the window's own buttons, and the next one
//! comes. At the end the report is in chat, in the server's log and in
//! `cr_uitour_report`.
//!
//! Run it once per shape of screen (`!uitour 5:4 stretched`): the text after
//! the command goes in the report.

use csrs::action::{Outcome, Rest};
use csrs::prelude::*;
use csrs::ui::{self, Accent, Banner, Block, Cell, Image, Info, Overlay, Place, Prompt, Status, Tile, Toast, Tone, Width, Window, act};

plugin! { name: "UI tour", author: "csrs", description: "Asks a player whether each part of the UI kit looks right", chat_prefix: "{lightblue}[Tour]{default}" }

permissions! {
    "uitour.use" => { default: op, description: "Take the tour of the UI kit" },
}

/// The parts, in order. `see_<name>` in lang/ says what should be on screen.
const STEPS: &[(&str, fn(&Ctx, Player))] = &[
    ("list", list),
    ("tiles", tiles),
    ("cards", cards),
    ("blocks", blocks),
    ("round", round),
    ("grid", grid),
    ("right", right),
    ("prompt", prompt),
    ("banner", banner),
    ("strip", strip),
    ("corners", corners),
];
/// The player's data: the tour they are on (`Option<Tour>`).
const K_TOUR: &str = "tour";
const K_REPORT: &str = "report";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Tour {
    /// What the player said about their screen.
    screen: String,
    step: usize,
    answers: Vec<Answer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum Answer {
    Good,
    Bad(String),
    Skipped,
}

fn tour(p: Player) -> Option<Tour> {
    p.data().get::<Option<Tour>>(K_TOUR).flatten()
}

fn clear(p: Player) {
    ui::close(p);
    ui::clear_status(p);
    ui::clear_info(p);
    ui::close_prompt(p);
    for (place, _) in PLACES {
        ui::close_overlay_named(p, place);
    }
}

/// Shows a step and says what to look for.
fn show(ctx: &Ctx, p: Player, tour: &Tour) {
    clear(p);
    let (name, draw) = STEPS[tour.step];
    draw(ctx, p);
    ctx.tell(p, "step", &[("n", &(tour.step + 1).to_string()), ("of", &STEPS.len().to_string()), ("see", &ctx.t(Some(p), &format!("see_{name}"), &[]))]);
    ctx.tell(p, "how", &[]);
}

fn answer(ctx: &Ctx, p: Player, answer: Answer) {
    let Some(mut tour) = tour(p) else { return };
    tour.answers.push(answer);
    tour.step += 1;
    if tour.step < STEPS.len() {
        if let Err(e) = p.data().set(K_TOUR, &Some(&tour)) {
            return warn!("the tour of {}: {}", p.name(), e.message());
        }
        return show(ctx, p, &tour);
    }
    finish(ctx, p, &tour);
}

/// The report as text: one line per part that is wrong.
fn report(tour: &Tour) -> Vec<String> {
    let good = tour.answers.iter().filter(|a| **a == Answer::Good).count();
    let screen = if tour.screen.is_empty() { "screen not said" } else { &tour.screen };
    let mut lines = vec![format!("{good} of {} good ({screen})", STEPS.len())];
    for (i, (name, _)) in STEPS.iter().enumerate() {
        match tour.answers.get(i) {
            Some(Answer::Good) => {}
            Some(Answer::Bad(what)) => lines.push(format!("{name}: bad. {what}").trim_end().to_string()),
            Some(Answer::Skipped) | None => lines.push(format!("{name}: not answered")),
        }
    }
    lines
}

fn finish(ctx: &Ctx, p: Player, tour: &Tour) {
    clear(p);
    if let Err(e) = p.data().set(K_TOUR, &None::<Tour>) {
        warn!("the tour of {}: {}", p.name(), e.message());
    }
    let lines = report(tour);
    ctx.tell(p, "end", &[]);
    for line in &lines {
        info!("{}: {line}", p.name());
        p.print_chat(line);
    }
    if let Err(e) = ctx.store().set(K_REPORT, &lines) {
        warn!("the report: {}", e.message());
    }
}

/// Look at each part of the on-screen UI and say whether it is right.
#[action(permission = "uitour.use", player_only, image = "i-info")]
fn uitour(ctx: &mut Ctx, screen: Option<Rest>) -> Outcome {
    let p = ctx.caller().player_only();
    if !ui::enabled(p) {
        return Outcome::err(ctx.tr("no_kit", &[]));
    }
    let tour = Tour { screen: screen.map(|s| s.0).unwrap_or_default(), ..Default::default() };
    if let Err(e) = p.data().set(K_TOUR, &Some(&tour)) {
        return Outcome::err(e.message());
    }
    show(ctx, p, &tour);
    Outcome::ok("")
}

/// `cr_uitour_report`: the last report.
#[command("uitour_report", who = "console")]
fn uitour_report(ctx: &mut Ctx) -> CmdResult {
    let lines: Vec<String> = ctx.store().get(K_REPORT).unwrap_or_default();
    if lines.is_empty() {
        ctx.reply("no tour yet: !uitour in the game");
    }
    for line in lines {
        ctx.reply(line);
    }
    Ok(())
}

// --- answers ------------------------------------------------------------------

/// "bad the button is cut" -> what they said, if it starts with one of the words.
fn after<'a>(text: &'a str, words: &str) -> Option<&'a str> {
    words.split(',').map(str::trim).filter(|w| !w.is_empty()).find_map(|w| {
        let rest = text.get(w.len()..).filter(|_| text.get(..w.len()).is_some_and(|t| t.to_lowercase() == w))?;
        (rest.is_empty() || rest.starts_with(|c: char| !c.is_alphanumeric())).then(|| rest.trim_start_matches(|c: char| !c.is_alphanumeric()))
    })
}

fn heard(ctx: &Ctx, args: &Args) -> HookResult {
    let Some(p) = ctx.caller().player().filter(|p| tour(*p).is_some()) else { return HookResult::Continue };
    let text = args.raw().trim().trim_matches('"').trim();
    let words = |key: &str| ctx.t(Some(p), key, &[]);
    if after(text, &words("words_stop")).is_some() {
        if let Some(tour) = tour(p) {
            finish(ctx, p, &tour);
        }
    } else if after(text, &words("words_skip")).is_some() {
        answer(ctx, p, Answer::Skipped);
    } else if let Some(what) = after(text, &words("words_bad")) {
        answer(ctx, p, Answer::Bad(what.to_string()));
    } else if after(text, &words("words_good")).is_some() {
        answer(ctx, p, Answer::Good);
    } else {
        return HookResult::Continue;
    }
    HookResult::Handled
}

#[command_listener("say")]
fn say(ctx: &mut Ctx, args: Args) -> HookResult {
    heard(ctx, &args)
}

#[command_listener("say_team")]
fn say_team(ctx: &mut Ctx, args: Args) -> HookResult {
    heard(ctx, &args)
}

/// The window's own answer buttons.
#[handler]
fn said(ctx: &mut Ctx, good: bool) {
    if let Some(p) = ctx.caller().player() {
        answer(ctx, p, if good { Answer::Good } else { Answer::Bad(String::new()) });
    }
}

#[handler]
fn nothing(_ctx: &mut Ctx) {}

// --- the parts ----------------------------------------------------------------

fn none() -> ui::Action {
    ui::act0("nothing")
}

/// Shows a window with the answer buttons at its end.
fn ask(ctx: &Ctx, p: Player, w: Window) {
    let t = |key: &str| ctx.t(Some(p), key, &[]);
    w.duo(Cell::new(t("ui_good")).primary().on_click(act("said", &true)), Cell::new(t("ui_bad")).danger().on_click(act("said", &false))).show(p);
}

fn list(ctx: &Ctx, p: Player) {
    let w = Window::new("List").subtitle("tabs, chips, rows").accent(Accent::Blue).tab("First", true, none()).tab("Second", false, none()).chip("All", true, none()).chip("Some", false, none());
    ask(ctx, p, w.row(ui::Row::new("A row").subtitle("with two buttons").meta("#1").button("One", none()).danger_button("Two", none())).row(ui::Row::new("Another row").subtitle("nothing behind it")).footer("the footer"));
}

fn tiles(ctx: &Ctx, p: Player) {
    let w = Window::new("Tiles").accent(Accent::Green);
    ask(ctx, p, w.tile(Tile::new("Mirage").image(Image::map("de_mirage")).on_click(none())).tile(Tile::new("Dust II").image(Image::map("de_dust2")).on_click(none())).tile(Tile::new("Icon").image(Image::icon("timer")).on_click(none())));
}

fn cards(ctx: &Ctx, p: Player) {
    let card = |name: &str, weapon: &str| Tile::new(name).subtitle("Rifle").weapon(weapon).on_click(none());
    ask(ctx, p, Window::new("Cards").team(csrs::Side::Ct).switch("T", false, none()).switch("CT", true, none()).cards().tile(card("AK-47", "ak47").active(true)).tile(card("M4A4", "m4a1")).tile(card("AWP", "awp")));
}

fn blocks(ctx: &Ctx, p: Player) {
    let w = Window::new("Blocks").team(csrs::Side::T);
    let w = w.blocks("", [Block::heading("Rifles")]).blocks("gap-3", [Block::card("AK-47").weapon("ak47").subtitle("$2700").active(true).on_click(none()), Block::card("Galil AR").weapon("galilar").subtitle("$1800").on_click(none())]);
    ask(ctx, p, w.blocks("gap-3", [Block::bar("Ready", "3 / 5", 60.0), Block::stat("1:12", "Bomb"), Block::dial("0:35", "Defuse", 60.0)]));
}

fn round(ctx: &Ctx, p: Player) {
    let w = Window::new("Round").accent(Accent::Purple);
    ask(ctx, p, w.blocks("gap-3", [Block::button("Accept").icon("check").class("bg-emerald-600 rounded-full").on_click(none()), Block::button("Decline").icon("cancel").class("border-2 border-slate-500 rounded-full").on_click(none())]));
}

fn grid(ctx: &Ctx, p: Player) {
    let cells = |names: &[&str]| names.iter().enumerate().map(|(i, n)| Cell::new(*n).active(i == 0).on_click(none())).collect::<Vec<_>>();
    ask(ctx, p, Window::new("Grid").accent(Accent::Gold).grid("Speed", cells(&["Slow", "Normal", "Fast"])).grid("Side", cells(&["T", "CT"])).pager("1 / 3", None, Some(none())));
}

fn right(ctx: &Ctx, p: Player) {
    ask(ctx, p, Window::new("Right").accent(Accent::Teal).position(ui::Position::Right).width(Width::Small).grid("Game", [Cell::new("Restart").on_click(none()), Cell::new("Noclip").active(true).on_click(none())]));
}

fn prompt(_ctx: &Ctx, p: Player) {
    Prompt::new("A question?").option("Yes", act("said", &true)).option("No", act("said", &false)).footer("two options").show(p);
}

fn banner(_ctx: &Ctx, p: Player) {
    Banner::new("RETAKE B").subtitle("a banner").team(csrs::Side::Ct).secs(20.0).show(p);
    for tone in [Tone::Good, Tone::Bad] {
        Toast::new("A toast").text("bottom right").tone(tone).show(p);
    }
}

fn strip(_ctx: &Ctx, p: Player) {
    Status::new().badge("TOUR").accent(Accent::Blue).segment("a strip at the top", Some(Tone::Info)).show(p);
    Info::new("Panel").line("Key", "value").bar(40.0, "40%").show(p);
}

const PLACES: [(&str, Place); 3] = [("top left", Place::TopLeft), ("top right", Place::TopRight), ("bottom", Place::Bottom)];

fn corners(_ctx: &Ctx, p: Player) {
    for (name, place) in PLACES {
        Overlay::named(name).place(place).panel().width(Width::Small).blocks("", [Block::text(name)]).show(p);
    }
}

#[cfg(test)]
mod tests {
    use csrs::testing::TestServer;

    use super::*;

    #[test]
    fn a_whole_tour() {
        let t = TestServer::start();
        let ana = t.player_with_ui("Ana");
        t.grant(ana, "uitour.use");
        t.chat(ana, "!uitour 5:4 stretched");
        assert_eq!(t.window(ana).title(), "List");
        t.command(ana, "say hello everyone");
        assert_eq!(t.window(ana).title(), "List", "not an answer");
        t.command(ana, "say \"good\"");
        assert_eq!(t.window(ana).title(), "Tiles");
        t.command(ana, "say \"bad, the map is cut\"");
        t.window(ana).click("Looks wrong");
        for _ in 3..STEPS.len() {
            t.command(ana, "say_team ok");
        }
        assert!(!t.window_open(ana) && t.status(ana).is_none());
        let n = STEPS.len();
        assert_eq!(t.console("uitour_report"), [format!("{} of {n} good (5:4 stretched)", n - 2), "tiles: bad. the map is cut".into(), "cards: bad.".into()]);
        assert!(tour(ana).is_none());
    }

    #[test]
    fn answers() {
        assert_eq!(after("Está mal: cortado", "está mal,mal"), Some("cortado"));
        assert_eq!(after("maldito", "mal"), None);
        assert_eq!(after("ok", "good,ok"), Some(""));
    }

    #[test]
    fn translations() {
        let t = TestServer::start();
        csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["see_", "ui_", "words_"]);
    }
}
