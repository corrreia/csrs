//! Server-sent events, line by line.

use crate::Event;

/// One message of the stream.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SseMessage {
    pub id: Option<String>,
    pub event: Option<String>,
    pub data: String,
}

impl SseMessage {
    /// The csrs event in `data` (its `seq` and `type` fall back to `id:` and `event:`).
    pub fn event(&self) -> Option<Event> {
        let mut e: Event = serde_json::from_str(&self.data).ok()?;
        if e.seq == 0 {
            e.seq = self.id.as_deref().and_then(|i| i.trim().parse().ok()).unwrap_or(0);
        }
        if e.kind.is_empty() {
            e.kind = self.event.clone().unwrap_or_default();
        }
        Some(e)
    }
}

/// Feed it lines (without the newline); it returns a message at each blank line.
#[derive(Debug, Default)]
pub struct SseParser {
    id: Option<String>,
    event: Option<String>,
    data: Option<String>,
}

impl SseParser {
    pub fn line(&mut self, line: &str) -> Option<SseMessage> {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            let data = self.data.take();
            let event = self.event.take();
            let id = self.id.take();
            return data.map(|data| SseMessage { id, event, data });
        }
        if line.starts_with(':') {
            return None; // a comment: keepalive
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "id" => self.id = Some(value.to_string()),
            "event" => self.event = Some(value.to_string()),
            "data" => match &mut self.data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => self.data = Some(value.to_string()),
            },
            _ => {} // retry and unknown fields
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Vec<SseMessage> {
        let mut p = SseParser::default();
        text.lines().filter_map(|l| p.line(l)).collect()
    }

    #[test]
    fn messages() {
        let m = parse(": keepalive\n\nid: 4\nevent: server.started\ndata: {\"type\":\"server.started\",\"body\":{}}\n\nid: 5\r\ndata: a\r\ndata: b\r\n\r\n");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].id.as_deref(), Some("4"));
        assert_eq!(m[0].event.as_deref(), Some("server.started"));
        let e = m[0].event().unwrap();
        assert_eq!((e.seq, e.kind.as_str()), (4, "server.started"));
        assert_eq!(m[1].data, "a\nb");
        assert!(m[1].event().is_none(), "not JSON");
    }

    #[test]
    fn keepalives_alone_make_nothing() {
        assert!(parse(": a\n\n: b\n\n").is_empty());
        // An event line without data is not dispatched.
        assert!(parse("event: x\n\n").is_empty());
    }

    #[test]
    fn data_wins_over_headers() {
        let m = parse("id: 9\nevent: other\ndata: {\"seq\":3,\"type\":\"update.finished\"}\n\n");
        let e = m[0].event().unwrap();
        assert_eq!((e.seq, e.kind.as_str()), (3, "update.finished"));
    }
}
