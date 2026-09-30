//! Custom Panorama HUDs (the game's `custom_hud_layout` entity).
//!
//! The layout itself (XML + CSS) lives on the clients, in a Workshop addon; the
//! server only drives its state:
//!
//! - **classes** on panels (`set_class`), which the stylesheet turns into
//!   visibility, colours, sizes, ...
//! - **dialog variables** (`set_text`): `<Label text="{s:title}"/>` shows the
//!   value set for `title` on that panel or one of its parents
//! - **cursor capture** per player, so buttons can be clicked; clicks arrive
//!   in `#[on_hud_click]` handlers with the button's id.
//!
//! Everything can be set for all players (`None`) or overridden for one.
//! A [`Hud`] is only a handle: [`Hud::get`] finds the layout's entity (or
//! creates it), so it survives map changes and plugin reloads without
//! duplicates. Call it from handlers once a map is running.
//!
//! ```ignore
//! const LAYOUT: &str = "panorama/layout/custom_game/my_menu.xml";
//!
//! #[command("menu")]
//! fn menu(ctx: &mut Ctx, p: Player) -> CmdResult {
//!     let hud = Hud::get(LAYOUT).ok_or("HUD unavailable")?;
//!     hud.set_text(Some(&p), "root", "title", "Hello");
//!     hud.set_class(Some(&p), "window", "open", true);
//!     hud.capture(&p, true);
//!     Ok(())
//! }
//!
//! #[on_hud_click]
//! fn clicked(ctx: &mut Ctx, click: HudClick) {
//!     if click.button == "close" {
//!         if let Some(hud) = Hud::find(LAYOUT) {
//!             hud.set_class(Some(&click.player), "window", "open", false);
//!             hud.capture(&click.player, false);
//!         }
//!     }
//! }
//! ```

use std::collections::HashMap;
use std::sync::Mutex;

use csrs_abi::{Bytes, Str};

use crate::entity::Entity;
use crate::schema::{CCSCustomHudLayout, EntityClass};
use crate::{ClientMessage, Player, host};

/// Entity class name of custom HUD layouts.
pub const CLASSNAME: &str = "custom_hud_layout";
/// Client-to-server usermessage id of a HUD click (`CS_UM_CustomHudClicked`).
pub const CLICK_MESSAGE: i32 = 390;

/// Handle to one layout's `custom_hud_layout` entity.
#[derive(Clone, Copy)]
pub struct Hud {
    entity: Entity,
}

/// Entity handle per layout path, so lookups don't walk the entity list every call.
static CACHE: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);

fn layout_of(e: &Entity) -> Option<String> {
    // SAFETY: the classname says this is a CCSCustomHudLayout.
    (e.classname() == CLASSNAME).then(|| unsafe { CCSCustomHudLayout::from_entity(*e) }.str_layout())
}

impl Hud {
    /// The layout's entity, created (and spawned) if there is none yet.
    /// `layout` is the source path inside the addon, extension included:
    /// `"panorama/layout/custom_game/my_menu.xml"`. `None` before a map has loaded.
    pub fn get(layout: &str) -> Option<Hud> {
        Hud::find(layout).or_else(|| Hud::create(layout))
    }

    /// The layout's entity if it exists (never creates one).
    pub fn find(layout: &str) -> Option<Hud> {
        let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        let cache = cache.get_or_insert_with(HashMap::new);
        if let Some(e) = cache.get(layout).and_then(|h| Entity::from_handle(*h))
            && layout_of(&e).as_deref() == Some(layout)
        {
            return Some(Hud { entity: e });
        }
        let e = Entity::iter().find(|e| layout_of(e).as_deref() == Some(layout))?;
        cache.insert(layout.to_string(), e.handle());
        Some(Hud { entity: e })
    }

    fn create(layout: &str) -> Option<Hud> {
        let e = Entity::create(CLASSNAME)?;
        if !e.spawn_with(&[("layout", layout)]) {
            e.remove();
            return None;
        }
        CACHE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(layout.to_string(), e.handle());
        Some(Hud { entity: e })
    }

    /// Removes every entity for this layout (e.g. in `#[on_unload]`).
    pub fn remove_all(layout: &str) {
        let doomed: Vec<Entity> = Entity::iter().filter(|e| layout_of(e).as_deref() == Some(layout)).collect();
        for e in doomed {
            e.remove();
        }
        if let Some(c) = CACHE.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            c.remove(layout);
        }
    }

    pub fn entity(&self) -> Entity {
        self.entity
    }

    /// The layout path this entity was spawned with.
    pub fn layout(&self) -> String {
        layout_of(&self.entity).unwrap_or_default()
    }

    /// Adds (`true`) or removes (`false`) `class` on the panel with id `panel`, for one
    /// player or (`None`) everyone. A player's value overrides the global one.
    pub fn set_class(&self, who: Option<&Player>, panel: &str, class: &str, on: bool) -> bool {
        self.class_status(who, panel, class, on as i32)
    }

    /// Drops an override: the panel goes back to the global value (or, for the
    /// global state, to what the layout file says).
    pub fn clear_class(&self, who: Option<&Player>, panel: &str, class: &str) -> bool {
        self.class_status(who, panel, class, -1)
    }

    fn class_status(&self, who: Option<&Player>, panel: &str, class: &str, status: i32) -> bool {
        unsafe { (host().hud_set_class)(self.entity.as_ptr(), slot(who), Str::new(panel), Str::new(class), status) }
    }

    /// Sets dialog variable `var` on `panel` (labels below it show it via `{s:var}`).
    pub fn set_text(&self, who: Option<&Player>, panel: &str, var: &str, value: &str) -> bool {
        unsafe { (host().hud_set_text)(self.entity.as_ptr(), slot(who), Str::new(panel), Str::new(var), Str::new(value), true) }
    }

    /// Drops a player's text override (they see the global value again).
    pub fn clear_text(&self, who: Option<&Player>, panel: &str, var: &str) -> bool {
        unsafe { (host().hud_set_text)(self.entity.as_ptr(), slot(who), Str::new(panel), Str::new(var), Str::new(""), false) }
    }

    /// Gives the player a mouse cursor and routes clicks on this layout's buttons to
    /// `#[on_hud_click]` (movement is blocked while any layout captures input).
    pub fn capture(&self, player: &Player, on: bool) -> bool {
        unsafe { (host().hud_capture)(self.entity.as_ptr(), player.slot, on as i32) >= 0 }
    }

    pub fn is_capturing(&self, player: &Player) -> bool {
        unsafe { (host().hud_capture)(self.entity.as_ptr(), player.slot, -1) == 1 }
    }

    /// Clears every class/text override (and the cursor) of one player, or with
    /// `None` every global value.
    pub fn reset(&self, who: Option<&Player>) -> bool {
        unsafe { (host().hud_reset)(self.entity.as_ptr(), slot(who)) }
    }
}

fn slot(who: Option<&Player>) -> i32 {
    who.map(|p| p.slot).unwrap_or(-1)
}

/// A click on a HUD button (`#[on_hud_click]`).
#[derive(Debug, Clone)]
pub struct HudClick {
    pub player: Player,
    /// The layout entity the button belongs to.
    pub layout: Option<Entity>,
    /// The `id` of the clicked `<Button>`.
    pub button: String,
}

impl HudClick {
    /// Decodes a `CCSUsrMsg_CustomHudClicked` client message.
    pub fn from_message(msg: &ClientMessage) -> Option<HudClick> {
        if msg.kind != CLICK_MESSAGE {
            return None;
        }
        let (handle, button) = decode_click(&msg.data)?;
        Some(HudClick { player: msg.player, layout: handle.and_then(from_packed), button })
    }

    /// True if the click came from this HUD's layout.
    pub fn is(&self, hud: &Hud) -> bool {
        self.layout.is_some_and(|e| e.as_ptr() == hud.entity.as_ptr())
    }

    /// True if the click came from the entity for `layout` (path as given to [`Hud::get`]).
    pub fn is_layout(&self, layout: &str) -> bool {
        self.layout.as_ref().and_then(layout_of).as_deref() == Some(layout)
    }
}

/// The entity behind a handle in its network ("packed") form: index in the low 14
/// bits, the low 10 bits of the serial above (CEntityHandle::ToPackedInt).
fn from_packed(packed: u32) -> Option<Entity> {
    let e = Entity::from_index((packed & 0x3FFF) as i32)?;
    (((e.handle() >> 15) & 0x3FF) == (packed >> 14)).then_some(e)
}

/// `optional uint32 custom_hud_layout = 1; optional string button_id = 2;`
fn decode_click(mut b: &[u8]) -> Option<(Option<u32>, String)> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&x, rest) = b.split_first()?;
            *b = rest;
            v |= u64::from(x & 0x7f) << shift;
            if x & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    let (mut handle, mut button) = (None, String::new());
    while !b.is_empty() {
        let key = varint(&mut b)?;
        match (key >> 3, key & 7) {
            (1, 0) => handle = Some(varint(&mut b)? as u32),
            (2, 2) => {
                let n = varint(&mut b)? as usize;
                if n > b.len() {
                    return None;
                }
                button = String::from_utf8_lossy(&b[..n]).into_owned();
                b = &b[n..];
            }
            (_, 0) => {
                varint(&mut b)?;
            }
            (_, 2) => {
                let n = varint(&mut b)? as usize;
                b = b.get(n..)?;
            }
            (_, 5) => b = b.get(4..)?,
            (_, 1) => b = b.get(8..)?,
            _ => return None,
        }
    }
    Some((handle.filter(|h| *h != 0xFF_FFFF), button))
}

impl crate::private::FromCall for HudClick {
    fn from_call(call: &csrs_abi::RawCall) -> Result<Self, crate::Error> {
        let msg = ClientMessage::from_call(call)?;
        HudClick::from_message(&msg).ok_or_else(|| "not a HUD click".into())
    }
}

/// Keyvalues for `Entity::spawn_with`.
pub(crate) fn spawn_kv(entity: &Entity, keys: &[(&str, &str)]) -> bool {
    let data = rmp_serde::to_vec(&keys.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>()).unwrap_or_default();
    unsafe { (host().entity_spawn_kv)(entity.as_ptr(), Bytes::new(&data)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_click() {
        // field 1 = 0x123456 (varint), field 2 = "close"
        let mut m = vec![0x08, 0xd6, 0xe8, 0x48, 0x12, 5];
        m.extend_from_slice(b"close");
        assert_eq!(decode_click(&m), Some((Some(0x123456), "close".into())));
        // default handle means none; unknown fields are skipped
        let m = [0x08, 0xff, 0xff, 0xff, 0x07, 0x18, 1, 0x12, 1, b'x'];
        assert_eq!(decode_click(&m), Some((None, "x".into())));
        assert_eq!(decode_click(&[0x12, 9, b'a']), None);
    }
}
