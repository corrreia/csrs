//! csrs supervisor: installs, starts, watches, restarts and updates a CS2
//! server running csrs, keeps its console and logs, serves the HTTP API and
//! runs extensions. `csrs server ...` (crates/csrs-cli) is its command line.
//!
//! One thread owns all state ([`supervisor::Sup`]); the game's output, the
//! link to the core, API requests and background jobs send it events.

pub mod api;
pub mod backups;
pub mod builds;
pub mod cli;
pub mod config;
pub mod console;
pub mod crashes;
pub mod events;
pub mod extensions;
pub mod game;
pub mod gamedata;
pub mod home;
pub mod http;
pub mod openapi;
pub mod packages;
pub mod pty;
pub mod steam;
pub mod supervisor;
#[macro_use]
pub mod util;

use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex, mpsc::channel};

use home::Home;
use supervisor::{Ev, Shared, Sup};

/// Takes the home's lock (one supervisor per home). The file stays open for the process's life.
fn lock(home: &Home) -> Result<std::fs::File, String> {
    use std::os::fd::AsRawFd;
    let path = home.pid_file();
    let f = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let pid = std::fs::read_to_string(&path).unwrap_or_default();
        return Err(format!("a supervisor is already running for {} (pid {})", home.root.display(), pid.trim()));
    }
    unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    let _ = f.set_len(0);
    let _ = std::fs::write(&path, format!("{}\n", std::process::id()));
    Ok(f)
}

/// The bundle's supervisor: a csrs package carries the `csrs` binary it was
/// built with, and the supervisor runs that one (systemd only launches it).
pub fn bundle_binary(home: &Home) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let b = home.csrs_current().join("csrs");
    let m = std::fs::metadata(&b).ok()?;
    (m.is_file() && m.permissions().mode() & 0o111 != 0).then(|| std::fs::canonicalize(&b).unwrap_or(b))
}

/// Runs the package's supervisor instead of this binary, if they differ.
fn trampoline(home: &Home) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    if std::env::var_os("CSRS_TRAMPOLINED").is_some() {
        unsafe { std::env::remove_var("CSRS_TRAMPOLINED") };
        return Ok(());
    }
    if std::env::var_os("CSRS_NO_BUNDLE").is_some() {
        return Ok(());
    }
    let Some(b) = bundle_binary(home) else { return Ok(()) };
    if std::fs::canonicalize("/proc/self/exe").ok().as_deref() == Some(b.as_path()) {
        return Ok(());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    eprintln!("csrs: running the csrs package's supervisor ({})", b.display());
    let err = std::process::Command::new(&b).args(&args).env("CSRS_TRAMPOLINED", "1").exec();
    Err(format!("exec {}: {err}", b.display()))
}

fn bind_unix(path: &std::path::Path) -> Result<UnixListener, String> {
    let _ = std::fs::remove_file(path);
    let l = UnixListener::bind(path).map_err(|e| format!("{}: {e}", path.display()))?;
    home::set_mode(path, 0o600);
    Ok(l)
}

/// `csrs server run`: the supervisor, in the foreground.
pub fn run(home: Home) -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0 && std::env::var("CSRS_ALLOW_ROOT").is_err() {
        return Err("refusing to run as root: run the supervisor (and so the game) as an ordinary user (`csrs server systemd` writes a unit with User=)".into());
    }
    let problems = home.cfg.problems();
    if !problems.is_empty() {
        return Err(format!("{} has problems:\n  {}", home.config_file.display(), problems.join("\n  ")));
    }
    home.make_dirs().map_err(|e| e.to_string())?;
    trampoline(&home)?;
    for s in [home.control_socket(), home.link_socket()] {
        // sockaddr_un holds 108 bytes.
        if s.as_os_str().len() > 100 {
            return Err(format!("{} is too long for a Unix socket (100 characters at most): set [paths] run to a shorter folder", s.display()));
        }
    }
    let _lock = lock(&home)?;
    util::log_init(&home.logs());
    util::prune_dated(&home.logs(), "console-", ".log", home.cfg.logs.keep_days);
    util::prune_dated(&home.logs(), "supervisor-", ".log", home.cfg.logs.keep_days);

    let admin_token = home.secret(&home.cfg.api.token).unwrap_or_default();
    if !home.cfg.api.token.is_empty() && admin_token.is_empty() {
        warn!("[api] token names '{}' but secrets/{} doesn't exist or is empty: no admin token", home.cfg.api.token, home.cfg.api.token);
    }
    let (tx, rx) = channel();
    let sh = Arc::new(Shared {
        console: console::Console::new(home.logs()),
        events: events::Events::open(home.events_dir(), home.name(), home.cfg.logs.events_keep_days),
        tx: Mutex::new(tx.clone()),
        tokens: Mutex::new(Vec::new()),
        admin_token: admin_token.clone(),
        openapi_core: Mutex::new(None),
        home: home.clone(),
    });

    // The control socket: `csrs server ...` (trusted: only this user can open it).
    let control = bind_unix(&home.control_socket())?;
    let shc = sh.clone();
    std::thread::Builder::new()
        .name("control".into())
        .spawn(move || {
            for s in control.incoming().flatten() {
                let sh = shc.clone();
                std::thread::spawn(move || http::serve(s, false, |req| match req {
                    Some(r) => api::route(&sh, r, http::Caller::admin("console")),
                    None => http::err(400, "bad request"),
                }));
            }
        })
        .map_err(|e| e.to_string())?;

    // The HTTP API.
    let bind = home.cfg.api.bind.clone();
    if !bind.is_empty() {
        match http::check_bind(&bind, &admin_token).and_then(|_| std::net::TcpListener::bind(&bind).map_err(|e| format!("can't listen on {bind}: {e}"))) {
            Ok(l) => {
                info!("HTTP API on http://{bind}/api ({})", if admin_token.is_empty() { "no token: this machine only, no browsers" } else { "requests need a token" });
                let sha = sh.clone();
                let cors = !admin_token.is_empty();
                std::thread::Builder::new()
                    .name("api".into())
                    .spawn(move || {
                        for s in l.incoming().flatten() {
                            let sh = sha.clone();
                            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                            std::thread::spawn(move || http::serve(s, cors, |req| match req {
                                Some(r) => match api::caller(&sh, &r) {
                                    Ok(who) => api::route(&sh, r, who),
                                    Err(reply) => reply,
                                },
                                None => http::err(400, "bad request"),
                            }));
                        }
                    })
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => error!("HTTP API not started: {e}"),
        }
    }

    // The link: the core in the game connects here.
    let link = bind_unix(&home.link_socket())?;
    std::thread::Builder::new()
        .name("link-accept".into())
        .spawn(move || {
            for s in link.incoming().flatten() {
                if tx.send(Ev::LinkUp(s)).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;

    // In a container panel (Pterodactyl): the game's console on stdout, commands from stdin.
    if std::env::var_os("CSRS_CONSOLE_STDIO").is_some() {
        let shc = sh.clone();
        std::thread::Builder::new()
            .name("stdio-out".into())
            .spawn(move || {
                let mut next = shc.console.next();
                loop {
                    for (n, l) in shc.console.since(next, std::time::Duration::from_secs(1)) {
                        println!("{l}");
                        next = n + 1;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let shc = sh.clone();
        std::thread::Builder::new()
            .name("stdio-in".into())
            .spawn(move || {
                use std::io::BufRead;
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    if !line.trim().is_empty() {
                        shc.ask(supervisor::Req::Console { lines: vec![line], by: "stdin".into() }, std::time::Duration::from_secs(5));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }
    let mut sup = Sup::new(sh.clone(), rx);
    // `csrs server reload`: a previous supervisor process handed the game over.
    if let Some(path) = std::env::var_os("CSRS_HANDOFF") {
        unsafe { std::env::remove_var("CSRS_HANDOFF") };
        if let Err(e) = sup.adopt(std::path::Path::new(&path)) {
            error!("couldn't take over the running game: {e}");
        }
    }
    sup.run();
    let _ = std::fs::remove_file(home.control_socket());
    let _ = std::fs::remove_file(home.link_socket());
    Ok(())
}
