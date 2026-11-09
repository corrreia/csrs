//! The small HTTP/1.1 every csrs endpoint speaks: one request per connection
//! (`Connection: close`), no keep-alive, no chunked bodies. The supervisor's
//! API and the extensions that listen (the panel, the Prometheus exporter)
//! read requests and write answers with it.

use std::io::{BufRead, Read, Write};

/// Request bodies larger than this are refused.
pub const MAX_BODY: usize = 4 << 20;
/// A request line and headers larger than this together are refused (before
/// any token check, so a connection holds at most this much of a head).
pub const MAX_HEAD: usize = 16 << 10;
/// Requests with more header lines than this are refused.
pub const MAX_HEADERS: usize = 100;

pub struct Request {
    pub method: String,
    /// The request target as sent (path and query, still encoded).
    pub target: String,
    /// The decoded path.
    pub path: String,
    pub query: Vec<(String, String)>,
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn q(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    /// A header's value; `name` in lower case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    /// The token of `Authorization: Bearer <token>`.
    pub fn bearer(&self) -> Option<&str> {
        let v = self.header("authorization")?;
        Some(v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")).unwrap_or(v).trim())
    }
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// One line of the head, charged to `budget`: `None` past it, or not UTF-8.
fn head_line<R: BufRead>(r: &mut R, budget: &mut usize) -> Option<String> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(*budget as u64 + 1).read_until(b'\n', &mut buf).ok()?;
    if n > *budget {
        return None;
    }
    *budget -= n;
    String::from_utf8(buf).ok()
}

/// Reads one request. `None`: not HTTP, cut off, a head over [`MAX_HEAD`] or
/// [`MAX_HEADERS`], or a body over `max_body`.
pub fn read_request<R: BufRead>(r: &mut R, max_body: usize) -> Option<Request> {
    let mut budget = MAX_HEAD;
    let line = head_line(r, &mut budget)?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let target = parts.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let h = head_line(r, &mut budget)?;
        if h.is_empty() {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if headers.len() == MAX_HEADERS {
            return None;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let length: usize = match headers.iter().find(|(k, _)| k == "content-length") {
        Some((_, v)) => v.parse().ok()?,
        None => 0,
    };
    if length > max_body {
        return None;
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body).ok()?;
    let (path, q) = target.split_once('?').unwrap_or((&target, ""));
    let query = q
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (crate::url::decode(k), crate::url::decode(v))
        })
        .collect();
    let path = crate::url::decode(path);
    Some(Request { method, target, path, query, headers, body })
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

/// Writes a whole answer. `headers` are complete lines, each ending in `\r\n`.
pub fn respond(w: &mut dyn Write, status: u16, content_type: &str, headers: &str, body: &[u8]) -> std::io::Result<()> {
    write!(w, "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n", reason(status), body.len())?;
    w.write_all(body)?;
    w.flush()
}

/// Starts a server-sent event stream (then [`crate::sse::write`] the messages).
pub fn respond_stream(w: &mut dyn Write, headers: &str) -> std::io::Result<()> {
    write!(w, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n{headers}Connection: close\r\n\r\n")?;
    w.flush()
}

/// Constant-time comparison of secrets.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Is the listen address `bind` only reachable from this machine?
pub fn is_loopback(bind: &str) -> bool {
    if let Ok(addr) = bind.parse::<std::net::SocketAddr>() {
        return addr.ip().is_loopback();
    }
    let host = bind.rsplit_once(':').map(|(h, _)| h).unwrap_or(bind);
    host.eq_ignore_ascii_case("localhost")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_and_reply() {
        let raw = b"POST /api/x%5Fy?since=3&types=server.*,update.* HTTP/1.1\r\nHost: localhost:27080\r\nAuthorization: Bearer tok\r\nContent-Length: 2\r\n\r\n{}";
        let req = read_request(&mut &raw[..], MAX_BODY).unwrap();
        assert_eq!((req.method.as_str(), req.path.as_str(), req.q("since"), req.bearer()), ("POST", "/api/x_y", Some("3"), Some("tok")));
        assert_eq!(req.target, "/api/x%5Fy?since=3&types=server.*,update.*");
        assert_eq!((req.q("types"), req.header("host"), req.body_text().as_str()), (Some("server.*,update.*"), Some("localhost:27080"), "{}"));
        assert!(read_request(&mut &raw[..], 1).is_none(), "a body over the limit");
        let mut out = Vec::new();
        respond(&mut out, 404, "text/plain", "X-A: b\r\n", b"no").unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nX-A: b\r\nConnection: close\r\n\r\nno");
    }

    /// The head is refused once it is too big or has too many headers, before more of it is kept.
    #[test]
    fn a_head_over_the_limits_is_refused() {
        let ok = |head: String| read_request(&mut format!("{head}\r\n").as_bytes(), MAX_BODY).is_some();
        let line = "GET / HTTP/1.1\r\n";
        let pad = |n: usize| format!("{line}X-Pad: {}\r\n", "a".repeat(n));
        // Exactly MAX_HEAD with the blank line that ends it.
        let fits = MAX_HEAD - line.len() - "X-Pad: \r\n".len() - 2;
        assert!(ok(pad(fits)));
        assert!(!ok(pad(fits + 1)), "a header over the limit");
        assert!(!ok(format!("GET /{} HTTP/1.1\r\n", "z".repeat(MAX_HEAD))), "a request line over the limit");
        // A long line without a newline is cut off at the limit, not read to the end.
        let mut endless = std::io::BufReader::new(std::io::repeat(b'z'));
        assert!(read_request(&mut endless, MAX_BODY).is_none());
        let headers = |n: usize| format!("{line}{}", "X-A: b\r\n".repeat(n));
        assert!(ok(headers(MAX_HEADERS)));
        assert!(!ok(headers(MAX_HEADERS + 1)), "too many headers");
    }

    #[test]
    fn secrets_and_addresses() {
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
        assert!(is_loopback("127.0.0.1:1") && is_loopback("[::1]:1") && is_loopback("localhost:8090"));
        assert!(!is_loopback("0.0.0.0:1") && !is_loopback("example.com:1"));
    }
}
