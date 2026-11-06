//! Demo plugin exercising the csrs API.
use csrs::prelude::*;

plugin! { name: "Demo", author: "csrs", description: "Exercises the csrs plugin API" }

permissions! {
    "demo.hp" => { default: op, description: "Set a player's health" },
    "demo.slay" => { default: op, description: "Slay players" },
    "demo.info" => { default: true, description: "Show server info" },
}

#[derive(Serialize, Deserialize, Default, csrs::Config)]
struct Config {
    greeting: String,
    max_hp: i32,
}

#[on_load]
fn loaded(ctx: &mut Ctx) -> Result<()> {
    let n = ctx.kv().incr("loads")?;
    let cfg: Config = ctx.config()?;
    info!("demo loaded (load #{n}, reload={}, greeting='{}')", ctx.is_reload(), cfg.greeting);
    Ok(())
}

#[on_unload]
fn unloading(ctx: &mut Ctx) {
    info!("demo unloading (reload={})", ctx.is_reload());
}

#[command("info", permission = "demo.info", description = "Show map, players and counters")]
fn info_cmd(ctx: &mut Ctx) -> CmdResult {
    let players: Vec<String> = ctx.players().map(|p| format!("{}(#{} hp={} team={})", p.name(), p.slot, p.health(), p.team().short_name())).collect();
    ctx.reply(format!("map={} tick={} loads={} players=[{}]", ctx.map_name(), ctx.tick(), ctx.kv().get::<i64>("loads").unwrap_or(0), players.join(", ")));
    Ok(())
}

#[command("hp", permission = "demo.hp", usage = "<target> <health>")]
fn hp(ctx: &mut Ctx, args: Args) -> CmdResult {
    let targets = ctx.targets(args.req(0, "target")?)?;
    let hp: i32 = args.parse(1, "health")?;
    for p in targets {
        let pawn = p.pawn().ok_or("player has no pawn")?;
        pawn.set_health(hp);
        ctx.reply(format!("set {} hp to {}", p.name(), pawn.health()));
    }
    Ok(())
}

#[command("smite", permission = "demo.slay", usage = "<target>")]
fn slay(ctx: &mut Ctx, args: Args) -> CmdResult {
    for p in ctx.targets(args.req(0, "target")?)? {
        if let Some(pawn) = p.pawn() {
            pawn.kill();
            ctx.reply(format!("slayed {}", p.name()));
        }
    }
    Ok(())
}

#[command("remind", usage = "<seconds> <text>")]
fn remind(ctx: &mut Ctx, args: Args) -> CmdResult {
    let secs: u64 = args.parse(0, "seconds")?;
    let text = args.rest(1);
    ctx.schedule_in(Duration::from_secs(secs), "reminder", &text)?;
    ctx.reply(format!("reminder in {secs}s"));
    Ok(())
}

#[handler]
fn reminder(ctx: &mut Ctx, text: String) {
    info!("reminder (v2 code): {text}");
    ctx.print_all(format!("[demo] reminder: {text}"));
}

#[event("player_death")]
fn on_death(ctx: &mut Ctx, ev: &Event) -> Result<()> {
    let victim = ev.player("userid").map(|p| p.name()).unwrap_or_default();
    let attacker = ev.player("attacker").map(|p| p.name()).unwrap_or_default();
    let deaths = ctx.kv().incr("deaths")?;
    info!("{attacker} killed {victim} with {} (total deaths {deaths})", ev.string("weapon"));
    Ok(())
}

#[event("round_start")]
fn on_round_start(ctx: &mut Ctx) -> Result<()> {
    let n = ctx.store().incr("rounds")?;
    info!("round start #{n} (persistent)");
    Ok(())
}

#[on_player_connect]
fn joined(_ctx: &mut Ctx, player: Player) {
    info!("player joined: {} (bot={})", player.name(), player.is_bot());
}

#[command("tell", permission = "demo.hp", usage = "<target> <message>")]
fn tell(ctx: &mut Ctx, args: Args) -> CmdResult {
    let msg = args.rest(1);
    for p in ctx.targets(args.req(0, "target")?)? {
        p.print_chat(format!(" \x04[demo]\x01 {msg}"));
        p.print_center(&msg);
        p.print_console(&msg);
    }
    ctx.print_all(format!("[demo] broadcast: {msg}"));
    ctx.reply("sent");
    Ok(())
}

#[command("jump", permission = "demo.hp", usage = "<target> [height]")]
fn jump(ctx: &mut Ctx, args: Args) -> CmdResult {
    let height: f32 = args.get(1).map(|h| h.parse()).transpose()?.unwrap_or(300.0);
    for p in ctx.targets(args.req(0, "target")?)? {
        let pawn = p.pawn().ok_or("no pawn")?;
        let before = pawn.origin().ok_or("no position")?;
        let to = Vector::new(before.x, before.y, before.z + height);
        pawn.teleport(Some(to), None, Some(Vector::new(0.0, 0.0, 0.0)));
        let after = pawn.origin().ok_or("no position")?;
        ctx.reply(format!("{}: z {:.1} -> {:.1}", p.name(), before.z, after.z));
    }
    Ok(())
}

#[command("probe", permission = "demo.hp", usage = "<target>", aliases = "probe2")]
fn probe(ctx: &mut Ctx, args: Args) -> CmdResult {
    use csrs::trace;
    let t = csrs::time::now();
    ctx.reply(format!("local time {} {} (utc{:+}h) game_dir={}", t.date(), t.time(), t.utc_offset / 3600, ctx.game_dir().display()));
    for p in ctx.targets(args.req(0, "target")?)? {
        let eye = p.eye_position();
        let ang = p.eye_angles();
        let hit = p.aim(trace::MASK_SHOT);
        ctx.reply(format!(
            "{}: eye={:?} ang={:?} aim_hit={:?} dist={:.0} entity={:?}",
            p.name(),
            eye,
            ang,
            hit.map(|h| h.end),
            hit.map(|h| h.distance()).unwrap_or(0.0),
            hit.and_then(|h| h.entity).map(|e| e.classname())
        ));
        if let Some(e) = eye {
            let down = trace::line(e, Vector::new(e.x, e.y, e.z - 1000.0), trace::MASK_SOLID, p.pawn().as_deref());
            ctx.reply(format!("  floor below at z={:?} contents(eye)={:#x}", down.map(|h| h.end.z), trace::point_contents(e, trace::MASK_SOLID)));
        }
        if let Some(pawn) = p.pawn() {
            ctx.reply(format!("  bounds={:?} name='{}'", trace::bounds(&pawn), pawn.name()));
            pawn.set_name(&format!("probe_{}", p.slot));
            ctx.reply(format!("  renamed -> '{}' collision_rules_changed={}", pawn.name(), pawn.collision_rules_changed()));
            ctx.reply(format!("  vscript SetGravity={:?} emit_sound={}", pawn.script_function("SetGravity").is_some(), pawn.emit_sound("Buttons.snd9", 1.0)));
        }
        if let Some(c) = p.controller().map(csrs::schema::CCSPlayerController::from) {
            use csrs::schema::SchemaClass;
            let dmg = c.damage_services().map(|d| d.damage_list());
            ctx.reply(format!(
                "  damage_list len={:?} stride={:?} CDamageRecord size={:?}",
                dmg.as_ref().map(|d| d.len()),
                dmg.as_ref().map(|d| d.stride()),
                csrs::schema::CDamageRecord::class_size()
            ));
        }
    }
    Ok(())
}


const TEST_LAYOUT: &str = "panorama/layout/custom_game/csrs_test.xml";

/// Exercises the custom HUD API and reads the entity's networked state back.
#[command("hudtest", permission = "demo.hp")]
fn hudtest(ctx: &mut Ctx, _args: Args) -> CmdResult {
    use csrs::schema::*;
    let hud = Hud::get(TEST_LAYOUT).ok_or("no HUD (no map loaded?)")?;
    let again = Hud::get(TEST_LAYOUT).map(|h| h.entity().index());
    ctx.reply(format!("hud entity #{} layout='{}' (second get -> {:?})", hud.entity().index(), hud.layout(), again));
    ctx.reply(format!(
        "global: class={} text={}",
        hud.set_class(None, "window", "open", true),
        hud.set_text(None, "root", "title", "Hello from csrs")
    ));
    for p in ctx.players().collect::<Vec<_>>() {
        ctx.reply(format!(
            "slot {}: class={} text={} capture={} capturing={}",
            p.slot,
            hud.set_class(Some(&p), "row0", "selected", p.slot % 2 == 0),
            hud.set_text(Some(&p), "root", "title", &format!("Hi {}", p.name())),
            hud.capture(&p, true),
            hud.is_capturing(&p)
        ));
        hud.capture(&p, false);
    }
    // Read back through the generated schema classes.
    let e = unsafe { CCSCustomHudLayout::from_entity(hud.entity()) };
    let names = |v: csrs::schema::UtlVector<csrs::schema::CStr>| v.iter().collect::<Vec<String>>();
    ctx.reply(format!("panels={:?} classes={:?} vars={:?}", names(e.panel_ids()), names(e.class_names()), names(e.dialog_variable_names())));
    if let Some(g) = e.global_layout_state() {
        ctx.reply(format!("global state: {} classes, {} texts", g.has_classes().len(), g.dialog_variable_strings().len()));
    }
    let states = e.player_layout_states();
    ctx.reply(format!("player states: {} (stride {})", states.len(), states.stride()));
    for (i, s) in states.iter().enumerate().filter(|(_, s)| s.has_classes().len() + s.dialog_variable_strings().len() > 0) {
        let texts: Vec<String> = s.dialog_variable_strings().iter().map(|d| format!("{}:{}={:?} set={}", d.panel_id_index(), d.dialog_variable_index(), d.value(), d.is_set())).collect();
        let classes: Vec<String> = s.has_classes().iter().map(|c| format!("{}:{}={}", c.panel_id_index(), c.class_name_index(), c.class_status().0)).collect();
        ctx.reply(format!("  [{i}] slot={} classes={classes:?} texts={texts:?}", s.player_slot()));
    }
    Ok(())
}

#[command("hudreset", permission = "demo.hp")]
fn hudreset(ctx: &mut Ctx, _args: Args) -> CmdResult {
    Hud::remove_all(TEST_LAYOUT);
    ctx.reply("removed");
    Ok(())
}

#[on_hud_click]
fn hud_clicked(ctx: &mut Ctx, click: HudClick) {
    info!("hud click from {}: button '{}' (ours: {})", click.player.name(), click.button, click.is_layout(TEST_LAYOUT));
    let _ = ctx;
}

/// Dumps a custom HUD's networked state: `cr_hudread <layout> [slot]`, as the
/// HUD dump `tools/panorama/preview.py` reads (the same lines as the uitest
/// plugin's `cr_uitest_read`).
#[command("hudread", permission = "demo.hp", usage = "<layout> [slot]", min_args = 1)]
fn hudread(ctx: &mut Ctx, args: Args) -> CmdResult {
    use csrs::schema::*;
    let hud = Hud::find(args.req(0, "layout")?).ok_or("no such HUD entity")?;
    let e = unsafe { CCSCustomHudLayout::from_entity(hud.entity()) };
    let panels: Vec<String> = e.panel_ids().iter().collect();
    let classes: Vec<String> = e.class_names().iter().collect();
    let vars: Vec<String> = e.dialog_variable_names().iter().collect();
    ctx.reply(format!("entity #{} '{}': {} panels, {} classes, {} vars", hud.entity().index(), hud.layout(), panels.len(), classes.len(), vars.len()));
    let slot: Option<usize> = args.get(1).and_then(|s| s.parse().ok());
    let name = |v: &[String], i: u16| v.get(i as usize).cloned().unwrap_or_else(|| format!("?{i}"));
    for (i, s) in e.player_layout_states().iter().enumerate().filter(|(i, _)| slot.is_none_or(|x| x == *i)) {
        if s.has_classes().is_empty() && s.dialog_variable_strings().is_empty() {
            continue;
        }
        ctx.reply(format!("hud slot {i} begin (slots: {})", e.player_layout_states().iter().count()));
        ctx.reply(format!("capture = {}", s.input_capture_enabled()));
        let on: Vec<String> = s
            .has_classes()
            .iter()
            .filter(|c| c.class_status().0 == 1)
            .map(|c| format!("#{}.{}", name(&panels, c.panel_id_index()), name(&classes, c.class_name_index())))
            .collect();
        // A few per line: console lines are cut when they get long.
        for chunk in on.chunks(8) {
            ctx.reply(format!("on: {}", chunk.join(" ")));
        }
        for d in s.dialog_variable_strings().iter().filter(|d| d.is_set()) {
            ctx.reply(format!("var {} = {:?}", name(&vars, d.dialog_variable_index()), d.value()));
        }
        ctx.reply(format!("hud slot {i} end"));
    }
    Ok(())
}

/// Shows every UI kit component on a slot: `cr_uidemo <slot>` (works on empty slots too).
#[command("uidemo", permission = "demo.hp", usage = "<slot>", min_args = 1)]
fn uidemo(ctx: &mut Ctx, args: Args) -> CmdResult {
    use csrs::ui::{self, Accent, Banner, Cell, Info, Position, Prompt, Row, Status, Tile, Toast, Tone, Window, act, act0};
    let p = Player::from_slot(args.parse(0, "slot")?);
    let maps = ["de_mirage", "de_inferno", "de_nuke", "de_ancient", "de_anubis", "de_dust2", "de_train", "de_vertigo"];
    let mut w = Window::new("UI kit demo")
        .subtitle("every component at once")
        .accent(Accent::Gold)
        .position(Position::Right)
        .tab("Maps", true, act("uidemo_click", &"tab maps"))
        .tab("Weapons", false, act("uidemo_click", &"tab weapons"))
        .chip("All", true, act("uidemo_click", &"chip all"))
        .chip("Rifles", false, act("uidemo_click", &"chip rifles"))
        .text("Click anything: the demo plugin logs what it got.");
    for (i, m) in maps.iter().enumerate() {
        w = w.tile(Tile::new(&m[3..]).map(m).struck(i == 2).active(i == 0).on_click(act("uidemo_click", &format!("tile {m}"))));
    }
    for (i, gun) in ["ak47", "m4a1_silencer", "awp"].iter().enumerate() {
        w = w.row(
            Row::new(*gun)
                .subtitle("a weapon")
                .meta(format!("#{i}"))
                .weapon(gun)
                .tone(if i == 2 { Tone::Warn } else { Tone::Good })
                .on_click(act("uidemo_click", &format!("row {gun}")))
                .primary_button("Buy", act("uidemo_click", &format!("buy {gun}")))
                .danger_button("Drop", act("uidemo_click", &format!("drop {gun}"))),
        );
    }
    w.grid("Toggles", [Cell::new("Noclip").active(true).on_click(act0("uidemo_noclip")), Cell::new("God"), Cell::new("Disabled").disabled(true), Cell::new("Danger").danger()])
        .pager("1 / 3", None, Some(act("uidemo_click", &"next page")))
        .footer("footer text")
        .on_close(act("uidemo_click", &"closed"))
        .show(p);
    Status::new().badge("Demo").accent(Accent::Blue).segment("segment one", None).segment("good", Some(Tone::Good)).hint("!hud").show(p);
    Info::new("Match").accent(Accent::Green).right().line("Phase", "Live").line_tone("Score", "7 - 5", Some(Tone::Good)).bar(65.0, "Ready 7 / 10").show(p);
    Toast::new("Hello").text("from the UI kit").tone(Tone::Good).secs(30.0).show(p);
    Banner::new("Knife round").subtitle("winner picks the side").accent(Accent::Orange).secs(30.0).show(p);
    Prompt::new("Restart the round?").option_with("Yes", "6", 75.0, true, act("uidemo_click", &"vote yes")).option_with("No", "2", 25.0, false, act("uidemo_click", &"vote no")).footer("20s left").show(p);
    ctx.reply(format!("shown on slot {} (enabled for them: {})", p.slot, ui::enabled(p)));
    Ok(())
}

/// The blocks and the overlay: `!blocks` (tabs switch screens), `!blocks 5` for
/// the overlay alone, `!blocks off` to hide the overlay.
#[command("blocks", permission = "demo.info", usage = "[1-5|off]")]
fn blocks_cmd(ctx: &mut Ctx, args: Args) -> CmdResult {
    let Some(p) = ctx.caller().player() else {
        ctx.reply("in game only");
        return Ok(());
    };
    match args.get(0).unwrap_or("1") {
        "off" => {
            csrs::ui::close_overlay(p);
        }
        n => blocks_screen(ctx, p, n.parse().unwrap_or(1)),
    }
    Ok(())
}

#[handler]
fn blocks_tab(ctx: &mut Ctx, n: u8) {
    if let Some(p) = ctx.caller().player() {
        blocks_screen(ctx, p, n);
    }
}

fn blocks_screen(_ctx: &mut Ctx, p: Player, n: u8) {
    use csrs::teams::Side;
    use csrs::ui::{self, Accent, Block, Overlay, Place, Width, Window, act};
    let click = |what: &str| act("uidemo_click", &what.to_string());
    if n == 5 {
        ui::close(p);
        Overlay::new()
            .place(Place::TopRight)
            .width(Width::Small)
            .panel()
            .team(Side::T)
            .blocks("gap-2", [Block::stat("1:12", "Bomb").class("text-amber-300"), Block::stat("3", "Alive"), Block::stat("2", "Enemies").class("text-red-400")])
            .blocks("mt-2", [Block::bar("Defuse", "62%", 62.0).side(Side::Ct)])
            .show(p);
        Overlay::named("dial").place(Place::Left).width(Width::Small).blocks("", [Block::dial("0:35", "Bomb", 60.0)]).show(p);
        return;
    }
    let tabs = ["Loadout CT", "Loadout T", "Stats", "Free style", "Overlay"];
    let mut w = Window::new(match n {
        3 => "Match stats",
        4 => "Store",
        _ => "Your loadout",
    })
    .subtitle("Blocks demo: !blocks 1-5, !blocks off");
    for (i, t) in tabs.iter().enumerate() {
        w = w.tab(*t, i + 1 == n as usize, act("blocks_tab", &(i as u8 + 1)));
    }
    // Weapon renders are sized by height (`img-cover`): this HUD ignores `contains` on them.
    let card = |t: &str, gun: &str, price: &str| Block::card(t).weapon(gun).subtitle(price).class("img-cover").on_click(click(t));
    w = match n {
        1 | 2 => {
            let side = if n == 1 { Side::Ct } else { Side::T };
            w.team(side)
                .accent(if n == 1 { Accent::Blue } else { Accent::Orange })
                .blocks("", [Block::heading("Full buy · rifle")])
                .blocks("gap-3", [card("M4A1-S", "m4a1_silencer", "$2900").active(true), card("M4A4", "m4a1", "$3100"), card("FAMAS", "famas", "$1950"), card("AUG", "aug", "$3300").badge("new")])
                .blocks("mt-2", [Block::heading("Pistol")])
                .blocks("gap-3", [card("USP-S", "usp_silencer", "$200").active(true), card("P250", "p250", "$300"), card("Five-SeveN", "fiveseven", "$500"), card("Desert Eagle", "deagle", "$700")])
                .blocks("mt-4 items-center", [
                    Block::text("Snipers only for the players who asked: switch it on to get an AWP on full buys.").class("text-sm w-2/3"),
                    Block::button("Done").primary().on_click(click("done")),
                ])
        }
        3 => w
            .accent(Accent::Teal)
            .blocks("gap-3", [
                Block::stat("24", "Kills"),
                Block::stat("1.32", "K/D").class("text-emerald-400"),
                Block::stat("87", "ADR"),
                Block::stat("#3", "Rank").class("bg-amber-500/20 border-amber-400 text-amber-300"),
            ])
            .blocks("mt-4 gap-3", [Block::bar("Headshots", "48%", 48.0), Block::bar("Clutches won", "7 / 12", 58.0).side(Side::Ct)])
            .blocks("mt-4", [Block::heading("Next map")])
            .blocks("gap-3", [
                Block::tile("Mirage").map("de_mirage").subtitle("4 votes").active(true).on_click(click("mirage")),
                Block::tile("Inferno").map("de_inferno").subtitle("2 votes").on_click(click("inferno")),
                Block::tile("Nuke").map("de_nuke").subtitle("banned").class("grayscale opacity-60"),
            ]),
        _ => w
            .accent(Accent::Purple)
            .blocks("gap-2", [
                Block::chip("All").class("sel-bg-rose-500").on_click(click("all")),
                Block::chip("Rifles").class("sel-bg-rose-500").active(true).on_click(click("rifles")),
                Block::chip("SMGs").class("sel-bg-rose-500").on_click(click("smgs")),
                Block::chip("Heavy").class("sel-bg-rose-500").on_click(click("heavy")),
                Block::spacer().class("w-1/3"),
            ])
            .blocks("mt-4 gap-4", [
                Block::button("Daily drop")
                    .subtitle("Open it before the next map")
                    .class("w-2/3 h-32 bg-rose-600 hover:bg-rose-500 rounded-xl text-3xl font-black tracking-widest shadow-lg")
                    .on_click(click("drop")),
                Block::card("Butterfly").weapon("knife_butterfly").badge("rare").subtitle("Fade").class("bg-slate-900 border-fuchsia-400 rounded-xl hover:scale-105 hover:glow img-cover").on_click(click("knife")),
            ])
            .blocks("mt-4 gap-2", [
                Block::button("Accept").icon("check").class("bg-emerald-600 hover:bg-emerald-500 border-0 rounded-full").on_click(click("accept")),
                Block::button("Decline").icon("cancel").class("bg-transparent border-2 border-slate-500 hover:border-white rounded-full").on_click(click("decline")),
                Block::divider().class("w-1/12 bg-transparent"),
                Block::button("Later").class("bg-transparent text-slate-400 hover:text-white normal-case font-normal").on_click(click("later")),
            ]),
    };
    w.show(p);
}

#[handler]
fn uidemo_click(ctx: &mut Ctx, what: String) {
    info!("ui kit click from slot {:?}: {what}", ctx.caller().player().map(|p| p.slot));
}

#[handler]
fn uidemo_noclip(ctx: &mut Ctx) {
    info!("ui kit noclip cell clicked by {:?}", ctx.caller().player().map(|p| p.slot));
}

/// Spawns a layout's HUD entity and toggles classes for everyone:
/// `cr_hudshow panorama/layout/custom_game/x.xml [panel class on|off]...`
#[command("hudshow", permission = "demo.hp", usage = "<layout> [panel class on|off]...", min_args = 1)]
fn hudshow(ctx: &mut Ctx, args: Args) -> CmdResult {
    let layout = args.req(0, "layout")?;
    let hud = Hud::get(layout).ok_or("could not create the HUD entity")?;
    let mut i = 1;
    while let (Some(panel), Some(class), Some(on)) = (args.get(i), args.get(i + 1), args.get(i + 2)) {
        hud.set_class(None, panel, class, on == "on");
        i += 3;
    }
    ctx.reply(format!("HUD entity #{} for '{}'", hud.entity().index(), hud.layout()));
    Ok(())
}

// ---------------------------------------------------------------------------
// Actions: one declaration -> console, chat, UI and HTTP API
// ---------------------------------------------------------------------------

use csrs::action::{Link, Outcome, Row as ViewRow, View};

/// Set a player's health.
#[action(group = "fun", permission = "demo.hp", image = "i-health", confirm = "Set {target}'s health to {amount}?")]
fn sethp(ctx: &mut Ctx, target: Player, #[param(presets = "1,50,100,200", min = 1, max = 1000)] amount: i32) -> Outcome {
    let _ = ctx;
    let Some(pawn) = target.pawn() else { return Outcome::err(format!("{} is not alive", target.name())) };
    pawn.set_health(amount.clamp(1, 1000));
    Outcome::ok(format!("{} now has {amount} HP", target.name())).data(&serde_json::json!({ "slot": target.slot, "health": amount }))
}

/// Everyone on the server, with a button to heal them.
#[view(group = "fun", image = "i-player")]
fn roster(ctx: &mut Ctx) -> View {
    View::new("Players")
        .empty("Nobody is here")
        .rows(ctx.players().map(|p| {
            ViewRow::new(p.name())
                .subtitle(format!("slot {} · {} HP", p.slot, p.health()))
                .image("i-player")
                .field("slot", p.slot)
                .link(Link::new("Heal", "sethp", &[&format!("#{}", p.slot), "100"]).primary())
        }))
}

fn demo_maps(_ctx: &Ctx) -> Vec<csrs::action::Choice> {
    ["de_mirage", "de_inferno", "de_nuke", "de_ancient"]
        .iter()
        .map(|m| csrs::action::Choice { value: m.to_string(), label: m.trim_start_matches("de_").to_string(), image: csrs::ui::Image::map(m) })
        .collect()
}

/// Pick a map (dynamic choices with pictures; doesn't change anything).
#[action(group = "fun", title = "Pick a map", image = "i-votechangelevel")]
fn pickmap(ctx: &mut Ctx, #[param(choices_from = "demo_maps")] map: String) -> Outcome {
    let _ = ctx;
    Outcome::ok(format!("You picked {map}"))
}
