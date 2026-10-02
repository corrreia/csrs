//! The core hands plugins what the supervisor sent (start info, restart
//! notices) as csrs-ipc writes it; the SDK has its own copies of those types
//! (plugins don't depend on csrs-ipc). Every shape must read into the SDK's
//! type and write back as the same JSON.

use csrs_ipc::{Notice, StartInfo, StartReason, When};
use serde_json::Value;

fn same_through<T: serde::de::DeserializeOwned + serde::Serialize>(v: &Value) {
    let sdk: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("the SDK can't read {v}: {e}"));
    assert_eq!(&serde_json::to_value(&sdk).unwrap(), v, "the SDK reads it differently");
}

#[test]
fn start_info_of_every_kind() {
    let reasons = [
        StartReason::Fresh,
        StartReason::Planned { why: "CS2 update".into() },
        StartReason::Crash { report: "crash-1.txt".into(), plugin: "match".into(), signal: "SIGSEGV".into() },
        StartReason::Hang { report: "crash-2.txt".into(), plugin: "chaos".into() },
        StartReason::Update { from: "1.41.8.7".into(), to: "1.41.8.8".into() },
        StartReason::Upgrade { package: "csrs".into(), from: "0.1.0+a".into(), to: "0.1.0+b".into() },
    ];
    for reason in reasons {
        let info = StartInfo { reason, previous_map: "de_inferno".into(), previous_uptime: 600, safe_mode: true };
        same_through::<csrs::server::StartInfo>(&serde_json::to_value(&info).unwrap());
    }
}

#[test]
fn notices_and_when() {
    let n = Notice { kind: "update".into(), at: 1_790_000_000, reason: "CS2 update".into(), seconds: 60 };
    same_through::<csrs::server::RestartNotice>(&serde_json::to_value(&n).unwrap());
    for w in [When::Now, When::Empty, When::Free] {
        same_through::<csrs::server::When>(&serde_json::to_value(w).unwrap());
    }
}
