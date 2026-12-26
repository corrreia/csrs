use std::collections::HashSet;
use std::io::{self, Read, Write};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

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

/// Reads the other side's frames. A message this side can't read (from a
/// newer or older version: the supervisor of a new package runs a game with
/// the old core until it restarts) is skipped, and the link goes on.
pub struct FrameReader<R> {
    from: R,
    /// Types of the messages skipped, each reported once.
    skipped: HashSet<String>,
}

impl<R: Read> FrameReader<R> {
    pub fn new(from: R) -> FrameReader<R> {
        FrameReader { from, skipped: HashSet::new() }
    }

    /// The next message this side knows. `Ok(None)` at a clean end of stream.
    /// `warn` is told about the first message of each type it skips.
    pub fn read<T: DeserializeOwned>(&mut self, mut warn: impl FnMut(&str)) -> io::Result<Option<T>> {
        while let Some(body) = self.body()? {
            match serde_json::from_slice(&body) {
                Ok(m) => return Ok(Some(m)),
                Err(e) => {
                    let kind = serde_json::from_slice::<Value>(&body).ok().and_then(|v| v["type"].as_str().map(str::to_string)).unwrap_or_default();
                    if self.skipped.insert(kind.clone()) {
                        warn(&format!("link: messages of type '{kind}' are skipped, this version can't read them ({e})"));
                    }
                }
            }
        }
        Ok(None)
    }

    fn body(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut len = [0u8; 4];
        match self.from.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(e) => return Err(e),
        }
        let n = u32::from_le_bytes(len) as usize;
        if n > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("frame of {n} bytes")));
        }
        let mut body = vec![0u8; n];
        self.from.read_exact(&mut body)?;
        Ok(Some(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FromCore, When};
    use serde_json::json;

    #[test]
    fn frames() {
        let mut buf = Vec::new();
        let a = FromCore::Restart { when: When::Free, reason: "x".into(), by: "match".into() };
        write_frame(&mut buf, &a).unwrap();
        write_frame(&mut buf, &a).unwrap();
        let mut r = FrameReader::new(&buf[..]);
        let mut read = || r.read::<FromCore>(|w| panic!("{w}")).unwrap();
        assert_eq!(read(), Some(a.clone()));
        assert_eq!(read(), Some(a));
        assert_eq!(read(), None);
    }

    /// Another version's messages: a type this one doesn't have, and one it
    /// has with a field missing. The messages after them still arrive.
    #[test]
    fn unreadable_messages_are_skipped() {
        let mut buf = Vec::new();
        for v in [json!({"type": "from_the_future", "x": 1}), json!({"type": "from_the_future", "x": 2}), json!({"type": "release", "id": "a"})] {
            write_frame(&mut buf, &v).unwrap();
        }
        let known = FromCore::Build { key: "match".into() };
        write_frame(&mut buf, &known).unwrap();
        let mut warnings = Vec::new();
        let mut r = FrameReader::new(&buf[..]);
        assert_eq!(r.read(|w| warnings.push(w.to_string())).unwrap(), Some(known));
        assert_eq!(warnings.len(), 2, "each type once: {warnings:?}");
        assert!(warnings[0].contains("'from_the_future'") && warnings[1].contains("'release'"), "{warnings:?}");
        assert_eq!(r.read::<FromCore>(|_| {}).unwrap(), None);
    }

    /// A broken stream still ends the link.
    #[test]
    fn a_broken_stream_is_an_error() {
        let huge = u32::MAX.to_le_bytes();
        assert!(FrameReader::new(&huge[..]).read::<FromCore>(|_| {}).is_err());
        let cut = [9, 0, 0, 0, b'{'];
        assert!(FrameReader::new(&cut[..]).read::<FromCore>(|_| {}).is_err());
    }
}
