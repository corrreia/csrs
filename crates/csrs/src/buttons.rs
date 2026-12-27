//! The buttons players hold: [`Player::holds`], and `#[on_button]` for the
//! moment one goes down (or up).
//!
//! ```ignore
//! #[on_button(Jump)]
//! fn jumped(ctx: &mut Ctx, p: Player) { .. }
//!
//! #[on_button(Use, released)]
//! fn let_go(ctx: &mut Ctx, p: Player) { .. }
//! ```
//!
//! They are the game's own actions, whatever key each player bound to them. The
//! SDK reads them once per tick for every living player (bots too), however
//! many `#[on_button]` a plugin has. A press shorter than a tick can be missed.

use std::sync::Mutex;

use csrs_abi::MAX_PLAYERS;

use crate::schema::{CCSPlayerController, CCSPlayerPawn, EntityClass, InputBitMask_t};
use crate::{Ctx, Player};

/// Something a player does with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    Attack,
    /// Zoom, silencer, the knife's heavy hit.
    Attack2,
    Jump,
    Duck,
    Forward,
    Back,
    Left,
    Right,
    Use,
    Reload,
    /// Walking quietly (shift).
    Walk,
    /// The scoreboard.
    Score,
    /// Looking at the weapon.
    Inspect,
}

impl Button {
    /// Its bit in the pawn's `m_pButtonStates`.
    pub fn bit(self) -> u64 {
        let mask = match self {
            Button::Attack => InputBitMask_t::IN_ATTACK,
            Button::Attack2 => InputBitMask_t::IN_ATTACK2,
            Button::Jump => InputBitMask_t::IN_JUMP,
            Button::Duck => InputBitMask_t::IN_DUCK,
            Button::Forward => InputBitMask_t::IN_FORWARD,
            Button::Back => InputBitMask_t::IN_BACK,
            Button::Left => InputBitMask_t::IN_MOVELEFT,
            Button::Right => InputBitMask_t::IN_MOVERIGHT,
            Button::Use => InputBitMask_t::IN_USE,
            Button::Reload => InputBitMask_t::IN_RELOAD,
            Button::Walk => InputBitMask_t::IN_SPEED,
            Button::Score => InputBitMask_t::IN_SCORE,
            Button::Inspect => InputBitMask_t::IN_LOOK_AT_WEAPON,
        };
        mask.0 as u64
    }
}

impl Player {
    /// Is the player holding this button down now? False while dead.
    pub fn holds(&self, button: Button) -> bool {
        held(*self).is_some_and(|(_, bits)| bits & button.bit() != 0)
    }
}

/// A living player's pawn (its handle) and the buttons they hold.
fn held(p: Player) -> Option<(u32, u64)> {
    let pawn: CCSPlayerPawn = CCSPlayerController::from(p.controller()?).player_pawn()?;
    let e = pawn.as_entity();
    crate::Pawn(e).is_alive().then_some(())?;
    Some((e.handle(), pawn.movement_services()?.buttons()?.button_states().get(0)?))
}

/// One player's buttons in the tick before and in this one.
#[derive(Clone, Copy)]
struct Hands {
    pawn: u32,
    before: u64,
    now: u64,
}

struct Seen {
    tick: i32,
    hands: [Option<Hands>; MAX_PLAYERS],
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

/// Forgets what was held (a new test server).
#[cfg(feature = "testing")]
pub(crate) fn reset() {
    *SEEN.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// The players who pressed (or let go of) `button` this tick. The first of
/// the plugin's handlers in a tick reads the buttons, for all of them.
#[doc(hidden)]
pub fn __changed(ctx: &Ctx, button: Button, released: bool) -> Vec<Player> {
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let seen = seen.get_or_insert(Seen { tick: ctx.tick() - 1, hands: [None; MAX_PLAYERS] });
    if seen.tick != ctx.tick() {
        seen.tick = ctx.tick();
        for (hands, slot) in seen.hands.iter_mut().zip(0..) {
            // What someone already holds as they spawn (or as the plugin loads) isn't a press.
            *hands = held(Player::from_slot(slot)).map(|(pawn, now)| match *hands {
                Some(h) if h.pawn == pawn => Hands { pawn, before: h.now, now },
                _ => Hands { pawn, before: now, now },
            });
        }
    }
    let bit = button.bit();
    let changed = |h: &Hands| (h.before ^ h.now) & bit != 0 && (h.now & bit == 0) == released;
    seen.hands.iter().zip(0..).filter(|(h, _)| h.as_ref().is_some_and(changed)).map(|(_, slot)| Player::from_slot(slot)).collect()
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::Side;
    use crate::testing::TestServer;

    static HEARD: Mutex<Vec<(&str, i32)>> = Mutex::new(Vec::new());

    #[crate::on_button(Inspect)]
    fn down(_ctx: &mut Ctx, p: Player) {
        HEARD.lock().unwrap().push(("down", p.slot));
    }

    #[crate::on_button(Inspect, released)]
    fn up(_ctx: &mut Ctx, p: Player) -> crate::Result<()> {
        HEARD.lock().unwrap().push(("up", p.slot));
        Ok(())
    }

    fn heard() -> Vec<(&'static str, i32)> {
        std::mem::take(&mut HEARD.lock().unwrap())
    }

    #[test]
    fn a_press_is_heard_once_however_long_it_lasts() {
        let t = TestServer::start();
        heard();
        let (ana, bob) = (t.player("Ana"), t.player("Bob"));
        t.spawn(ana, Side::Ct);
        t.spawn(bob, Side::T);
        t.tick();
        t.press(bob, Button::Jump);
        t.press(ana, Button::Inspect);
        t.advance(1.0);
        assert!(ana.holds(Button::Inspect) && !bob.holds(Button::Inspect));
        assert_eq!(heard(), [("down", ana.slot)]);
        t.release(ana, Button::Inspect);
        t.tick();
        assert_eq!(heard(), [("up", ana.slot)]);
    }

    #[test]
    fn what_is_held_while_spawning_is_not_a_press() {
        let t = TestServer::start();
        heard();
        let ana = t.player("Ana");
        t.spawn(ana, Side::Ct);
        t.press(ana, Button::Inspect);
        assert_eq!(heard(), [("down", ana.slot)]);
        ana.slay();
        t.advance(0.5);
        assert!(!ana.holds(Button::Inspect));
        assert_eq!(heard(), [], "dying isn't letting go");
        t.spawn(ana, Side::Ct);
        t.tick();
        assert!(ana.holds(Button::Inspect));
        assert_eq!(heard(), [], "nor is spawning with it down a press");
    }
}
