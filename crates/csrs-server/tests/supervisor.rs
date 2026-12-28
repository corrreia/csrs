//! The supervisor against a fake game (fakegame/main.rs): start, link,
//! console, crashes, quarantine, hangs, holds, planned restarts, stop/start,
//! events, shutdown. No CS2 needed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use csrs_ipc::layout::package;
use csrs_server::home::Home;
use csrs_server::http::{unix_request, unix_stream};
use serde_json::{Value, json};

fn setup() -> Home {
    let root = std::env::temp_dir().join(format!("csrs-sup-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    csrs_server::home::init(&root, None, None).unwrap();
    std::fs::write(
        root.join("csrs.toml"),
        r#"
[api]
bind = ""
[watchdog]
startup = "5s"
hang = "2s"
stop_grace = "3s"
backoff = ["500ms"]
hang_dump = "signal"
[plugins]
watch = false
build_before_start = false
[updates.cs2]
check_every = ""
[gamedata]
feed = ""
[backups]
enabled = false
"#,
    )
    .unwrap();
    let home = Home::load(&root).unwrap();
    // A fake CS2 install.
    let bin = home.game().join("bin/linuxsteamrt64");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_csrs-fakegame"), bin.join("cs2")).unwrap();
    std::fs::create_dir_all(home.csgo().join(package::METAMOD).join("bin")).unwrap();
    std::fs::write(home.csgo().join("gameinfo.gi"), "\"GameInfo\"\n{\n\tSearchPaths\n\t{\n\t\tGame\tcsgo\n\t}\n}\n").unwrap();
    std::fs::write(home.csgo().join("steam.inf"), "PatchVersion=1.0.0.0\n").unwrap();
    // A fake csrs package.
    let pkg = root.join("pkg");
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(package::library(&pkg), "");
    write(package::gamedata(&pkg), "{}");
    write(pkg.join(package::METAMOD_VDF), "x");
    write(pkg.join(package::VERSION), "0.0.1");
    // A bundled supervisor, which CSRS_NO_BUNDLE (set in `lifecycle`) keeps from running.
    let bundled = pkg.join(package::SUPERVISOR);
    write(bundled.clone(), "#!/bin/sh\necho 'the package supervisor ran: CSRS_NO_BUNDLE was not honoured' >&2\nexit 1\n");
    std::fs::set_permissions(&bundled, <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755)).unwrap();
    csrs_server::packages::install_csrs(&home, &pkg).unwrap();
    home
}

fn get(sock: &Path, path: &str) -> Value {
    unix_request(sock, "GET", path, None).map(|(_, v)| v).unwrap_or(Value::Null)
}

fn post(sock: &Path, path: &str, body: Value) -> (u16, Value) {
    unix_request(sock, "POST", path, Some(&body)).unwrap()
}

fn exec(sock: &Path, line: &str) -> Vec<String> {
    let (_, v) = post(sock, "/api/supervisor/exec", json!({"lines": [line], "wait": 0.5}));
    v["output"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// Waits for the status to satisfy `f`.
fn wait(sock: &Path, what: &str, secs: u64, f: impl Fn(&Value) -> bool) -> Value {
    let t = Instant::now();
    loop {
        let v = get(sock, "/api/supervisor");
        if f(&v) {
            return v;
        }
        if t.elapsed() > Duration::from_secs(secs) {
            panic!("timed out waiting for: {what}\nlast status: {}", serde_json::to_string_pretty(&v).unwrap());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The status satisfies `f` every time it is looked at for `ms`.
fn stays(sock: &Path, what: &str, ms: u64, f: impl Fn(&Value) -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        let v = get(sock, "/api/supervisor");
        assert!(f(&v), "{what}\nstatus: {}", serde_json::to_string_pretty(&v).unwrap());
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn running(v: &Value) -> bool {
    v["state"] == "running" && v["linked"] == true
}

#[test]
fn lifecycle() {
    // The only test in this process, and no thread runs yet: nothing reads
    // the environment meanwhile. Without it the supervisor would exec the
    // package's (fake) supervisor in place of this test.
    unsafe { std::env::set_var(csrs_server::bundle::ENV_NO_BUNDLE, "1") };
    let home = setup();
    let sock: PathBuf = home.control_socket();
    let h2 = home.clone();
    let sup = std::thread::spawn(move || csrs_server::run(h2));

    // Starts and links.
    let v = wait(&sock, "running", 15, running);
    let pid1 = v["pid"].as_i64().unwrap();
    assert_eq!(v["map"], "de_dust2");
    assert_eq!(v["start"]["reason"], "fresh");
    let gi = std::fs::read_to_string(home.csgo().join("gameinfo.gi")).unwrap();
    assert!(gi.contains(&csrs_server::game::metamod_line()), "the Metamod line was added: {gi}");
    assert!(std::fs::read_link(home.game().join(package::CORE_IN_GAME)).is_ok(), "the package is linked into the game");

    // The console.
    let out = exec(&sock, "status");
    assert!(out.iter().any(|l| l.contains("fakegame: status: 0 humans")), "{out:?}");

    // The core's routes go over the link.
    let v = get(&sock, "/api/plugins");
    assert_eq!(v["echo"], "GET /api/plugins", "{v}");
    // One API description, with the supervisor's routes in it.
    let spec = get(&sock, "/api/openapi.json");
    assert!(spec["paths"]["/api/supervisor/restart"]["post"].is_object(), "{spec}");
    // Every read route it describes answers (the live streams aside).
    for (path, ops) in spec["paths"].as_object().unwrap() {
        let Some(op) = ops.get("get") else { continue };
        let ours = op["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == "Supervisor" || t == "Events"));
        if !ours || op["responses"]["200"]["content"]["text/event-stream"].is_object() {
            continue;
        }
        let (status, _) = unix_request(&sock, "GET", path, None).unwrap();
        assert!(status != 404 && status != 405, "documented {path} answers {status}");
    }

    // Events from the core reach the event log and the stream.
    let last = get(&sock, "/api/events/last")["seq"].as_u64().unwrap();
    let s2 = sock.clone();
    let stream = std::thread::spawn(move || {
        let mut got = Vec::new();
        let _ = unix_stream(&s2, &format!("/api/events?since={last}&types=fake.*"), |kind, _| {
            got.push(kind.to_string());
            false
        });
        got
    });
    // A message only a newer core sends doesn't cut the link.
    exec(&sock, "future");
    // The stream starts after `last`, so it gets the event whenever it connects.
    exec(&sock, "event hello");
    assert_eq!(stream.join().unwrap(), vec!["fake.hello"]);
    assert_eq!(get(&sock, "/api/supervisor")["linked"], true);

    // A crash: restarted, with the reason, the plugin named.
    exec(&sock, "crash match");
    let v = wait(&sock, "restarted after a crash", 15, |v| running(v) && v["pid"].as_i64() != Some(pid1));
    assert_eq!(v["start"]["reason"], "crash");
    assert_eq!(v["start"]["plugin"], "match");
    let c = get(&sock, "/api/supervisor/crashes");
    assert_eq!(c["crashes"].as_array().unwrap().len(), 1);
    assert!(c["quarantined"].as_array().unwrap().is_empty());

    // The same plugin again: quarantined.
    let pid2 = v["pid"].as_i64().unwrap();
    exec(&sock, "crash match");
    let v = wait(&sock, "restarted after the second crash", 15, |v| running(v) && v["pid"].as_i64() != Some(pid2));
    assert_eq!(v["quarantined"][0]["plugin"], "match", "{v}");
    let ev = get(&sock, "/api/events/recent?n=50&types=plugin.quarantined");
    assert_eq!(ev["events"].as_array().unwrap().len(), 1);
    assert_eq!(get(&sock, "/api/supervisor/crashes")["crashes"].as_array().unwrap().len(), 2, "still in the history");
    assert_eq!(v["last_crash"]["settled"], true, "{v}");
    let (s, _) = post(&sock, "/api/supervisor/quarantine/release", json!({"plugin": "match"}));
    assert_eq!(s, 200);

    // A hang: no frames for `hang`, the stuck thread gets SIGABRT, restarted.
    let pid3 = v["pid"].as_i64().unwrap();
    exec(&sock, "hang");
    let v = wait(&sock, "restarted after a hang", 20, |v| running(v) && v["pid"].as_i64() != Some(pid3));
    assert_eq!(v["start"]["reason"], "hang");

    // A planned restart waits for holds (when = free).
    let pid4 = v["pid"].as_i64().unwrap();
    exec(&sock, "players 2");
    exec(&sock, "hold live");
    wait(&sock, "the hold", 5, |v| v["holds"].as_array().is_some_and(|h| h.len() == 1));
    let (s, _) = post(&sock, "/api/supervisor/restart", json!({"when": "free", "reason": "test"}));
    assert_eq!(s, 200);
    stays(&sock, "held: not restarted yet", 1500, |v| v["pid"].as_i64() == Some(pid4) && v["planned"]["when"] == "free");
    exec(&sock, "release live");
    let v = wait(&sock, "restarted once released", 15, |v| running(v) && v["pid"].as_i64() != Some(pid4));
    assert_eq!(v["start"]["reason"], "planned");

    // when = empty waits for the players to leave.
    let pid5 = v["pid"].as_i64().unwrap();
    exec(&sock, "players 3");
    wait(&sock, "the players", 5, |v| v["humans"] == 3);
    post(&sock, "/api/supervisor/restart", json!({"when": "empty"}));
    stays(&sock, "not before empty", 1500, |v| v["pid"].as_i64() == Some(pid5) && v["planned"]["when"] == "empty");
    exec(&sock, "players 0");
    let v = wait(&sock, "restarted once empty", 15, |v| running(v) && v["pid"].as_i64() != Some(pid5));

    // A plugin asks for a restart itself.
    let pid6 = v["pid"].as_i64().unwrap();
    exec(&sock, "restart now");
    let v = wait(&sock, "restarted on the plugin's request", 15, |v| running(v) && v["pid"].as_i64() != Some(pid6));

    // Stop and start.
    let (s, _) = post(&sock, "/api/supervisor/stop", json!({"reason": "test"}));
    assert_eq!(s, 200);
    wait(&sock, "stopped", 10, |v| v["state"] == "stopped");

    // A new supervisor (after a reboot, say) leaves the stopped server stopped.
    unsafe { libc::raise(libc::SIGTERM) };
    sup.join().unwrap().unwrap();
    let h3 = home.clone();
    let sup = std::thread::spawn(move || csrs_server::run(h3));
    wait(&sock, "the new supervisor, the server stopped", 10, |v| v["state"] == "stopped");
    stays(&sock, "still stopped", 1000, |v| v["state"] == "stopped");
    post(&sock, "/api/supervisor/start", json!({}));
    let v2 = wait(&sock, "started again", 15, running);
    assert_ne!(v2["pid"], v["pid"]);

    // The console log has everything (in more than one file if the day changed meanwhile).
    let mut log = String::new();
    for f in std::fs::read_dir(home.logs()).unwrap().flatten() {
        if f.file_name().to_string_lossy().starts_with(csrs_server::util::CONSOLE_LOG.prefix) {
            log += &std::fs::read_to_string(f.path()).unwrap();
        }
    }
    assert!(log.contains("fakegame: starting on de_dust2") && log.contains("> status"), "{log}");

    // Shutdown: SIGTERM stops the game, then the supervisor.
    unsafe { libc::raise(libc::SIGTERM) };
    sup.join().unwrap().unwrap();
    assert!(!sock.exists());
    std::fs::remove_dir_all(&home.root).ok();
}
