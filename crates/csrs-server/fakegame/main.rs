//! A fake `cs2` for the supervisor's tests: it speaks the link like csrs in
//! the game does, beats the heartbeat page, and obeys console lines:
//!
//! - `quit`              exit 0 (`FAKE_IGNORE_QUIT=1`: ignore it)
//! - `crash <plugin>`    write a csrs crash report naming `<plugin>`, then abort
//! - `hang`              stop running frames
//! - `players <n>`       that many humans
//! - `restart <when>`    ask the supervisor for a restart
//! - `hold <id>` / `release <id>`
//! - `event <kind>`      publish an event
//! - `future`            send a message of a type the supervisor doesn't know
//!
//! `FAKE_NO_CSRS=1`: behave like a game where csrs didn't load.

use std::io::BufRead;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use csrs_ipc::{BeatPage, CheckReport, FromCore, Phase, PluginBrief, PluginState, ToCore, When};
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let map = args.iter().position(|a| a == "+map").and_then(|i| args.get(i + 1)).cloned().unwrap_or_else(|| "de_dust2".into());
    println!("fakegame: starting on {map} (args: {})", args[1..].join(" "));
    println!("[META] Loaded 1 plugin.");
    let csrs = std::env::var("FAKE_NO_CSRS").is_err() && std::env::var(csrs_ipc::ENV_LINK).is_ok();
    let hung = Arc::new(AtomicBool::new(false));
    let humans = Arc::new(AtomicU32::new(0));
    let link: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));
    let send = {
        let link = link.clone();
        move |m: FromCore| {
            if let Some(s) = link.lock().unwrap().as_mut() {
                let _ = csrs_ipc::write_frame(s, &m);
            }
        }
    };

    let beat = if csrs { std::env::var(csrs_ipc::ENV_BEAT).ok().and_then(|p| BeatPage::open(std::path::Path::new(&p)).ok()) } else { None };
    let beat = beat.map(Arc::new);
    if csrs {
        if let Some(b) = &beat {
            let tid = unsafe { libc::syscall(libc::SYS_gettid) } as u32;
            b.beat().set_ids(std::process::id(), tid);
            b.beat().set_phase(Phase::Running);
        }
        let path = std::env::var(csrs_ipc::ENV_LINK).unwrap();
        let s = UnixStream::connect(&path).expect("connect to the supervisor");
        let reader = s.try_clone().unwrap();
        *link.lock().unwrap() = Some(s);
        let tid = unsafe { libc::syscall(libc::SYS_gettid) } as u32;
        send(FromCore::Hello { protocol: csrs_ipc::PROTOCOL, pid: std::process::id(), game_tid: tid, csrs: "0.0.0-fake".into(), abi: csrs_abi::ABI_VERSION, cs2_build: "fake".into() });
        send(FromCore::Plugins { ready: true, plugins: vec![PluginBrief { key: "fake".into(), state: PluginState::Loaded, ..Default::default() }] });
        send(FromCore::State { map: map.clone(), humans: 0, bots: 0 });
        let send2 = send.clone();
        std::thread::spawn(move || {
            let mut r = csrs_ipc::FrameReader::new(reader);
            while let Ok(Some(m)) = r.read::<ToCore>(|w| println!("fakegame: {w}")) {
                match m {
                    ToCore::Welcome { start, quarantined, .. } => {
                        println!("fakegame: welcome, start {:?}, quarantined {:?}", start.reason, quarantined.iter().map(|q| &q.plugin).collect::<Vec<_>>());
                    }
                    ToCore::Notice { notice } => println!("fakegame: NOTICE {} in {}s: {}", notice.kind, notice.seconds, notice.reason),
                    ToCore::Stopping { id, .. } => {
                        println!("fakegame: stopping");
                        send2(FromCore::Reply { id, status: 200, body: json!({"ok": true}) });
                    }
                    ToCore::Api { id, method, path, .. } => send2(FromCore::Reply { id, status: 200, body: json!({"ok": true, "echo": format!("{method} {path}")}) }),
                    ToCore::Check { id, what } => send2(FromCore::Reply { id, status: 200, body: csrs_ipc::event::body(&CheckReport { ok: true, text: format!("{}: fine", what.as_str()) }) }),
                    ToCore::Load { key, .. } => println!("fakegame: load {key}"),
                    other => println!("fakegame: {other:?}"),
                }
            }
        });
    } else {
        println!("fakegame: no csrs");
    }

    // The game thread: frames.
    {
        let (beat, hung) = (beat.clone(), hung.clone());
        std::thread::spawn(move || {
            loop {
                if !hung.load(Ordering::SeqCst)
                    && let Some(b) = &beat
                {
                    b.beat().tick();
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        });
    }

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let mut w = line.split_whitespace();
        match w.next().unwrap_or("") {
            "quit" if std::env::var("FAKE_IGNORE_QUIT").is_err() => {
                println!("fakegame: quitting");
                std::process::exit(0);
            }
            "quit" => println!("fakegame: ignoring quit"),
            "crash" => {
                let plugin = w.next().unwrap_or(csrs_ipc::layout::crash::NO_PLUGIN);
                if let Ok(data) = std::env::var(csrs_ipc::ENV_DATA) {
                    use csrs_ipc::layout::{Instance, crash};
                    let logs = Instance::new(data).logs();
                    let _ = std::fs::create_dir_all(&logs);
                    let report = format!("{}\n\n{}  SIGSEGV (invalid memory access)\n{} {plugin}\n\n{}\n", crash::TITLE, crash::SIGNAL, crash::PLUGIN, crash::BACKTRACE);
                    let _ = std::fs::write(logs.join(crash::file_name(csrs_util::time::unix_secs())), report);
                }
                println!("[csrs] CRASH: SIGSEGV");
                std::process::abort();
            }
            "hang" => {
                println!("fakegame: hanging");
                hung.store(true, Ordering::SeqCst);
            }
            "players" => {
                let n: u32 = w.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                humans.store(n, Ordering::SeqCst);
                send(FromCore::State { map: map.clone(), humans: n, bots: 0 });
            }
            "restart" => {
                let when = When::parse(w.next().unwrap_or("now")).unwrap_or(When::Now);
                send(FromCore::Restart { when, reason: "the fake asked".into(), by: "fake".into() });
            }
            "hold" => send(FromCore::Hold { id: w.next().unwrap_or("x").into(), plugin: "fake".into(), reason: "testing".into() }),
            "release" => send(FromCore::Release { id: w.next().unwrap_or("x").into(), plugin: "fake".into() }),
            "event" => send(FromCore::Event { kind: format!("fake.{}", w.next().unwrap_or("x")), body: json!({"n": 1}) }),
            "future" => {
                if let Some(s) = link.lock().unwrap().as_mut() {
                    let _ = csrs_ipc::write_frame(s, &json!({"type": "from_the_future", "x": 1}));
                }
            }
            "status" => println!("fakegame: status: {} humans", humans.load(Ordering::SeqCst)),
            other => println!("fakegame: unknown command '{other}'"),
        }
    }
}
