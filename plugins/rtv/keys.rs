//! Voting with keys, for who is playing: they move the lit line of the small card
//! (`board::gate_card`) and vote for it. The mouse stays theirs. `vote_keys` says
//! which: W / S and E ("wse"), or Inspect ("inspect": a tap moves, holding votes).
//!
//! The game acts on W, S and E as well, so only taps count: walking or defusing
//! holds them, and E alone, with no line lit, is a door or a weapon.
//!
//! Keys are read every tick, so only while a vote runs ([`watch`]); the vote
//! itself is only touched when a tap or a hold happens.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use csrs::prelude::*;

use crate::vote;

/// The longest W, S or E is down and still a tap.
const TAP_SECS: f32 = 0.3;

/// The keys of a `vote_keys` setting, and how long down is held.
pub fn of(cfg: &crate::Settings) -> (&'static [Button], f32) {
    match cfg.vote_keys.as_str() {
        "wse" => (&[Button::Forward, Button::Back, Button::Use], TAP_SECS),
        "inspect" => (&[Button::Inspect], cfg.vote_hold_secs.clamp(0.2, 3.0)),
        _ => (&[], TAP_SECS),
    }
}

/// One of a player's keys.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Key {
    Up,
    /// Down since this game time.
    Down(f32),
    /// Down, and it did what it does (or it was down before we looked).
    Spent,
}

/// What a key did.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Did {
    Tap,
    Hold,
}

static WATCHING: AtomicBool = AtomicBool::new(false);
static KEYS: Mutex<Vec<(i32, Button, Key)>> = Mutex::new(Vec::new());

/// A vote opened, or ended.
pub fn watch(on: bool) {
    KEYS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    WATCHING.store(on, Ordering::Relaxed);
}

/// The key one tick later.
fn step(before: Option<Key>, down: bool, now: f32, hold: f32) -> (Key, Option<Did>) {
    match (before, down) {
        // Held since before the vote, or before they spawned: not for us.
        (None, true) => (Key::Spent, None),
        (None | Some(Key::Up | Key::Spent), false) => (Key::Up, None),
        (Some(Key::Up), true) => (Key::Down(now), None),
        (Some(Key::Down(since)), true) if now - since >= hold => (Key::Spent, Some(Did::Hold)),
        (Some(Key::Down(_)), false) => (Key::Up, Some(Did::Tap)),
        (Some(k), true) => (k, None),
    }
}

#[on_tick]
fn vote_keys(ctx: &mut Ctx) {
    if !WATCHING.load(Ordering::Relaxed) {
        return;
    }
    let cfg = ctx.config_shared::<crate::Settings>();
    let (buttons, hold) = of(&cfg);
    let now = ctx.curtime();
    let mut did = Vec::new();
    {
        let mut keys = KEYS.lock().unwrap_or_else(|e| e.into_inner());
        // The dead are forgotten: what they hold when they spawn isn't a press.
        *keys = ctx
            .players()
            .filter(|p| !p.is_bot() && p.is_alive())
            .flat_map(|p| buttons.iter().map(move |b| (p, *b)))
            .map(|(p, b)| {
                let before = keys.iter().find(|(slot, button, _)| (*slot, *button) == (p.slot, b)).map(|(_, _, k)| *k);
                let (key, done) = step(before, p.holds(b), now, hold);
                did.extend(done.map(|d| (p, b, d)));
                (p.slot, b, key)
            })
            .collect();
    }
    for (p, b, d) in did {
        act(ctx, p, b, d);
    }
}

fn act(ctx: &Ctx, p: Player, button: Button, did: Did) {
    let Some(mut v) = vote::active(ctx) else { return };
    // Only with the small card in front of them.
    if !csrs::ui::enabled(p) || !vote::on_board(ctx, &v) || !v.ballot.picking(p) || v.ballot.cursor(p) {
        return;
    }
    let (lit, n) = (v.lit.get(&p.slot).copied(), v.req.options.len());
    // With no line lit, they light the first: nobody votes without seeing for what.
    let to = match (button, did, lit) {
        (Button::Inspect, Did::Hold, Some(i)) | (Button::Use, Did::Tap, Some(i)) => return vote::pick(ctx, p, i),
        (Button::Use, ..) | (Button::Forward | Button::Back, Did::Hold, _) => return,
        (_, _, None) => 0,
        (Button::Forward, _, Some(i)) => (i + n - 1) % n,
        (_, _, Some(i)) => (i + 1) % n,
    };
    v.lit.insert(p.slot, to);
    vote::save(ctx, &v);
    vote::card(ctx, p, &v).redraw(ctx, p, &v.ballot);
}

/// The next player in their slot starts with no line lit.
#[on_player_disconnect]
fn vote_keys_left(ctx: &mut Ctx, p: Player) {
    if let Some(mut v) = vote::active(ctx)
        && v.lit.remove(&p.slot).is_some()
    {
        vote::save(ctx, &v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_and_holds() {
        let run = |downs: &[bool]| {
            let (mut k, mut out) = (None, Vec::new());
            for (i, d) in downs.iter().enumerate() {
                let (next, did) = step(k, *d, i as f32 * 0.1, 0.35);
                k = Some(next);
                out.extend(did);
            }
            out
        };
        assert_eq!(run(&[false, true, false]), [Did::Tap]);
        assert_eq!(run(&[false, true, true, true, true, true, true, true, false]), [Did::Hold], "once, and letting go is no tap");
        assert_eq!(run(&[true, true, true, true, true, false]), [], "held before the vote");
        assert_eq!(run(&[true, false, true, false]), [Did::Tap]);
    }
}
