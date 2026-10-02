//! Plain HTTP to other services (webhooks, Alertmanager, ntfy).

use std::time::Duration;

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
}

/// HTTP client for outgoing calls (status codes are returned, not errors).
#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        Http::new(Duration::from_secs(15))
    }
}

impl Http {
    pub fn new(timeout: Duration) -> Http {
        Http { agent: ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into() }
    }

    /// Sends `body` with `method` (POST, PUT, ...) and the given headers.
    pub fn send(&self, method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<Reply, String> {
        let mut req = match method.to_ascii_uppercase().as_str() {
            "PUT" => self.agent.put(url),
            "PATCH" => self.agent.patch(url),
            "POST" => self.agent.post(url),
            other => return Err(format!("method {other} is not supported (POST, PUT, PATCH)")),
        };
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let mut resp = req.send(body).map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<f64>().ok()).map(Duration::from_secs_f64);
        let body = resp.body_mut().read_to_string().unwrap_or_default();
        Ok(Reply { status, retry_after, body })
    }

    /// POSTs JSON.
    pub fn post_json(&self, url: &str, headers: &[(String, String)], body: &serde_json::Value) -> Result<Reply, String> {
        let mut h = vec![("Content-Type".to_string(), "application/json".to_string())];
        h.extend(headers.iter().cloned());
        self.send("POST", url, &h, body.to_string().as_bytes())
    }
}

/// Retries a call while it answers 429 or 5xx (waiting as asked, at most `tries` times).
pub fn with_retries(tries: usize, mut call: impl FnMut() -> Result<Reply, String>) -> Result<Reply, String> {
    let mut last = Err("not sent".to_string());
    for i in 0..tries.max(1) {
        last = call();
        match &last {
            Ok(r) if (r.status == 429 || r.status >= 500) && i + 1 < tries => {
                let wait = r.retry_after.unwrap_or(Duration::from_secs(1 << i.min(5))).min(Duration::from_secs(60));
                std::thread::sleep(wait);
            }
            _ => return last,
        }
    }
    last
}
