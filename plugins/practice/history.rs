//! Grenade throw history: !last, !back, !forward, !rethrow, !throwindex,
//! !lastindex, !delay, detonation times.
//!
//! `grenade_thrown` records where the player stood and looked; the projectile
//! entity (read one frame after it spawns, once its velocity is set) adds the
//! trajectory data used by !rethrow and the detonation timer.

use std::collections::BTreeMap;

use csrs::action::{Choice, Outcome, Rest};
use csrs::prelude::*;
use csrs::schema::{CBaseCSGrenadeProjectile, CCSPlayerPawn};

use crate::grenade::{GrenadeKind, PROJECTILES, kind_name};
use crate::natives;
use crate::util::{self, Spot};

/// What a projectile looked like right after it was thrown.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Projectile {
    pub origin: Vector,
    pub angles: Vector,
    pub velocity: Vector,
    #[serde(default)]
    pub ang_velocity: Vector,
    /// Item definition index of the grenade (molotov vs incendiary, ...).
    #[serde(default)]
    pub item_index: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Throw {
    pub spot: Spot,
    pub kind: Option<GrenadeKind>,
    /// Game time (`ctx.curtime()`) of the throw.
    pub at: f32,
    pub projectile: Option<Projectile>,
    /// Seconds to wait before re-throwing it (!delay).
    #[serde(default)]
    pub delay: f32,
}

/// One player's throws on the current map, oldest first, plus the position
/// !back/!forward are at (`None` = not browsing, i.e. after the newest throw).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct History {
    pub map: String,
    pub throws: Vec<Throw>,
    pub cursor: Option<usize>,
}

impl History {
    /// Drops everything if it belongs to another map.
    pub fn for_map(mut self, map: &str) -> History {
        if self.map != map {
            self = History { map: map.to_string(), ..History::default() };
        }
        self
    }

    pub fn push(&mut self, t: Throw, cap: usize) {
        self.throws.push(t);
        let cap = cap.max(1);
        if self.throws.len() > cap {
            let extra = self.throws.len() - cap;
            self.throws.drain(..extra);
        }
        self.cursor = None;
    }

    /// Adds projectile data to the newest matching throw from the last 2 s.
    /// Returns false if there is none (the caller then records a new throw).
    pub fn attach(&mut self, kind: GrenadeKind, now: f32, p: Projectile) -> bool {
        for t in self.throws.iter_mut().rev().take(4) {
            if now - t.at > 2.0 {
                break;
            }
            if t.projectile.is_none() && (t.kind.is_none() || t.kind == Some(kind)) {
                t.kind = Some(kind);
                t.projectile = Some(p);
                return true;
            }
        }
        false
    }

    /// Index of the newest throw (and stop browsing there).
    pub fn last(&mut self) -> Option<usize> {
        let i = self.throws.len().checked_sub(1)?;
        self.cursor = Some(i);
        Some(i)
    }

    /// One throw older than the current one (the newest if not browsing).
    pub fn back(&mut self) -> Option<usize> {
        let newest = self.throws.len().checked_sub(1)?;
        let i = self.cursor.map_or(newest, |c| c.min(newest).saturating_sub(1));
        self.cursor = Some(i);
        Some(i)
    }

    /// One throw newer than the current one.
    pub fn forward(&mut self) -> Option<usize> {
        let newest = self.throws.len().checked_sub(1)?;
        let i = self.cursor.map_or(newest, |c| (c + 1).min(newest));
        self.cursor = Some(i);
        Some(i)
    }

    /// Throw number `n` (1 = oldest).
    pub fn goto(&mut self, n: usize) -> Option<usize> {
        (1..=self.throws.len()).contains(&n).then(|| {
            self.cursor = Some(n - 1);
            n - 1
        })
    }
}

const K_HISTORY: &str = "history";

pub fn history(ctx: &Ctx, p: Player) -> History {
    p.data().get::<History>(K_HISTORY).unwrap_or_default().for_map(&ctx.map_name())
}

fn save_history(p: Player, h: &History) {
    let _ = p.data().set(K_HISTORY, h);
}

// ---------------------------------------------------------------------------
// Recording
// ---------------------------------------------------------------------------

#[event]
fn on_grenade_thrown(ctx: &mut Ctx, ev: events::EventGrenadeThrown) {
    if !util::active(ctx) {
        return;
    }
    let Some(p) = ev.userid().filter(|p| !p.is_bot()) else { return };
    let Some(pawn) = util::live_pawn(p) else { return };
    let Some(spot) = util::spot_of(pawn) else { return };
    let kind = GrenadeKind::from_weapon(&ev.weapon());
    let now = ctx.curtime();
    let mut h = history(ctx, p);
    // The projectile may have been recorded first (it creates the entry then).
    if let Some(t) = h.throws.last_mut()
        && t.projectile.is_some()
        && t.kind == kind
        && now - t.at < 0.25
    {
        t.spot = spot;
        save_history(p, &h);
        return;
    }
    h.push(Throw { spot, kind, at: now, projectile: None, delay: 0.0 }, util::config(ctx).history_size);
    save_history(p, &h);
}

/// Projectiles we spawned ourselves (!rethrow): not recorded as throws.
const K_OWN: &str = "own_projectiles";

#[on_entity_spawned]
fn on_spawned(ctx: &mut Ctx, e: Entity) -> Result<()> {
    let class = e.classname();
    if !PROJECTILES.contains(&class.as_str()) || !util::active(ctx) {
        return Ok(());
    }
    // Velocity and thrower are set after spawning: read it next frame.
    ctx.post("record_projectile", &e.handle())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct NadeTime {
    slot: i32,
    kind: GrenadeKind,
    at: f32,
}

/// Entity index -> thrower and throw time, for the detonation messages.
const K_TIMES: &str = "nade_times";

#[handler]
fn record_projectile(ctx: &mut Ctx, handle: u32) {
    if !util::active(ctx) {
        return;
    }
    let own: Vec<u32> = ctx.kv().get(K_OWN).unwrap_or_default();
    if own.contains(&handle) {
        return;
    }
    let Some(e) = Entity::from_handle(handle) else { return };
    let Some(kind) = GrenadeKind::from_projectile(&e.classname()) else { return };
    let proj = unsafe { CBaseCSGrenadeProjectile::from_entity(e) };
    let Some(thrower) = proj.thrower() else { return };
    let Some(ctrl) = Pawn::from(thrower).controller() else { return };
    let p = Player::from_slot(ctrl.index() - 1);
    if !p.is_connected() || p.is_bot() {
        return;
    }
    let now = ctx.curtime();
    let Some(origin) = e.origin() else { return };
    let angles = proj.body_component().and_then(|b| b.scene_node()).map(|n| n.abs_rotation()).unwrap_or_default();
    let data = Projectile { origin, angles, velocity: e.velocity().unwrap_or_default(), ang_velocity: proj.ang_velocity(), item_index: proj.item_index() };

    let mut h = history(ctx, p);
    if !h.attach(kind, now, data) {
        // No grenade_thrown seen for it: record the throw from here.
        let spot = util::live_pawn(p).and_then(util::spot_of);
        if let Some(spot) = spot {
            h.push(Throw { spot, kind: Some(kind), at: now, projectile: Some(data), delay: 0.0 }, util::config(ctx).history_size);
        }
    }
    save_history(p, &h);

    let _ = ctx.kv().update(K_TIMES, |m: &mut BTreeMap<i32, NadeTime>| {
        m.retain(|_, t| now - t.at < 60.0 && now >= t.at);
        m.insert(e.index(), NadeTime { slot: p.slot, kind, at: now });
    });
}

fn detonated(ctx: &Ctx, entity_index: i32) {
    let mut m: BTreeMap<i32, NadeTime> = ctx.kv().get(K_TIMES).unwrap_or_default();
    let Some(t) = m.remove(&entity_index) else { return };
    let _ = ctx.kv().set(K_TIMES, &m);
    if !util::active(ctx) || util::dryrun(ctx) || !util::config(ctx).show_detonation_times {
        return;
    }
    let p = Player::from_slot(t.slot);
    let took = (ctx.curtime() - t.at).max(0.0) as f64;
    let kind = kind_name(ctx, Some(p), Some(t.kind));
    let secs = util::secs(took);
    if crate::ui::toasts(ctx, p) {
        crate::ui::toast(&ctx.t(Some(p), "ui_toast_pop", &[("kind", &kind)]), &ctx.t(Some(p), "ui_toast_pop_secs", &[("secs", &secs)]), p);
    } else {
        util::tell(ctx, p, "detonate_time", &[("kind", &kind), ("secs", &secs)]);
    }
}

#[event]
fn on_smoke_detonate(ctx: &mut Ctx, ev: events::EventSmokegrenadeDetonate) {
    detonated(ctx, ev.entityid());
}

#[event]
fn on_flash_detonate(ctx: &mut Ctx, ev: events::EventFlashbangDetonate) {
    detonated(ctx, ev.entityid());
}

#[event]
fn on_he_detonate(ctx: &mut Ctx, ev: events::EventHegrenadeDetonate) {
    detonated(ctx, ev.entityid());
}

#[event]
fn on_decoy_started(ctx: &mut Ctx, ev: events::EventDecoyStarted) {
    detonated(ctx, ev.entityid());
}

/// Forget per-map state (entity indices and positions mean nothing on a new map).
pub fn reset_map_state(ctx: &Ctx) {
    ctx.kv().remove(K_TIMES);
    ctx.kv().remove(K_OWN);
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// The caller's newest throws (newest first), for the UI's pickers.
pub fn throw_choices(ctx: &Ctx) -> Vec<Choice> {
    let Some(p) = ctx.caller().player() else { return Vec::new() };
    let h = history(ctx, p);
    let team = p.team();
    (0..crate::ui::ROWS)
        .filter_map(|row| crate::ui::throw_number(h.throws.len(), row))
        .map(|n| {
            let t = &h.throws[n - 1];
            let image = crate::ui::weapon(t.kind, t.projectile.map(|pr| pr.item_index).unwrap_or(0), team).map(csrs::ui::Image::weapon).unwrap_or_default();
            Choice { value: n.to_string(), label: format!("#{n} {}", kind_name(ctx, Some(p), t.kind)), image }
        })
        .collect()
}

/// Teleports to throw `i` and says which one it is.
fn go_to(ctx: &Ctx, p: Player, pawn: CCSPlayerPawn, h: &History, i: usize) -> String {
    let t = &h.throws[i];
    util::teleport(pawn, &t.spot);
    if let Some(kind) = t.kind {
        p.client_command(kind.slot_command());
    }
    let kind = kind_name(ctx, Some(p), t.kind);
    util::tr(ctx, "throw_teleport", &[("n", &(i + 1).to_string()), ("total", &h.throws.len().to_string()), ("kind", &kind)])
}

/// Shared shape of !last / !back / !forward.
fn browse(ctx: &Ctx, step: impl FnOnce(&mut History) -> Option<usize>) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let mut h = history(ctx, p);
    if h.throws.is_empty() {
        return Err(util::tr(ctx, "no_throws", &[]).into());
    }
    let pawn = util::alive_pawn(ctx, p)?;
    let i = step(&mut h).ok_or_else(|| util::tr(ctx, "no_throws", &[]))?;
    let msg = go_to(ctx, p, pawn, &h, i);
    save_history(p, &h);
    Ok(msg)
}

/// Go back to where you threw your last grenade.
#[action(group = "throws", permission = "practice.use", image = "i-undo", order = 21, player_only, title = "Last throw", close, when = "crate::util::active")]
fn last(ctx: &mut Ctx) -> Result<String> {
    browse(ctx, History::last)
}

/// Step back through your grenade throws, or jump to throw number N.
#[action(group = "throws", permission = "practice.use", image = "i-back", order = 22, player_only, title = "Back", close, when = "crate::util::active")]
fn back(ctx: &mut Ctx, #[param(title = "Throw number", presets_from = "throw_choices")] number: Option<u32>) -> Result<String> {
    let Some(n) = number else { return browse(ctx, History::back) };
    let p = util::practice_player(ctx)?;
    let total = history(ctx, p).throws.len();
    if total > 0 && !(1..=total).contains(&(n as usize)) {
        return Err(util::tr(ctx, "back_range", &[("total", &total.to_string())]).into());
    }
    browse(ctx, |h| h.goto(n as usize))
}

/// Step forward through your grenade throws.
#[action(group = "throws", permission = "practice.use", image = "i-skip", order = 23, player_only, title = "Forward", close, when = "crate::util::active")]
fn forward(ctx: &mut Ctx) -> Result<String> {
    browse(ctx, History::forward)
}

/// Remembers a projectile we created, so it isn't recorded as a new throw.
fn mark_own(ctx: &Ctx, handle: u32) {
    let _ = ctx.kv().update(K_OWN, |v: &mut Vec<u32>| {
        v.push(handle);
        let extra = v.len().saturating_sub(32);
        v.drain(..extra);
    });
}

/// Without the game's factory, a flashbang still works as a plain entity
/// (MatchZy does the same): create, spawn, then launch it.
fn flash_without_factory(ctx: &Ctx, p: Player, data: &Projectile) -> bool {
    let Some(e) = ctx.create_entity("flashbang_projectile") else { return false };
    mark_own(ctx, e.handle());
    e.spawn();
    let g = unsafe { CBaseCSGrenadeProjectile::from_entity(e) };
    g.set_initial_position(data.origin);
    g.set_initial_velocity(data.velocity);
    if let Some(pawn) = util::live_pawn(p) {
        g.set_thrower(Some(&pawn));
        g.set_original_thrower(Some(&pawn));
        g.set_owner_entity(Some(&util::base_entity(pawn)));
        g.set_team_num(pawn.team_num());
    }
    e.teleport(Some(data.origin), Some(data.angles), Some(data.velocity));
    true
}

/// Throws `t` again for `p`, right now. The error (in `p`'s language) says why it can't.
fn rethrow_now(ctx: &Ctx, p: Player, t: &Throw) -> std::result::Result<(), String> {
    let kind_txt = kind_name(ctx, Some(p), t.kind);
    let why = |key: &str| ctx.t(Some(p), key, &[("kind", &kind_txt)]);
    let (Some(kind), Some(data)) = (t.kind, t.projectile) else { return Err(why("rethrow_no_data")) };
    let pawn = util::live_pawn(p);
    let team = p.team();
    let item_def = if data.item_index != 0 { i32::from(data.item_index) } else { natives::default_item_def(kind, team) };
    let spawn = natives::Spawn {
        kind,
        origin: data.origin,
        angles: data.angles,
        velocity: data.velocity,
        ang_velocity: data.ang_velocity,
        item_def,
        team,
        thrower: pawn.map(|pw| pw.as_ptr()).unwrap_or(std::ptr::null_mut()),
    };
    match natives::spawn(ctx, &spawn) {
        Ok(e) => {
            mark_own(ctx, e.handle());
            Ok(())
        }
        Err(natives::Unavailable::Factory) if kind == GrenadeKind::Flash && flash_without_factory(ctx, p, &data) => Ok(()),
        Err(natives::Unavailable::Factory) => Err(why("rethrow_unavailable")),
        Err(natives::Unavailable::BadData) => Err(why("rethrow_no_data")),
        Err(natives::Unavailable::Failed) => Err(why("rethrow_failed")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DelayedThrow {
    slot: i32,
    steamid: u64,
    throw: Throw,
}

/// Throws now, or after the throw's !delay.
fn throw_or_schedule(ctx: &Ctx, p: Player, t: &Throw) -> Result<()> {
    if t.delay > 0.0 {
        let job = DelayedThrow { slot: p.slot, steamid: p.steamid(), throw: t.clone() };
        ctx.schedule_in(Duration::from_secs_f32(t.delay.min(MAX_DELAY)), "delayed_throw", &job)?;
    } else {
        rethrow_now(ctx, p, t)?;
    }
    Ok(())
}

#[handler]
fn delayed_throw(ctx: &mut Ctx, job: DelayedThrow) {
    let p = Player::from_slot(job.slot);
    if util::active(ctx)
        && p.is_connected()
        && p.steamid() == job.steamid
        && let Err(why) = rethrow_now(ctx, p, &job.throw)
    {
        p.print_chat(why);
    }
}

const MAX_DELAY: f32 = 30.0;

/// Throw your last grenade again, from where it left your hand.
#[action(group = "throws", permission = "practice.use", image = "w-hegrenade", order = 20, player_only, title = "Rethrow", when = "crate::util::active")]
fn rethrow(ctx: &mut Ctx) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let h = history(ctx, p);
    let t = h.throws.last().ok_or_else(|| util::tr(ctx, "no_throws", &[]))?;
    let n = h.throws.len().to_string();
    throw_or_schedule(ctx, p, t)?;
    Ok(util::tr(ctx, "throwindex_throwing", &[("n", &n), ("total", &n)]))
}

/// Parses !throwindex numbers: the valid ones, and a message for each bad one.
pub fn parse_indices(text: &str, total: usize) -> (Vec<usize>, Vec<(String, bool)>) {
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    for a in text.split(|c: char| c.is_whitespace() || c == ',').filter(|a| !a.is_empty()) {
        match a.parse::<usize>() {
            Ok(n) if (1..=total).contains(&n) => ok.push(n),
            Ok(_) => bad.push((a.to_string(), true)),
            Err(_) => bad.push((a.to_string(), false)),
        }
    }
    (ok, bad)
}

/// Throw grenades from your history again (numbers from !lastindex; several at once).
#[action(group = "throws", permission = "practice.use", image = "i-round_hash", order = 24, player_only, title = "Throw by number", when = "crate::util::active")]
fn throwindex(ctx: &mut Ctx, #[param(presets_from = "throw_choices")] numbers: Rest) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let h = history(ctx, p);
    if h.throws.is_empty() {
        return Err(util::tr(ctx, "no_throws", &[]).into());
    }
    let total = h.throws.len().to_string();
    let (ok, bad) = parse_indices(&numbers, h.throws.len());
    let mut lines = Vec::new();
    for (arg, is_number) in &bad {
        lines.push(if *is_number { util::tr(ctx, "back_range", &[("total", &total)]) } else { util::tr(ctx, "not_a_number", &[("arg", arg)]) });
    }
    for n in &ok {
        throw_or_schedule(ctx, p, &h.throws[n - 1])?;
        lines.push(util::tr(ctx, "throwindex_throwing", &[("n", &n.to_string()), ("total", &total)]));
    }
    if ok.is_empty() {
        if lines.is_empty() {
            lines.push(util::tr(ctx, "throwindex_usage", &[("total", &total)]));
        }
        return Err(lines.join(" ").into());
    }
    Ok(lines.join(" "))
}

/// The number of your last grenade throw (for !throwindex and !back).
#[action(group = "throws", permission = "practice.use", image = "i-info_i", order = 25, player_only, title = "Last throw number", when = "crate::util::active")]
fn lastindex(ctx: &mut Ctx) -> Result<Outcome> {
    let p = util::practice_player(ctx)?;
    match history(ctx, p).throws.len() {
        0 => Err(util::tr(ctx, "no_throws", &[]).into()),
        n => Ok(Outcome::ok(util::tr(ctx, "lastindex", &[("n", &n.to_string())])).data(&n)),
    }
}

/// Parses a !delay argument: seconds, 0 (no delay) to 30.
pub fn parse_delay(s: &str) -> Option<f32> {
    let v: f32 = s.trim().replace(',', ".").parse().ok()?;
    (v.is_finite() && (0.0..=MAX_DELAY).contains(&v)).then_some(v)
}

/// Wait this long before re-throwing your last grenade (!rethrow / !throwindex); 0 = no delay.
#[action(group = "throws", permission = "practice.use", image = "i-hourglass", order = 26, player_only, title = "Rethrow delay", when = "crate::util::active")]
fn delay(ctx: &mut Ctx, #[param(presets = "0,0.5,1,1.5,2,3,5,10", min = 0, max = 30)] seconds: String) -> Result<String> {
    let p = util::practice_player(ctx)?;
    let secs = parse_delay(&seconds).ok_or_else(|| util::tr(ctx, "delay_usage", &[("max", &MAX_DELAY.to_string())]))?;
    let mut h = history(ctx, p);
    let n = h.throws.len();
    let t = h.throws.last_mut().ok_or_else(|| util::tr(ctx, "no_throws", &[]))?;
    t.delay = secs;
    save_history(p, &h);
    Ok(util::tr(ctx, "delay_set", &[("secs", &util::secs(f64::from(secs))), ("n", &n.to_string())]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(at: f32) -> Throw {
        Throw { spot: Spot::default(), kind: Some(GrenadeKind::Smoke), at, projectile: None, delay: 0.0 }
    }

    #[test]
    fn browsing() {
        let mut h = History::default();
        assert_eq!(h.last(), None);
        assert_eq!(h.back(), None);
        for i in 0..3 {
            h.push(t(i as f32), 10);
        }
        assert_eq!(h.back(), Some(2)); // first !back goes to the newest
        assert_eq!(h.back(), Some(1));
        assert_eq!(h.back(), Some(0));
        assert_eq!(h.back(), Some(0)); // stays at the oldest
        assert_eq!(h.forward(), Some(1));
        assert_eq!(h.forward(), Some(2));
        assert_eq!(h.forward(), Some(2));
        assert_eq!(h.goto(1), Some(0));
        assert_eq!(h.goto(4), None);
        h.push(t(5.0), 10); // a new throw resets browsing
        assert_eq!(h.cursor, None);
        assert_eq!(h.last(), Some(3));
    }

    #[test]
    fn capped() {
        let mut h = History::default();
        for i in 0..5 {
            h.push(t(i as f32), 3);
        }
        assert_eq!(h.throws.len(), 3);
        assert_eq!(h.throws[0].at, 2.0);
    }

    #[test]
    fn attaches_projectiles() {
        let p = Projectile { origin: Vector::new(1.0, 2.0, 3.0), angles: Vector::default(), velocity: Vector::default(), ang_velocity: Vector::default(), item_index: 0 };
        let mut h = History::default();
        h.push(t(10.0), 10);
        assert!(!h.attach(GrenadeKind::Flash, 10.1, p)); // other kind
        assert!(h.attach(GrenadeKind::Smoke, 10.1, p));
        assert!(!h.attach(GrenadeKind::Smoke, 10.2, p)); // already has one
        h.push(t(20.0), 10);
        assert!(!h.attach(GrenadeKind::Smoke, 25.0, p)); // too late
    }

    #[test]
    fn indices() {
        let (ok, bad) = parse_indices("1 3,9 x", 5);
        assert_eq!(ok, vec![1, 3]);
        assert_eq!(bad, vec![("9".to_string(), true), ("x".to_string(), false)]);
        assert_eq!(parse_indices("", 5), (vec![], vec![]));
    }

    #[test]
    fn delays() {
        assert_eq!(parse_delay("1.5"), Some(1.5));
        assert_eq!(parse_delay("0,5"), Some(0.5));
        assert_eq!(parse_delay("0"), Some(0.0));
        assert_eq!(parse_delay("-1"), None);
        assert_eq!(parse_delay("31"), None);
        assert_eq!(parse_delay("NaN"), None);
        assert_eq!(parse_delay("x"), None);
    }

    #[test]
    fn map_change_clears() {
        let mut h = History { map: "de_dust2".into(), ..History::default() };
        h.push(t(1.0), 10);
        assert_eq!(h.clone().for_map("de_dust2").throws.len(), 1);
        assert!(h.for_map("de_mirage").throws.is_empty());
    }
}
