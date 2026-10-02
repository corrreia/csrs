use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Largest frame accepted (API bodies, plugin lists).
const MAX_FRAME: usize = 16 << 20;

/// Writes one frame: `u32` little-endian length, then the JSON.
pub fn write_frame<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(io::Error::other)?;
    if body.len() > MAX_FRAME {
        return Err(io::Error::other("frame too large"));
    }
    let mut buf = Vec::with_capacity(4 + body.len());
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    w.write_all(&buf)?;
    w.flush()
}

/// Reads one frame. `Ok(None)` at a clean end of stream.
pub fn read_frame<R: Read, T: DeserializeOwned>(r: &mut R) -> io::Result<Option<T>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame of {n} bytes")));
    }
    let mut body = vec![0u8; n];
    r.read_exact(&mut body)?;
    serde_json::from_slice(&body).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FromCore, When};

    #[test]
    fn frames() {
        let mut buf = Vec::new();
        let a = FromCore::Restart { when: When::Free, reason: "x".into(), by: "match".into() };
        write_frame(&mut buf, &a).unwrap();
        write_frame(&mut buf, &a).unwrap();
        let mut r = &buf[..];
        assert_eq!(read_frame::<_, FromCore>(&mut r).unwrap(), Some(a.clone()));
        assert_eq!(read_frame::<_, FromCore>(&mut r).unwrap(), Some(a));
        assert_eq!(read_frame::<_, FromCore>(&mut r).unwrap(), None);
    }
}
