//! Fun: big heads and a third-person camera.
//!
//! - `!bighead [size]`: your own head size (`m_flBigHeadScale`, the field
//!   behind the game's Big Head mutator); no size switches between normal
//!   and `bighead_scale`.
//! - `!bigheadkd`: everyone's head follows their scoreboard KD instead.
//! - `!thirdperson` (`!3p`): third person. A `point_camera` follows behind the player and
//!   becomes their view (`m_hViewEntity`), as in criskkky's SwiftlyS2
//!   ThirdPerson plugin (https://github.com/criskkky/sws2-thirdperson,
//!   Apache-2.0).
//!
//! Big heads need the game rules' Big Head mutator bit, which the plugin turns
//! on while anyone's head isn't 1x, and the size written after the game resets
//! it each frame (`#[on_check_transmit]`). Everything is reapplied from the
//! tick, so it survives respawns, map changes and reloads by itself.
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use csrs::action::Outcome;
use csrs::entity::{schema_offset, Entity, Vector};
use csrs::prelude::*;
use csrs::schema::CCSPlayerController;
use csrs::trace;
use csrs::ui::MenuEntry;

plugin! { name: "Fun", author: "csrs", description: "Big heads and a third-person camera" }

permissions! {
    "fun.bighead" => { default: true, description: "Change your own head size" },
    "fun.thirdperson" => { default: op, description: "Third person (it shows around corners)" },
    "fun.admin" => { default: op, description: "Heads by KD for everyone" },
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
    /// Third person: how far behind the player the camera is.
    tp_distance: f32,
    /// Third person: how far above the eyes the camera is.
    tp_height: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { bighead_scale: 2.0, min_scale: 0.5, max_scale: 4.0, kd_heads: false, kd_step: 0.5, tp_distance: 110.0, tp_height: 10.0 }
    }
}

fn settings(ctx: &Ctx) -> Settings {
    ctx.config::<Settings>().unwrap_or_default()
}

/// `player.data()` keys: the head size asked for, third person on, the camera's handle.
const P_HEAD: &str = "head";
const P_TP: &str = "tp";
const P_CAMERA: &str = "camera";
/// `ctx.kv()`: KD heads switched by `!bigheadkd` (else the setting); the
/// mutator bit set by this plugin; the game rules proxy's handle.
const K_KD: &str = "kd_heads";
const K_MUTATOR: &str = "mutator";
const K_RULES: &str = "rules";
/// `CCSGameRules::m_nActiveMutators` bit the game checks before drawing big heads.
const MUTATOR_BIG_HEAD: i32 = 1;
const HEAD: &str = "m_flBigHeadScale";
/// Head sizes are worked out every this many ticks; cameras move every tick.
const HEAD_EVERY: u32 = 16;
static TICKS: AtomicU32 = AtomicU32::new(0);
/// Each slot's head size (f32 bits), for `#[on_check_transmit]`.
static WANT: [AtomicU32; 64] = [const { AtomicU32::new(0x3f80_0000) }; 64];

/// Head size for a KD: 1 at KD 1, `step` bigger per 1 of KD above, smaller below.
fn kd_scale(kills: i32, deaths: i32, s: &Settings) -> f32 {
    let kd = kills.max(0) as f32 / deaths.max(1) as f32;
    (1.0 + (kd - 1.0) * s.kd_step).clamp(s.min_scale, s.max_scale)
}

fn kd_heads(ctx: &Ctx, s: &Settings) -> bool {
    ctx.kv().get::<bool>(K_KD).unwrap_or(s.kd_heads)
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// Your own head size.
#[action(group = "fun", permission = "fun.bighead", image = "i-kill_headshot", order = 1, player_only)]
fn bighead(ctx: &mut Ctx, #[param(presets = "1,1.5,2,3")] size: Option<f32>) -> Outcome {
    let Some(p) = ctx.caller().player() else { return Outcome::err(ctx.t(None, "players_only", &[])) };
    let s = settings(ctx);
    let now: f32 = p.data().get(P_HEAD).unwrap_or(1.0);
    let size = size.unwrap_or(if now == 1.0 { s.bighead_scale } else { 1.0 });
    if !size.is_finite() {
        return Outcome::err(ctx.t(Some(p), "bad_size", &[]));
    }
    let size = size.clamp(s.min_scale, s.max_scale);
    if let Err(e) = p.data().set(P_HEAD, &size) {
        return Outcome::err(e.message());
    }
    let size = format!("{size:.2}").trim_end_matches('0').trim_end_matches('.').to_string();
    let key = if kd_heads(ctx, &s) { "head_set_kd" } else { "head_set" };
    Outcome::ok(ctx.t(Some(p), key, &[("size", &size)]))
}

/// Everyone's head follows their KD (again to stop).
#[action(group = "fun", permission = "fun.admin", image = "i-stats", order = 3)]
fn bigheadkd(ctx: &mut Ctx, on: Option<bool>) -> Outcome {
    let s = settings(ctx);
    let on = on.unwrap_or(!kd_heads(ctx, &s));
    if let Err(e) = ctx.kv().set(K_KD, &on) {
        return Outcome::err(e.message());
    }
    let who = ctx.caller().player().map(|p| p.name()).unwrap_or_else(|| "console".into());
    for p in ctx.players().filter(|p| !p.is_bot()) {
        p.print_chat(ctx.t(Some(p), if on { "kd_on" } else { "kd_off" }, &[("name", &who)]));
    }
    Outcome::ok(ctx.t(ctx.caller().player(), if on { "kd_on" } else { "kd_off" }, &[("name", &who)]))
}

/// Third person on or off.
#[action(group = "fun", permission = "fun.thirdperson", image = "i-camera", order = 2, player_only, aliases = "3p")]
fn thirdperson(ctx: &mut Ctx) -> Outcome {
    let Some(p) = ctx.caller().player() else { return Outcome::err(ctx.t(None, "players_only", &[])) };
    let on = !p.data().get::<bool>(P_TP).unwrap_or(false);
    if let Err(e) = p.data().set(P_TP, &on) {
        return Outcome::err(e.message());
    }
    if !on {
        camera_off(p);
    }
    Outcome::ok(ctx.t(Some(p), if on { "tp_on" } else { "tp_off" }, &[]))
}

/// One tile; the actions are on its page.
#[menu_entries]
fn hub_entries(ctx: &mut Ctx, p: Player) -> Vec<MenuEntry> {
    vec![MenuEntry::group(ctx.t(Some(p), "group.fun", &[]), "fun").subtitle(ctx.t(Some(p), "hub_sub", &[])).section("play").icon("smile")]
}

// ---------------------------------------------------------------------------
// The game
// ---------------------------------------------------------------------------

#[on_tick]
fn tick(ctx: &mut Ctx) {
    if TICKS.fetch_add(1, Ordering::Relaxed) % HEAD_EVERY == 0 {
        let s = settings(ctx);
        let kd = kd_heads(ctx, &s);
        let mut any = false;
        for p in ctx.players() {
            let want = wanted_head(p, &s, kd);
            any |= want != 1.0;
            if let Some(w) = WANT.get(p.slot as usize) {
                w.store(want.to_bits(), Ordering::Relaxed);
            }
        }
        mutator(ctx, any);
    }
    for p in ctx.players() {
        if !p.is_bot() && p.data().get::<bool>(P_TP).unwrap_or(false) {
            follow(ctx, p);
        }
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

#[on_player_disconnect]
fn left(_ctx: &mut Ctx, p: Player) {
    remove_camera(p);
    if let Some(w) = WANT.get(p.slot as usize) {
        w.store(1.0f32.to_bits(), Ordering::Relaxed);
    }
}

#[on_unload]
fn unload(ctx: &mut Ctx) {
    if ctx.is_reload() {
        return;
    }
    for p in ctx.players() {
        camera_off(p);
    }
    mutator(ctx, false);
}

/// The head size a player should have now (1 while dead).
fn wanted_head(p: Player, s: &Settings, kd: bool) -> f32 {
    if !p.pawn().is_some_and(|pawn| pawn.is_alive()) {
        return 1.0;
    }
    if kd {
        let stats = p.controller().and_then(|c| CCSPlayerController::from(c).action_tracking_services()).and_then(|a| a.match_stats());
        stats.map(|m| kd_scale(m.kills(), m.deaths(), s)).unwrap_or(1.0)
    } else {
        p.data().get::<f32>(P_HEAD).unwrap_or(1.0)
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
            let Some(e) = Entity::iter().find(|e| e.classname() == "cs_gamerules") else { return };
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

/// Moves (or makes) the camera behind a player in third person; none while dead.
fn follow(ctx: &mut Ctx, p: Player) {
    let Some(pawn) = p.pawn().filter(|pawn| pawn.is_alive()) else {
        camera_off(p);
        return;
    };
    // `v_angle` is the player's own input, what other third-person plugins
    // follow (with `m_angEyeAngles` the mouse got stuck).
    let (Some(eye), Some(angles)) = (p.eye_position(), pawn.get::<Vector>("CBasePlayerPawn", "v_angle")) else { return };
    let s = settings(ctx);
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
    let camera = match p.data().get::<u32>(P_CAMERA).and_then(Entity::from_handle) {
        Some(c) => c,
        None => {
            let Some(c) = ctx.create_entity("point_camera") else { return };
            if !c.spawn() {
                c.remove();
                return;
            }
            let _ = p.data().set(P_CAMERA, &c.handle());
            set_view(&pawn, c.handle());
            c
        }
    };
    camera.teleport(Some(pos), Some(angles), None);
}

/// Back to first person: the player's own view, and no camera.
fn camera_off(p: Player) {
    if let Some(pawn) = p.pawn() {
        set_view(&pawn, u32::MAX);
    }
    remove_camera(p);
}

fn remove_camera(p: Player) {
    if let Some(c) = p.data().get::<u32>(P_CAMERA).and_then(Entity::from_handle) {
        c.remove();
    }
    let _ = p.data().set(P_CAMERA, &u32::MAX);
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
    use std::collections::BTreeSet;

    const EN: &str = include_str!("lang/en.toml");
    const PT: &str = include_str!("lang/pt.toml");

    fn keys(text: &str) -> BTreeSet<String> {
        text.lines()
            .filter_map(|l| l.split_once(" = "))
            .map(|(k, _)| k.trim().trim_matches('"').to_string())
            .collect()
    }

    #[test]
    fn kd_sizes() {
        let s = Settings::default();
        assert_eq!(kd_scale(10, 10, &s), 1.0);
        assert_eq!(kd_scale(6, 2, &s), 2.0, "KD 3");
        assert_eq!(kd_scale(5, 0, &s), 3.0, "no deaths counts as 1");
        assert_eq!(kd_scale(1, 2, &s), 0.75, "KD 0.5");
        assert_eq!(kd_scale(0, 10, &s), 0.5);
        assert_eq!(kd_scale(100, 1, &s), s.max_scale);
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

    #[test]
    fn third_person_needs_permission() {
        let t = TestServer::start();
        let alice = t.player("Alice");
        assert!(!t.action(alice, "thirdperson", &[]).ok, "op by default");
        t.op(alice);
        assert_eq!(t.chat(alice, "!thirdperson"), ["Third person on."]);
        assert_eq!(t.chat(alice, "!3p"), ["Third person off."]);
    }

    #[test]
    fn translations_match() {
        let (en, pt) = (keys(EN), keys(PT));
        assert_eq!(en, pt);
        let src = include_str!("plugin.rs");
        for k in ["players_only", "bad_size", "head_set", "head_set_kd", "kd_on", "kd_off", "tp_on", "tp_off", "hub_sub", "group.fun"] {
            assert!(src.contains(&format!("\"{k}\"")) && en.contains(k), "{k}");
        }
        for a in ["bighead", "bigheadkd", "thirdperson"] {
            for k in [format!("action.{a}"), format!("action.{a}.summary")] {
                assert!(en.contains(&k), "{k}");
            }
        }
        assert!(en.contains("action.bighead.size") && en.contains("action.bigheadkd.on"));
    }
}
