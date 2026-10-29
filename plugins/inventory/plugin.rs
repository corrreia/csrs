//! inventory — skins, knives, gloves, agents, music kits, pins and StatTrak from
//! inventory.cstrike.app. A csrs port of Ian Lucas's Inventory Simulator (MIT).
//!
//! Players pick their loadout on the website; the plugin fetches it when they
//! join (`!ws` refreshes) and makes the game hand out those items.

mod model;
mod natives;

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use csrs::action::{Link, Outcome, Row as ViewRow, SteamId, View};
use csrs::prelude::*;
use csrs::schema::*;

use model::{Equipped, TEAM_CT, TEAM_T};
use natives::{FIRST_ITEM_ID, INVENTORIES};

plugin! { name: "Inventory", author: "csrs (port of Inventory Simulator by Ian Lucas)", description: "Skins from inventory.cstrike.app" }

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
        }
    }
}

const KV_INVENTORIES: &str = "inventories";
const KV_POLL_TIMER: &str = "poll_timer";
const IN_USE: u64 = 1 << 5;

/// Config cached for hot paths (ticks, hooks); reloaded on plugin load.
static CONFIG: std::sync::Mutex<Option<Config>> = std::sync::Mutex::new(None);

fn cfg() -> Config {
    CONFIG.lock().unwrap_or_else(|p| p.into_inner()).clone().unwrap_or_default()
}

fn body_hash(body: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut h);
    h.finish()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn save_inventories(ctx: &Ctx) -> Result<()> {
    let snapshot: HashMap<u64, Equipped> = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).clone().unwrap_or_default();
    ctx.kv().set(KV_INVENTORIES, &snapshot)
}

/// Fetches a player's equipped items in the background.
fn fetch(ctx: &Ctx, player: Player, url: &str, manual: bool) {
    let steamid = player.steamid();
    if steamid == 0 {
        return;
    }
    let poster = ctx.poster();
    let url = format!("{}/api/equipped/v5/{steamid}.json", url.trim_end_matches('/'));
    ctx.spawn(move || {
        let result = ureq::get(&url).call().map_err(|e| e.to_string()).and_then(|mut r| r.body_mut().read_to_string().map_err(|e| e.to_string()));
        let _ = match result {
            Ok(body) => poster.post("inventory_fetched", &(player.slot, steamid, body, manual)),
            Err(e) => poster.post("inventory_failed", &(player.slot, steamid, e, manual)),
        };
    });
}

#[on_load]
fn load(ctx: &mut Ctx) -> Result<()> {
    csrs::colors::set_prefix("{lime}[Inventory]{default}");
    let cfg: Config = ctx.config()?;
    *CONFIG.lock().unwrap_or_else(|p| p.into_inner()) = Some(cfg.clone());
    natives::FALLBACK_TEAM.store(cfg.fallback_team, std::sync::atomic::Ordering::Relaxed);
    // One polling timer (timers survive hot reloads, so replace the previous one).
    if let Some(old) = ctx.kv().get::<TimerId>(KV_POLL_TIMER) {
        ctx.cancel(old);
    }
    if cfg.refresh_interval > 0 {
        let id = ctx.schedule_every(Duration::from_secs(cfg.refresh_interval), "poll_inventories", &())?;
        ctx.kv().set(KV_POLL_TIMER, &id)?;
    }
    let saved: HashMap<u64, Equipped> = ctx.kv().get(KV_INVENTORIES).unwrap_or_default();
    *INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()) = Some(saved);
    natives::init(ctx)?;
    // Players already on the server (plugin loaded or reloaded mid-game).
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let known = INVENTORIES.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|m| m.contains_key(&p.steamid()));
        if known {
            natives::send_inventory_update(p);
        } else {
            fetch(ctx, p, &cfg.url, false);
        }
    }
    info!("inventory ready ({} cached)", INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|m| m.len()).unwrap_or(0));
    Ok(())
}

#[on_unload]
fn unload(ctx: &mut Ctx) -> Result<()> {
    natives::shutdown();
    save_inventories(ctx)
}

#[on_player_connect]
fn connected(ctx: &mut Ctx, player: Player) -> Result<()> {
    if player.is_bot() {
        return Ok(());
    }
    let cfg: Config = ctx.config()?;
    fetch(ctx, player, &cfg.url, false);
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
    let equipped: Equipped = serde_json::from_str(&body).map_err(|e| Error::msg(format!("bad inventory for {steamid}: {e}")))?;
    let old = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(steamid, equipped.clone());
    save_inventories(ctx)?;
    let player = Player::from_slot(slot);
    if player.is_connected() && player.steamid() == steamid {
        player.data().set("inv_hash", &body_hash(&body))?;
        natives::send_inventory_update(player);
        if manual && cfg().apply_immediately {
            regive(ctx, player, &equipped, old.as_ref())?;
        }
        let key = if manual { "ws_done" } else { "loaded" };
        if manual && csrs::ui::enabled(player) {
            skins_toast(ctx, player);
        } else {
            player.print_chat(ctx.t(Some(player), key, &[("url", &cfg().url)]));
        }
    }
    Ok(())
}

/// Automatic refresh: re-checks every human player's loadout in one background pass.
#[handler]
fn poll_inventories(ctx: &mut Ctx) {
    let targets: Vec<(i32, u64)> = ctx.players().filter(|p| !p.is_bot() && p.steamid() != 0).map(|p| (p.slot, p.steamid())).collect();
    if targets.is_empty() {
        return;
    }
    let base = cfg().url;
    let poster = ctx.poster();
    ctx.spawn(move || {
        for (slot, steamid) in targets {
            if csrs::shutting_down() {
                return;
            }
            let url = format!("{}/api/equipped/v5/{steamid}.json", base.trim_end_matches('/'));
            if let Ok(body) = ureq::get(&url).call().map_err(|e| e.to_string()).and_then(|mut r| r.body_mut().read_to_string().map_err(|e| e.to_string())) {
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
        return Ok(()); // unchanged
    }
    let equipped: Equipped = serde_json::from_str(&body)?;
    let old = INVENTORIES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(steamid, equipped.clone());
    player.data().set("inv_hash", &hash)?;
    save_inventories(ctx)?;
    natives::send_inventory_update(player);
    if old.is_some() {
        if cfg().apply_immediately {
            regive(ctx, player, &equipped, old.as_ref())?;
        }
        if csrs::ui::enabled(player) {
            skins_toast(ctx, player);
        } else {
            player.print_chat(ctx.t(Some(player), "auto_updated", &[]));
        }
    }
    Ok(())
}

/// "Loadout updated" as a UI kit toast.
fn skins_toast(ctx: &Ctx, player: Player) {
    let text = if cfg().apply_immediately { "ui_toast_skins_now" } else { "ui_toast_skins_spawn" };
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
    let fallback = cfg().fallback_team;
    if !same(new.agents.get(&team), old.and_then(|o| o.agents.get(&team))) {
        natives::refresh_agent(pawn);
    }
    if !same(new.glove(team, fallback), old.and_then(|o| o.glove(team, fallback))) {
        ctx.post("gloves_step1", &player.slot)?;
    }
    let Some(ws) = CCSPlayerPawn::try_from(pawn).ok().and_then(|p| p.weapon_services()) else { return Ok(()) };
    let active = pawn.active_weapon().map(|w| w.handle());
    let steam_low = (player.steamid() & 0xFFFF_FFFF) as u32;
    let mut targets = Vec::new();
    for weapon in ws.my_weapons().iter().flatten() {
        let ent = weapon.as_entity();
        let econ = unsafe { CEconEntity::from_entity(ent) };
        if econ.original_owner_xuid_low() != steam_low {
            continue;
        }
        let Some(view) = econ.attribute_manager().and_then(|m| m.item()) else { continue };
        let def = view.item_definition_index();
        let Some((name, slot)) = natives::item_definition(def) else { continue };
        let is_knife = slot == model::SLOT_MELEE;
        if !(is_knife || (2..=25).contains(&slot)) {
            continue; // grenades, C4, equipment keep their default look
        }
        let (now, before) = if is_knife {
            (new.knife(team, fallback), old.and_then(|o| o.knife(team, fallback)))
        } else {
            (new.weapon(team, def, fallback), old.and_then(|o| o.weapon(team, def, fallback)))
        };
        if same(now, before) {
            continue;
        }
        let give = if is_knife { "weapon_knife".to_string() } else { name };
        let slot_cmd = if is_knife { "slot3" } else if slot <= 7 { "slot2" } else { "slot1" };
        let reserve = weapon.reserve_ammo().get(0).unwrap_or(0);
        targets.push((ent, give, weapon.clip1(), reserve, active == Some(ent.handle()), slot_cmd));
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
    let left = pawn
        .get_ptr("CBasePlayerPawn", "m_pMovementServices")
        .and_then(|p| unsafe { CCSPlayer_MovementServices::from_ptr(p) })
        .map(|m| m.left())
        .unwrap_or_default();
    let decal_ent = ctx.create_entity("player_spray_decal").ok_or("could not create spray")?;
    let decal = unsafe { CPlayerSprayDecal::from_entity(decal_ent) };
    decal.set_end_pos(end);
    decal.set_start(end);
    decal.set_left(left);
    decal.set_normal(normal);
    decal.set_account_id((player.steamid() & 0xFFFF_FFFF) as u32);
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

fn spray_cooldown_left(player: Player) -> u64 {
    let last: u64 = player.data().get("spray_at").unwrap_or(0);
    (last + cfg().spray_cooldown).saturating_sub(now())
}

/// Spray your equipped graffiti where you are looking.
#[action(player_only, image = "i-sticker", order = 2, when = "spray_on")]
fn spray(ctx: &mut Ctx) -> Outcome {
    let Some(player) = ctx.caller().player() else { return Outcome::err("players only") };
    let t = |key: &str, args: &[(&str, &str)]| ctx.t(Some(player), key, args);
    if !cfg().spray_enabled {
        return Outcome::err(t("spray_disabled", &[]));
    }
    let wait = spray_cooldown_left(player);
    if wait > 0 {
        return Outcome::err(t("spray_cooldown", &[("secs", &wait.to_string())]));
    }
    if graffiti(player.steamid()).is_none() {
        return Outcome::err(t("spray_none", &[]));
    }
    match spray_now(ctx, player) {
        Ok(true) => {
            let _ = player.data().set("spray_at", &now());
            Outcome::ok(t("spray_done", &[]))
        }
        Ok(false) => Outcome::err(t("spray_blocked", &[])),
        Err(e) => Outcome::err(e.message()),
    }
}

/// Spray changer: the game's own spray gets the player's website graffiti.
#[on_entity_created]
fn entity_created(ctx: &mut Ctx, e: Entity) -> Result<()> {
    if cfg().spray_changer && e.classname() == "player_spray_decal" {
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
    let Some(player) = ctx.players().find(|p| (p.steamid() & 0xFFFF_FFFF) as u32 == account) else { return };
    if let Some(item) = graffiti(player.steamid()) {
        decal.set_player(item.def.unwrap_or(0) as i32);
        decal.set_tint_id(item.tint.unwrap_or(0));
    }
}

/// Spray on use: pressing E while looking at a wall sprays (optional).
#[on_tick]
fn tick(ctx: &mut Ctx) -> Result<()> {
    let c = cfg();
    if !c.spray_on_use || !c.spray_enabled {
        return Ok(());
    }
    for player in ctx.players().filter(|p| !p.is_bot()) {
        let Some(pawn) = player.pawn().filter(|p| p.is_alive()) else { continue };
        let Some(buttons) = pawn
            .get_ptr("CBasePlayerPawn", "m_pMovementServices")
            .and_then(|p| unsafe { CPlayer_MovementServices::from_ptr(p) })
            .and_then(|m| m.buttons())
            .and_then(|b| b.button_states().get(0))
        else {
            continue;
        };
        let pressed = buttons & IN_USE != 0;
        let was: bool = player.data().get("use_down").unwrap_or(false);
        if pressed != was {
            player.data().set("use_down", &pressed)?;
        }
        if !pressed || was || spray_cooldown_left(player) > 0 {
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
            player.data().set("spray_at", &now())?;
        }
    }
    Ok(())
}

#[handler]
fn inventory_failed(ctx: &mut Ctx, data: (i32, u64, String, bool)) {
    let (slot, steamid, error, manual) = data;
    warn!("fetching inventory of {steamid} failed: {error}");
    let player = Player::from_slot(slot);
    if manual && player.is_connected() && player.steamid() == steamid {
        player.print_chat(ctx.t(Some(player), "fetch_failed", &[("error", &error)]));
    }
}

/// Refresh your skins from the website now.
#[action(permission = "inventory.ws", player_only, image = "i-refresh", order = 1, when = "ws_on")]
fn ws(ctx: &mut Ctx) -> Outcome {
    let Some(player) = ctx.caller().player() else { return Outcome::err("players only") };
    let cfg: Config = ctx.config().unwrap_or_else(|_| cfg());
    if !cfg.ws_enabled {
        return Outcome::err(ctx.t(Some(player), "ws_disabled", &[]));
    }
    let last: u64 = player.data().get("ws_at").unwrap_or(0);
    let wait = (last + cfg.ws_cooldown).saturating_sub(now());
    if wait > 0 {
        return Outcome::err(ctx.t(Some(player), "ws_cooldown", &[("secs", &wait.to_string())]));
    }
    let _ = player.data().set("ws_at", &now());
    fetch(ctx, player, &cfg.url, true);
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
    let fallback = natives::FALLBACK_TEAM.load(std::sync::atomic::Ordering::Relaxed);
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
    let cfg: Config = ctx.config()?;
    if cfg.stattrak_ignore_bots && victim.is_bot() {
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
    let class = weapon.classname();
    let is_knife = class.contains("knife") || class.contains("bayonet");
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

/// Rows describing a loadout, for `wscheck`.
fn loadout_rows(ctx: &Ctx, player: Option<Player>, e: &Equipped) -> Vec<ViewRow> {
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
    vec![
        ViewRow::new(t("loadout_ct")).subtitle(or_none(names(e.ct_weapons.values(), 6))).meta(e.ct_weapons.len().to_string()).image("w-m4a1").field("count", e.ct_weapons.len()),
        ViewRow::new(t("loadout_t")).subtitle(or_none(names(e.t_weapons.values(), 6))).meta(e.t_weapons.len().to_string()).image("w-ak47").field("count", e.t_weapons.len()),
        ViewRow::new(t("loadout_knives")).subtitle(or_none(team_items(&e.knives))).meta(e.knives.len().to_string()).image("w-knife").field("count", e.knives.len()),
        ViewRow::new(t("loadout_gloves")).subtitle(or_none(team_items(&e.gloves))).meta(e.gloves.len().to_string()).image("w-ct_gloves").field("count", e.gloves.len()),
        ViewRow::new(t("loadout_agents")).subtitle(or_none(team_items(&e.agents))).meta(e.agents.len().to_string()).image("i-player").field("count", e.agents.len()),
        ViewRow::new(t("loadout_extras"))
            .subtitle(or_none(
                // Music kits and graffiti are told apart by other fields than `def`: just say they're there.
                [(e.music_kit.is_some(), t("loadout_music")), (e.collectible.is_some(), format!("{} {}", t("loadout_pin"), single(&e.collectible))), (e.graffiti.is_some(), t("loadout_graffiti"))]
                    .into_iter()
                    .filter_map(|(on, label)| on.then_some(label))
                    .collect::<Vec<_>>()
                    .join(" · "),
            ))
            .image("i-sticker")
            .field("music_kit", e.music_kit.is_some())
            .field("pin", e.collectible.is_some())
            .field("graffiti", e.graffiti.is_some()),
    ]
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
    let c = cfg();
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

/// Fetch any SteamID's loadout from the website (admin diagnostic).
///
/// Blocks for up to 5 seconds: actions answer right away, so the fetch can't
/// run in the background like the players' own refreshes.
#[action(permission = "inventory.admin", image = "i-search", order = 10)]
fn wscheck(ctx: &mut Ctx, steamid: SteamId) -> Outcome {
    let player = ctx.caller().player();
    let url = format!("{}/api/equipped/v5/{}.json", cfg().url.trim_end_matches('/'), steamid.0);
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(5))).build().into();
    let result = agent
        .get(&url)
        .call()
        .map_err(|e| e.to_string())
        .and_then(|mut r| r.body_mut().read_to_string().map_err(|e| e.to_string()))
        .and_then(|b| serde_json::from_str::<Equipped>(&b).map_err(|e| e.to_string()));
    match result {
        Ok(e) => {
            info!(
                "wscheck {}: {} CT weapons, {} T weapons, {} knives, {} gloves, {} agents, music kit={}, pin={}",
                steamid.0,
                e.ct_weapons.len(),
                e.t_weapons.len(),
                e.knives.len(),
                e.gloves.len(),
                e.agents.len(),
                e.music_kit.is_some(),
                e.collectible.is_some()
            );
            let title = ctx.t(player, "wscheck_title", &[("steamid", &steamid.0.to_string())]);
            Outcome::from(View::new(title).rows(loadout_rows(ctx, player, &e))).data(&e)
        }
        Err(err) => {
            warn!("wscheck {} failed: {err}", steamid.0);
            Outcome::err(ctx.t(player, "wscheck_failed", &[("steamid", &steamid.0.to_string()), ("error", &err)]))
        }
    }
}

/// Refresh/Spray only appear in the menu and API when switched on in config.
fn ws_on(_: &Ctx) -> bool {
    cfg().ws_enabled
}

fn spray_on(_: &Ctx) -> bool {
    cfg().spray_enabled
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use csrs::testing::TestServer;

    use super::{Equipped, INVENTORIES, model};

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
