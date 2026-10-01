//! Showcase: a folder plugin (plugins/showcase/) exercising csrs features.
use csrs::prelude::*;

plugin! { name: "Showcase", author: "csrs" }

permissions! {
    "showcase.admin" => { default: op, description: "Showcase admin commands" },
}

#[derive(Serialize, Deserialize, csrs::Config)]
struct Config {
    motd: String,
}
impl Default for Config {
    fn default() -> Self {
        Config { motd: "welcome to the showcase".into() }
    }
}

#[on_load]
fn load(ctx: &mut Ctx) -> Result<()> {
    ctx.create_convar("showcase_amount", ConVarKind::Int, 5, "Showcase amount")?;
    let cfg: Config = ctx.config()?;
    info!("showcase loaded: motd='{}' amount={:?} dir={}", cfg.motd, ctx.convar_as::<i32>("showcase_amount"), ctx.plugin_dir().display());
    Ok(())
}

// --- command listener: block `echo blocked`, rewrite nothing else
#[command_listener("echo")]
fn echo_listener(_ctx: &mut Ctx, args: Args) -> HookResult {
    if args.get(0) == Some("blocked") {
        info!("listener blocked an echo");
        return HookResult::Handled;
    }
    HookResult::Continue
}

// --- event pre-hook: rename the weapon on every death
#[event_pre("player_death")]
fn death_pre(_ctx: &mut Ctx, ev: &Event) -> HookResult {
    ev.set_string("weapon", "rustknife");
    HookResult::Changed
}

// --- entity lifecycle (only counts our test entities)
#[on_entity_spawned]
fn spawned(ctx: &mut Ctx, e: Entity) -> Result<()> {
    if e.classname() == "logic_relay" {
        ctx.kv().incr("relays_spawned")?;
    }
    Ok(())
}

#[on_entity_deleted]
fn deleted(ctx: &mut Ctx, e: Entity) -> Result<()> {
    if e.classname() == "logic_relay" {
        ctx.kv().incr("relays_deleted")?;
    }
    Ok(())
}

// --- entity outputs
#[entity_output("logic_relay", "OnTrigger")]
fn relay_fired(ctx: &mut Ctx, out: Output) -> Result<HookResult> {
    let n = ctx.kv().incr("relay_outputs")?;
    info!("output {}:{} fired (#{n})", out.classname, out.output);
    Ok(HookResult::Continue)
}

// --- damage: optional god mode for a slot, and logging
#[on_take_damage]
fn damage(ctx: &mut Ctx, dmg: Damage) -> Result<HookResult> {
    let victim = dmg.victim_player();
    info!("damage {:.1} to {:?} (type {:#x})", dmg.damage(), victim.map(|p| p.name()), dmg.damage_type());
    if let Some(p) = victim
        && ctx.kv().get::<bool>(&format!("god_{}", p.slot)).unwrap_or(false)
    {
        return Ok(HookResult::Handled);
    }
    Ok(HookResult::Continue)
}

#[command("god", permission = "showcase.admin", usage = "<target> <on|off>")]
fn god(ctx: &mut Ctx, args: Args) -> CmdResult {
    let on = args.req(1, "on|off")? == "on";
    for p in ctx.targets(args.req(0, "target")?)? {
        ctx.kv().set(&format!("god_{}", p.slot), &on)?;
        ctx.reply(format!("god {} for {}", if on { "on" } else { "off" }, p.name()));
    }
    Ok(())
}

// --- the big test command
#[command("showcase", permission = "showcase.admin", usage = "<test>")]
fn showcase(ctx: &mut Ctx, args: Args) -> CmdResult {
    match args.req(0, "test")? {
        "relay" => {
            let relay = ctx.create_entity("logic_relay").ok_or("create failed")?;
            relay.spawn();
            relay.accept_input("Trigger", "", None, None);
            relay.remove();
            ctx.reply("relay created, triggered and removed");
        }
        "counts" => {
            let kv = ctx.kv();
            ctx.reply(format!(
                "relays spawned={} deleted={} outputs={}",
                kv.get::<i64>("relays_spawned").unwrap_or(0),
                kv.get::<i64>("relays_deleted").unwrap_or(0),
                kv.get::<i64>("relay_outputs").unwrap_or(0)
            ));
        }
        "convar" => {
            ctx.reply(format!("showcase_amount = {:?}", ctx.convar_as::<i32>("showcase_amount")));
            ctx.reply(format!("mp_roundtime = {:?}", ctx.convar("mp_roundtime")));
        }
        "t" => {
            let amount = ctx.convar("showcase_amount").unwrap_or_default();
            let text = ctx.t(None, "greeting", &[("name", "console"), ("amount", &amount)]);
            ctx.reply(text);
        }
        "econ" => {
            let who = 76561198000000042u64;
            let before: i64 = ctx.call("econ", "balance", &who)?;
            let after: i64 = ctx.call("econ", "add", &serde_json_like(who, 25))?;
            ctx.reply(format!("econ balance {before} -> {after}"));
        }
        "missing" => {
            let r: Result<i64> = ctx.call("nope", "balance", &1u64);
            ctx.reply(format!("call to missing plugin: {:?}", r.err()));
        }
        "give" => {
            for p in ctx.targets(args.req(1, "target")?)? {
                let w = p.give_item("weapon_deagle");
                ctx.reply(format!("gave deagle to {}: {:?}", p.name(), w.map(|e| e.classname())));
                let active = p.pawn().and_then(|pw| pw.active_weapon()).map(|e| e.classname());
                ctx.reply(format!("{} active weapon: {:?}", p.name(), active));
            }
        }
        "strip" => {
            for p in ctx.targets(args.req(1, "target")?)? {
                ctx.reply(format!("remove_weapons {}: {}", p.name(), p.remove_weapons()));
            }
        }
        "drop" => {
            for p in ctx.targets(args.req(1, "target")?)? {
                ctx.reply(format!("drop {}: {}", p.name(), p.drop_active_weapon()));
            }
        }
        "switch" => {
            for p in ctx.targets(args.req(1, "target")?)? {
                let to = if p.team() == Team::Terrorist { Team::CounterTerrorist } else { Team::Terrorist };
                p.switch_team(to);
                ctx.reply(format!("{} -> {:?} (alive={})", p.name(), p.team(), p.is_alive()));
            }
        }
        "kick" => {
            for p in ctx.targets(args.req(1, "target")?)? {
                ctx.reply(format!("kicking {}", p.name()));
                p.kick("showcase kick test");
            }
        }
        "maptimer" => {
            ctx.schedule_in_map(Duration::from_secs(20), "map_timer", &"should not fire after a map change")?;
            ctx.schedule_in(Duration::from_secs(20), "map_timer", &"survives map changes")?;
            ctx.reply("scheduled a map-bound and a normal timer (20s)");
        }
        "menu" => {
            let p = ctx.targets(args.req(1, "target")?)?[0];
            let r = Menu::new("Showcase").item("One", "picked", &1)?.item("Two", "picked", &2)?.show(p);
            ctx.reply(format!("menu for {}: {:?}", p.name(), r.err()));
        }
        other => return Err(format!("unknown test '{other}'").into()),
    }
    Ok(())
}

fn serde_json_like(steamid: u64, amount: i64) -> AddReq {
    AddReq { steamid, amount }
}

#[derive(Serialize)]
struct AddReq {
    steamid: u64,
    amount: i64,
}

#[handler]
fn map_timer(_ctx: &mut Ctx, text: String) {
    info!("map timer fired: {text}");
}

#[handler]
fn picked(ctx: &mut Ctx, n: i32) {
    ctx.reply(format!("you picked {n}"));
}

// --- per-player visibility: hide our own test relays from everyone (cheap per tick)
#[on_check_transmit]
fn transmit(ctx: &mut Ctx, t: Transmit) {
    let Some(hidden) = ctx.kv().get::<i32>("hidden_entity") else { return };
    for v in t.players() {
        v.hide(hidden);
    }
}

// --- generated schema classes + typed events
#[event]
fn typed_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) -> Result<()> {
    let victim = ev.userid().map(|p| p.name()).unwrap_or_default();
    info!("typed death: {victim} by {:?} with {} (headshot={})", ev.attacker().map(|p| p.name()), ev.weapon(), ev.headshot());
    ctx.kv().incr("typed_deaths")?;
    Ok(())
}

#[event_pre]
fn typed_round_pre(_ctx: &mut Ctx, ev: events::EventRoundStart) -> HookResult {
    info!("typed pre round_start: timelimit={} objective='{}'", ev.timelimit(), ev.objective());
    HookResult::Continue
}

#[command("schema", permission = "showcase.admin", usage = "<target>", min_args = 1)]
fn schema_test(ctx: &mut Ctx, args: Args) -> CmdResult {
    use schema::*;
    for p in ctx.targets(args.req(0, "target")?)? {
        let c = CCSPlayerController::from(p.controller().ok_or("no controller")?);
        let pawn = c.player_pawn().ok_or("no pawn")?;
        let ws = pawn.weapon_services().ok_or("no weapon services")?;
        let weapons: Vec<String> = ws.my_weapons().iter().flatten().map(|w| format!("{}(clip {})", w.as_entity().classname(), w.clip1())).collect();
        ctx.reply(format!(
            "{}: hp={} armor={} move={:?} alive={} money={:?} weapons=[{}]",
            p.name(),
            pawn.health(),
            pawn.armor_value(),
            pawn.move_type(),
            c.pawn_is_alive(),
            c.in_game_money_services().map(|m| m.account()),
            weapons.join(", ")
        ));
        pawn.set_health(pawn.health() + 23);
        if pawn.move_type() == MoveType_t::MOVETYPE_WALK {
            pawn.set_move_type(MoveType_t::MOVETYPE_NOCLIP);
        }
        ctx.reply(format!("  -> hp={} move={:?}", pawn.health(), pawn.move_type()));
    }
    Ok(())
}
