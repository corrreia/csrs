//! Fun: big heads, a third-person camera, and admin fun commands.
//!
//! - `!bighead [players] [size]`: head size (`m_flBigHeadScale`, the field
//!   behind the game's Big Head mutator); no size switches between normal and
//!   `bighead_scale`. No players: your own.
//! - `!bigheadkd`: everyone's head follows their scoreboard KD instead.
//! - `!thirdperson [players]` (`!3p`): third person. A `point_camera` follows
//!   behind the player and becomes their view (`m_hViewEntity`), as in
//!   criskkky's SwiftlyS2 ThirdPerson plugin
//!   (https://github.com/criskkky/sws2-thirdperson, Apache-2.0).
//! - `!autobhop [on]` (`!bunnyhop`): auto bunny hop for everyone, over whatever
//!   is being played: only `sv_autobunnyhopping` and `sv_enablebunnyhopping`,
//!   which get the server's own values back after. Game modes that set them
//!   themselves (`auto_bhop_skip_modes`) go first ([`auto_bhop_sync`]).
//! - Admin fun commands, after SourceMod's funcommands: `!beacon`, `!slap`,
//!   `!freeze`, `!speed`, `!gravity`, `!noclip`, `!god`, each on players.
//!   `!speed` and `!noclip` are also names of movement modes (bhop's
//!   speedometer, kz's noclip), and `!autobhop` is bhop's switch too: while
//!   such a mode runs, the core gives the name to it, so `!setspeed`,
//!   `!setnoclip` and `!bunnyhop` always reach these.
//!
//! Each player has one [`Effects`] record, what they should have; actions
//! only edit it. The tick makes the game match it ([`reconcile`]), again and
//! again, because the game resets some of it (head sizes every frame, speed
//! after a hit). What the tick changed in the game is kept in [`Applied`], so
//! it only ever undoes its own changes.
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use csrs::action::{Outcome, Param, ParamSpec, Players};
use csrs::entity::{schema_offset, Entity, Vector};
use csrs::pawns;
use csrs::prelude::*;
use csrs::rng::Rng;
use csrs::schema::{CBeam, CCSPlayerController, CCSPlayerPawn, Color, MoveType_t};
use csrs::trace;
use csrs::ui::MenuEntry;

plugin! { name: "Fun", author: "csrs", description: "Big heads, third person and admin fun commands" }

permissions! {
    "fun.bighead" => { default: true, description: "Change your own head size" },
    "fun.bighead.others" => { default: op, description: "Change other players' head size (!bighead <players> [size])" },
    "fun.thirdperson" => { default: op, description: "Third person (it shows around corners)" },
    "fun.thirdperson.others" => { default: op, description: "Put other players in third person (!thirdperson <players>)" },
    "fun.admin" => { default: op, description: "Heads by KD for everyone" },
    "fun.autobhop" => { default: op, description: "Auto bunny hop for everyone (!autobhop)" },
    "fun.beacon" => { default: op, description: "Beacon on players (!beacon)" },
    "fun.slap" => { default: op, description: "Slap players (!slap)" },
    "fun.freeze" => { default: op, description: "Freeze players (!freeze)" },
    "fun.speed" => { default: op, description: "Change players' speed (!speed)" },
    "fun.gravity" => { default: op, description: "Change players' gravity (!gravity)" },
    "fun.noclip" => { default: op, description: "Noclip for players (!noclip)" },
    "fun.god" => { default: op, description: "God mode for players (!god)" },
}

/// Fun settings.
#[derive(Serialize, Deserialize, Config)]
#[serde(default)]
struct Settings {
    /// Head size `!bighead` switches to (1 is normal).
    bighead_scale: f32,
    /// Smallest head size, for `!bighead` and the KD heads.
    min_scale: f32,
    /// Biggest head size, for `!bighead` and the KD heads.
    max_scale: f32,
    /// Heads follow KD from the start (`!bigheadkd` switches it until the server restarts).
    kd_heads: bool,
    /// KD heads: how much bigger per 1 of KD above 1 (KD 3 with 0.5 is 2x), and smaller below.
    kd_step: f32,
    /// Auto bunny hop for everyone from the start (`!autobhop` switches it until the server restarts).
    auto_bhop: bool,
    /// Auto bunny hop: jumps may go faster than the game's limit (sv_enablebunnyhopping);
    /// off, holding jump still hops, at about running speed.
    auto_bhop_keep_speed: bool,
    /// Auto bunny hop waits while one of these game modes (plugin names) runs: they set bunny hopping themselves.
    auto_bhop_skip_modes: Vec<String>,
    /// Third person: how far behind the player the camera is.
    tp_distance: f32,
    /// Third person: how far above the eyes the camera is.
    tp_height: f32,
    /// Beacon: the ring's widest radius (units); it grows to this between beeps.
    beacon_radius: f32,
    /// Beacon: seconds between beeps.
    beacon_interval: f32,
    /// Beacon: how many straight pieces the ring is made of.
    beacon_segments: u32,
    /// Beacon: the ring's line width.
    beacon_width: f32,
    /// Beacon: the ring's height above the player's feet.
    beacon_height: f32,
    /// Beacon: the sound event of the beep (empty: no sound).
    beacon_sound: String,
    /// Slap: damage when `!slap` is given none.
    slap_damage: i32,
    /// Slap: sideways push (units per second, in a random direction).
    slap_push: f32,
    /// Slap: upward push (units per second).
    slap_lift: f32,
    /// Slap: the sound event (empty: no sound).
    slap_sound: String,
    /// Slowest `!speed` (1 is normal).
    min_speed: f32,
    /// Fastest `!speed`.
    max_speed: f32,
    /// Lowest `!gravity` (1 is normal).
    min_gravity: f32,
    /// Highest `!gravity`.
    max_gravity: f32,
    /// Beacon, freeze, speed, gravity, noclip and god mode end when a round starts (they always end on death).
    round_reset: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            bighead_scale: 2.0,
            min_scale: 0.5,
            max_scale: 4.0,
            kd_heads: false,
            kd_step: 0.5,
            auto_bhop: false,
            auto_bhop_keep_speed: true,
            auto_bhop_skip_modes: vec!["bhop".into(), "kz".into(), "surf".into()],
            tp_distance: 110.0,
            tp_height: 10.0,
            beacon_radius: 250.0,
            beacon_interval: 1.0,
            beacon_segments: 16,
            beacon_width: 2.0,
            beacon_height: 10.0,
            beacon_sound: "Buttons.snd9".into(),
            slap_damage: 0,
            slap_push: 250.0,
            slap_lift: 300.0,
            slap_sound: "Player.DamageFall".into(),
            min_speed: 0.1,
            max_speed: 5.0,
            min_gravity: 0.1,
            max_gravity: 5.0,
            round_reset: true,
        }
    }
}

fn settings(ctx: &Ctx) -> Settings {
    ctx.config_or_default()
}

/// `player.data()` keys: the player's [`Effects`] and [`Applied`].
const K_FX: &str = "fx";
const K_APPLIED: &str = "applied";
/// `ctx.kv()`: KD heads switched by `!bigheadkd` (else the setting); auto
/// bunny hop switched by `!autobhop` (else the setting), and the values its
/// console variables had before; the mutator bit set by this plugin; the game rules proxy's handle.
const K_KD: &str = "kd_heads";
const K_BHOP: &str = "auto_bhop";
const K_BHOP_BEFORE: &str = "auto_bhop_before";
const K_MUTATOR: &str = "mutator";
const K_RULES: &str = "rules";
/// `CCSGameRules::m_nActiveMutators` bit the game checks before drawing big heads.
const MUTATOR_BIG_HEAD: i32 = 1;
const HEAD: &str = "m_flBigHeadScale";
/// Head sizes are worked out every this many ticks; everything else every tick.
const HEAD_EVERY: u32 = 16;
/// Auto bunny hop's console variables are checked every this many ticks (about a second).
const BHOP_EVERY: u32 = 64;
/// Hold jump to keep hopping; and jumps may exceed the game's speed limit.
const AUTO_HOP: &str = "sv_autobunnyhopping";
const KEEP_SPEED: &str = "sv_enablebunnyhopping";
static TICKS: AtomicU32 = AtomicU32::new(0);
/// Each slot's head size (f32 bits), for `#[on_check_transmit]`.
static WANT: [AtomicU32; 64] = [const { AtomicU32::new(0x3f80_0000) }; 64];

/// What a player should have. Actions edit this; [`reconcile`] makes it so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Effects {
    head: f32,
    third_person: bool,
    beacon: bool,
    frozen: bool,
    noclip: bool,
    god: bool,
    speed: f32,
    gravity: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Effects { head: 1.0, third_person: false, beacon: false, frozen: false, noclip: false, god: false, speed: 1.0, gravity: 1.0 }
    }
}

impl Effects {
    /// Ends what admins gave (head size and third person are the player's own).
    fn end_admin_effects(&mut self) {
        *self = Effects { head: self.head, third_person: self.third_person, ..Effects::default() };
    }
}

/// What [`reconcile`] changed in the game, to undo exactly that.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Applied {
    camera: Option<u32>,
    beams: Vec<u32>,
    /// Game time of the beacon's next beep.
    beep_at: f32,
    move_type: Option<u8>,
    speed: Option<f32>,
    gravity: Option<f32>,
}

fn effects(p: Player) -> Effects {
    p.data().get(K_FX).unwrap_or_default()
}

fn edit(p: Player, f: impl FnOnce(&mut Effects)) -> std::result::Result<(), String> {
    let mut fx = effects(p);
    f(&mut fx);
    p.data().set(K_FX, &fx).map_err(|e| e.message().to_string())
}

/// Head size for a KD: 1 at KD 1, `step` bigger per 1 of KD above, smaller below.
fn kd_scale(kills: i32, deaths: i32, s: &Settings) -> f32 {
    let kd = kills.max(0) as f32 / deaths.max(1) as f32;
    (1.0 + (kd - 1.0) * s.kd_step).clamp(s.min_scale, s.max_scale)
}

fn kd_heads(ctx: &Ctx, s: &Settings) -> bool {
    ctx.kv().get::<bool>(K_KD).unwrap_or(s.kd_heads)
}

/// `1.50` -> `1.5`, `2.00` -> `2`.
fn number(v: f32) -> String {
    format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_string()
}

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

/// `!bighead`'s first word: players (read like the SDK's `Players`), or a
/// size, which is for your own head (`!bighead 3`).
#[derive(Debug, Clone)]
enum HeadFor {
    Players(Vec<Player>),
    Size(f32),
}

impl Param for HeadFor {
    fn describe(spec: &mut ParamSpec) {
        Players::describe(spec);
    }
    fn parse(ctx: &Ctx, raw: &str) -> std::result::Result<Self, String> {
        match raw.trim().parse::<f32>() {
            Ok(n) => Ok(HeadFor::Size(n)),
            Err(_) => Players::parse(ctx, raw).map(|p| HeadFor::Players(p.0)),
        }
    }
}

/// The players an optional target means: none is the caller; anyone else
/// needs `others`.
fn aimed(ctx: &Ctx, players: Option<Vec<Player>>, others: &str) -> std::result::Result<Vec<Player>, String> {
    let me = ctx.caller().player();
    let Some(players) = players else { return me.map(|p| vec![p]).ok_or_else(|| ctx.t(None, "players_only", &[])) };
    if players.iter().any(|p| Some(*p) != me) && !ctx.caller().has_permission(others) {
        return Err(ctx.t(me, "not_others", &[]));
    }
    Ok(players)
}

/// "Bob, Ana" (or "5 players" when there are more than three).
fn names(ctx: &Ctx, players: &[Player]) -> String {
    if players.len() > 3 {
        return ctx.tr("n_players", &[("n", &players.len().to_string())]);
    }
    players.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
}

/// Tells the people an admin used `action` on (not the admin, not bots).
fn tell_targets(ctx: &Ctx, players: &[Player], action: &str) {
    let me = ctx.caller().player();
    let admin = ctx.caller().name();
    for p in players.iter().copied().filter(|p| Some(*p) != me) {
        let what = csrs::action::title(ctx, p, action);
        ctx.tell(p, "by_admin", &[("name", &admin), ("action", &what)]);
    }
}

/// Edits every target's record, then answers with `key` and their names.
fn apply(ctx: &Ctx, players: &[Player], action: &str, key: &str, args: &[(&str, &str)], f: impl Fn(&mut Effects)) -> Outcome {
    for p in players {
        if let Err(e) = edit(*p, &f) {
            return Outcome::err(e);
        }
    }
    tell_targets(ctx, players, action);
    let who = names(ctx, players);
    let mut all = vec![("names", who.as_str())];
    all.extend_from_slice(args);
    Outcome::ok(ctx.tr(key, &all))
}

/// On for everyone unless they all have it already, then off for everyone.
fn toggle(ctx: &Ctx, players: &[Player], action: &str, field: fn(&mut Effects) -> &mut bool) -> Outcome {
    let on = !players.iter().all(|p| *field(&mut effects(*p)));
    let key = format!("{action}_{}", if on { "on" } else { "off" });
    apply(ctx, players, action, &key, &[], |fx| *field(fx) = on)
}

/// A multiplier from 1 up to `max` and down to `min`; 1 resets.
fn multiplier(ctx: &Ctx, v: f32, min: f32, max: f32) -> std::result::Result<f32, String> {
    if !v.is_finite() {
        return Err(ctx.tr("bad_value", &[]));
    }
    Ok(v.clamp(min, max))
}

// ---------------------------------------------------------------------------
// Actions: yours
// ---------------------------------------------------------------------------

/// Head size (no players: yours).
#[action(group = "fun", permission = "fun.bighead", image = "i-kill_headshot", order = 1)]
fn bighead(ctx: &mut Ctx, players: Option<HeadFor>, #[param(presets = "1,1.5,2,3")] size: Option<f32>) -> Outcome {
    let (players, size) = match (players, size) {
        (Some(HeadFor::Size(n)), None) => (None, Some(n)),
        (Some(HeadFor::Size(n)), Some(_)) => return Outcome::err(ctx.tr("no_target", &[("target", &number(n))])),
        (Some(HeadFor::Players(v)), size) => (Some(v), size),
        (None, size) => (None, size),
    };
    let players = match aimed(ctx, players, "fun.bighead.others") {
        Ok(v) => v,
        Err(e) => return Outcome::err(e),
    };
    let s = settings(ctx);
    let all_big = players.iter().all(|p| effects(*p).head != 1.0);
    let size = size.unwrap_or(if all_big { 1.0 } else { s.bighead_scale });
    if !size.is_finite() {
        return Outcome::err(ctx.tr("bad_size", &[]));
    }
    let size = size.clamp(s.min_scale, s.max_scale);
    let shown = number(size);
    let me = ctx.caller().player();
    if players.len() == 1 && Some(players[0]) == me {
        if let Err(e) = edit(players[0], |fx| fx.head = size) {
            return Outcome::err(e);
        }
        let key = if kd_heads(ctx, &s) { "head_set_kd" } else { "head_set" };
        return Outcome::ok(ctx.t(me, key, &[("size", &shown)]));
    }
    apply(ctx, &players, "bighead", "head_set_for", &[("size", &shown)], |fx| fx.head = size)
}

/// Third person on or off (no players: yours).
#[action(group = "fun", permission = "fun.thirdperson", image = "i-camera", order = 2, aliases = "3p")]
fn thirdperson(ctx: &mut Ctx, players: Option<Players>) -> Outcome {
    let players = match aimed(ctx, players.map(|p| p.0), "fun.thirdperson.others") {
        Ok(v) => v,
        Err(e) => return Outcome::err(e),
    };
    let me = ctx.caller().player();
    if players.len() == 1 && Some(players[0]) == me {
        let on = !effects(players[0]).third_person;
        if let Err(e) = edit(players[0], |fx| fx.third_person = on) {
            return Outcome::err(e);
        }
        return Outcome::ok(ctx.t(me, if on { "tp_on" } else { "tp_off" }, &[]));
    }
    toggle(ctx, &players, "thirdperson", |fx| &mut fx.third_person)
}

// ---------------------------------------------------------------------------
// Actions: admins
// ---------------------------------------------------------------------------

/// Everyone's head follows their KD (again to stop).
#[action(group = "funadmin", permission = "fun.admin", image = "i-stats", order = 1)]
fn bigheadkd(ctx: &mut Ctx, on: Option<bool>) -> Outcome {
    let s = settings(ctx);
    let on = on.unwrap_or(!kd_heads(ctx, &s));
    if let Err(e) = ctx.kv().set(K_KD, &on) {
        return Outcome::err(e.message());
    }
    let who = ctx.caller().name();
    ctx.announce(if on { "kd_on" } else { "kd_off" }, &[("name", &who)]);
    Outcome::ok(ctx.tr(if on { "kd_on" } else { "kd_off" }, &[("name", &who)]))
}

/// Hold jump to keep hopping, for everyone (again to stop).
#[action(group = "funadmin", permission = "fun.autobhop", image = "i-exojump", order = 0, aliases = "bunnyhop")]
fn autobhop(ctx: &mut Ctx, on: Option<bool>) -> Outcome {
    let s = settings(ctx);
    let on = on.unwrap_or(!auto_bhop(ctx, &s));
    if let Err(e) = ctx.kv().set(K_BHOP, &on) {
        return Outcome::err(e.message());
    }
    auto_bhop_sync(ctx, &s);
    let mode = bhop_mode(ctx, &s).map(|_| csrs::modes::active_title(ctx).unwrap_or_default());
    let key = match (on, &mode) {
        (true, None) => "autobhop_on",
        (false, None) => "autobhop_off",
        (true, Some(_)) => "autobhop_on_after",
        (false, Some(_)) => "autobhop_off_after",
    };
    let who = ctx.caller().name();
    let args = [("name", who.as_str()), ("mode", mode.as_deref().unwrap_or_default())];
    ctx.announce_except(ctx.caller().player(), key, &args);
    Outcome::ok(ctx.tr(key, &args))
}

/// A ring and a beep on players, so everyone finds them (again to stop).
#[action(group = "funadmin", permission = "fun.beacon", image = "i-broadcast_ring", order = 2)]
fn beacon(ctx: &mut Ctx, players: Players) -> Outcome {
    toggle(ctx, &players, "beacon", |fx| &mut fx.beacon)
}

/// Knock players into the air, with some damage.
#[action(group = "funadmin", permission = "fun.slap", image = "i-pet_activity_kick", order = 3)]
fn slap(ctx: &mut Ctx, players: Players, #[param(presets = "0,5,10,25,50")] damage: Option<i32>) -> Outcome {
    let s = settings(ctx);
    let damage = damage.unwrap_or(s.slap_damage).max(0);
    let alive: Vec<(Player, Pawn)> = players.iter().filter_map(|p| p.pawn().filter(|pawn| pawn.is_alive()).map(|pawn| (*p, pawn))).collect();
    if alive.is_empty() {
        return Outcome::err(ctx.tr("none_alive", &[]));
    }
    let mut rng = Rng::from_time();
    for (p, pawn) in &alive {
        let angle = (rng.below(3600) as f32 / 10.0).to_radians();
        let v = pawn.velocity().unwrap_or_default();
        let push = Vector::new(v.x + angle.cos() * s.slap_push, v.y + angle.sin() * s.slap_push, v.z + s.slap_lift);
        pawn.teleport(None, None, Some(push));
        if !s.slap_sound.is_empty() {
            ctx.emit_sound(pawn, &s.slap_sound, 1.0);
        }
        if damage > 0 && !effects(*p).god {
            let hp = pawn.health() - damage;
            if hp <= 0 {
                p.slay();
            } else {
                pawn.set_health(hp);
            }
        }
    }
    let hit: Vec<Player> = alive.iter().map(|(p, _)| *p).collect();
    tell_targets(ctx, &hit, "slap");
    Outcome::ok(ctx.tr("slapped", &[("names", &names(ctx, &hit)), ("damage", &damage.to_string())]))
}

/// Players can't move (again to let go).
#[action(group = "funadmin", permission = "fun.freeze", image = "i-cold_trend", order = 4)]
fn freeze(ctx: &mut Ctx, players: Players) -> Outcome {
    toggle(ctx, &players, "freeze", |fx| &mut fx.frozen)
}

/// Players run faster or slower (1 is normal).
#[action(group = "funadmin", permission = "fun.speed", image = "i-fast", order = 5, aliases = "setspeed")]
fn speed(ctx: &mut Ctx, players: Players, #[param(presets = "0.5,1,1.5,2,3")] multiplier: f32) -> Outcome {
    let s = settings(ctx);
    let v = match self::multiplier(ctx, multiplier, s.min_speed, s.max_speed) {
        Ok(v) => v,
        Err(e) => return Outcome::err(e),
    };
    apply(ctx, &players, "speed", "speed_set", &[("value", &number(v))], |fx| fx.speed = v)
}

/// Players fall faster or slower (1 is normal).
#[action(group = "funadmin", permission = "fun.gravity", image = "i-parachute", order = 6)]
fn gravity(ctx: &mut Ctx, players: Players, #[param(presets = "0.25,0.5,1,2")] multiplier: f32) -> Outcome {
    let s = settings(ctx);
    let v = match self::multiplier(ctx, multiplier, s.min_gravity, s.max_gravity) {
        Ok(v) => v,
        Err(e) => return Outcome::err(e),
    };
    apply(ctx, &players, "gravity", "gravity_set", &[("value", &number(v))], |fx| fx.gravity = v)
}

/// Players fly through walls (again to stop).
#[action(group = "funadmin", permission = "fun.noclip", image = "i-map_ghost", order = 7, aliases = "setnoclip")]
fn noclip(ctx: &mut Ctx, players: Players) -> Outcome {
    toggle(ctx, &players, "noclip", |fx| &mut fx.noclip)
}

/// Players take no damage (again to stop).
#[action(group = "funadmin", permission = "fun.god", image = "i-shield", order = 8)]
fn god(ctx: &mut Ctx, players: Players) -> Outcome {
    toggle(ctx, &players, "god", |fx| &mut fx.god)
}

/// One tile in Play for your own fun, one in Admin for the rest.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    let t = |k: &str| ctx.t(Some(p), k, &[]);
    vec![
        MenuEntry::group(t("group.fun"), "fun").subtitle(t("hub_sub")).section("play").icon("smile"),
        MenuEntry::group(t("group.funadmin"), "funadmin").subtitle(t("hub_admin_sub")).section("admin").icon("pet_effect_sparks"),
    ]
}

// ---------------------------------------------------------------------------
// The game
// ---------------------------------------------------------------------------

#[on_tick]
fn tick(ctx: &mut Ctx) {
    let s = ctx.config_shared::<Settings>();
    let n = TICKS.fetch_add(1, Ordering::Relaxed);
    if n % BHOP_EVERY == 0 {
        auto_bhop_sync(ctx, &s);
    }
    let heads = (n % HEAD_EVERY == 0).then(|| kd_heads(ctx, &s));
    let now = ctx.curtime();
    let mut any_head = false;
    for p in ctx.players() {
        let fx = p.data().get::<Effects>(K_FX).unwrap_or_default();
        if let Some(kd) = heads {
            let want = wanted_head(p, fx.head, &s, kd);
            any_head |= want != 1.0;
            if let Some(w) = WANT.get(p.slot as usize) {
                w.store(want.to_bits(), Ordering::Relaxed);
            }
        }
        let before = p.data().get::<Applied>(K_APPLIED).unwrap_or_default();
        if fx == Effects::default() && before == Applied::default() {
            continue;
        }
        let mut after = before.clone();
        reconcile(ctx, p, &fx, &mut after, &s, now);
        if after != before {
            let _ = p.data().set(K_APPLIED, &after);
        }
    }
    if heads.is_some() {
        mutator(ctx, any_head);
    }
}

fn auto_bhop(ctx: &Ctx, s: &Settings) -> bool {
    ctx.kv().get::<bool>(K_BHOP).unwrap_or(s.auto_bhop)
}

/// The running game mode that sets bunny hopping itself, if any.
fn bhop_mode(ctx: &Ctx, s: &Settings) -> Option<String> {
    csrs::modes::active(ctx).filter(|k| s.auto_bhop_skip_modes.iter().any(|m| m.eq_ignore_ascii_case(k)))
}

/// Makes the server's bunny hopping match the switch (idempotent; again and
/// again, as a new map resets it). While a mode that sets it itself runs
/// nothing is touched, on or off: when it ends it puts back what it found,
/// and this goes on from there.
fn auto_bhop_sync(ctx: &Ctx, s: &Settings) {
    let on = auto_bhop(ctx, s);
    let kept = ctx.kv().get::<BTreeMap<String, String>>(K_BHOP_BEFORE);
    if (!on && kept.is_none()) || bhop_mode(ctx, s).is_some() {
        return;
    }
    let kept = kept.unwrap_or_default();
    let mut before = kept.clone();
    let mut set = Vec::new();
    for (name, want) in [(AUTO_HOP, on), (KEEP_SPEED, on && s.auto_bhop_keep_speed)] {
        if want {
            let Some(now) = ctx.convar(name) else { continue };
            if !ctx.convar_on(name) {
                set.push((name, "1".to_string()));
            }
            before.entry(name.to_string()).or_insert(now);
        } else if let Some(value) = before.remove(name) {
            set.push((name, value));
        }
    }
    if before != kept {
        let saved = if before.is_empty() {
            ctx.kv().remove(K_BHOP_BEFORE);
            Ok(())
        } else {
            ctx.kv().set(K_BHOP_BEFORE, &before)
        };
        if let Err(e) = saved {
            // Without them it couldn't be undone.
            warn!("auto bunny hop: the server's values aren't kept: {}", e.message());
            return;
        }
    }
    for (name, value) in set {
        // Now, and again after the commands already waiting (a mode that just ended).
        ctx.set_convar(name, &value);
        ctx.server_command(format!("{name} {value}"));
    }
}

/// Makes the game match `fx` (idempotent; called every tick). The pawn is only
/// touched while alive; what was changed is undone only if it is still ours.
fn reconcile(ctx: &Ctx, p: Player, fx: &Effects, applied: &mut Applied, s: &Settings, now: f32) {
    let alive = p.pawn().filter(|pawn| pawn.is_alive());
    if fx.third_person && !p.is_bot() && alive.is_some() {
        follow(ctx, p, applied, s);
    } else if applied.camera.is_some() {
        camera_off(p, applied);
    }
    let Some((body, pawn)) = alive.and_then(|body| CCSPlayerPawn::try_from(body).ok().map(|pawn| (body, pawn))) else {
        remove_beams(applied);
        return;
    };
    if fx.beacon {
        beacon_ring(ctx, &body, applied, s, now);
    } else {
        remove_beams(applied);
    }

    let want_move = if fx.frozen {
        Some(MoveType_t::MOVETYPE_NONE)
    } else if fx.noclip {
        Some(MoveType_t::MOVETYPE_NOCLIP)
    } else {
        None
    };
    match (want_move, applied.move_type) {
        (Some(m), _) => {
            if pawn.move_type() != m || pawn.actual_move_type() != m {
                pawns::set_move_type(pawn, m);
            }
            applied.move_type = Some(m.0);
        }
        (None, Some(mine)) => {
            if pawn.move_type().0 == mine {
                pawns::set_move_type(pawn, MoveType_t::MOVETYPE_WALK);
            }
            applied.move_type = None;
        }
        (None, None) => {}
    }

    // The game slows a player it hits and lets the speed recover by itself.
    sync_f32(fx.speed, &mut applied.speed, || pawn.velocity_modifier(), |v| pawn.set_velocity_modifier(v));
    sync_f32(fx.gravity, &mut applied.gravity, || pawn.actual_gravity_scale(), |v| pawn.set_actual_gravity_scale(v));
}

/// A multiplier the game may change back: written while it isn't 1, and put
/// back to 1 once (if it still has our value) when it is 1 again.
fn sync_f32(want: f32, mine: &mut Option<f32>, get: impl Fn() -> f32, set: impl Fn(f32) -> bool) {
    if want != 1.0 {
        if get() != want {
            set(want);
        }
        *mine = Some(want);
    } else if let Some(v) = mine.take()
        && get() == v
    {
        set(1.0);
    }
}

/// The beacon: a ring around the feet growing to `beacon_radius` between beeps.
fn beacon_ring(ctx: &Ctx, pawn: &Pawn, applied: &mut Applied, s: &Settings, now: f32) {
    let Some(feet) = pawn.origin() else { return };
    let segments = s.beacon_segments.clamp(3, 64) as usize;
    if applied.beams.len() != segments || applied.beams.iter().any(|h| Entity::from_handle(*h).is_none()) {
        remove_beams(applied);
        let color = match Team::from_num(pawn.team_num()) {
            Team::CounterTerrorist => Color::rgba(60, 120, 255, 255),
            Team::Terrorist => Color::rgba(255, 70, 40, 255),
            _ => Color::rgba(255, 255, 255, 255),
        };
        for _ in 0..segments {
            let Some(e) = ctx.create_entity("beam") else { break };
            let Some(beam) = e.cast::<CBeam>() else {
                e.remove();
                break;
            };
            beam.set_life_state(1);
            beam.set_width(s.beacon_width);
            beam.set_render(color);
            e.teleport(Some(feet), Some(Vector::default()), Some(Vector::default()));
            e.spawn();
            applied.beams.push(e.handle());
        }
    }
    let interval = s.beacon_interval.max(0.1);
    if now >= applied.beep_at || applied.beep_at - now > interval {
        applied.beep_at = now + interval;
        if !s.beacon_sound.is_empty() {
            ctx.emit_sound(pawn, &s.beacon_sound, 1.0);
        }
    }
    let grown = 1.0 - (applied.beep_at - now) / interval;
    let r = s.beacon_radius * grown.clamp(0.05, 1.0);
    let z = feet.z + s.beacon_height;
    let at = |i: usize| {
        let a = i as f32 / segments as f32 * std::f32::consts::TAU;
        Vector::new(feet.x + r * a.cos(), feet.y + r * a.sin(), z)
    };
    for (i, h) in applied.beams.iter().enumerate() {
        let Some(e) = Entity::from_handle(*h) else { continue };
        e.teleport(Some(at(i)), None, None);
        if let Some(beam) = e.cast::<CBeam>() {
            beam.set_end_pos(at(i + 1));
        }
    }
}

fn remove_beams(applied: &mut Applied) {
    applied.beep_at = 0.0;
    for e in applied.beams.drain(..).filter_map(Entity::from_handle) {
        e.remove();
    }
}

/// The game puts every head back to 1 each frame, after `#[on_tick]`: the
/// size is written again here, just before the frame is sent.
#[on_check_transmit]
fn heads(ctx: &mut Ctx, _t: Transmit) {
    for p in ctx.players() {
        let Some(want) = WANT.get(p.slot as usize).map(|w| f32::from_bits(w.load(Ordering::Relaxed))) else { continue };
        if want == 1.0 {
            continue;
        }
        let Some(pawn) = p.pawn().filter(|pawn| pawn.is_alive()) else { continue };
        if pawn.get::<f32>("CCSPlayerPawn", HEAD).is_some_and(|now| now != want) {
            pawn.set::<f32>("CCSPlayerPawn", HEAD, want);
        }
    }
}

#[on_take_damage]
fn god_damage(_ctx: &mut Ctx, dmg: Damage) -> HookResult {
    match dmg.victim_player() {
        Some(p) if p.data().get::<Effects>(K_FX).is_some_and(|fx| fx.god) => HookResult::Handled,
        _ => HookResult::Continue,
    }
}

#[event]
fn died(_ctx: &mut Ctx, ev: events::EventPlayerDeath) {
    if let Some(p) = ev.userid().filter(|p| p.data().get::<Effects>(K_FX).is_some()) {
        let _ = edit(p, Effects::end_admin_effects);
    }
}

#[event]
fn round_start(ctx: &mut Ctx, _ev: events::EventRoundStart) {
    if !settings(ctx).round_reset {
        return;
    }
    for p in ctx.players().filter(|p| p.data().get::<Effects>(K_FX).is_some()) {
        let _ = edit(p, Effects::end_admin_effects);
    }
}

#[on_player_disconnect]
fn left(_ctx: &mut Ctx, p: Player) {
    let mut applied = p.data().get::<Applied>(K_APPLIED).unwrap_or_default();
    remove_camera(&mut applied);
    remove_beams(&mut applied);
    if let Some(w) = WANT.get(p.slot as usize) {
        w.store(1.0f32.to_bits(), Ordering::Relaxed);
    }
}

#[on_unload]
fn unload(ctx: &mut Ctx) {
    if ctx.is_reload() {
        return;
    }
    let s = settings(ctx);
    let now = ctx.curtime();
    for p in ctx.players() {
        if let Some(mut applied) = p.data().get::<Applied>(K_APPLIED) {
            reconcile(ctx, p, &Effects::default(), &mut applied, &s, now);
            let _ = p.data().set(K_APPLIED, &applied);
        }
    }
    mutator(ctx, false);
    let _ = ctx.kv().set(K_BHOP, &false);
    auto_bhop_sync(ctx, &s);
    // Loaded again, it starts from the setting.
    ctx.kv().remove(K_BHOP);
}

/// The head size a player should have now (1 while dead).
fn wanted_head(p: Player, own: f32, s: &Settings, kd: bool) -> f32 {
    if !p.pawn().is_some_and(|pawn| pawn.is_alive()) {
        return 1.0;
    }
    if kd {
        let stats = p.controller().and_then(|c| CCSPlayerController::from(c).action_tracking_services()).and_then(|a| a.match_stats());
        stats.map(|m| kd_scale(m.kills(), m.deaths(), s)).unwrap_or(1.0)
    } else {
        own
    }
}

/// The game draws `m_flBigHeadScale` only while the game rules' Big Head
/// mutator is on: on while someone's head isn't 1, and off again after (only
/// if this plugin turned it on).
fn mutator(ctx: &mut Ctx, on: bool) {
    let ours = ctx.kv().get::<bool>(K_MUTATOR).unwrap_or(false);
    if !on && !ours {
        return;
    }
    let proxy = match ctx.kv().get::<u32>(K_RULES).and_then(Entity::from_handle) {
        Some(e) => e,
        None => {
            let Some(e) = ctx.entities_by_class(csrs::gamerules::PROXY_CLASS).into_iter().next() else { return };
            let _ = ctx.kv().set(K_RULES, &e.handle());
            e
        }
    };
    let (Some(rules), Some(off)) = (proxy.get_ptr("CCSGameRulesProxy", "m_pGameRules"), schema_offset("CCSGameRules", "m_nActiveMutators")) else { return };
    if rules.is_null() {
        return;
    }
    let at = unsafe { (rules as *mut u8).add(off as usize) as *mut i32 };
    let now = unsafe { std::ptr::read_unaligned(at) };
    let want = if on { now | MUTATOR_BIG_HEAD } else { now & !MUTATOR_BIG_HEAD };
    if want != now {
        unsafe { std::ptr::write_unaligned(at, want) };
        // The rules aren't an entity: announced on the proxy's pointer to them.
        proxy.set::<*mut c_void>("CCSGameRulesProxy", "m_pGameRules", rules);
    }
    let _ = ctx.kv().set(K_MUTATOR, &on);
}

/// Moves (or makes) the camera behind a player in third person.
fn follow(ctx: &Ctx, p: Player, applied: &mut Applied, s: &Settings) {
    let Some(pawn) = p.pawn() else { return };
    // `v_angle` is the player's own input, what other third-person plugins
    // follow (with `m_angEyeAngles` the mouse got stuck).
    let (Some(eye), Some(angles)) = (p.eye_position(), pawn.get::<Vector>("CBasePlayerPawn", "v_angle")) else { return };
    // Behind on the ground plane only: looking up or down doesn't swing it.
    let f = trace::forward(Vector::new(0.0, angles.y, 0.0));
    let head = Vector::new(eye.x, eye.y, eye.z + s.tp_height);
    let back = Vector::new(head.x - f.x * s.tp_distance, head.y - f.y * s.tp_distance, head.z - f.z * s.tp_distance);
    // Not through walls: stop a little before what's behind.
    let pos = match trace::line(head, back, trace::MASK_SOLID, Some(&pawn)) {
        Some(hit) if hit.did_hit => {
            let d = (s.tp_distance * hit.fraction - 8.0).max(0.0);
            Vector::new(head.x - f.x * d, head.y - f.y * d, head.z - f.z * d)
        }
        _ => back,
    };
    let camera = match applied.camera.and_then(Entity::from_handle) {
        Some(c) => c,
        None => {
            let Some(c) = ctx.create_entity("point_camera") else { return };
            if !c.spawn() {
                c.remove();
                return;
            }
            applied.camera = Some(c.handle());
            set_view(&pawn, c.handle());
            c
        }
    };
    camera.teleport(Some(pos), Some(angles), None);
}

/// Back to first person: the player's own view, and no camera.
fn camera_off(p: Player, applied: &mut Applied) {
    if let Some(pawn) = p.pawn() {
        set_view(&pawn, u32::MAX);
    }
    remove_camera(applied);
}

fn remove_camera(applied: &mut Applied) {
    if let Some(c) = applied.camera.take().and_then(Entity::from_handle) {
        c.remove();
    }
}

/// The pawn's camera services look through `handle` (`u32::MAX`: their own eyes).
fn set_view(pawn: &Entity, handle: u32) {
    let (Some(services), Some(off)) = (pawn.get_ptr("CBasePlayerPawn", "m_pCameraServices"), schema_offset("CPlayer_CameraServices", "m_hViewEntity")) else { return };
    if services.is_null() {
        return;
    }
    unsafe { std::ptr::write_unaligned((services as *mut u8).add(off as usize) as *mut u32, handle) };
    // The services aren't an entity: the change is announced on the pawn's
    // pointer to them (rewriting the same pointer notifies).
    pawn.set::<*mut c_void>("CBasePlayerPawn", "m_pCameraServices", services);
}

#[cfg(test)]
mod tests {
    use super::*;
    use csrs::testing::TestServer;

    fn fx(t: &TestServer, p: Player) -> Effects {
        t.run(|_| effects(p))
    }

    #[test]
    fn kd_sizes() {
        let s = Settings { kd_step: 0.5, min_scale: 0.5, max_scale: 4.0, ..Settings::default() };
        assert_eq!(kd_scale(10, 10, &s), 1.0);
        assert_eq!(kd_scale(6, 2, &s), 2.0, "KD 3");
        assert_eq!(kd_scale(5, 0, &s), 3.0, "no deaths counts as 1");
        assert_eq!(kd_scale(1, 2, &s), 0.75, "KD 0.5");
        assert_eq!(kd_scale(0, 10, &s), 0.5);
        assert_eq!(kd_scale(100, 1, &s), 4.0);
        assert_eq!(kd_scale(0, 0, &Settings { min_scale: 0.8, ..s }), 0.8);
    }

    #[test]
    fn bighead_switches_and_clamps() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert_eq!(t.chat(alice, "!bighead"), ["Your head is now 2x."]);
        assert_eq!(t.chat(alice, "!bighead"), ["Your head is now 1x."]);
        assert_eq!(t.chat(alice, "!bighead 9"), ["Your head is now 4x."]);
        assert_eq!(t.chat(alice, "!bighead 1.5"), ["Your head is now 1.5x."]);
        assert!(!t.console_action("bighead", &[]).ok, "players only");
    }

    #[test]
    fn bighead_on_others_is_for_admins() {
        let t = TestServer::start();
        let (alice, bob, bot) = (t.player("Alice"), t.player("Bob"), t.bot("Sox"));
        assert!(!t.action(alice, "bighead", &["Bob", "3"]).ok);
        assert_eq!(fx(&t, bob).head, 1.0);
        assert_eq!(t.chat(alice, "!bighead @me 3"), ["Your head is now 3x."], "yourself needs nothing more");
        t.op(alice);
        assert_eq!(t.chat(alice, "!bighead Bob 3"), ["Head 3x: Bob."]);
        assert_eq!(fx(&t, bob).head, 3.0);
        assert!(t.printed_to(bob).iter().any(|l| l == "Alice used Big head on you."), "{:?}", t.printed_to(bob));
        assert!(t.action(alice, "bighead", &["@all", "9"]).ok);
        assert!([alice, bob, bot].iter().all(|p| fx(&t, *p).head == 4.0), "clamped to max_scale");
        assert!(t.action(alice, "bighead", &["@all"]).ok);
        assert!([alice, bob, bot].iter().all(|p| fx(&t, *p).head == 1.0), "all big: back to normal");
        assert!(t.console_action("bighead", &["Sox", "2"]).ok, "the console aims at players");
        assert_eq!(fx(&t, bot).head, 2.0);
        assert!(!t.console_action("bighead", &["3", "2"]).ok);
    }

    #[test]
    fn kd_heads_are_for_admins() {
        let t = TestServer::start();
        let (alice, bob) = (t.player("Alice"), t.player("Bob"));
        assert!(!t.action(alice, "bigheadkd", &[]).ok);
        t.op(alice);
        assert!(t.action(alice, "bigheadkd", &[]).ok);
        assert!(t.printed_to(bob).iter().any(|l| l.contains("KD")), "everyone is told: {:?}", t.printed_to(bob));
        assert_eq!(t.chat(bob, "!bighead 2"), ["Your head is 2x once KD heads are off."]);
        assert!(t.action(alice, "bigheadkd", &["false"]).ok);
    }

    fn hops(t: &TestServer) -> (String, String) {
        (t.convar(AUTO_HOP).unwrap(), t.convar(KEEP_SPEED).unwrap())
    }

    fn set_hops(t: &TestServer, auto: &str, keep: &str) {
        t.set_convar(AUTO_HOP, auto);
        t.set_convar(KEEP_SPEED, keep);
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.into(), b.into())
    }

    fn mode(t: &TestServer, key: &str, on: bool) {
        t.mock_export(key, csrs::modes::ACTIVE, move |_: ()| on);
    }

    #[test]
    fn auto_bhop_gives_back_the_servers_values() {
        let t = TestServer::start();
        set_hops(&t, "false", "true");
        let (alice, bob) = (t.player("Alice"), t.player("Bob"));
        assert!(!t.action(bob, "autobhop", &[]).ok, "for admins");
        t.op(alice);
        assert_eq!(t.chat(alice, "!autobhop"), ["Alice turned on auto bunny hop: hold jump to keep hopping."]);
        assert!(t.printed_to(bob).iter().any(|l| l.contains("hold jump")), "everyone is told");
        assert_eq!(hops(&t), pair("1", "true"));
        // Only bunny hopping changes.
        assert!(t.server_commands().iter().all(|c| c.starts_with(AUTO_HOP) || c.starts_with(KEEP_SPEED)));
        // A new map resets it: on again.
        set_hops(&t, "false", "false");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("1", "1"));
        assert_eq!(t.chat(alice, "!bunnyhop"), ["Alice turned off auto bunny hop."]);
        assert_eq!(hops(&t), pair("false", "true"), "what the server had");
        assert_eq!(t.server_commands().last().map(String::as_str), Some("sv_enablebunnyhopping true"));
        // Off, it is left alone.
        set_hops(&t, "1", "0");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("1", "0"));
    }

    #[test]
    fn auto_bhop_settings() {
        let t = TestServer::start();
        set_hops(&t, "0", "0");
        let set = |name: &str, v: &str| t.set_convar(&csrs::manifest::setting_convar(&t.key(), name), v);
        set("auto_bhop_keep_speed", "0");
        set("auto_bhop", "1");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("1", "0"));
        set("auto_bhop_keep_speed", "1");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("1", "1"));
        set("auto_bhop", "0");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("0", "0"));
    }

    /// kz, bhop and surf set it themselves, and put back what they found when they end.
    #[test]
    fn auto_bhop_waits_for_modes_that_set_it() {
        let t = TestServer::start();
        set_hops(&t, "0", "0");
        let admin = t.player("Admin");
        t.op(admin);
        t.action(admin, "autobhop", &[]);
        // kz starts over it, and keeps its own values.
        mode(&t, "kz", true);
        set_hops(&t, "0", "1");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("0", "1"));
        // Switched off meanwhile: not touched until kz ends, then undone.
        assert_eq!(t.chat(admin, "!autobhop"), ["Admin turned off auto bunny hop. While kz runs, it decides."]);
        assert_eq!(hops(&t), pair("0", "1"));
        mode(&t, "kz", false);
        set_hops(&t, "1", "1");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("0", "0"), "the values from before auto bunny hop, not kz's memory of it");
        // Switched on during a mode: it starts when the mode ends.
        mode(&t, "bhop", true);
        set_hops(&t, "1", "1");
        assert_eq!(t.chat(admin, "!autobhop"), ["Admin turned on auto bunny hop: it starts when bhop ends."]);
        mode(&t, "bhop", false);
        set_hops(&t, "0", "0");
        t.advance(2.0);
        assert_eq!(hops(&t), pair("1", "1"));
        // Any other mode runs with it.
        mode(&t, "deathmatch", true);
        t.advance(2.0);
        assert_eq!(hops(&t), pair("1", "1"));
        assert!(t.action(admin, "autobhop", &["off"]).ok);
        assert_eq!(hops(&t), pair("0", "0"));
    }

    #[test]
    fn third_person_needs_permission() {
        let t = TestServer::start();
        let (alice, bob) = (t.player("Alice"), t.player("Bob"));
        assert!(!t.action(alice, "thirdperson", &[]).ok, "op by default");
        t.grant(alice, "fun.thirdperson");
        assert_eq!(t.chat(alice, "!thirdperson"), ["Third person on."]);
        assert_eq!(t.chat(alice, "!3p"), ["Third person off."]);
        assert!(!t.action(alice, "thirdperson", &["Bob"]).ok, "others need fun.thirdperson.others");
        t.op(alice);
        assert_eq!(t.chat(alice, "!3p Bob"), ["Third person on: Bob."]);
        assert!(fx(&t, bob).third_person);
    }

    #[test]
    fn admin_commands_are_for_admins() {
        let t = TestServer::start();
        let (alice, _bot) = (t.player("Alice"), t.bot("Sox"));
        for (action, args) in [("beacon", &["Sox"][..]), ("slap", &["Sox"]), ("freeze", &["Sox"]), ("speed", &["Sox", "2"]), ("gravity", &["Sox", "2"]), ("noclip", &["Sox"]), ("god", &["Sox"])] {
            assert!(!t.action(alice, action, args).ok, "{action}");
            t.grant(alice, &format!("fun.{action}"));
            assert!(action == "slap" || t.action(alice, action, args).ok, "{action} with its permission");
        }
        assert_eq!(t.chat(alice, "!slap Sox"), ["None of them is alive."]);
    }

    #[test]
    fn toggles_switch_everyone_together() {
        let t = TestServer::start();
        let (admin, a, b) = (t.player("Root"), t.player("Ann"), t.player("Ben"));
        t.op(admin);
        assert_eq!(t.chat(admin, "!beacon Ann"), ["Beacon on: Ann."]);
        assert_eq!(t.chat(admin, "!beacon @all"), ["Beacon on: Root, Ann, Ben."], "on for all unless all have it");
        assert!(fx(&t, a).beacon && fx(&t, b).beacon);
        assert_eq!(t.chat(admin, "!beacon @all"), ["Beacon off: Root, Ann, Ben."]);
        assert!(!fx(&t, a).beacon && !fx(&t, b).beacon);
        assert_eq!(t.chat(admin, "!freeze Ben"), ["Frozen: Ben."]);
        assert_eq!(t.chat(admin, "!freeze Ben"), ["Unfrozen: Ben."]);
        assert_eq!(t.chat(admin, "!noclip Ann"), ["Noclip on: Ann."]);
        assert_eq!(t.chat(admin, "!god Ann"), ["God mode on: Ann."]);
        assert!(fx(&t, a).noclip && fx(&t, a).god && !fx(&t, b).noclip);
        assert!(!t.action(admin, "god", &["Nobody"]).ok);
    }

    #[test]
    fn speed_and_gravity_clamp() {
        let t = TestServer::start();
        let (admin, bot) = (t.player("Admin"), t.bot("Sox"));
        t.op(admin);
        assert_eq!(t.chat(admin, "!speed Sox 9"), ["Speed 5x: Sox."]);
        assert_eq!(t.chat(admin, "!speed Sox 0"), ["Speed 0.1x: Sox."]);
        assert_eq!(t.chat(admin, "!gravity Sox 0.5"), ["Gravity 0.5x: Sox."]);
        assert_eq!((fx(&t, bot).speed, fx(&t, bot).gravity), (0.1, 0.5));
        assert!(!t.action(admin, "speed", &["Sox", "nan"]).ok);
        assert!(!t.action(admin, "speed", &["Sox"]).ok, "a multiplier is needed");
        assert!(t.action(admin, "speed", &["Sox", "1"]).ok && t.action(admin, "gravity", &["Sox", "1"]).ok);
        assert_eq!(fx(&t, bot), Effects::default(), "1 resets");
    }

    /// `!speed` and `!noclip` may go to a running movement mode: these names are fun's alone.
    #[test]
    fn unambiguous_names() {
        let t = TestServer::start();
        let (admin, bot) = (t.player("Admin"), t.bot("Sox"));
        t.op(admin);
        assert_eq!(t.chat(admin, "!setspeed Sox 2"), ["Speed 2x: Sox."]);
        t.chat(admin, "!setnoclip Sox");
        assert!(fx(&t, bot).noclip);
    }

    #[test]
    fn admin_effects_end_on_death_and_round_start() {
        let t = TestServer::start();
        let (admin, bot) = (t.player("Admin"), t.bot("Sox"));
        t.op(admin);
        for line in ["!bighead Sox 3", "!god Sox", "!beacon Sox", "!speed Sox 2"] {
            t.chat(admin, line);
        }
        t.event("player_death", &[("userid", bot.into())]);
        assert_eq!(fx(&t, bot), Effects { head: 3.0, ..Effects::default() }, "the head stays, the rest ends");
        t.chat(admin, "!noclip Sox");
        t.event("round_start", &[]);
        assert!(!fx(&t, bot).noclip);
    }

    #[test]
    fn translations() {
        let t = TestServer::start();
        let keys = [
            "players_only", "bad_size", "bad_value", "no_target", "not_others", "none_alive", "head_set", "head_set_kd", "head_set_for", "kd_on", "kd_off", "autobhop_on", "autobhop_off", "autobhop_on_after", "autobhop_off_after", "tp_on", "tp_off", "slapped",
            "speed_set", "gravity_set", "n_players", "by_admin", "hub_sub", "hub_admin_sub",
        ];
        csrs::testing::lang::check(&t, &csrs::testing::lang::sources(&t), &keys);
        // Keys made at run time.
        let built: Vec<String> = ["thirdperson", "beacon", "freeze", "noclip", "god"].iter().flat_map(|a| [format!("{a}_on"), format!("{a}_off")]).collect();
        assert!(csrs::testing::lang::Lang::of(&t).missing(built.iter().map(String::as_str)).is_empty());
    }
}
