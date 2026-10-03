//! The running game: state (in `ctx.kv()`, so it survives hot reloads), the
//! game events that move players up and down the ladder, handing out the
//! level's weapon, respawns, spawn protection, and the end of a game.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::weapons::{self, Armor, Loadout};

use crate::config::{self, Settings};
use crate::ladder::{self, Change, Kill, Level, Milestone, Progress};
use crate::{life, ui};

const K_GAME: &str = "game";
/// Mirror of `Game::active`, read on every damage event (cheaper than the whole game).
const K_ACTIVE: &str = "active";
/// Player data: the items the player was given (pickups of anything else are taken back).
const K_HELD: &str = "gg_held";
/// Player data: game time of the last equip (so a pickup loop can't spin).
const K_EQUIPPED_AT: &str = "gg_equipped_at";

pub const DEFAULT_ENTER: &str = include_str!("cfg/gungame.cfg");
pub const DEFAULT_EXIT: &str = include_str!("cfg/gungame_exit.cfg");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub active: bool,
    /// Someone won; waiting for the map vote or the restart.
    pub ended: bool,
    /// Counts games, so timers of an earlier game do nothing.
    pub number: u32,
    /// Progress by player slot (cleared when the slot changes hands).
    pub players: BTreeMap<i32, Progress>,
    pub leader: Option<i32>,
    pub winner: String,
}

pub fn load(ctx: &Ctx) -> Game {
    ctx.kv().get(K_GAME).unwrap_or_default()
}

pub fn save(ctx: &Ctx, g: &Game) {
    let _ = ctx.kv().set(K_GAME, g);
    let _ = ctx.kv().set(K_ACTIVE, &g.active);
}

/// GunGame mode is on (also `when` for the actions that only make sense then).
pub fn active(ctx: &Ctx) -> bool {
    ctx.kv().get::<bool>(K_ACTIVE).unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// Text in the language of whoever runs the current action.
pub fn tr(ctx: &Ctx, key: &str, args: &[(&str, &str)]) -> String {
    ctx.t(ctx.caller().player(), key, args)
}

/// Chat to one human player, in their language.
pub fn tell(ctx: &Ctx, p: Player, key: &str, args: &[(&str, &str)]) {
    if p.is_connected() && !p.is_bot() {
        p.print_chat(ctx.t(Some(p), key, args));
    }
}

/// Every human gets `key`; `weapon` (a short name) is translated per reader as `{weapon}`.
pub fn announce(ctx: &Ctx, key: &str, args: &[(&str, &str)], weapon: Option<&str>) {
    for p in ctx.players().filter(|p| !p.is_bot()) {
        let w = weapon.map(|w| weapon_title(ctx, Some(p), w)).unwrap_or_default();
        let mut all: Vec<(&str, &str)> = args.to_vec();
        if weapon.is_some() {
            all.push(("weapon", &w));
        }
        p.print_chat(ctx.t(Some(p), key, &all));
    }
}

/// A weapon's name for a reader: `wpn_<name>` from lang/ (knives, grenades),
/// otherwise its display name (brand names are the same in every language).
pub fn weapon_title(ctx: &Ctx, reader: Option<Player>, weapon: &str) -> String {
    let key = format!("wpn_{}", weapons::short(weapon));
    let t = ctx.t(reader, &key, &[]);
    if t != key { t } else { weapons::title(weapon) }
}

// ---------------------------------------------------------------------------
// Rules glue
// ---------------------------------------------------------------------------

/// What a player on `level` gets: armour, the knife (if every level has one),
/// then the level's weapon (given last so it is in hand).
pub fn items_for(s: &Settings, level: &Level) -> Vec<String> {
    let mut items = Vec::new();
    if let Some(armor) = Armor::parse(&s.armor).unwrap_or(Armor::Helmet).item() {
        items.push(armor.to_string());
    }
    if level.weapon == "knifegg" {
        items.push(weapons::class("knifegg"));
    } else if level.is_knife() {
        items.push(weapons::class("knife"));
    } else {
        if s.always_knife {
            items.push(weapons::class("knife"));
        }
        items.push(weapons::class(&level.weapon));
    }
    items
}

/// The level a player is on, clamped to the ladder.
pub fn level_of<'a>(lad: &'a [Level], p: &Progress) -> Option<&'a Level> {
    lad.get(p.level.min(lad.len().saturating_sub(1)))
}

fn connected(slot: i32) -> bool {
    Player::from_slot(slot).is_connected()
}

/// The unique leader among connected players.
pub fn leader_of(g: &Game) -> Option<i32> {
    let list: Vec<(i32, Progress)> = g.players.iter().filter(|(k, _)| connected(**k)).map(|(k, v)| (*k, *v)).collect();
    ladder::leader(&list)
}

/// A game is worth protecting from another mode: at least two humans play
/// and someone has got past the first level.
pub fn busy(g: &Game) -> bool {
    let humans = g.players.keys().map(|k| Player::from_slot(*k)).filter(|p| p.is_connected() && !p.is_bot()).count();
    g.active && !g.ended && humans >= 2 && g.players.values().any(|p| p.level > 0)
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

fn apply_teams(ctx: &Ctx, s: &Settings) {
    ctx.server_command(format!("mp_teammates_are_enemies {}", if s.ffa { 1 } else { 0 }));
}

/// Turns GunGame on: the enter cfg, a fresh game.
pub fn enter(ctx: &Ctx) {
    let old = load(ctx);
    save(ctx, &Game { active: true, number: old.number + 1, ..Game::default() });
    let s = config::get(ctx);
    csrs::cfgfile::exec(ctx, &s.enter_cfg, DEFAULT_ENTER);
    apply_teams(ctx, &s);
    ui::draw_all(ctx);
}

/// Turns GunGame off (exit cfg). Returns whether it was on.
pub fn leave(ctx: &Ctx) -> bool {
    let mut g = load(ctx);
    if !g.active {
        return false;
    }
    g.active = false;
    g.ended = false;
    g.players.clear();
    g.leader = None;
    save(ctx, &g);
    for p in ctx.players() {
        life::unprotect(p);
        let _ = p.data().set(K_HELD, &Vec::<String>::new());
    }
    ui::clear_all(ctx);
    let s = config::get(ctx);
    csrs::cfgfile::exec(ctx, &s.exit_cfg, DEFAULT_EXIT);
    true
}

/// Everyone back to the first level (a new game on the same map).
pub fn new_game(ctx: &Ctx) {
    let mut g = load(ctx);
    if !g.active {
        return;
    }
    g.ended = false;
    g.winner.clear();
    g.players.clear();
    g.leader = None;
    g.number += 1;
    save(ctx, &g);
    apply_teams(ctx, &config::get(ctx));
    ctx.server_command(format!("mp_restartgame {}", config::get(ctx).restart_countdown_secs.clamp(3, 30)));
    ui::draw_all(ctx);
}

/// Strips the player and gives what their level gets (the level's weapon in hand).
pub fn equip(ctx: &Ctx, p: Player) {
    let g = load(ctx);
    let Some(prog) = g.players.get(&p.slot).copied().filter(|_| g.active) else { return };
    let s = config::get(ctx);
    let lad = s.ladder();
    let Some(level) = level_of(&lad, &prog) else { return };
    let items = items_for(&s, level);
    let _ = p.data().set(K_HELD, &items);
    let _ = p.data().set(K_EQUIPPED_AT, &ctx.curtime());
    weapons::give(p, &Loadout::from_items(&items));
}

/// Sets a player's level by hand (the admin action). Returns the new progress.
pub fn set_level(ctx: &Ctx, p: Player, level: usize) -> Progress {
    let mut g = load(ctx);
    let lad = config::get(ctx).ladder();
    let prog = Progress { level: level.min(lad.len().saturating_sub(1)), kills: 0 };
    g.players.insert(p.slot, prog);
    g.leader = leader_of(&g);
    save(ctx, &g);
    equip(ctx, p);
    ui::draw_all(ctx);
    prog
}

// ---------------------------------------------------------------------------
// Game events
// ---------------------------------------------------------------------------

#[event]
fn gg_spawn(ctx: &mut Ctx, ev: events::EventPlayerSpawn) -> Result<()> {
    let mut g = load(ctx);
    let Some(p) = ev.userid() else { return Ok(()) };
    if !g.active {
        return Ok(());
    }
    let s = config::get(ctx);
    if !g.players.contains_key(&p.slot) {
        // A late joiner starts at the handicap level.
        let others: Vec<usize> = g.players.iter().filter(|(k, _)| **k != p.slot && connected(**k)).map(|(_, v)| v.level).collect();
        let level = ladder::handicap(&s.ladder(), s.handicap(), &others);
        g.players.insert(p.slot, Progress { level, kills: 0 });
        save(ctx, &g);
        if level > 0 {
            tell(ctx, p, "gg_handicap", &[("level", &(level + 1).to_string())]);
        }
    }
    life::protect(p, ctx.curtime(), s.spawn_protect_secs);
    // After the game's own spawn loadout.
    ctx.schedule_in(Duration::from_millis(100), "gg_equip", &(p.slot, g.number))?;
    ui::draw(ctx, p);
    Ok(())
}

#[handler]
fn gg_equip(ctx: &mut Ctx, req: (i32, u32)) {
    let (slot, number) = req;
    let g = load(ctx);
    if g.active && g.number == number {
        equip(ctx, Player::from_slot(slot));
    }
}

#[handler]
fn gg_respawn(ctx: &mut Ctx, slot: i32) {
    if active(ctx) {
        life::respawn(Player::from_slot(slot));
    }
}

fn team_num(p: Option<Player>) -> u8 {
    p.map(|p| p.team() as u8).unwrap_or(0)
}

#[event]
fn gg_death(ctx: &mut Ctx, ev: events::EventPlayerDeath) -> Result<()> {
    let mut g = load(ctx);
    let Some(victim) = ev.userid() else { return Ok(()) };
    if !g.active {
        return Ok(());
    }
    let s = config::get(ctx);
    ctx.schedule_in(Duration::from_secs_f32(s.respawn_delay_secs.max(0.1)), "gg_respawn", &victim.slot)?;
    if g.ended {
        return Ok(());
    }
    let attacker = ev.attacker().filter(|a| a.is_connected());
    let kill = ladder::classify(attacker.map(|a| a.slot), victim.slot, team_num(attacker), team_num(Some(victim)), s.ffa, &ev.weapon());
    let (lad, rules) = (s.ladder(), s.rules());
    // The victim's side: a knife steals a level.
    let mut stolen = None;
    if kill == (Kill::Enemy { knife: true })
        && let Some(v) = g.players.get_mut(&victim.slot)
        && let Change::Down { to, .. } = ladder::on_knifed(&rules, v)
    {
        stolen = Some(to);
    }
    // The killer's side (for a suicide, the victim's own).
    let killer = match (kill, attacker) {
        (Kill::Suicide, _) | (_, None) => victim,
        (_, Some(a)) => a,
    };
    let prog = g.players.entry(killer.slot).or_default();
    let change = ladder::on_kill(&lad, &rules, prog, kill);
    let after = *prog;
    let old_leader = g.leader;
    g.leader = leader_of(&g);
    if change == Change::Won {
        g.ended = true;
        g.winner = killer.name();
    }
    save(ctx, &g);

    if let Some(to) = stolen {
        tell(ctx, victim, "gg_stolen", &[("name", &killer.name()), ("level", &(to + 1).to_string())]);
        tell(ctx, killer, "gg_steal", &[("name", &victim.name())]);
    }
    react(ctx, &s, &lad, killer, kill, change, after, g.number)?;
    if change != Change::Won && s.announce_leader && g.leader != old_leader
        && let Some(slot) = g.leader
        && let Some(prog) = g.players.get(&slot)
        && let Some(level) = level_of(&lad, prog)
    {
        let who = Player::from_slot(slot);
        announce(ctx, "gg_leader", &[("name", &who.name()), ("level", &(prog.level + 1).to_string())], Some(&level.weapon));
    }
    ui::draw_all(ctx);
    Ok(())
}

/// Tells the killer what the kill did, hands out the new weapon and makes the announcements.
#[allow(clippy::too_many_arguments)]
fn react(ctx: &Ctx, s: &Settings, lad: &[Level], killer: Player, kill: Kill, change: Change, after: Progress, number: u32) -> Result<()> {
    let total = lad.len().to_string();
    match change {
        Change::None => {}
        Change::Progress => {
            let left = ladder::kills_to_next(lad, &after).to_string();
            tell(ctx, killer, "gg_progress", &[("left", &left)]);
        }
        Change::Up { to, .. } | Change::Down { to, .. } => {
            let level = &lad[to];
            let w = weapon_title(ctx, Some(killer), &level.weapon);
            let lv = (to + 1).to_string();
            let key = match (change, kill) {
                (Change::Up { .. }, _) => "gg_level_up",
                (_, Kill::Suicide) => "gg_down_suicide",
                (_, Kill::Teamkill) => "gg_down_teamkill",
                _ => "gg_level_down",
            };
            tell(ctx, killer, key, &[("level", &lv), ("total", &total), ("weapon", &w)]);
            if s.turbo && killer.is_alive() {
                ctx.schedule_in(Duration::from_millis(50), "gg_equip", &(killer.slot, number))?;
            }
            if matches!(change, Change::Up { .. }) {
                let name = killer.name();
                match ladder::milestone(lad, to) {
                    Some(Milestone::Last) => {
                        announce(ctx, "gg_last_level", &[("name", &name)], Some(&level.weapon));
                        ui::banner_all(ctx, "ui_banner_last", "ui_banner_last_sub", &[("name", &name)], Some(&level.weapon), csrs::ui::Accent::Orange);
                    }
                    Some(Milestone::Knife) if s.announce_levels => announce(ctx, "gg_knife_level", &[("name", &name)], None),
                    Some(Milestone::Grenade) if s.announce_levels => announce(ctx, "gg_nade_level", &[("name", &name)], Some(&level.weapon)),
                    _ => {}
                }
            }
        }
        Change::Won => {
            let name = killer.name();
            announce(ctx, "gg_winner", &[("name", &name)], None);
            ui::banner_all(ctx, "ui_banner_win", "ui_banner_win_sub", &[("name", &name)], None, csrs::ui::Accent::Gold);
            ctx.schedule_in(Duration::from_secs_f32(s.end_delay_secs.max(1.0)), "gg_after_win", &number)?;
        }
    }
    Ok(())
}

/// rtv's `start_map_vote` request (a serde-compatible copy of `plugins/rtv`'s `MapVoteRequest`).
#[derive(Debug, Default, Serialize)]
struct MapVoteRequest {
    maps: Vec<String>,
    title: String,
    keep: bool,
    secs: u32,
    then: String,
    notify_plugin: String,
    notify_export: String,
}

/// The part of rtv's `VoteResult` this plugin reads.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct VoteResult {
    /// The winning option: a map id, `@keep` ("don't change"), `None` for no votes.
    pub winner: Option<String>,
}

/// Asks rtv for a map vote (nominations and its pool, "don't change" included;
/// the winner loads at once). False when rtv isn't loaded or refused (a vote runs).
fn start_map_vote(ctx: &Ctx) -> bool {
    let req = MapVoteRequest { keep: true, then: "now".into(), notify_plugin: crate::KEY.into(), notify_export: "map_voted".into(), ..Default::default() };
    ctx.call::<_, bool>("rtv", "start_map_vote", &req).unwrap_or(false)
}

#[handler]
fn gg_after_win(ctx: &mut Ctx, number: u32) -> Result<()> {
    let g = load(ctx);
    if !g.active || !g.ended || g.number != number {
        return Ok(());
    }
    let s = config::get(ctx);
    if s.end_action.trim().eq_ignore_ascii_case("mapvote") && start_map_vote(ctx) {
        announce(ctx, "gg_mapvote", &[], None);
        // If the map changes, the map start begins a new game; if it doesn't, this does.
        ctx.schedule_in_map(Duration::from_secs_f32(s.map_vote_wait_secs.max(5.0)), "gg_new_game", &number)?;
    } else {
        new_game(ctx);
        announce(ctx, "gg_new_game", &[], None);
    }
    Ok(())
}

#[handler]
fn gg_new_game(ctx: &mut Ctx, number: u32) {
    let g = load(ctx);
    if g.active && g.ended && g.number == number {
        new_game(ctx);
        announce(ctx, "gg_new_game", &[], None);
    }
}

/// `gungame::map_voted(VoteResult)`: rtv's answer. When the map stays ("don't
/// change" or no votes), the new game starts now instead of after the wait.
#[export]
pub fn map_voted(ctx: &mut Ctx, r: VoteResult) -> Result<bool> {
    let g = load(ctx);
    if g.active && g.ended && r.winner.as_deref().is_none_or(|w| w.starts_with('@')) {
        new_game(ctx);
        announce(ctx, "gg_new_game", &[], None);
    }
    Ok(true)
}

#[event]
fn gg_fire(ctx: &mut Ctx, ev: events::EventWeaponFire) {
    if !active(ctx) {
        return;
    }
    if let Some(p) = ev.userid()
        && config::get(ctx).protect_ends_on_fire
        && life::protected(p, ctx.curtime())
    {
        life::unprotect(p);
    }
}

#[event]
fn gg_thrown(ctx: &mut Ctx, ev: events::EventGrenadeThrown) -> Result<()> {
    if !active(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    let held: Vec<String> = p.data().get(K_HELD).unwrap_or_default();
    let thrown = ev.weapon();
    if let Some(item) = held.iter().find(|h| weapons::is_grenade(h) && weapons::same(h, &thrown)) {
        let secs = config::get(ctx).nade_refill_secs.max(0.05);
        ctx.schedule_in(Duration::from_secs_f32(secs), "gg_refill", &(p.slot, item.clone(), load(ctx).number))?;
    }
    Ok(())
}

/// The grenade level's grenade comes back after a throw.
#[handler]
fn gg_refill(ctx: &mut Ctx, req: (i32, String, u32)) {
    let (slot, item, number) = req;
    let g = load(ctx);
    let p = Player::from_slot(slot);
    let held: Vec<String> = p.data().get(K_HELD).unwrap_or_default();
    if g.active && g.number == number && held.contains(&item) {
        weapons::give_item(p, &item);
    }
}

#[event]
fn gg_pickup(ctx: &mut Ctx, ev: events::EventItemPickup) -> Result<()> {
    if !active(ctx) {
        return Ok(());
    }
    let Some(p) = ev.userid() else { return Ok(()) };
    let held: Vec<String> = p.data().get(K_HELD).unwrap_or_default();
    if held.is_empty() || weapons::pickup_allowed(&ev.item(), &held) || !config::get(ctx).block_pickups {
        return Ok(());
    }
    // Strip and give again (at most twice a second, so a name the game reports
    // differently can't loop).
    let last = p.data().get::<f32>(K_EQUIPPED_AT).unwrap_or(-10.0);
    if ctx.curtime() - last >= 0.5 {
        ctx.schedule_in(Duration::from_millis(50), "gg_equip", &(p.slot, load(ctx).number))?;
    }
    Ok(())
}

#[on_take_damage]
fn gg_damage(ctx: &mut Ctx, dmg: Damage) -> HookResult {
    if !active(ctx) || dmg.victim.classname() != "player" {
        return HookResult::Continue;
    }
    match dmg.victim_player() {
        Some(p) if life::protected(p, ctx.curtime()) => HookResult::Handled,
        _ => HookResult::Continue,
    }
}

/// Drop, buy, autobuy and rebuy do nothing while GunGame is on.
fn blocked(ctx: &Ctx, drop: bool) -> HookResult {
    if !active(ctx) || ctx.caller().player().is_none() {
        return HookResult::Continue;
    }
    if drop && !config::get(ctx).block_drop {
        return HookResult::Continue;
    }
    HookResult::Handled
}

#[command_listener("drop")]
fn gg_no_drop(ctx: &mut Ctx, _args: Args) -> HookResult {
    blocked(ctx, true)
}

#[command_listener("buy")]
fn gg_no_buy(ctx: &mut Ctx, _args: Args) -> HookResult {
    blocked(ctx, false)
}

#[command_listener("autobuy")]
fn gg_no_autobuy(ctx: &mut Ctx, _args: Args) -> HookResult {
    blocked(ctx, false)
}

#[command_listener("rebuy")]
fn gg_no_rebuy(ctx: &mut Ctx, _args: Args) -> HookResult {
    blocked(ctx, false)
}

#[on_player_connect]
fn gg_connect(ctx: &mut Ctx, p: Player) {
    // A new person in this slot: they start fresh (handicap on first spawn).
    let mut g = load(ctx);
    if g.players.remove(&p.slot).is_some() {
        save(ctx, &g);
    }
}

#[on_player_disconnect]
fn gg_disconnect(ctx: &mut Ctx, p: Player) {
    let mut g = load(ctx);
    if g.players.remove(&p.slot).is_some() {
        g.leader = leader_of(&g).filter(|l| *l != p.slot);
        save(ctx, &g);
        if g.active {
            ui::draw_all(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loadouts() {
        let s = Settings::default();
        let lad = ladder::parse(&["ak47", "hegrenade", "knife", "knifegg"], 1, 1).0;
        assert_eq!(items_for(&s, &lad[0]), vec!["item_assaultsuit", "weapon_knife", "weapon_ak47"]);
        assert_eq!(items_for(&s, &lad[2]), vec!["item_assaultsuit", "weapon_knife"]);
        assert_eq!(items_for(&s, &lad[3]), vec!["item_assaultsuit", "weapon_knifegg"]);
        let bare = Settings { armor: "none".into(), always_knife: false, ..Settings::default() };
        assert_eq!(items_for(&bare, &lad[1]), vec!["weapon_hegrenade"]);
        assert_eq!(items_for(&bare, &lad[2]), vec!["weapon_knife"]);
        // What they were given can be picked up again (a refilled grenade).
        let held = items_for(&bare, &lad[1]);
        assert!(weapons::pickup_allowed("hegrenade", &held));
        assert!(!weapons::pickup_allowed("ak47", &held));
    }
}
