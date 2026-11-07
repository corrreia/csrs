//! Plain HTTP to other services (webhooks, Alertmanager, ntfy).

use std::time::{Duration, Instant};

/// An answer, whatever its status.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    /// From a `Retry-After` header in seconds.
    pub retry_after: Option<Duration>,
    pub body: String,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The reply if it is a success (2xx); else an error naming `service`
    /// with the start of what it answered.
    pub fn into_result(self, service: &str) -> Result<Reply, String> {
        if self.ok() { Ok(self) } else { Err(format!("{service} answered HTTP {}: {}", self.status, crate::summary::truncate(self.body.trim(), 200))) }
    }
}

/// A method that sends a body (case doesn't matter in a config: `"post"` is POST).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Post,
    Put,
    Patch,
}

impl Method {
    pub fn parse(text: &str) -> Result<Method, String> {
        match text.to_ascii_uppercase().as_str() {
            "POST" => Ok(Method::Post),
            "PUT" => Ok(Method::Put),
            "PATCH" => Ok(Method::Patch),
            other => Err(format!("method {other} is not supported (POST, PUT, PATCH)")),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Method {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Method::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// An `Authorization: Bearer` header.
pub fn bearer(token: &str) -> (String, String) {
    ("Authorization".to_string(), format!("Bearer {token}"))
}

/// HTTP client for outgoing calls (status codes are returned, not errors).
#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        Http::new(DEFAULT_TIMEOUT)
    }
}

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);

impl Http {
    pub fn new(timeout: Duration) -> Http {
        Http { agent: ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into() }
    }

    /// `method` is POST, PUT or PATCH ([`Method::parse`]).
    pub fn send(&self, method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Reply, String> {
        self.send_with(Method::parse(method)?, url, headers, body)
    }

    pub fn send_with(&self, method: Method, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Reply, String> {
        let mut req = match method {
            Method::Put => self.agent.put(url),
            Method::Patch => self.agent.patch(url),
            Method::Post => self.agent.post(url),
        };
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let mut resp = req.send(body).map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<f64>().ok()).map(Duration::from_secs_f64);
        let body = resp.body_mut().read_to_string().unwrap_or_else(|e| format!("(the answer couldn't be read: {e})"));
        Ok(Reply { status, retry_after, body })
    }

    pub fn post_json(&self, url: &str, headers: &[(String, String)], body: &serde_json::Value) -> Result<Reply, String> {
        let mut h = vec![("Content-Type".to_string(), "application/json".to_string())];
        h.extend(headers.iter().cloned());
        self.send_with(Method::Post, url, &h, body.to_string().as_bytes())
    }
}

/// The most [`with_retries`] waits in all, so a struggling service can't hold
/// the event stream for long (the client retries the whole event later).
pub const RETRY_BUDGET: Duration = Duration::from_secs(30);

/// Retries a call while it answers 429 or 5xx, at most `tries` times, waiting
/// what the service asks (`Retry-After`) or a growing delay, and never more
/// than [`RETRY_BUDGET`] in all.
pub fn with_retries(tries: usize, mut call: impl FnMut() -> Result<Reply, String>) -> Result<Reply, String> {
    let started = Instant::now();
    let mut i = 0;
    loop {
        let r = call()?;
        let busy = r.status == 429 || r.status >= 500;
        let wait = r.retry_after.unwrap_or(Duration::from_secs(1 << i.min(5)));
        i += 1;
        if !busy || i >= tries.max(1) || started.elapsed() + wait > RETRY_BUDGET {
            return Ok(r);
        }
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u16, retry: Option<u64>) -> Reply {
        Reply { status, retry_after: retry.map(Duration::from_millis), body: "slow down".into() }
    }

    #[test]
    fn retries_follow_the_service() {
        let mut calls = 0;
        let r = with_retries(3, || {
            calls += 1;
            Ok(reply(if calls < 3 { 429 } else { 200 }, Some(1)))
        })
        .unwrap();
        assert_eq!((r.status, calls), (200, 3));
        let mut calls = 0;
        let r = with_retries(5, || {
            calls += 1;
            Ok(reply(429, Some(60_000)))
        })
        .unwrap();
        assert_eq!((r.status, calls), (429, 1), "a wait over the budget isn't waited");
        assert_eq!(reply(503, None).into_result("ntfy").unwrap_err(), "ntfy answered HTTP 503: slow down");
        assert!(reply(204, None).into_result("x").is_ok());
    }
}
