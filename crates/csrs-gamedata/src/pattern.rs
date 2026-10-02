//! IDA-style signature patterns: `"55 48 89 E5 ? ?"` (`?` and `??` are wildcards).

/// A parsed pattern: `None` is a wildcard byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    bytes: Vec<Option<u8>>,
    /// Index of the first fixed byte (searched for first).
    anchor: usize,
}

impl Pattern {
    pub fn parse(text: &str) -> Result<Pattern, String> {
        let bytes = text
            .split_whitespace()
            .map(|t| if t.starts_with('?') { Ok(None) } else { u8::from_str_radix(t, 16).map(Some).map_err(|_| format!("'{t}' is not a hex byte")) })
            .collect::<Result<Vec<_>, _>>()?;
        if bytes.is_empty() {
            return Err("empty pattern".into());
        }
        let anchor = bytes.iter().position(|b| b.is_some()).ok_or("a pattern of only wildcards")?;
        Ok(Pattern { bytes, anchor })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Offset of the first match in `hay`.
    pub fn find(&self, hay: &[u8]) -> Option<usize> {
        let n = self.bytes.len();
        if hay.len() < n {
            return None;
        }
        let first = self.bytes[self.anchor].unwrap();
        // Positions where the anchor byte may be, so the whole pattern fits.
        let window = &hay[self.anchor..hay.len() - (n - self.anchor - 1)];
        let mut from = 0;
        while let Some(p) = window[from..].iter().position(|&b| b == first) {
            let start = from + p;
            if self.bytes.iter().enumerate().all(|(j, b)| b.is_none_or(|b| hay[start + j] == b)) {
                return Some(start);
            }
            from = start + 1;
        }
        None
    }

    /// How many places in `hay` match (overlapping matches count; counting stops at `limit`).
    pub fn count(&self, hay: &[u8], limit: usize) -> usize {
        let mut n = 0;
        let mut from = 0;
        while n < limit
            && let Some(off) = self.find(&hay[from..])
        {
            n += 1;
            from += off + 1;
        }
        n
    }
}

/// Offset of the first occurrence of `needle` in `hay`.
pub fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        let p = hay[i..=hay.len() - needle.len()].iter().position(|&b| b == needle[0])?;
        let start = i + p;
        if &hay[start..start + needle.len()] == needle {
            return Some(start);
        }
        i = start + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan() {
        let hay = [0x00, 0x48, 0x8B, 0x05, 0x10, 0x48, 0x89, 0xE5];
        assert_eq!(Pattern::parse("48 89 ? ").unwrap().find(&hay), Some(5));
        assert_eq!(Pattern::parse("8B ? 10").unwrap().find(&hay), Some(2));
        assert_eq!(Pattern::parse("FF").unwrap().find(&hay), None);
        assert_eq!(Pattern::parse("? 48").unwrap().find(&hay), Some(0));
        assert_eq!(Pattern::parse("89 E5 00").unwrap().find(&hay), None, "runs off the end");
        assert_eq!(find_bytes(b"abc17Foo\0", b"17Foo\0"), Some(3));
    }

    #[test]
    fn patterns() {
        assert_eq!(Pattern::parse("48 ? ?? 05").unwrap().count(&[0x48, 0x01, 0x02, 0x05], 3), 1);
        // A wildcard matches a newline byte too.
        assert_eq!(Pattern::parse("48 ? 05").unwrap().count(&[0x48, 0x0a, 0x05], 3), 1);
        assert_eq!(Pattern::parse("AA BB").unwrap().count(&[0xAA, 0xBB, 0xAA, 0xBB, 0xAA, 0xBB], 2), 2, "stops at the limit");
        assert_eq!(Pattern::parse("AA AA").unwrap().count(&[0xAA, 0xAA, 0xAA], 5), 2, "overlapping");
        assert!(Pattern::parse("").is_err());
        assert!(Pattern::parse("? ?").is_err());
        assert!(Pattern::parse("4G").is_err());
    }
}
