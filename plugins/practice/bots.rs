//! Practice bots: !bot, !crouchbot, !boost, !crouchboost, !nobots.
//!
//! `bot_add_ct`/`bot_add_t` can't be told where to put the bot, so a request
//! is queued (owner, team, spot, crouch). The next bot that spawns on that
//! team claims the oldest pending request; every time that bot spawns (it
//! respawns after dying) it is teleported to its spot. Requests nobody claims
//! time out. Right after placing a bot, the owner and the bot (which stand in
//! the same place) don't collide until they no longer overlap.
//!
//! The game answers `bot_add_<team>` with two bots: the one asked for and an
//! extra (on either team). The first to spawn on a team takes the request
//! (and is moved to the team that was asked for if it landed on the other);
//! right after a request, a bot that spawns with no request left is the extra
//! and is removed again (as MatchZy does). A bot's first spawn event comes before it is on a team: that
//! one is ignored, the bot spawns again once it has joined.

use std::collections::BTreeMap;

use csrs::prelude::*;
use csrs::schema::CCSPlayerPawn;

use crate::util::{self, Spot};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Request {
    id: i64,
    owner: Player,
    spot: Spot,
    crouch: bool,
    /// Put the owner on top of the bot once it's placed (!boost).
    #[serde(default)]
    boost: bool,
    /// Game time of the request.
    at: f32,
    /// The team the bot was added to (0: any, for requests made before this was kept).
    #[serde(default)]
    team: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PracticeBot {
    owner: Player,
    spot: Spot,
    crouch: bool,
    placed_once: bool,
    #[serde(default)]
    boost: bool,
}

const K_REQUESTS: &str = "bot_requests";
const K_BOTS: &str = "bots";
const K_SEQ: &str = "bot_seq";
const K_UNSTICK: &str = "unstick";
/// Game time of the last `bot_add` (extras are only removed shortly after one).
const K_LAST_ADD: &str = "bot_last_add";

fn requests(ctx: &Ctx) -> Vec<Request> {
    ctx.kv().get(K_REQUESTS).unwrap_or_default()
}

fn bots(ctx: &Ctx) -> BTreeMap<i32, PracticeBot> {
    ctx.kv().get(K_BOTS).unwrap_or_default()
}

fn add_bot(ctx: &Ctx, crouch: bool, boost: bool) -> Result<String> {
    let p = util::practice_player(ctx)?;
    // A bot of the other side.
    let (add, team) = match p.team() {
        Team::CounterTerrorist => ("bot_add_t", Team::Terrorist),
        Team::Terrorist => ("bot_add_ct", Team::CounterTerrorist),
        _ => return Err(util::tr(ctx, "bot_need_team", &[]).into()),
    };
    let pawn = util::alive_pawn(ctx, p)?;
    let mut spot = util::spot_of(pawn).ok_or_else(|| util::tr(ctx, "must_be_alive", &[]))?;
    spot.ang = Vector::new(0.0, spot.ang.y, 0.0); // bots only need the facing
    let crouch = crouch || util::is_crouched(pawn);
    let id = ctx.kv().incr(K_SEQ)?;
    let now = ctx.curtime();
    let timeout = util::config(ctx).bot_timeout_secs.clamp(1.0, 30.0);
    ctx.kv().update(K_REQUESTS, |v: &mut Vec<Request>| {
        v.retain(|r| now - r.at < timeout && now >= r.at);
        v.push(Request { id, owner: p, spot, crouch, boost, at: now, team: team as u8 });
    })?;
    ctx.kv().set(K_LAST_ADD, &now)?;
    // The prac cfg sets these too; repeat them in case something reset them.
    for cmd in ["bot_quota_mode normal", "bot_stop 1", "bot_freeze 1", "bot_zombie 1", add] {
        ctx.server_command(cmd);
    }
    ctx.schedule_in(Duration::from_secs_f32(timeout), "bot_request_timeout", &id)?;
    Ok(util::tr(ctx, "bot_adding", &[]))
}

/// Place a bot (of the other side) where you stand, looking where you look.
#[action(group = "bots", permission = "practice.use", image = "i-bot", order = 50, player_only, title = "Bot", when = "crate::util::active")]
fn bot(ctx: &mut Ctx) -> Result<String> {
    add_bot(ctx, false, false)
}

/// Place a crouching bot where you stand.
#[action(group = "bots", permission = "practice.use", image = "i-bot", order = 51, player_only, title = "Crouch bot", when = "crate::util::active")]
fn crouchbot(ctx: &mut Ctx) -> Result<String> {
    add_bot(ctx, true, false)
}

/// Place a bot where you stand and stand on top of it.
#[action(group = "bots", permission = "practice.use", image = "i-bot", order = 52, player_only, title = "Boost", when = "crate::util::active")]
fn boost(ctx: &mut Ctx) -> Result<String> {
    add_bot(ctx, false, true)
}

/// Place a crouching bot where you stand and stand on top of it.
#[action(group = "bots", permission = "practice.use", image = "i-bot", order = 53, player_only, title = "Crouch boost", when = "crate::util::active")]
fn crouchboost(ctx: &mut Ctx) -> Result<String> {
    add_bot(ctx, true, true)
}

/// Kick all practice bots.
#[action(group = "bots", permission = "practice.use", image = "i-remove", order = 54, player_only, title = "Remove bots", when = "crate::util::active")]
fn nobots(ctx: &mut Ctx) -> Result<String> {
    util::practice_player(ctx)?;
    kick_all(ctx);
    Ok(util::tr(ctx, "bots_removed", &[]))
}

/// Kicks every bot (practice mode keeps bot_quota at 0, so all bots are ours)
/// and forgets pending requests.
pub fn kick_all(ctx: &Ctx) {
    ctx.server_command("bot_kick");
    reset(ctx);
}

/// Forgets bots, requests and collision fixes (map change, practice end).
pub fn reset(ctx: &Ctx) {
    ctx.kv().remove(K_REQUESTS);
    ctx.kv().remove(K_BOTS);
    let unstick: BTreeMap<i32, Unstick> = ctx.kv().get(K_UNSTICK).unwrap_or_default();
    for u in unstick.values() {
        ctx.cancel(u.timer);
        restore_collision(u);
    }
    ctx.kv().remove(K_UNSTICK);
}

#[handler]
fn bot_request_timeout(ctx: &mut Ctx, id: i64) -> Result<()> {
    let mut reqs = requests(ctx);
    let Some(i) = reqs.iter().position(|r| r.id == id) else { return Ok(()) };
    let r = reqs.remove(i);
    ctx.kv().set(K_REQUESTS, &reqs)?;
    if util::active(ctx) {
        util::tell(ctx, r.owner, "bot_failed", &[]);
    }
    Ok(())
}

/// The request a bot of `team` takes: the oldest one for its team, else the
/// oldest one there is (the game doesn't always put the bot where it was
/// asked to; the bot is then moved to the right team).
fn request_for(reqs: &[Request], team: u8) -> Option<usize> {
    reqs.iter().position(|r| r.team == 0 || r.team == team).or((!reqs.is_empty()).then_some(0))
}

/// Gives `bot` a pending request (see `request_for`). Returns true if it got one.
fn claim(ctx: &Ctx, bot: Player) -> Result<bool> {
    let mut reqs = requests(ctx);
    let now = ctx.curtime();
    let timeout = util::config(ctx).bot_timeout_secs.clamp(1.0, 30.0);
    reqs.retain(|r| now - r.at < timeout && now >= r.at);
    let Some(i) = request_for(&reqs, bot.team() as u8) else {
        ctx.kv().set(K_REQUESTS, &reqs)?;
        return Ok(false);
    };
    let r = reqs.remove(i);
    ctx.kv().set(K_REQUESTS, &reqs)?;
    if r.team != 0 && r.team != bot.team() as u8 {
        bot.switch_team(Team::from_num(r.team));
    }
    ctx.kv().update(K_BOTS, |m: &mut BTreeMap<i32, PracticeBot>| {
        m.insert(bot.slot, PracticeBot { owner: r.owner, spot: r.spot, crouch: r.crouch, placed_once: false, boost: r.boost });
    })?;
    Ok(true)
}

#[on_player_disconnect]
fn bot_disconnected(ctx: &mut Ctx, player: Player) -> Result<()> {
    if bots(ctx).contains_key(&player.slot) {
        ctx.kv().update(K_BOTS, |m: &mut BTreeMap<i32, PracticeBot>| {
            m.remove(&player.slot);
        })?;
    }
    Ok(())
}

/// What to do with a bot that just spawned.
#[derive(Debug, PartialEq)]
enum Spawned {
    /// One of ours (already, or it just took a request): put it on its spot.
    Place,
    /// Not on a team yet (the spawn event at connect), or a bot that has
    /// nothing to do with a recent `!bot`: leave it alone.
    Ignore,
    /// The extra bot the game added along with the one that was asked for.
    Remove,
}

fn on_spawn(ours: bool, team: Team, claimed: impl FnOnce() -> bool, just_added: bool) -> Spawned {
    if ours {
        Spawned::Place
    } else if !matches!(team, Team::Terrorist | Team::CounterTerrorist) {
        Spawned::Ignore
    } else if claimed() {
        Spawned::Place
    } else if just_added {
        Spawned::Remove
    } else {
        Spawned::Ignore
    }
}

/// Called from the player_spawn handler for bots.
pub fn bot_spawned(ctx: &Ctx, bot: Player) -> Result<()> {
    let ours = bots(ctx).contains_key(&bot.slot);
    let window = util::config(ctx).bot_timeout_secs.clamp(1.0, 30.0) + 2.0;
    let since = ctx.curtime() - ctx.kv().get::<f32>(K_LAST_ADD).unwrap_or(f32::MIN);
    let mut failed = None;
    let what = on_spawn(ours, bot.team(), || claim(ctx, bot).unwrap_or_else(|e| { failed = Some(e); false }), (0.0..=window).contains(&since));
    if let Some(e) = failed {
        return Err(e);
    }
    match what {
        Spawned::Ignore => return Ok(()),
        Spawned::Remove => {
            // `bot_kick <name>` also takes it out of bot_quota, so it isn't added back.
            ctx.server_command(&format!("bot_kick {}", bot.name()));
            return Ok(());
        }
        Spawned::Place => {}
    }
    // Let the game finish placing it at a spawn point first.
    ctx.schedule_in(Duration::from_millis(100), "place_bot", &bot.slot)?;
    Ok(())
}

#[handler]
fn place_bot(ctx: &mut Ctx, slot: i32) -> Result<()> {
    if !util::active(ctx) {
        return Ok(());
    }
    let mut all = bots(ctx);
    let Some(b) = all.get_mut(&slot) else { return Ok(()) };
    let bot = Player::from_slot(slot);
    let Some(pawn) = util::live_pawn(bot) else { return Ok(()) };
    util::teleport(pawn, &b.spot);
    if b.crouch {
        crouch(pawn);
        ctx.schedule_in(Duration::from_millis(100), "crouch_bot", &slot)?;
    }
    let boost_now = b.boost && !b.placed_once;
    if let Some(owner_pawn) = util::live_pawn(b.owner) {
        if boost_now {
            // Stand on the bot's head (MatchZy lifts the player by 80 units).
            let up = Spot { pos: Vector::new(b.spot.pos.x, b.spot.pos.y, b.spot.pos.z + BOOST_HEIGHT), ang: owner_pawn.eye_angles() };
            util::teleport(owner_pawn, &up);
        } else {
            start_unstick(ctx, b.owner, owner_pawn, bot, pawn)?;
        }
    }
    if !b.placed_once {
        b.placed_once = true;
        let key = match (b.crouch, boost_now) {
            (_, true) => "bot_boosted",
            (true, false) => "bot_placed_crouch",
            (false, false) => "bot_placed",
        };
        util::tell(ctx, b.owner, key, &[]);
        ctx.kv().set(K_BOTS, &all)?;
    }
    Ok(())
}

/// How far above the bot's feet a boosted player is put.
const BOOST_HEIGHT: f32 = 80.0;

/// FL_DUCKING in m_fFlags.
const FL_DUCKING: u32 = 1 << 1;

fn crouch(pawn: CCSPlayerPawn) {
    pawn.set_flags(pawn.flags() | FL_DUCKING);
    if let Some(m) = util::movement(pawn) {
        m.set_duck_amount(1.0);
        m.set_ducked(true);
    }
    if let Some(ai) = pawn.bot() {
        ai.set_is_crouching(true);
    }
}

#[handler]
fn crouch_bot(ctx: &mut Ctx, slot: i32) {
    if !util::active(ctx) {
        return;
    }
    if let Some(pawn) = util::live_pawn(Player::from_slot(slot)) {
        crouch(pawn);
    }
}

// ---------------------------------------------------------------------------
// Temporary no-collision between a bot and its owner
// ---------------------------------------------------------------------------

const COLLISION_GROUP_DEBRIS: u8 = 1;
const COLLISION_GROUP_PLAYER_MOVEMENT: u8 = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Unstick {
    timer: TimerId,
    a: Player,
    b: Player,
    /// Original (collision group, collision attribute group) of a and b.
    groups: [(u8, u8); 2],
    ticks: u32,
}

fn groups_of(pawn: CCSPlayerPawn) -> (u8, u8) {
    let c = pawn.collision();
    let g = c.map(|c| c.collision_group()).unwrap_or(COLLISION_GROUP_PLAYER_MOVEMENT);
    let a = c.and_then(|c| c.collision_attribute()).map(|a| a.collision_group()).unwrap_or(g);
    // If a previous unstick is still running, don't save its temporary value.
    let fix = |v: u8| if v == COLLISION_GROUP_DEBRIS { COLLISION_GROUP_PLAYER_MOVEMENT } else { v };
    (fix(g), fix(a))
}

fn set_groups(pawn: CCSPlayerPawn, (group, attr): (u8, u8)) {
    if let Some(c) = pawn.collision() {
        c.set_collision_group(group);
        if let Some(a) = c.collision_attribute() {
            a.set_collision_group(attr);
        }
    }
}

fn restore_collision(u: &Unstick) {
    for (p, g) in [(u.a, u.groups[0]), (u.b, u.groups[1])] {
        if let Some(pawn) = util::live_pawn(p) {
            set_groups(pawn, g);
        }
    }
}

fn start_unstick(ctx: &Ctx, owner: Player, owner_pawn: CCSPlayerPawn, bot: Player, bot_pawn: CCSPlayerPawn) -> Result<()> {
    let mut all: BTreeMap<i32, Unstick> = ctx.kv().get(K_UNSTICK).unwrap_or_default();
    if let Some(old) = all.remove(&bot.slot) {
        ctx.cancel(old.timer);
        restore_collision(&old);
    }
    let groups = [groups_of(owner_pawn), groups_of(bot_pawn)];
    set_groups(owner_pawn, (COLLISION_GROUP_DEBRIS, COLLISION_GROUP_DEBRIS));
    set_groups(bot_pawn, (COLLISION_GROUP_DEBRIS, COLLISION_GROUP_DEBRIS));
    let timer = ctx.schedule_every(Duration::from_millis(100), "unstick_check", &bot.slot)?;
    all.insert(bot.slot, Unstick { timer, a: owner, b: bot, groups, ticks: 0 });
    ctx.kv().set(K_UNSTICK, &all)
}

/// World-space bounding box of a pawn.
fn bounds(pawn: CCSPlayerPawn) -> Option<(Vector, Vector)> {
    let o = pawn.as_entity().origin()?;
    let c = pawn.collision()?;
    let (mn, mx) = (c.mins(), c.maxs());
    Some((Vector::new(o.x + mn.x, o.y + mn.y, o.z + mn.z), Vector::new(o.x + mx.x, o.y + mx.y, o.z + mx.z)))
}

pub fn boxes_overlap(a: (Vector, Vector), b: (Vector, Vector)) -> bool {
    a.0.x <= b.1.x && a.1.x >= b.0.x && a.0.y <= b.1.y && a.1.y >= b.0.y && a.0.z <= b.1.z && a.1.z >= b.0.z
}

#[handler]
fn unstick_check(ctx: &mut Ctx, bot_slot: i32) -> Result<()> {
    let mut all: BTreeMap<i32, Unstick> = ctx.kv().get(K_UNSTICK).unwrap_or_default();
    let Some(u) = all.get_mut(&bot_slot) else { return Ok(()) };
    u.ticks += 1;
    let (a, b) = (util::live_pawn(u.a), util::live_pawn(u.b));
    let still_inside = match (a.and_then(bounds), b.and_then(bounds)) {
        (Some(x), Some(y)) => boxes_overlap(x, y),
        _ => false,
    };
    // Give up after 20 s (e.g. the owner stays inside the bot).
    if still_inside && u.ticks < 200 && util::active(ctx) {
        return ctx.kv().set(K_UNSTICK, &all);
    }
    let u = all.remove(&bot_slot).expect("present");
    ctx.cancel(u.timer);
    restore_collision(&u);
    ctx.kv().set(K_UNSTICK, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawns() {
        let (t, ct) = (Team::Terrorist, Team::CounterTerrorist);
        // A bot's first spawn event comes before it has a team: never judge it then.
        assert_eq!(on_spawn(false, Team::None, || panic!("no claim before it has a team"), true), Spawned::Ignore);
        // On a team with a request waiting: it is the one that was asked for.
        assert_eq!(on_spawn(false, t, || true, true), Spawned::Place);
        // On a team with nothing waiting, right after a !bot: the game's extra.
        assert_eq!(on_spawn(false, ct, || false, true), Spawned::Remove);
        // Nobody asked for a bot lately: not ours to remove.
        assert_eq!(on_spawn(false, ct, || false, false), Spawned::Ignore);
        // Ours respawning: back to its spot, no claim needed.
        assert_eq!(on_spawn(true, t, || panic!("already ours"), false), Spawned::Place);
    }

    #[test]
    fn requests_go_to_the_right_team() {
        let req = |id: i64, team: u8| Request { id, owner: Player::from_slot(0), spot: Spot::default(), crouch: false, boost: false, at: 0.0, team };
        let (t, ct) = (Team::Terrorist as u8, Team::CounterTerrorist as u8);
        let reqs = vec![req(1, ct), req(2, t), req(3, ct)];
        // A bot takes the oldest request for its own team first.
        assert_eq!(request_for(&reqs, t), Some(1));
        assert_eq!(request_for(&reqs, ct), Some(0));
        // Landed on the other team: it still takes the request (and is moved over).
        assert_eq!(request_for(&reqs[..1], t), Some(0));
        assert_eq!(request_for(&[], t), None);
        // Requests stored before the team was kept go to whoever comes.
        assert_eq!(request_for(&[req(4, 0)], t), Some(0));
    }

    #[test]
    fn overlap() {
        let a = (Vector::new(0.0, 0.0, 0.0), Vector::new(32.0, 32.0, 72.0));
        let b = (Vector::new(16.0, 16.0, 0.0), Vector::new(48.0, 48.0, 72.0));
        let c = (Vector::new(33.0, 0.0, 0.0), Vector::new(64.0, 32.0, 72.0));
        assert!(boxes_overlap(a, b));
        assert!(!boxes_overlap(a, c));
    }
}
