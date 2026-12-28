//! inventory — skins, knives, gloves, agents, music kits, pins, pets and StatTrak from
//! inventory.cstrike.app. A csrs port of Ian Lucas's Inventory Simulator (MIT).
//!
//! Players pick their loadout on the website; the plugin fetches it when they
//! join (`!ws` refreshes) and makes the game hand out those items.

mod model;
mod natives;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use csrs::action::{Link, Outcome, Rest, Row as ViewRow, SteamId, View};
use csrs::prelude::*;
use csrs::schema::*;
use csrs::time::unix_now;
use csrs::weapons;

use model::{Equipped, TEAM_CT, TEAM_T};
use natives::{FALLBACK_TEAM, FIRST_ITEM_ID, GIVEN_PETS, INVENTORIES};

plugin! { name: "Inventory", author: "csrs (port of Inventory Simulator by Ian Lucas)", description: "Skins from inventory.cstrike.app", chat_prefix: "{lime}[Inventory]{default}" }

permissions! {
    "inventory.ws" => { default: true, description: "Refresh your inventory with !ws" },
    "inventory.admin" => { default: op, description: "Inventory diagnostics" },
}

#[derive(Serialize, Deserialize, Clone, csrs::Config)]
#[serde(default)]
struct Config {
    /// Inventory Simulator service.
    url: String,
    /// Let players refresh with !ws.
    ws_enabled: bool,
    /// Seconds between !ws uses per player.
    ws_cooldown: u64,
    /// Use the other team's item when the player has none for their team.
    fallback_team: bool,
    /// Don't count bot kills on StatTrak.
    stattrak_ignore_bots: bool,
    /// Seconds between automatic loadout checks per player (0 = only on join / !ws).
    refresh_interval: u64,
    /// Swap changed weapons, gloves and agent right away instead of on next spawn.
    apply_immediately: bool,
    /// Allow !spray (sprays your website graffiti where you look).
    spray_enabled: bool,
    /// Seconds between !spray uses per player.
    spray_cooldown: u64,
    /// Replace the normal spray's decal with your website graffiti.
    spray_changer: bool,
    /// Spray by pressing the use key (E) while looking at a wall.
    spray_on_use: bool,
    /// Let players' pet chickens on the server (a changed pet shows from the next round).
    pets: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            url: "https://inventory.cstrike.app".into(),
            ws_enabled: true,
            ws_cooldown: 30,
            fallback_team: false,
            stattrak_ignore_bots: true,
            refresh_interval: 20,
            apply_immediately: true,
            spray_enabled: true,
            spray_cooldown: 30,
            spray_changer: true,
            spray_on_use: false,
            pets: true,
        }
    }
}

const KV_INVENTORIES: &str = "inventories";
/// Pets given with `!wspet`, until the server restarts.
const KV_GIVEN_PETS: &str = "given_pets";
const KV_POLL_TIMER: &str = "poll_timer";
/// How long one request to the website may take.
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
/// A refresh pass is running (the next one waits for it).
static POLLING: AtomicBool = AtomicBool::new(false);

fn config(ctx: &Ctx) -> Config {
    ctx.config_or_default()
}

fn body_hash(body: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut h);
    h.finish()
}

fn save_inventories(ctx: &Ctx) -> Result<()> {
    let snapshot: HashMap<u64, Equipped> = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).clone().unwrap_or_default();
    ctx.kv().set(KV_INVENTORIES, &snapshot)
}

/// Where the service has a player's equipped items.
fn equipped_url(service: &str, steamid: u64) -> String {
    format!("{}/api/equipped/v5/{steamid}.json", service.trim_end_matches('/'))
}

/// The HTTP client for the website (requests give up after [`HTTP_TIMEOUT`]).
fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(HTTP_TIMEOUT)).build().into()
}

/// The body of a GET (blocks: background threads only).
fn get_text(agent: &ureq::Agent, url: &str) -> std::result::Result<String, String> {
    agent.get(url).call().map_err(|e| e.to_string()).and_then(|mut r| r.body_mut().read_to_string().map_err(|e| e.to_string()))
}

/// Fetches a player's equipped items in the background.
fn fetch(ctx: &Ctx, player: Player, manual: bool) {
    let steamid = player.steamid();
    if steamid == 0 {
        return;
    }
    let poster = ctx.poster();
    let url = equipped_url(&config(ctx).url, steamid);
    ctx.spawn(move || {
        let _ = match get_text(&agent(), &url) {
            Ok(body) => poster.post("inventory_fetched", &(player.slot, steamid, body, manual)),
            Err(e) => poster.post("inventory_failed", &(player.slot, steamid, e, manual)),
        };
    });
}

/// The automatic refresh every `refresh_interval` (replacing the previous one).
fn schedule_polling(ctx: &Ctx, cfg: &Config) -> Result<()> {
    ctx.cancel_kept_timer(KV_POLL_TIMER);
    if cfg.refresh_interval > 0 {
        ctx.keep_timer(KV_POLL_TIMER, ctx.schedule_every(Duration::from_secs(cfg.refresh_interval), "poll_inventories", &()))?;
    }
    Ok(())
}

#[on_load]
fn load(ctx: &mut Ctx) -> Result<()> {
    let cfg = config(ctx);
    FALLBACK_TEAM.store(cfg.fallback_team, Ordering::Relaxed);
    schedule_polling(ctx, &cfg)?;
    let saved: HashMap<u64, Equipped> = ctx.kv().get(KV_INVENTORIES).unwrap_or_default();
    *INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()) = Some(saved);
    *GIVEN_PETS.lock().unwrap_or_else(|p| p.into_inner()) = Some(ctx.kv().get(KV_GIVEN_PETS).unwrap_or_default());
    natives::init(ctx)?;
    // Players already on the server (plugin loaded or reloaded mid-game).
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let known = INVENTORIES.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|m| m.contains_key(&p.steamid()));
        if known {
            natives::send_inventory_update(p);
        } else {
            fetch(ctx, p, false);
        }
    }
    info!("inventory ready ({} cached)", INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|m| m.len()).unwrap_or(0));
    Ok(())
}

#[on_config_change]
fn settings_changed(ctx: &mut Ctx) -> Result<()> {
    let cfg = config(ctx);
    FALLBACK_TEAM.store(cfg.fallback_team, Ordering::Relaxed);
    schedule_polling(ctx, &cfg)
}

#[on_unload]
fn unload(ctx: &mut Ctx) -> Result<()> {
    natives::shutdown();
    save_inventories(ctx)
}

#[on_player_connect]
fn connected(ctx: &mut Ctx, player: Player) -> Result<()> {
    if !player.is_bot() {
        fetch(ctx, player, false);
    }
    Ok(())
}

#[on_player_disconnect]
fn disconnected(ctx: &mut Ctx, player: Player) -> Result<()> {
    let steamid = player.steamid();
    if steamid != 0 {
        INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).remove(&steamid);
        save_inventories(ctx)?;
    }
    Ok(())
}

#[handler]
fn inventory_fetched(ctx: &mut Ctx, data: (i32, u64, String, bool)) -> Result<()> {
    let (slot, steamid, body, manual) = data;
    let equipped: Equipped = match serde_json::from_str(&body) {
        Ok(e) => e,
        Err(e) => {
            failed(ctx, slot, steamid, &format!("bad inventory: {e}"), manual);
            return Ok(());
        }
    };
    let old = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(steamid, equipped.clone());
    save_inventories(ctx)?;
    let player = Player::from_slot(slot);
    if player.is_connected() && player.steamid() == steamid {
        player.data().set("inv_hash", &body_hash(&body))?;
        natives::send_inventory_update(player);
        let cfg = config(ctx);
        if manual && cfg.apply_immediately {
            regive(ctx, player, &equipped, old.as_ref())?;
        }
        let key = if manual { "ws_done" } else { "loaded" };
        if manual && csrs::ui::enabled(player) {
            skins_toast(ctx, player);
        } else {
            ctx.tell(player, key, &[("url", &cfg.url)]);
        }
    }
    Ok(())
}

/// Automatic refresh: re-checks every human player's loadout in one
/// background pass; skipped while the previous pass still runs.
#[handler]
fn poll_inventories(ctx: &mut Ctx) {
    let targets: Vec<(i32, u64)> = ctx.players().filter(|p| !p.is_bot() && p.steamid() != 0).map(|p| (p.slot, p.steamid())).collect();
    if targets.is_empty() || POLLING.swap(true, Ordering::AcqRel) {
        return;
    }
    let service = config(ctx).url;
    let poster = ctx.poster();
    ctx.spawn(move || {
        struct Done;
        impl Drop for Done {
            fn drop(&mut self) {
                POLLING.store(false, Ordering::Release);
            }
        }
        let _done = Done;
        let agent = agent();
        for (slot, steamid) in targets {
            if csrs::shutting_down() {
                return;
            }
            if let Ok(body) = get_text(&agent, &equipped_url(&service, steamid)) {
                let _ = poster.post("inventory_polled", &(slot, steamid, body));
            }
        }
    });
}

#[handler]
fn inventory_polled(ctx: &mut Ctx, data: (i32, u64, String)) -> Result<()> {
    let (slot, steamid, body) = data;
    let player = Player::from_slot(slot);
    if !player.is_connected() || player.steamid() != steamid {
        return Ok(());
    }
    let hash = body_hash(&body);
    if player.data().get::<u64>("inv_hash") == Some(hash) {
        return Ok(());
    }
    let equipped: Equipped = serde_json::from_str(&body)?;
    let old = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(steamid, equipped.clone());
    player.data().set("inv_hash", &hash)?;
    save_inventories(ctx)?;
    natives::send_inventory_update(player);
    if old.is_some() {
        if config(ctx).apply_immediately {
            regive(ctx, player, &equipped, old.as_ref())?;
        }
        if csrs::ui::enabled(player) {
            skins_toast(ctx, player);
        } else {
            ctx.tell(player, "auto_updated", &[]);
        }
    }
    Ok(())
}

/// "Loadout updated" as a UI kit toast.
fn skins_toast(ctx: &Ctx, player: Player) {
    let text = if config(ctx).apply_immediately { "ui_toast_skins_now" } else { "ui_toast_skins_spawn" };
    csrs::ui::Toast::new(ctx.t(Some(player), "ui_toast_skins", &[])).text(ctx.t(Some(player), text, &[])).tone(csrs::ui::Tone::Good).show(player);
}

fn same(a: Option<&model::Item>, b: Option<&model::Item>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.hash.is_some() && x.hash == y.hash,
        _ => false,
    }
}

/// Applies loadout changes right away: agent, gloves, and held weapons/knife.
fn regive(ctx: &Ctx, player: Player, new: &Equipped, old: Option<&Equipped>) -> Result<()> {
    let Some(pawn) = player.pawn().filter(|p| p.is_alive()) else { return Ok(()) };
    let team = player.team() as u8;
    let fallback = config(ctx).fallback_team;
    if !same(new.agents.get(&team), old.and_then(|o| o.agents.get(&team))) {
        natives::refresh_agent(pawn);
    }
    if !same(new.glove(team, fallback), old.and_then(|o| o.glove(team, fallback))) {
        ctx.post("gloves_step1", &player.slot)?;
    }
    let Some(ws) = CCSPlayerPawn::try_from(pawn).ok().and_then(|p| p.weapon_services()) else { return Ok(()) };
    let active = pawn.active_weapon().map(|w| w.handle());
    let steam_low = player.account_id();
    let mut targets = Vec::new();
    for weapon in ws.my_weapons().iter().flatten() {
        let ent = weapon.as_entity();
        let econ = unsafe { CEconEntity::from_entity(ent) };
        if econ.original_owner_xuid_low() != steam_low {
            continue;
        }
        let Some(def) = weapons::def_of(ent) else { continue };
        let Some((name, loadout_slot)) = natives::item_definition(def) else { continue };
        let Some(held) = model::held_in(loadout_slot) else { continue };
        let is_knife = held == weapons::Slot::Melee;
        let (now, before) = if is_knife {
            (new.knife(team, fallback), old.and_then(|o| o.knife(team, fallback)))
        } else {
            (new.weapon(team, def, fallback), old.and_then(|o| o.weapon(team, def, fallback)))
        };
        if same(now, before) {
            continue;
        }
        let give = if is_knife { "weapon_knife".to_string() } else { name };
        let reserve = weapon.reserve_ammo().get(0).unwrap_or(0);
        targets.push((ent, give, weapon.clip1(), reserve, active == Some(ent.handle()), held.command()));
    }
    for (ent, give, clip, reserve, was_active, slot_cmd) in targets {
        natives::drop_weapon(pawn, ent);
        ent.remove();
        if let Some(new_weapon) = player.give_item(&give) {
            ctx.schedule_in(Duration::from_millis(500), "restore_ammo", &(new_weapon.handle(), clip, reserve, player.slot, was_active, slot_cmd.to_string()))?;
        }
    }
    Ok(())
}

#[handler]
fn restore_ammo(_ctx: &mut Ctx, data: (u32, i32, i32, i32, bool, String)) {
    let (handle, clip, reserve, slot, was_active, slot_cmd) = data;
    if let Some(w) = Entity::from_handle(handle).and_then(|e| unsafe { CBasePlayerWeapon::from_ptr(e.as_ptr()) }) {
        if clip >= 0 {
            w.set_clip1(clip);
        }
        w.reserve_ammo().set(0, reserve);
    }
    if was_active {
        Player::from_slot(slot).client_command(&slot_cmd);
    }
}

// --- graffiti -------------------------------------------------------------

fn graffiti(steamid: u64) -> Option<model::Item> {
    let g = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_ref()?.get(&steamid)?.graffiti.clone()?;
    (g.def.is_some() && g.tint.is_some() && g.charges != Some(0)).then_some(g)
}

/// Sprays the player's website graffiti where they are looking.
fn spray_now(ctx: &Ctx, player: Player) -> Result<bool> {
    let Some(item) = graffiti(player.steamid()) else { return Ok(false) };
    let Some(pawn) = player.pawn().filter(|p| p.is_alive()) else { return Ok(false) };
    let Some((end, normal)) = natives::spray_trace(pawn) else { return Ok(false) };
    // Player pawns always carry CCSPlayer_MovementServices.
    let left = CCSPlayerPawn::try_from(pawn)
        .ok()
        .and_then(|p| p.movement_services())
        .map(|m| unsafe { m.cast::<CCSPlayer_MovementServices>() }.left())
        .unwrap_or_default();
    let decal_ent = ctx.create_entity("player_spray_decal").ok_or("could not create a player_spray_decal")?;
    let decal = unsafe { CPlayerSprayDecal::from_entity(decal_ent) };
    decal.set_end_pos(end);
    decal.set_start(end);
    decal.set_left(left);
    decal.set_normal(normal);
    decal.set_account_id(player.account_id());
    decal.set_player(item.def.unwrap_or(0) as i32);
    decal.set_tint_id(item.tint.unwrap_or(0));
    decal_ent.spawn();
    player.play_sound("sounds/items/spraycan_spray.vsnd");
    if let Some(inv) = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|m| m.get_mut(&player.steamid()))
        && let Some(g) = inv.graffiti.as_mut()
        && let Some(c) = g.charges.as_mut()
    {
        *c = (*c - 1).max(0);
    }
    Ok(true)
}

fn spray_cooldown_left(cfg: &Config, player: Player) -> u64 {
    let last: u64 = player.data().get("sprayed_at").unwrap_or(0);
    (last + cfg.spray_cooldown).saturating_sub(unix_now())
}

/// Spray your equipped graffiti where you are looking.
#[action(player_only, image = "i-sticker", order = 2, when = "spraying_enabled")]
fn spray(ctx: &mut Ctx) -> Outcome {
    let player = ctx.caller().player_only();
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(player), key, args);
    let cfg = config(ctx);
    if !cfg.spray_enabled {
        return Outcome::err(t("spray_disabled", &[]));
    }
    let wait = spray_cooldown_left(&cfg, player);
    if wait > 0 {
        return Outcome::err(t("spray_cooldown", &[("secs", &wait.to_string())]));
    }
    if graffiti(player.steamid()).is_none() {
        return Outcome::err(t("spray_none", &[]));
    }
    match spray_now(ctx, player) {
        Ok(true) => {
            let _ = player.data().set("sprayed_at", &unix_now());
            Outcome::ok(t("spray_done", &[]))
        }
        Ok(false) => Outcome::err(t("spray_blocked", &[])),
        Err(e) => {
            warn!("spraying: {}", e.message());
            Outcome::err(t("spray_failed", &[]))
        }
    }
}

/// Spray changer: the game's own spray gets the player's website graffiti.
#[on_entity_created]
fn entity_created(ctx: &mut Ctx, e: Entity) -> Result<()> {
    if e.classname() == "player_spray_decal" && config(ctx).spray_changer {
        ctx.post("fix_spray", &e.handle())?;
    }
    Ok(())
}

#[handler]
fn fix_spray(ctx: &mut Ctx, handle: u32) {
    let Some(e) = Entity::from_handle(handle) else { return };
    let decal = unsafe { CPlayerSprayDecal::from_entity(e) };
    let account = decal.account_id();
    if account == 0 {
        return;
    }
    let Some(player) = ctx.players().find(|p| p.account_id() == account) else { return };
    if let Some(item) = graffiti(player.steamid()) {
        decal.set_player(item.def.unwrap_or(0) as i32);
        decal.set_tint_id(item.tint.unwrap_or(0));
    }
}

// --- pets -----------------------------------------------------------------

/// The game makes each player's pet at the start of the round, from the item
/// `GetItemInLoadout` gives it. Its colour is on the model, so it is set here:
/// right away, because players only read it when the pet first reaches them.
#[on_entity_spawned]
fn entity_spawned(ctx: &mut Ctx, e: Entity) -> Result<()> {
    if e.classname() == "chicken" {
        paint_pet(e);
        ctx.post("pet_spawned", &e.handle())?;
    }
    Ok(())
}

/// Once the game is done making the pet: the colour again, in case the game
/// only said whose pet it is by now, or away with it when pets are off.
#[handler]
fn pet_spawned(ctx: &mut Ctx, handle: u32) {
    let Some(e) = Entity::from_handle(handle) else { return };
    if config(ctx).pets {
        paint_pet(e);
    } else if pet_owner(e).is_some() {
        e.remove();
    }
}

/// Whose pet a chicken is (the map's own chickens are nobody's).
fn pet_owner(chicken: Entity) -> Option<Player> {
    csrs::entity::Controller::from(chicken.cast::<CChicken>()?.owner()?).player()
}

/// Gives a player's pet its colour.
fn paint_pet(chicken: Entity) {
    let Some(owner) = pet_owner(chicken) else { return };
    let Some(group) = natives::pet_of(owner.steamid()).map(|pet| pet.material_group()) else { return };
    // A chicken is a model, and a model's scene node is always a CSkeletonInstance.
    if let Some(node) = chicken.base().body_component().and_then(|b| b.scene_node()) {
        let skeleton = unsafe { node.cast::<CSkeletonInstance>() };
        if skeleton.material_group() != group {
            skeleton.set_material_group(group);
        }
    }
}

/// Give a player a pet chicken, whatever they have on the website (`off` takes it back).
///
/// It lasts until the server restarts and shows from the next round.
#[action(permission = "inventory.admin", image = "i-plus", order = 11)]
fn wspet(
    ctx: &mut Ctx,
    #[param(title = "Player")] player: Player,
    #[param(title = "Pet", choices = "catalana,polish,silkie,chick,egg,off")] pet: String,
    #[param(title = "Colour (0: the usual one)", default = 0, min = 0, max = 13)] colour: u32,
    #[param(title = "Stage of a breed", default = "hen", choices = "hen,pullet")] stage: String,
    #[param(title = "Name")] name: Option<Rest>,
) -> Outcome {
    let who = player.name();
    let steamid = player.steamid();
    if player.is_bot() || steamid == 0 {
        return Outcome::err(ctx.tr("pet_bot", &[]));
    }
    if !config(ctx).pets {
        return Outcome::err(ctx.tr("pet_disabled", &[]));
    }
    let given = match model::PetKind::from_name(&pet) {
        None => None,
        Some(kind) => {
            if kind.colours() > 0 && colour > kind.colours() {
                return Outcome::err(ctx.tr("pet_colours", &[("pet", &pet), ("max", &kind.colours().to_string())]));
            }
            let name = name.map(|n| n.0.trim().to_string()).unwrap_or_default();
            if name.chars().count() > model::PET_NAME_MAX {
                return Outcome::err(ctx.tr("pet_name_long", &[("max", &model::PET_NAME_MAX.to_string())]));
            }
            // The seed is the pet's shade, from 1 to 100000.
            let seed = csrs::rng::Rng::from_time().below(100_000) as i32 + 1;
            Some(model::Item::pet(kind, colour, stage == "pullet", &name, seed))
        }
    };
    let key = if given.is_some() { "pet_given" } else { "pet_taken" };
    let saved = {
        let mut guard = GIVEN_PETS.lock().unwrap_or_else(|p| p.into_inner());
        let pets = guard.get_or_insert_with(HashMap::new);
        match given {
            Some(item) => pets.insert(steamid, item),
            None => pets.remove(&steamid),
        };
        pets.clone()
    };
    if let Err(e) = ctx.kv().set(KV_GIVEN_PETS, &saved) {
        warn!("keeping the given pets: {}", e.message());
    }
    natives::send_inventory_update(player);
    Outcome::ok(ctx.tr(key, &[("player", &who), ("pet", &pet)]))
}

/// Spray on use: pressing E while looking at a wall sprays (optional).
#[on_tick]
fn tick(ctx: &mut Ctx) -> Result<()> {
    let c = ctx.config_shared::<Config>();
    if !c.spray_on_use || !c.spray_enabled {
        return Ok(());
    }
    for player in ctx.players().filter(|p| !p.is_bot()) {
        let Some(pawn) = player.pawn().filter(|p| p.is_alive()) else { continue };
        let Some(buttons) = CCSPlayerPawn::try_from(pawn)
            .ok()
            .and_then(|p| p.movement_services())
            .and_then(|m| m.buttons())
            .and_then(|b| b.button_states().get(0))
        else {
            continue;
        };
        let pressed = buttons & InputBitMask_t::IN_USE.0 as u64 != 0;
        let was: bool = player.data().get("use_down").unwrap_or(false);
        if pressed != was {
            player.data().set("use_down", &pressed)?;
        }
        if !pressed || was || spray_cooldown_left(&c, player) > 0 {
            continue;
        }
        if let Ok(cs) = CCSPlayerPawn::try_from(pawn)
            && (cs.is_buy_menu_open() || cs.is_defusing())
        {
            continue;
        }
        if pawn.active_weapon().is_some_and(|w| w.classname() == "weapon_c4") {
            continue;
        }
        if spray_now(ctx, player)? {
            player.data().set("sprayed_at", &unix_now())?;
        }
    }
    Ok(())
}

#[handler]
fn inventory_failed(ctx: &mut Ctx, data: (i32, u64, String, bool)) {
    let (slot, steamid, error, manual) = data;
    failed(ctx, slot, steamid, &error, manual);
}

/// A fetch that brought no inventory: logged, and the player hears it if they asked (`!ws`).
fn failed(ctx: &Ctx, slot: i32, steamid: u64, error: &str, manual: bool) {
    warn!("fetching inventory of {steamid} failed: {error}");
    let player = Player::from_slot(slot);
    if manual && player.is_connected() && player.steamid() == steamid {
        ctx.tell(player, "fetch_failed", &[("error", error)]);
    }
}

/// Refresh your skins from the website now.
#[action(permission = "inventory.ws", player_only, image = "i-refresh", order = 1, when = "refresh_enabled")]
fn ws(ctx: &mut Ctx) -> Outcome {
    let player = ctx.caller().player_only();
    let cfg = config(ctx);
    if !cfg.ws_enabled {
        return Outcome::err(ctx.t(Some(player), "ws_disabled", &[]));
    }
    let last: u64 = player.data().get("refreshed_at").unwrap_or(0);
    let wait = (last + cfg.ws_cooldown).saturating_sub(unix_now());
    if wait > 0 {
        return Outcome::err(ctx.t(Some(player), "ws_cooldown", &[("secs", &wait.to_string())]));
    }
    let _ = player.data().set("refreshed_at", &unix_now());
    fetch(ctx, player, true);
    Outcome::ok(ctx.t(Some(player), "ws_refreshing", &[("url", &cfg.url)]))
}

/// Gloves only show after re-creating the wearables once the pawn spawned.
#[event]
fn player_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    let Some(player) = ev.userid() else { return Ok(()) };
    if player.is_bot() {
        return Ok(());
    }
    // The game may only have the player's items now: check the offsets and apply.
    if natives::offsets_unchecked() {
        natives::send_inventory_update(player);
    }
    let team = player.team() as u8;
    let fallback = config(ctx).fallback_team;
    let has_gloves = INVENTORIES
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .and_then(|m| m.get(&player.steamid()))
        .is_some_and(|e| e.glove(team, fallback).is_some());
    if has_gloves {
        ctx.post("gloves_step1", &player.slot)?;
    }
    Ok(())
}

#[handler]
fn gloves_step1(ctx: &mut Ctx, slot: i32) -> Result<()> {
    if let Some(pawn) = Player::from_slot(slot).pawn() {
        pawn.accept_input("SetBodygroup", "first_or_third_person,0", None, None);
        ctx.post("gloves_step2", &slot)?;
    }
    Ok(())
}

#[handler]
fn gloves_step2(_ctx: &mut Ctx, slot: i32) {
    let Some(pawn) = Player::from_slot(slot).pawn() else { return };
    natives::update_wearables(pawn);
    if let Ok(cs) = CCSPlayerPawn::try_from(pawn) {
        cs.set_econ_gloves_changed(cs.econ_gloves_changed().wrapping_add(1));
    }
}

/// StatTrak: count kills on the attacker's custom weapon.
#[event_pre]
fn player_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) -> Result<HookResult> {
    let (Some(attacker), Some(victim)) = (ev.attacker(), ev.userid()) else { return Ok(HookResult::Continue) };
    if attacker == victim || attacker.is_bot() {
        return Ok(HookResult::Continue);
    }
    if victim.is_bot() && config(ctx).stattrak_ignore_bots {
        return Ok(HookResult::Continue);
    }
    let Some(weapon) = attacker.pawn().and_then(|p| p.active_weapon()) else { return Ok(HookResult::Continue) };
    let Some(view) = unsafe { CEconEntity::from_entity(weapon) }.attribute_manager().and_then(|m| m.item()) else {
        return Ok(HookResult::Continue);
    };
    if view.item_id() < FIRST_ITEM_ID {
        return Ok(HookResult::Continue);
    }
    let team = attacker.team() as u8;
    if team != TEAM_T && team != TEAM_CT {
        return Ok(HookResult::Continue);
    }
    let is_knife = weapons::is_knife(&weapon.classname());
    let new_count = {
        let mut guard = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner());
        let Some(item) = guard.as_mut().and_then(|m| m.get_mut(&attacker.steamid())).and_then(|e| e.weapon_mut(team, view.item_definition_index(), is_knife))
        else {
            return Ok(HookResult::Continue);
        };
        match item.stattrak {
            Some(n) if n >= 0 => {
                item.stattrak = Some(n + 1);
                n + 1
            }
            _ => return Ok(HookResult::Continue),
        }
    };
    if let Some(list) = view.networked_dynamic_attributes() {
        natives::set_attribute(list.as_ptr(), "kill eater", f32::from_bits(new_count as u32));
    }
    save_inventories(ctx)?;
    Ok(HookResult::Continue)
}


// ---------------------------------------------------------------------------
// Loadout view and admin check (console, chat, !menu and HTTP API)
// ---------------------------------------------------------------------------

/// A readable name for an item definition (`ak47`, `knife_karambit`, ...).
fn def_name(def: Option<u16>) -> String {
    let Some(def) = def else { return "?".into() };
    natives::item_definition(def).map(|(n, _)| n.trim_start_matches("weapon_").to_string()).unwrap_or_else(|| format!("#{def}"))
}

/// `ak47, m4a1_silencer, +3` for a set of items.
fn names<'a>(items: impl Iterator<Item = &'a model::Item>, max: usize) -> String {
    let mut defs: Vec<Option<u16>> = items.map(|i| i.def).collect();
    defs.sort();
    let all: Vec<String> = defs.into_iter().map(def_name).collect();
    let mut shown = all.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if all.len() > max {
        shown += &format!(", +{}", all.len() - max);
    }
    shown
}

/// Lines describing a loadout, for `wscheck`.
fn loadout_lines(ctx: &Ctx, player: Option<Player>, e: &Equipped) -> Vec<String> {
    let t = |key: &str| ctx.t(player, key, &[]);
    let none = t("loadout_none");
    let or_none = |s: String| if s.is_empty() { none.clone() } else { s };
    let team_items = |m: &HashMap<u8, model::Item>| {
        let mut v: Vec<(&u8, &model::Item)> = m.iter().collect();
        v.sort_by_key(|(k, _)| **k);
        v.iter()
            .map(|(team, i)| format!("{} {}", if **team == TEAM_CT { "CT" } else { "T" }, def_name(i.def)))
            .collect::<Vec<_>>()
            .join(" · ")
    };
    let single = |i: &Option<model::Item>| i.as_ref().map(|i| def_name(i.def)).unwrap_or_default();
    // Music kits and graffiti are told apart by other fields than `def`: just say they're there.
    let extras = [(e.music_kit.is_some(), t("loadout_music")), (e.collectible.is_some(), format!("{} {}", t("loadout_pin"), single(&e.collectible))), (e.graffiti.is_some(), t("loadout_graffiti")), (e.pet.is_some(), t("loadout_pet"))]
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect::<Vec<_>>()
        .join(" · ");
    [
        (t("loadout_ct"), names(e.ct_weapons.values(), 6)),
        (t("loadout_t"), names(e.t_weapons.values(), 6)),
        (t("loadout_knives"), team_items(&e.knives)),
        (t("loadout_gloves"), team_items(&e.gloves)),
        (t("loadout_agents"), team_items(&e.agents)),
        (t("loadout_extras"), extras),
    ]
    .into_iter()
    .map(|(title, items)| format!("{title}: {}", or_none(items)))
    .collect()
}

/// The player's corner of `!menu`: their loadout, a refresh and the spray.
/// Tiles for actions that are off (`when`) or not allowed don't show.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<csrs::ui::MenuEntry> {
    use csrs::ui::MenuEntry;
    let t = |k: &str| ctx.t(Some(p), k, &[]);
    vec![
        MenuEntry::action(t("action.loadout"), "loadout").subtitle(t("action.loadout.summary")).section("me").weapon("ak47").order(0),
        MenuEntry::action(t("action.ws"), "ws").subtitle(t("action.ws.summary")).section("me").icon("refresh").order(1),
        MenuEntry::action(t("action.spray"), "spray").subtitle(t("action.spray.summary")).section("me").icon("sticker").order(2),
    ]
}

#[view(image = "w-ak47", order = 0)]
fn loadout(ctx: &mut Ctx) -> View {
    let c = config(ctx);
    let player = ctx.caller().player();
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(player, key, args);
    let when = if c.refresh_interval > 0 { t("loadout_when_auto", &[("secs", &c.refresh_interval.to_string())]) } else { t("loadout_when_join", &[]) };
    let mut refresh = ViewRow::new(t("loadout_when", &[])).subtitle(when).image("i-timer").field("refresh_interval", c.refresh_interval);
    if c.ws_enabled && player.is_some() {
        refresh = refresh.link(Link::new(t("loadout_refresh", &[]), "ws", &[]).primary());
    }
    let mut view = View::new(t("action.loadout", &[])).row(ViewRow::new(t("loadout_site", &[])).subtitle(c.url.clone()).image("i-globe").field("url", &c.url)).row(
        ViewRow::new(t("loadout_how", &[])).subtitle(t("loadout_how_sub", &[])).image("i-steam_logo_white"),
    );
    view = view.row(refresh);
    // Only whether they arrived: what is equipped is the website's to show.
    if let Some(p) = player {
        let loaded = INVENTORIES.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|m| m.contains_key(&p.steamid()));
        let status = t(if loaded { "loadout_loaded" } else { "loadout_not_loaded" }, &[]);
        view = view.row(ViewRow::new(t("loadout_yours", &[])).subtitle(status).image("i-info").field("loaded", loaded));
    }
    view
}

/// Fetch any SteamID's loadout from the website (admin diagnostic). The
/// answer comes in chat (the console's in the server log) once the website
/// replied.
#[action(permission = "inventory.admin", image = "i-search", order = 10)]
fn wscheck(ctx: &mut Ctx, steamid: SteamId) -> Outcome {
    let steamid = steamid.0;
    let url = equipped_url(&config(ctx).url, steamid);
    let who = ctx.caller().player().map(|p| (p.slot, p.steamid()));
    let poster = ctx.poster();
    ctx.spawn(move || {
        let _ = poster.post("check_answered", &(who, steamid, get_text(&agent(), &url)));
    });
    Outcome::ok(ctx.tr("wscheck_fetching", &[("steamid", &steamid.to_string())]))
}

/// The website's answer to `wscheck`, to whoever asked (if they're still here).
#[handler]
fn check_answered(ctx: &mut Ctx, data: (Option<(i32, u64)>, u64, std::result::Result<String, String>)) {
    let (who, steamid, body) = data;
    let asker = who.map(|(slot, sid)| (Player::from_slot(slot), sid)).filter(|(p, sid)| p.is_connected() && p.steamid() == *sid).map(|(p, _)| p);
    let id = steamid.to_string();
    let lines = match body.and_then(|b| serde_json::from_str::<Equipped>(&b).map_err(|e| e.to_string())) {
        Ok(e) => {
            info!(
                "wscheck {steamid}: {} CT weapons, {} T weapons, {} knives, {} gloves, {} agents, music kit={}, pin={}, pet={}",
                e.ct_weapons.len(),
                e.t_weapons.len(),
                e.knives.len(),
                e.gloves.len(),
                e.agents.len(),
                e.music_kit.is_some(),
                e.collectible.is_some(),
                e.pet.is_some()
            );
            let mut lines = vec![ctx.t(asker, "wscheck_title", &[("steamid", &id)])];
            lines.extend(loadout_lines(ctx, asker, &e));
            lines
        }
        Err(err) => {
            warn!("wscheck {steamid} failed: {err}");
            vec![ctx.t(asker, "wscheck_failed", &[("steamid", &id), ("error", &err)])]
        }
    };
    if let Some(p) = asker {
        for line in lines {
            p.print_chat(line);
        }
    }
}

/// Refresh/Spray only appear in the menu and API when switched on in config.
fn refresh_enabled(ctx: &Ctx) -> bool {
    config(ctx).ws_enabled
}

fn spraying_enabled(ctx: &Ctx) -> bool {
    config(ctx).spray_enabled
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use csrs::prelude::*;
    use csrs::schema::*;
    use csrs::testing::TestServer;

    use super::{Equipped, INVENTORIES, model};

    #[test]
    fn translations() {
        let t = TestServer::start();
        csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &["loaded", "ws_", "fetch_", "auto_", "spray_", "ui_", "loadout_", "wscheck_", "pet_"]);
    }

    /// Settings changed while running apply at once: the refresh timer follows `refresh_interval`.
    #[test]
    fn settings_apply_without_a_reload() {
        let t = TestServer::start();
        let timer = |t: &TestServer| t.run(|ctx| ctx.kept_timer(super::KV_POLL_TIMER));
        assert!(timer(&t).is_some(), "polls by default");
        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "refresh_interval"), "0");
        assert!(timer(&t).is_none(), "{:?}", timer(&t));
    }

    /// A chicken as the game makes one: its owner is known when it spawns.
    fn chicken(t: &TestServer, owner: Option<Player>) -> Entity {
        if let Some(p) = owner {
            t.spawn(p, csrs::Side::Ct);
        }
        let e = t.run(|ctx| ctx.create_entity("chicken")).unwrap();
        let owner = owner.map(|p| CCSPlayerController::from(p.controller().unwrap()));
        e.cast::<CChicken>().unwrap().set_owner(owner.as_ref());
        e.spawn();
        e
    }

    fn colour(chicken: Entity) -> u32 {
        let node = chicken.base().body_component().unwrap().scene_node().unwrap();
        unsafe { node.cast::<CSkeletonInstance>() }.material_group()
    }

    #[test]
    fn a_pet_gets_its_colour_and_goes_away_when_pets_are_off() {
        let t = TestServer::start();
        let p = t.player("Player");
        let picked = model::Item { style: Some(5), ..Default::default() };
        let group = picked.material_group();
        let website = Equipped { pet: Some(picked), ..Default::default() };
        INVENTORIES.lock().unwrap().get_or_insert_with(HashMap::new).insert(p.steamid(), website);
        assert_eq!(colour(chicken(&t, Some(p))), group);
        let wild = chicken(&t, None);
        assert_eq!(colour(wild), 0, "the map's chickens stay as they are");

        t.set_convar(&csrs::manifest::setting_convar(&t.key(), "pets"), "false");
        t.grant(p, "inventory.admin");
        chicken(&t, Some(p));
        t.advance(0.1);
        let left: Vec<u32> = t.entities("chicken").iter().filter(|e| super::pet_owner(**e).is_some()).map(|e| e.handle()).collect();
        assert_eq!(left.len(), 1, "the new pet is gone, the one from before the setting stays");
        assert!(Entity::from_handle(wild.handle()).is_some());
        assert!(!t.action(p, "wspet", &[&format!("#{}", p.slot), "silkie"]).ok, "pets are off");
    }

    #[test]
    fn an_admin_gives_a_pet_over_the_websites_and_takes_it_back() {
        let t = TestServer::start();
        let p = t.player("Player");
        assert!(!t.action(p, "wspet", &[&format!("#{}", p.slot), "chick"]).ok, "admins only");
        t.grant(p, "inventory.admin");
        let website = model::Item { pet_id: Some(5), ..Default::default() };
        INVENTORIES.lock().unwrap().get_or_insert_with(HashMap::new).insert(p.steamid(), Equipped { pet: Some(website), ..Default::default() });
        let me = format!("#{}", p.slot);
        let run = |args: &[&str]| t.action(p, "wspet", &[&[me.as_str()], args].concat());
        let pet = || super::natives::pet_of(p.steamid()).unwrap();

        let out = run(&["silkie", "9", "pullet", "Miss Nugget"]);
        assert!(out.ok, "{}", out.message);
        let given = pet();
        assert_eq!((given.pet_id, given.style, given.upgrade_level, given.nametag.as_deref()), (Some(4), Some(9), Some(2), Some("Miss Nugget")));
        assert_eq!(colour(chicken(&t, Some(p))), given.material_group());

        assert!(!run(&["silkie", "10"]).ok, "a silkie has 9 colours");
        assert!(!run(&["polish", "1", "hen", "A name that is far too long"]).ok);
        assert_eq!(pet().hash, given.hash, "a refused one changes nothing");

        assert!(run(&["chick"]).ok);
        assert_eq!((pet().pet_id, pet().style, pet().upgrade_level), (Some(2), None, Some(1)));
        assert!(run(&["off"]).ok);
        assert_eq!(pet().pet_id, Some(5), "the website's again");
    }

    #[test]
    fn own_loadout_says_whether_skins_arrived_not_what_they_are() {
        let t = TestServer::start();
        let p = t.player("Player");
        // (titles, the status line)
        let shown = |t: &TestServer| {
            let v = t.action(p, "loadout", &[]).view.expect("a view");
            assert!(v.rows.iter().any(|r| r.sub.contains("!ws")), "how to refresh stays: {:?}", v.rows);
            let status: Vec<String> = v.rows.iter().filter(|r| r.title == "Your skins").map(|r| r.sub.clone()).collect();
            (v.rows.iter().map(|r| r.title.clone()).collect::<Vec<_>>(), status)
        };
        assert_eq!(shown(&t).1, ["Not loaded yet"]);

        let mut e = Equipped::default();
        e.ct_weapons.insert(7, model::Item { def: Some(7), ..Default::default() });
        e.knives.insert(3, model::Item { def: Some(507), ..Default::default() });
        INVENTORIES.lock().unwrap().get_or_insert_with(HashMap::new).insert(p.steamid(), e);
        let (titles, status) = shown(&t);
        assert_eq!(status, ["Loaded"]);
        assert!(!titles.iter().any(|t| ["CT weapons", "Knives", "Gloves"].contains(&t.as_str())), "no item list: {titles:?}");
    }
}
