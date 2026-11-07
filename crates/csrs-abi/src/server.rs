//! What the supervisor tells plugins (why the server started, restart
//! notices) and what plugins ask it (`HostApi::server`). The supervisor and
//! the core (through csrs-ipc) and the SDK all use these types, so the JSON
//! they exchange has one definition.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{CAP_EVENTS, CAP_SERVER};
use crate::{SERVER_BAD, SERVER_HOLD, SERVER_PUBLISH, SERVER_RELEASE, SERVER_RESTART, SERVER_START, SERVER_STATUS, SERVER_UNAVAILABLE};

/// When a requested restart should happen.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum When {
    /// Now (players still get the notices).
    Now,
    /// When no human players are on.
    #[default]
    Empty,
    /// When nothing holds it (no plugin or extension said "not now").
    Free,
}

impl When {
    /// What people type (`now`, `empty`, `free`, also `asap`, `when_empty`,
    /// `when_free`; any case). JSON is read the same way.
    pub fn parse(s: &str) -> Option<When> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "now" | "asap" => When::Now,
            "empty" | "when_empty" => When::Empty,
            "free" | "when_free" => When::Free,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            When::Now => "now",
            When::Empty => "empty",
            When::Free => "free",
        }
    }

    /// In words, for logs and admins ("when the server is empty").
    pub fn describe(self) -> &'static str {
        match self {
            When::Now => "now",
            When::Empty => "when the server is empty",
            When::Free => "when nothing holds it",
        }
    }
}

impl<'de> Deserialize<'de> for When {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        When::parse(&text).ok_or_else(|| serde::de::Error::custom(format!("unknown restart time '{text}' (now, empty or free)")))
    }
}

/// Why this server process was started. A missing field reads as empty.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StartReason {
    /// First start (or the supervisor itself was started).
    #[default]
    Fresh,
    /// A planned restart (admin, schedule, plugin, extension).
    Planned {
        #[serde(default)]
        why: String,
    },
    /// The previous process crashed.
    Crash {
        /// Path of the crash report, if the core wrote one.
        #[serde(default)]
        report: String,
        /// The plugin whose code was running, if any.
        #[serde(default)]
        plugin: String,
        /// "SIGSEGV", "exit code 1", ...
        #[serde(default)]
        signal: String,
    },
    /// The previous process stopped running frames and was killed.
    Hang {
        #[serde(default)]
        report: String,
        #[serde(default)]
        plugin: String,
    },
    /// CS2 was updated.
    Update {
        #[serde(default)]
        from: String,
        #[serde(default)]
        to: String,
    },
    /// A csrs, Metamod or MultiAddonManager package changed.
    Upgrade {
        #[serde(default)]
        package: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        to: String,
    },
    /// A reason this build doesn't know (a newer supervisor's).
    #[serde(other)]
    Unknown,
}

impl StartReason {
    /// Its `reason` in JSON (`fresh`, `crash`...).
    pub fn name(&self) -> &'static str {
        match self {
            StartReason::Fresh => "fresh",
            StartReason::Planned { .. } => "planned",
            StartReason::Crash { .. } => "crash",
            StartReason::Hang { .. } => "hang",
            StartReason::Update { .. } => "update",
            StartReason::Upgrade { .. } => "upgrade",
            StartReason::Unknown => "unknown",
        }
    }

    /// The reason called `name` (its [`name`](Self::name)) with empty fields;
    /// `Unknown` for a name this build doesn't know.
    pub fn from_name(name: &str) -> StartReason {
        serde_json::from_value(serde_json::json!({ "reason": name })).unwrap_or(StartReason::Unknown)
    }
}

/// Why this server process started and what ran before it (`SERVER_START`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct StartInfo {
    #[serde(flatten)]
    pub reason: StartReason,
    /// The map that was running before.
    pub previous_map: String,
    /// How long the previous process ran, in seconds (0 = unknown).
    pub previous_uptime: u64,
    /// Started without plugins after repeated crashes (plugins never see this
    /// as true while running, but it is part of the record).
    pub safe_mode: bool,
}

/// What a planned restart is for; the supervisor plans them by it.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    #[default]
    Restart,
    /// A CS2 update: the server stops, SteamCMD updates it, it starts again.
    Update,
    /// A csrs, Metamod or MultiAddonManager package.
    Upgrade,
    Stop,
    /// A kind this build doesn't know (a newer supervisor's).
    #[serde(other)]
    Unknown,
}

impl NoticeKind {
    /// Its name in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            NoticeKind::Restart => "restart",
            NoticeKind::Update => "update",
            NoticeKind::Upgrade => "upgrade",
            NoticeKind::Stop => "stop",
            NoticeKind::Unknown => "unknown",
        }
    }
}

impl std::fmt::Display for NoticeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Plugins written when `kind` was text keep building (`kind: "update".into()`).
impl From<&str> for NoticeKind {
    fn from(name: &str) -> NoticeKind {
        serde_json::from_value(Value::String(name.into())).unwrap_or(NoticeKind::Unknown)
    }
}

impl PartialEq<&str> for NoticeKind {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// What players and plugins are told before a planned restart or stop
/// (`HandlerKind::RestartNotice`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct Notice {
    pub kind: NoticeKind,
    /// Unix time (seconds) it happens; 0 = when the server is empty / free.
    pub at: u64,
    pub reason: String,
    /// Seconds left when this notice was sent (0 = waiting for empty / free).
    pub seconds: u64,
}

/// A pending restart was called off (`HandlerKind::NoticeCancelled`).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
#[serde(default)]
pub struct NoticeCancelled {
    pub reason: String,
}

/// A `HostApi::server` call: the operation and its payload.
#[derive(Debug, Clone, PartialEq)]
pub enum ServerRequest {
    /// Why this process started (`StartInfo`).
    Start,
    /// The supervisor's status (JSON object).
    Status,
    Restart { when: When, reason: String },
    /// Delay planned restarts until released; the same `id` again replaces the reason.
    Hold { id: String, reason: String },
    Release { id: String },
    /// An event for the supervisor's extensions, seen as `<plugin>.<kind>`.
    Publish { kind: String, body: Value },
}

#[derive(Serialize, Deserialize)]
struct RestartBody {
    when: Option<When>,
    #[serde(default)]
    reason: String,
}

#[derive(Serialize, Deserialize)]
struct HoldBody {
    #[serde(default)]
    id: String,
    #[serde(default)]
    reason: String,
}

#[derive(Serialize, Deserialize)]
struct ReleaseBody {
    #[serde(default)]
    id: String,
}

#[derive(Serialize, Deserialize)]
struct PublishBody {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    body: Value,
}

impl ServerRequest {
    pub fn op(&self) -> u32 {
        match self {
            ServerRequest::Start => SERVER_START,
            ServerRequest::Status => SERVER_STATUS,
            ServerRequest::Restart { .. } => SERVER_RESTART,
            ServerRequest::Hold { .. } => SERVER_HOLD,
            ServerRequest::Release { .. } => SERVER_RELEASE,
            ServerRequest::Publish { .. } => SERVER_PUBLISH,
        }
    }

    /// The capability a plugin needs for it (`None`: every plugin may).
    pub fn capability(&self) -> Option<&'static str> {
        match self {
            ServerRequest::Start | ServerRequest::Status => None,
            ServerRequest::Restart { .. } | ServerRequest::Hold { .. } | ServerRequest::Release { .. } => Some(CAP_SERVER),
            ServerRequest::Publish { .. } => Some(CAP_EVENTS),
        }
    }

    /// The JSON payload (empty for requests without one).
    pub fn payload(&self) -> Vec<u8> {
        let json = match self {
            ServerRequest::Start | ServerRequest::Status => return Vec::new(),
            ServerRequest::Restart { when, reason } => serde_json::to_vec(&RestartBody { when: Some(*when), reason: reason.clone() }),
            ServerRequest::Hold { id, reason } => serde_json::to_vec(&HoldBody { id: id.clone(), reason: reason.clone() }),
            ServerRequest::Release { id } => serde_json::to_vec(&ReleaseBody { id: id.clone() }),
            ServerRequest::Publish { kind, body } => serde_json::to_vec(&PublishBody { kind: kind.clone(), body: body.clone() }),
        };
        json.expect("plain structs always serialize")
    }

    /// Reads and checks a call: `Err(SERVER_UNAVAILABLE)` for an operation
    /// this ABI doesn't know, `Err(SERVER_BAD)` for a payload that isn't
    /// JSON or misses what the operation needs (a valid `when`, an `id`, a
    /// `kind` without spaces).
    pub fn decode(op: u32, payload: &[u8]) -> Result<ServerRequest, i32> {
        fn body<T: serde::de::DeserializeOwned>(payload: &[u8]) -> Result<T, i32> {
            serde_json::from_slice(if payload.is_empty() { b"{}" } else { payload }).map_err(|_| SERVER_BAD)
        }
        let request = match op {
            SERVER_START | SERVER_STATUS => {
                if !payload.is_empty() {
                    serde_json::from_slice::<Value>(payload).map_err(|_| SERVER_BAD)?;
                }
                if op == SERVER_START { ServerRequest::Start } else { ServerRequest::Status }
            }
            SERVER_RESTART => {
                let b: RestartBody = body(payload)?;
                ServerRequest::Restart { when: b.when.ok_or(SERVER_BAD)?, reason: b.reason }
            }
            SERVER_HOLD => {
                let b: HoldBody = body(payload)?;
                ServerRequest::Hold { id: b.id, reason: b.reason }
            }
            SERVER_RELEASE => ServerRequest::Release { id: body::<ReleaseBody>(payload)?.id },
            SERVER_PUBLISH => {
                let b: PublishBody = body(payload)?;
                ServerRequest::Publish { kind: b.kind, body: b.body }
            }
            _ => return Err(SERVER_UNAVAILABLE),
        };
        let valid = match &request {
            ServerRequest::Hold { id, .. } | ServerRequest::Release { id } => !id.trim().is_empty(),
            ServerRequest::Publish { kind, .. } => !kind.is_empty() && !kind.contains(char::is_whitespace),
            _ => true,
        };
        if valid { Ok(request) } else { Err(SERVER_BAD) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json<T: Serialize>(v: &T) -> String {
        serde_json::to_string(v).unwrap()
    }

    #[test]
    fn start_info_json() {
        let crash = StartInfo {
            reason: StartReason::Crash { report: "crash-1.txt".into(), plugin: "match".into(), signal: "SIGSEGV".into() },
            previous_map: "de_inferno".into(),
            previous_uptime: 600,
            safe_mode: false,
        };
        let text = r#"{"reason":"crash","report":"crash-1.txt","plugin":"match","signal":"SIGSEGV","previous_map":"de_inferno","previous_uptime":600,"safe_mode":false}"#;
        assert_eq!(json(&crash), text);
        assert_eq!(serde_json::from_str::<StartInfo>(text).unwrap(), crash);
        assert_eq!(serde_json::from_str::<StartInfo>(r#"{"reason":"fresh"}"#).unwrap(), StartInfo::default());
        let newer: StartInfo = serde_json::from_str(r#"{"reason":"migrated","from":"x","previous_map":"de_mirage"}"#).unwrap();
        assert_eq!((newer.reason, newer.previous_map.as_str()), (StartReason::Unknown, "de_mirage"), "a newer supervisor's reason is not taken for a fresh start");
        assert_eq!(StartReason::from_name("migrated"), StartReason::Unknown);
        let partial: StartInfo = serde_json::from_str(r#"{"reason":"crash","signal":"SIGSEGV"}"#).unwrap();
        assert_eq!(partial.reason, StartReason::Crash { report: String::new(), plugin: String::new(), signal: "SIGSEGV".into() }, "a missing field reads as empty");
        for (reason, name) in [
            (StartReason::Fresh, "fresh"),
            (StartReason::Planned { why: "x".into() }, "planned"),
            (StartReason::Hang { report: "r".into(), plugin: "p".into() }, "hang"),
            (StartReason::Update { from: "1".into(), to: "2".into() }, "update"),
            (StartReason::Upgrade { package: "csrs".into(), from: "1".into(), to: "2".into() }, "upgrade"),
        ] {
            assert!(json(&reason).starts_with(&format!(r#"{{"reason":"{name}""#)), "{}", json(&reason));
            assert_eq!(reason.name(), name);
            assert_eq!(StartReason::from_name(name).name(), name);
            let info = StartInfo { reason, ..Default::default() };
            assert_eq!(serde_json::from_str::<StartInfo>(&json(&info)).unwrap(), info);
        }
    }

    #[test]
    fn notices_json() {
        let n = Notice { kind: NoticeKind::Update, at: 1_790_000_000, reason: "CS2 update".into(), seconds: 60 };
        assert_eq!(json(&n), r#"{"kind":"update","at":1790000000,"reason":"CS2 update","seconds":60}"#);
        assert_eq!(serde_json::from_str::<Notice>(&json(&n)).unwrap(), n);
        for k in [NoticeKind::Restart, NoticeKind::Update, NoticeKind::Upgrade, NoticeKind::Stop] {
            assert_eq!(json(&k), format!("\"{k}\""));
            assert_eq!(NoticeKind::from(k.as_str()), k);
        }
        let newer: Notice = serde_json::from_str(r#"{"kind":"migrate","seconds":5}"#).unwrap();
        assert_eq!((newer.kind, newer.seconds), (NoticeKind::Unknown, 5), "a newer supervisor's kind still reaches the plugin");
        assert_eq!(json(&NoticeCancelled { reason: "by admin".into() }), r#"{"reason":"by admin"}"#);
    }

    #[test]
    fn when_reads_what_people_type() {
        assert_eq!(json(&When::Free), r#""free""#);
        assert_eq!(When::parse("when_empty"), Some(When::Empty));
        assert_eq!(When::parse(" NOW "), Some(When::Now));
        assert_eq!(When::parse("x"), None);
        assert_eq!(serde_json::from_str::<When>(r#""asap""#).unwrap(), When::Now, "JSON takes the same words");
        for w in [When::Now, When::Empty, When::Free] {
            assert_eq!(When::parse(w.as_str()), Some(w));
            assert_eq!(serde_json::from_str::<When>(&json(&w)).unwrap(), w);
        }
    }

    #[test]
    fn requests_round_trip_with_the_payloads_plugins_send() {
        let r = ServerRequest::Restart { when: When::Free, reason: "map pool".into() };
        assert_eq!(String::from_utf8(r.payload()).unwrap(), r#"{"when":"free","reason":"map pool"}"#);
        let all = [
            ServerRequest::Start,
            ServerRequest::Status,
            r,
            ServerRequest::Hold { id: "live".into(), reason: "a match".into() },
            ServerRequest::Release { id: "live".into() },
            ServerRequest::Publish { kind: "ended".into(), body: serde_json::json!({"score": [16, 9]}) },
        ];
        for r in all {
            assert_eq!(ServerRequest::decode(r.op(), &r.payload()), Ok(r));
        }
    }

    #[test]
    fn bad_requests_are_refused() {
        assert_eq!(ServerRequest::decode(SERVER_RESTART, br#"{"reason":"x"}"#), Err(SERVER_BAD), "no when");
        assert_eq!(ServerRequest::decode(SERVER_RESTART, br#"{"when":"later"}"#), Err(SERVER_BAD));
        assert_eq!(ServerRequest::decode(SERVER_HOLD, br#"{"id":" "}"#), Err(SERVER_BAD));
        assert_eq!(ServerRequest::decode(SERVER_RELEASE, b""), Err(SERVER_BAD));
        assert_eq!(ServerRequest::decode(SERVER_PUBLISH, br#"{"kind":""}"#), Err(SERVER_BAD));
        assert_eq!(ServerRequest::decode(SERVER_PUBLISH, br#"{"kind":"match ended"}"#), Err(SERVER_BAD));
        assert_eq!(ServerRequest::decode(SERVER_START, b"{not json"), Err(SERVER_BAD));
        assert_eq!(ServerRequest::decode(99, b""), Err(SERVER_UNAVAILABLE));
        assert_eq!(ServerRequest::decode(SERVER_RESTART, br#"{"when":"now"}"#).unwrap().capability(), Some(CAP_SERVER));
        assert_eq!(ServerRequest::decode(SERVER_STATUS, b"").unwrap().capability(), None);
    }
}
