//! Percent-encoding of URL paths and query values, for the API's server and
//! its clients (the `csrs server` commands, extensions).

/// Percent-encodes a query value. Globs keep `*` and lists keep `,`, so an
/// event filter (`types=server.*,match.ended`) stays readable.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~*,".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decoding (`+` as space).
pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 3 <= b.len() => match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => {
                    out.push(v);
                    i += 3;
                    continue;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        assert_eq!(encode("a b/c"), "a%20b%2Fc");
        assert_eq!(encode("server.*,match ended"), "server.*,match%20ended");
        assert_eq!(decode("x%5Fy+z%zz"), "x_y z%zz");
        let odd = "ç/é ?&=*,";
        assert_eq!(decode(&encode(odd)), odd);
    }
}
