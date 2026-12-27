//! Small effects: a colour over a player's screen, a shake, a text floating in
//! the map.
//!
//! ```ignore
//! fx::fade(victim, Color::RED.alpha(120), 0.5);
//! fx::shake(victim, 4.0, 0.3);
//! fx::text_at(ctx, pos, "+1", 2.0);
//! ```
//!
//! [`fade`] and [`shake`] need the capability `usermessages`, [`text_at`] needs
//! `entities`.

use std::time::Duration;

use crate::entity::{Entity, Vector};
use crate::schema::{CPointWorldText, EntityClass, PointWorldTextJustifyHorizontal_t, PointWorldTextJustifyVertical_t, PointWorldTextReorientMode_t};
use crate::{Ctx, Player};

pub use crate::schema::Color;

/// Fade times are in 1/512 of a second.
const FADE_SECOND: f32 = 512.0;
/// From the colour to clear.
const FADE_IN: u32 = 0x1;
/// Replaces a fade that is still running.
const FADE_PURGE: u32 = 0x10;
const SHAKE_START: u32 = 0;
/// Jolts per second.
const SHAKE_FREQUENCY: f32 = 40.0;
/// The most a protobuf varint of 32 bits holds in fade time, rounded down.
const LONGEST: f32 = 60.0;

/// Covers a player's screen with a colour that clears over `seconds`. An opaque
/// one blinds them at first: `Color::RED.alpha(100)` only tints. False for a
/// bot, or without the capability.
pub fn fade(p: Player, color: Color, seconds: f32) -> bool {
    let mut m = Vec::new();
    varint(&mut m, 1, (seconds.clamp(0.0, LONGEST) * FADE_SECOND) as u32);
    varint(&mut m, 2, 0);
    varint(&mut m, 3, FADE_IN | FADE_PURGE);
    fixed(&mut m, 4, [color.r, color.g, color.b, color.a]);
    !p.is_bot() && p.send_usermessage("Fade", &m)
}

/// Shakes a player's view: `amplitude` around 4 is a knock, 16 an explosion
/// next to them. False for a bot, or without the capability.
pub fn shake(p: Player, amplitude: f32, seconds: f32) -> bool {
    let mut m = Vec::new();
    varint(&mut m, 1, SHAKE_START);
    fixed(&mut m, 2, amplitude.to_le_bytes());
    fixed(&mut m, 3, SHAKE_FREQUENCY.to_le_bytes());
    fixed(&mut m, 4, seconds.clamp(0.0, LONGEST).to_le_bytes());
    !p.is_bot() && p.send_usermessage("Shake", &m)
}

/// A white text at `pos` that everyone sees and that turns to face them, for
/// `seconds` (or until the map changes). Change the entity it returns for
/// another look: `schema::CPointWorldText` has the colour, the size, the font.
pub fn text_at(ctx: &Ctx, pos: Vector, text: &str, seconds: f32) -> Option<Entity> {
    let e = ctx.create_entity("point_worldtext")?;
    // SAFETY: "point_worldtext" entities are CPointWorldText.
    let t = unsafe { CPointWorldText::from_entity(e) };
    t.set_message_text(text);
    t.set_enabled(true);
    t.set_fullbright(true);
    t.set_color(Color::WHITE);
    t.set_font_size(80.0);
    t.set_world_units_per_px(0.15);
    t.set_justify_horizontal(PointWorldTextJustifyHorizontal_t::POINT_WORLD_TEXT_JUSTIFY_HORIZONTAL_CENTER);
    t.set_justify_vertical(PointWorldTextJustifyVertical_t::POINT_WORLD_TEXT_JUSTIFY_VERTICAL_CENTER);
    t.set_reorient_mode(PointWorldTextReorientMode_t::POINT_WORLD_TEXT_REORIENT_AROUND_UP);
    e.spawn();
    // Upright: it lies flat without the roll.
    e.teleport(Some(pos), Some(Vector::new(0.0, 0.0, 90.0)), None);
    let after = Duration::from_secs_f32(seconds.clamp(0.0, 3600.0));
    if let Err(err) = ctx.schedule_in_map(after, REMOVE, &e.handle()) {
        crate::__log(csrs_abi::LOG_WARN, &format!("text_at: {err:?}"));
        e.remove();
        return None;
    }
    Some(e)
}

const REMOVE: &str = "csrs.fx.remove";

#[crate::handler("csrs.fx.remove")]
fn remove(_ctx: &mut Ctx, handle: u32) {
    if let Some(e) = Entity::from_handle(handle) {
        e.remove();
    }
}

/// A protobuf varint field.
fn varint(m: &mut Vec<u8>, field: u8, mut v: u32) {
    m.push(field << 3);
    while v >= 0x80 {
        m.push(v as u8 | 0x80);
        v >>= 7;
    }
    m.push(v as u8);
}

/// A protobuf 32-bit field.
fn fixed(m: &mut Vec<u8>, field: u8, v: [u8; 4]) {
    m.push(field << 3 | 5);
    m.extend(v);
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use crate::Side;
    use crate::testing::TestServer;

    #[test]
    fn a_fade_and_a_shake_reach_only_their_player() {
        let t = TestServer::start();
        let (ana, bob, bot) = (t.player("Ana"), t.player("Bob"), t.bot("Bot"));
        assert!(fade(ana, Color::RED.alpha(100), 0.5));
        assert!(shake(ana, 4.0, 0.25));
        assert!(!fade(bot, Color::RED, 0.5));
        let sent = t.usermessages(ana);
        assert_eq!(sent[0], ("Fade".into(), vec![0x08, 0x80, 0x02, 0x10, 0, 0x18, 0x11, 0x25, 255, 0, 0, 100]));
        assert_eq!(sent[1].0, "Shake");
        assert_eq!(sent[1].1, [&[0x08, 0, 0x15][..], &4.0f32.to_le_bytes(), &[0x1d], &40.0f32.to_le_bytes(), &[0x25], &0.25f32.to_le_bytes()].concat());
        assert!(t.usermessages(bob).is_empty());
    }

    #[test]
    fn a_text_floats_where_it_was_put_then_goes() {
        let t = TestServer::start();
        let ana = t.player("Ana");
        t.spawn(ana, Side::Ct).at(10.0, 20.0, 30.0);
        let text = t.run(|ctx| text_at(ctx, crate::pawns::position(ana).unwrap(), "+1", 2.0)).unwrap();
        assert_eq!(text.origin(), Some(Vector::new(10.0, 20.0, 30.0)));
        assert_eq!(unsafe { CPointWorldText::from_entity(text) }.message_text(), "+1");
        t.advance(1.9);
        assert_eq!(t.entities("point_worldtext").len(), 1);
        t.advance(0.2);
        assert!(t.entities("point_worldtext").is_empty());
        assert_eq!(t.logs(), Vec::<String>::new());
    }
}
