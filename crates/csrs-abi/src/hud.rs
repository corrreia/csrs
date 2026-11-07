//! Custom HUD layouts (the game's `custom_hud_layout` entity): what a click on
//! one of their buttons looks like when the client sends it. The core reads
//! clicks for the UI kit, the SDK for `#[on_hud_click]`.

/// Entity class name of custom HUD layouts.
pub const LAYOUT_CLASSNAME: &str = "custom_hud_layout";

/// Client-to-server usermessage id of a HUD click (`CS_UM_CustomHudClicked`).
pub const CLICK_MESSAGE: i32 = 390;

/// The packed entity handle a click carries when it names no layout.
pub const NO_LAYOUT: u32 = 0xFF_FFFF;

/// An entity handle in its network ("packed") form (CEntityHandle::ToPackedInt):
/// the index in the low 14 bits, the low 10 bits of the serial above. Full
/// handles have a 15-bit index with the serial above it.
pub fn to_packed(handle: u32) -> u32 {
    (handle & 0x3FFF) | (((handle >> 15) & 0x3FF) << 14)
}

/// The entity index of a packed handle (see [`to_packed`]).
pub fn packed_index(packed: u32) -> u32 {
    packed & 0x3FFF
}

/// Appends a protobuf varint.
pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Reads a protobuf varint from the front of `b`.
pub fn read_varint(b: &mut &[u8]) -> Option<u64> {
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

/// `CCSUsrMsg_CustomHudClicked { optional uint32 custom_hud_layout = 1; optional string button_id = 2; }`:
/// the layout entity's packed handle (`None` when it names none) and the button's id.
pub fn decode_click(mut b: &[u8]) -> Option<(Option<u32>, String)> {
    let (mut handle, mut button) = (None, String::new());
    while !b.is_empty() {
        let key = read_varint(&mut b)?;
        match (key >> 3, key & 7) {
            (1, 0) => handle = Some(read_varint(&mut b)? as u32),
            (2, 2) => {
                let n = read_varint(&mut b)? as usize;
                button = String::from_utf8_lossy(b.get(..n)?).into_owned();
                b = &b[n..];
            }
            (_, 0) => {
                read_varint(&mut b)?;
            }
            (_, 2) => {
                let n = read_varint(&mut b)? as usize;
                b = b.get(n..)?;
            }
            (_, 5) => b = b.get(4..)?,
            (_, 1) => b = b.get(8..)?,
            _ => return None,
        }
    }
    Some((handle.filter(|h| *h != NO_LAYOUT), button))
}

/// The message a client sends for a click (for simulating one).
pub fn encode_click(layout: Option<u32>, button: &str) -> Vec<u8> {
    let mut msg = Vec::new();
    if let Some(h) = layout {
        msg.push(1 << 3);
        put_varint(&mut msg, h.into());
    }
    msg.push(2 << 3 | 2);
    put_varint(&mut msg, button.len() as u64);
    msg.extend_from_slice(button.as_bytes());
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_handles() {
        let handle = (5 << 15) | 300;
        assert_eq!(to_packed(handle), (5 << 14) | 300);
        assert_eq!(packed_index(to_packed(handle)), 300);
        assert_ne!(to_packed((6 << 15) | 300), to_packed(handle), "another serial is another entity");
    }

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

    #[test]
    fn encoded_clicks_decode() {
        assert_eq!(decode_click(&encode_click(Some(0x1234), "tile-3")), Some((Some(0x1234), "tile-3".into())));
        assert_eq!(decode_click(&encode_click(None, "x")), Some((None, "x".into())));
        let mut v = Vec::new();
        put_varint(&mut v, 300);
        assert_eq!(v, [0xac, 0x02]);
        assert_eq!(read_varint(&mut v.as_slice()), Some(300));
    }
}
