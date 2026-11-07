//! `csrs server ...`: the supervisor's command line. Most commands talk to the
//! running supervisor over its control socket (`run/<name>.ctl`); `init`,
//! `install`, `run`, `systemd`, `config` and `check` work without one.

use std::io::BufRead;
use std::path::Path;

use csrs_ipc::PluginState;
use csrs_ipc::api as path;
use csrs_ipc::event::Event;
use csrs_ipc::status::{Crashes, Extensions, PluginBuilds, Status};
use serde_json::{Value, json};

use crate::home::{self, Home};
use crate::http::{unix_request, unix_stream};

pub const USAGE: &str = "csrs server: run a CS2 server with csrs (the supervisor)

usage: csrs server [--home <dir>] [--instance <name>] <command>

  --home: the server home (default ~/csrs, or $CSRS_HOME)
  --instance (-i): which server of the home (default: [server] name; or $CSRS_INSTANCE)

setting up
  init [--game <CS2 install>] [--import <old addons/csrs>]
                          make a server home (default ~/csrs, or $CSRS_HOME)
  install [--package <dir|.tar.gz>] [--validate] [--rust] [--no-game] [--force]
                          SteamCMD, CS2, Metamod, MultiAddonManager and csrs
                          (--force: even while the supervisor runs)
  systemd [--user <name>] print a systemd unit that runs the supervisor
  config                  every setting in effect, and where it comes from
  instances               the servers of this home and their state
  instance add <name> [--port <n>] [--api <addr:port>]
                          another server from the same CS2 install ([instances.<name>])
  check                   validate csrs.toml, the files, versions and gamedata

running
  run                     the supervisor, in the foreground (systemd runs this)
  status [--json]         state, versions, players, holds, crashes
  start | stop [reason]
  reload                  restart the supervisor itself (e.g. a new csrs binary); the game keeps running
  restart [--when now|empty|free] [--in 5m] [reason]
  cancel                  call off a planned restart or update
  console                 the game's console (type commands; Ctrl-D leaves)
  exec <line>... [--wait <s>] [--until <text>]
                          run console lines and print what they printed (for --wait
                          seconds, or until a line with <text> appears)
  logs [-f] [-n N] [--supervisor]
  events [-f] [-n N] [--types a.*,b]

changes
  update [--check]        update CS2 now (or only check)
  upgrade --from <dir|.tar.gz> [--when now|empty|free]
                          install a csrs package; the server restarts with it
                          (when: default from [updates.csrs] policy)
  rollback                back to the previous csrs version
  plugins [build <name>]  plugin builds
  backup                  back up stores, configs and permissions now

problems
  crashes [clear]         the crash history and quarantined plugins (clear: forget it;
                          the next start is a normal one, not safe mode or vanilla)
  quarantine release <plugin>
  hold <id> <reason> | release <id>
  extensions              managed extensions and their state";

/// Command-line arguments: `--name value` for the names in `with_values`,
/// other `--name` / `-x` as flags, the rest positional; after `--`, `rest`.
pub struct Args {
    pub positional: Vec<String>,
    pub flags: Vec<String>,
    pub values: Vec<(String, String)>,
    pub rest: Vec<String>,
}

impl Args {
    pub fn parse(args: &[String], with_values: &[&str]) -> Args {
        let mut a = Args { positional: Vec::new(), flags: Vec::new(), values: Vec::new(), rest: Vec::new() };
        let mut it = args.iter();
        while let Some(x) = it.next() {
            if x == "--" {
                a.rest = it.by_ref().cloned().collect();
            } else if let Some(name) = x.strip_prefix("--").or_else(|| x.strip_prefix('-').filter(|n| n.len() == 1)) {
                if with_values.contains(&name) {
                    a.values.push((name.to_string(), it.next().cloned().unwrap_or_default()));
                } else {
                    a.flags.push(name.to_string());
                }
            } else {
                a.positional.push(x.clone());
            }
        }
        a
    }
    pub fn flag(&self, n: &str) -> bool {
        self.flags.iter().any(|f| f == n)
    }
    pub fn value(&self, n: &str) -> Option<&str> {
        self.values.iter().rev().find(|(k, _)| k == n).map(|(_, v)| v.as_str())
    }
}

fn load(root: &Path, instance: Option<&str>) -> Result<Home, String> {
    if !root.join("csrs.toml").exists() && !root.join("instances").exists() {
        return Err(format!("no server home at {} (csrs server init, or --home <dir>)", root.display()));
    }
    Home::load_instance(root, instance)
}

fn call(home: &Home, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let (status, v) = unix_request(&home.control_socket(), method, path, body.as_ref())?;
    if !(200..300).contains(&status) {
        return Err(v.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("HTTP {status}: {v}")));
    }
    Ok(v)
}

/// A `GET` answer, read as the type the supervisor writes it from.
fn call_as<T: serde::de::DeserializeOwned>(home: &Home, path: &str) -> Result<T, String> {
    serde_json::from_value(call(home, "GET", path, None)?).map_err(|e| format!("the supervisor's answer to {path} can't be read: {e}"))
}

fn say(v: &Value) {
    match v.get("message").and_then(Value::as_str) {
        Some(m) => println!("{m}"),
        None => println!("{}", serde_json::to_string_pretty(v).unwrap_or_default()),
    }
}

pub fn main(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let mut home_dir: Option<String> = None;
    if let Some(i) = args.iter().position(|a| a == "--home") {
        args.remove(i);
        if i < args.len() {
            home_dir = Some(args.remove(i));
        }
    }
    let mut instance: Option<String> = std::env::var(csrs_ipc::ENV_INSTANCE).ok().filter(|s| !s.is_empty());
    if let Some(i) = args.iter().position(|a| a == "--instance" || a == "-i") {
        args.remove(i);
        if i < args.len() {
            instance = Some(args.remove(i));
        }
    }
    let inst = instance.as_deref();
    let root = home::locate(home_dir.as_deref());
    let Some(cmd) = args.first().cloned() else {
        println!("{USAGE}");
        return Ok(());
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        "init" => {
            let a = Args::parse(rest, &["game", "import"]);
            let out = home::init(&root, a.value("game").map(Path::new), a.value("import").map(Path::new))?;
            print!("{out}");
            println!("next: csrs server --home {} install [--package <csrs package>]", root.display());
            Ok(())
        }
        "install" => install(&root, inst, rest),
        "run" => crate::run(load(&root, inst)?),
        "systemd" => {
            let a = Args::parse(rest, &["user"]);
            let home = load(&root, inst)?;
            let user = a.value("user").map(str::to_string).unwrap_or_else(|| std::env::var("USER").unwrap_or_else(|_| "cs2".into()));
            print!("{}", systemd_unit(&home, &user));
            eprintln!("\n# as root: save it as /etc/systemd/system/csrs-{}.service, then\n#   systemctl daemon-reload && systemctl enable --now csrs-{}", home.name(), home.name());
            Ok(())
        }
        "config" => {
            let home = load(&root, inst)?;
            print!("{}", crate::config::explain(&home.cfg, &home.config_file));
            Ok(())
        }
        "check" => check(&root, inst),
        "instances" => {
            let home = load(&root, inst)?;
            for name in home.cfg.instance_names() {
                let h = Home::load_instance(&root, Some(&name))?;
                let state = match unix_request(&h.control_socket(), "GET", path::STATUS, None).map(|(_, v)| serde_json::from_value::<Status>(v)) {
                    Ok(Ok(st)) => format!("{} ({})", st.detail, st.game.map_or("-".into(), |g| g.map)),
                    Ok(Err(e)) => format!("the supervisor's status can't be read: {e}"),
                    Err(_) => "supervisor not running".into(),
                };
                println!("{name:<12} port {:<6} {}  {state}", h.cfg.server.port, h.instance.display());
            }
            Ok(())
        }
        "instance" => match rest.first().map(String::as_str) {
            Some("add") => {
                let a = Args::parse(&rest[1..], &["port", "api"]);
                let name = a.positional.first().ok_or("instance add <name> [--port <n>] [--api <addr:port>]")?;
                instance_add(&root, name, a.value("port"), a.value("api"))
            }
            _ => Err("instance add <name> [--port <n>] [--api <addr:port>]".into()),
        },
        "status" => {
            let a = Args::parse(rest, &[]);
            let home = load(&root, inst)?;
            let v = call(&home, "GET", path::STATUS, None)?;
            if a.flag("json") {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                let st: Status = serde_json::from_value(v).map_err(|e| format!("the supervisor's status can't be read: {e}"))?;
                print!("{}", status_text(&st));
            }
            Ok(())
        }
        "start" => say_call(&root, inst, "POST", path::START, json!({})),
        "stop" => say_call(&root, inst, "POST", path::STOP, json!({"reason": rest.join(" ")})),
        "cancel" => say_call(&root, inst, "POST", path::CANCEL, json!({})),
        "restart" => {
            let a = Args::parse(rest, &["when", "in"]);
            say_call(&root, inst, "POST", path::RESTART, json!({"when": a.value("when").unwrap_or("now"), "in": a.value("in").unwrap_or(""), "reason": a.positional.join(" ")}))
        }
        "update" => {
            let a = Args::parse(rest, &[]);
            say_call(&root, inst, "POST", path::UPDATE, json!({"check": a.flag("check")}))
        }
        "upgrade" => {
            let a = Args::parse(rest, &["from", "when"]);
            let from = a.value("from").ok_or("upgrade needs --from <package folder or .tar.gz>")?;
            let from = std::fs::canonicalize(from).map_err(|e| format!("{from}: {e}"))?;
            say_call(&root, inst, "POST", path::UPGRADE, json!({"from": from.display().to_string(), "when": a.value("when").unwrap_or("")}))
        }
        "rollback" => say_call(&root, inst, "POST", path::ROLLBACK, json!({})),
        "backup" => say_call(&root, inst, "POST", path::BACKUP, json!({})),
        "reload" => say_call(&root, inst, "POST", path::RELOAD, json!({})),
        "hold" => {
            let id = rest.first().ok_or("hold <id> <reason>")?;
            say_call(&root, inst, "POST", path::HOLD, json!({"id": id, "reason": rest[1..].join(" ")}))
        }
        "release" => say_call(&root, inst, "POST", path::RELEASE, json!({"id": rest.first().ok_or("release <id>")?})),
        "quarantine" => match rest.first().map(String::as_str) {
            Some("release") => say_call(&root, inst, "POST", path::QUARANTINE_RELEASE, json!({"plugin": rest.get(1).ok_or("quarantine release <plugin>")?})),
            _ => {
                let v: Crashes = call_as(&load(&root, inst)?, path::CRASHES)?;
                print_list(&v.quarantined, |q| format!("{}  since {}  ({}; report {})", q.plugin, crate::util::timestamp(q.since), q.reason, q.report), "no quarantined plugins");
                Ok(())
            }
        },
        "crashes" if rest.first().map(String::as_str) == Some("clear") => say_call(&root, inst, "POST", path::CRASHES_CLEAR, json!({})),
        "crashes" => {
            let v: Crashes = call_as(&load(&root, inst)?, path::CRASHES)?;
            print_list(&v.crashes, |c| {
                let plugin = if c.plugin.is_empty() { String::new() } else { format!(", plugin '{}'", c.plugin) };
                format!("{}  {} {}{plugin}, after {}  {}", crate::util::timestamp(c.time), c.kind.as_str(), c.signal, csrs_util::duration::compact(std::time::Duration::from_secs(c.uptime)), c.report)
            }, "no crashes recorded");
            print_list(&v.quarantined, |q| format!("quarantined: {} ({})", q.plugin, q.reason), "");
            if v.safe_mode {
                println!("the next start is in SAFE MODE (no plugins)");
            }
            if v.vanilla {
                println!("the next start is VANILLA CS2 (no csrs)");
            }
            Ok(())
        }
        "extensions" => {
            let v: Extensions = call_as(&load(&root, inst)?, path::EXTENSIONS)?;
            print_list(&v.extensions, |e| {
                let state = if e.running {
                    format!("running (pid {}, up {})", e.pid.unwrap_or_default(), csrs_util::duration::compact(std::time::Duration::from_secs(e.uptime.unwrap_or_default())))
                } else {
                    format!("NOT running: {}", if e.error.is_empty() { &e.last_exit } else { &e.error })
                };
                format!("{}  {state}  restarts {}", e.name, e.restarts)
            }, "no extensions configured ([extensions.<name>] in csrs.toml)");
            Ok(())
        }
        "plugins" => {
            let home = load(&root, inst)?;
            if rest.first().map(String::as_str) == Some("build") {
                return say_call(&root, inst, "POST", path::PLUGIN_BUILD, json!({"key": rest.get(1).ok_or("plugins build <name>")?}));
            }
            let v: PluginBuilds = call_as(&home, path::PLUGIN_BUILDS)?;
            print_list(&v.plugins, |p| {
                let err = p.error.as_deref().map(|e| format!("\n    {}", e.lines().take(6).collect::<Vec<_>>().join("\n    "))).unwrap_or_default();
                // The build, then what the game made of it (a good build can still fail to load).
                let game = match (p.game, p.game_reason.as_deref().unwrap_or("")) {
                    (Some(g), "") => format!(", {}", g.as_str()),
                    (Some(g), why) => format!(", {}: {why}", g.as_str()),
                    (None, _) => String::new(),
                };
                format!("{}  build {}{game}{err}", p.key, p.state.as_str())
            }, "no plugins in plugins/");
            Ok(())
        }
        "exec" => {
            let a = Args::parse(rest, &["wait", "until"]);
            if a.positional.is_empty() {
                return Err("exec <console line>...".into());
            }
            let wait: f64 = a.value("wait").and_then(|w| w.parse().ok()).unwrap_or(path::DEFAULT_EXEC_WAIT.as_secs_f64());
            let v = call(&load(&root, inst)?, "POST", path::EXEC, Some(json!({"lines": a.positional, "wait": wait, "until": a.value("until")})))?;
            for l in v["output"].as_array().into_iter().flatten() {
                println!("{}", l.as_str().unwrap_or(""));
            }
            Ok(())
        }
        "logs" => {
            let a = Args::parse(rest, &["n"]);
            let home = load(&root, inst)?;
            let n: usize = a.value("n").and_then(|n| n.parse().ok()).unwrap_or(100);
            if a.flag("supervisor") {
                let f = crate::util::SUPERVISOR_LOG.today(&home.logs());
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                let lines: Vec<&str> = text.lines().collect();
                for l in &lines[lines.len().saturating_sub(n)..] {
                    println!("{l}");
                }
                return Ok(());
            }
            let v = call(&home, "GET", &format!("{}?n={n}", path::LOGS), None)?;
            for l in v["lines"].as_array().into_iter().flatten() {
                println!("{}", l.as_str().unwrap_or(""));
            }
            if a.flag("f") || a.flag("follow") {
                unix_stream(&home.control_socket(), path::CONSOLE, |_, d| {
                    println!("{d}");
                    true
                })?;
            }
            Ok(())
        }
        "events" => {
            let a = Args::parse(rest, &["n", "types"]);
            let home = load(&root, inst)?;
            let types = a.value("types").unwrap_or("");
            let n: usize = a.value("n").and_then(|n| n.parse().ok()).unwrap_or(30);
            let v = call(&home, "GET", &format!("{}?n={n}&types={}", path::EVENTS_RECENT, csrs_ipc::url::encode(types)), None)?;
            let recent: Vec<Event> = serde_json::from_value(v["events"].clone()).map_err(|e| format!("events: {e}"))?;
            for e in &recent {
                println!("{}", event_line(e));
            }
            if a.flag("f") || a.flag("follow") {
                unix_stream(&home.control_socket(), &format!("{}?types={}", path::EVENTS, csrs_ipc::url::encode(types)), |_, d| {
                    if let Ok(e) = serde_json::from_str::<Event>(d) {
                        println!("{}", event_line(&e));
                    }
                    true
                })?;
            }
            Ok(())
        }
        "console" => console(&load(&root, inst)?),
        other => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    }
}

fn say_call(root: &Path, inst: Option<&str>, method: &str, path: &str, body: Value) -> Result<(), String> {
    let v = call(&load(root, inst)?, method, path, Some(body))?;
    say(&v);
    Ok(())
}

fn print_list<T>(items: &[T], f: impl Fn(&T) -> String, empty: &str) {
    for x in items {
        println!("{}", f(x));
    }
    if items.is_empty() && !empty.is_empty() {
        println!("{empty}");
    }
}

fn event_line(e: &Event) -> String {
    format!("{}  #{:<5} {:<24} {}", crate::util::timestamp(e.time / 1000), e.seq, e.kind, e.body)
}

pub fn status_text(st: &Status) -> String {
    let mut out = format!("{}: {}\n", st.instance, st.detail);
    if let Some(g) = &st.game {
        out += &format!("  map {}, {} player(s), {} bot(s)", g.map, g.humans, g.bots);
        if let Some(ms) = g.frame_ms {
            out += &format!(", {ms:.1} ms/frame");
        }
        out += &format!(", phase {}\n", g.phase);
    }
    let ver = &st.versions;
    let or_dash = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
    out += &format!(
        "  csrs {}{}, CS2 {} (build {}), Metamod {}, MultiAddonManager {}\n",
        or_dash(&ver.csrs),
        ver.csrs_previous.as_ref().map(|p| format!(" (previous {p})")).unwrap_or_default(),
        or_dash(&ver.cs2),
        or_dash(&ver.cs2_build),
        or_dash(&ver.metamod),
        or_dash(&ver.multiaddonmanager)
    );
    if st.game.as_ref().is_some_and(|g| g.safe_mode) {
        out += "  SAFE MODE: no plugins (after repeated crashes)\n";
    }
    if st.game.as_ref().is_some_and(|g| g.vanilla) {
        out += "  VANILLA: CS2 without csrs (after repeated crashes)\n";
    }
    if let Some(p) = &st.planned {
        out += &format!("  planned: {} ({}) {}, asked by {}\n", p.kind, p.when.as_str(), p.reason, p.by);
    }
    if let Some(u) = &st.update_available {
        out += &format!("  CS2 update available: {u}\n");
    }
    for h in &st.holds {
        out += &format!("  hold: {} by {}: {}\n", h.id, h.by, h.reason);
    }
    if let Some(g) = &st.game {
        let loaded = g.plugins.iter().filter(|p| p.state == PluginState::Loaded).count();
        out += &format!("  plugins: {loaded} loaded");
        let other: Vec<String> = g.plugins.iter().filter(|p| p.state != PluginState::Loaded).map(|p| format!("{} ({})", p.key, p.state.as_str())).collect();
        if !other.is_empty() {
            out += &format!(", not: {}", other.join(", "));
        }
        out.push('\n');
    }
    for q in &st.quarantined {
        out += &format!("  QUARANTINED: {} ({})\n", q.plugin, q.reason);
    }
    if let Some(c) = &st.last_crash {
        out += &format!("  last crash: {} {} {}\n", crate::util::timestamp(c.time), c.signal, if c.plugin.is_empty() { String::new() } else { format!("(plugin '{}')", c.plugin) });
    }
    out += &format!("  restarts {}, crashes {} (recent), linked: {}\n", st.restarts, st.crashes, st.linked);
    out
}

fn console(home: &Home) -> Result<(), String> {
    let v = call(home, "GET", &format!("{}?n=40", path::LOGS), None)?;
    for l in v["lines"].as_array().into_iter().flatten() {
        println!("{}", l.as_str().unwrap_or(""));
    }
    eprintln!("-- connected to {}'s console; type commands, Ctrl-D leaves --", home.name());
    let sock = home.control_socket();
    std::thread::spawn(move || {
        let _ = unix_stream(&sock, path::CONSOLE, |_, d| {
            println!("{d}");
            true
        });
        eprintln!("-- the console stream ended --");
        std::process::exit(0);
    });
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Err(e) = call(home, "POST", path::EXEC, Some(json!({"lines": [line], "wait": 0}))) {
            eprintln!("{e}");
        }
    }
    Ok(())
}

pub fn systemd_unit(home: &Home, user: &str) -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "csrs".into());
    format!(
        "[Unit]
Description=csrs CS2 server ({name})
After=network-online.target
Wants=network-online.target

[Service]
User={user}
ExecStart={exe} server --home {home} --instance {name} run
# SIGTERM goes to the supervisor only; it stops the game gracefully first.
KillMode=mixed
TimeoutStopSec=120
Restart=always
RestartSec=5
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
",
        name = home.name(),
        home = home.root.display()
    )
}

fn check(root: &Path, inst: Option<&str>) -> Result<(), String> {
    let home = load(root, inst)?;
    let mut problems = home.cfg.problems();
    let mut ok = Vec::new();
    let pv = csrs_gamedata::patch_version(&home.game());
    match &pv {
        Some(v) => ok.push(format!("CS2 {v} in {}", home.install.display())),
        None => problems.push(format!("CS2 is not installed in {} (csrs server install)", home.install.display())),
    }
    match crate::packages::csrs_current(&home) {
        Some(v) => ok.push(format!("csrs package {v}")),
        None => problems.push("no csrs package (csrs server install --package <dir>)".into()),
    }
    for (name, want) in [("metamod", &home.cfg.versions.metamod), ("multiaddonmanager", &home.cfg.versions.multiaddonmanager)] {
        match crate::packages::installed(&home, name) {
            Some(v) if &v == want => ok.push(format!("{name} {v}")),
            Some(v) => problems.push(format!("{name} {v} installed, csrs.toml wants {want} (csrs server install)")),
            None if want.is_empty() => {}
            None => problems.push(format!("{name} is not installed (csrs server install)")),
        }
    }
    if pv.is_some() {
        let gi = std::fs::read_to_string(home.csgo().join("gameinfo.gi")).unwrap_or_default();
        if gi.contains(&crate::game::metamod_line()) {
            ok.push("gameinfo.gi has the Metamod line".into());
        } else {
            ok.push("gameinfo.gi lacks the Metamod line (it is added at every start)".into());
        }
        let (lines, missing) = crate::gamedata::prepare_report(&home);
        if missing > 0 {
            problems.push(format!("gamedata: {missing} signature(s) not usable:\n    {}", lines.join("\n    ")));
        } else {
            ok.push(lines.first().cloned().unwrap_or_default() + " all usable");
        }
    }
    if !home.cfg.api.bind.is_empty()
        && let Err(e) = crate::http::check_bind(&home.cfg.api.bind, &home.secret(&home.cfg.api.token).unwrap_or_default())
    {
        problems.push(e);
    }
    for p in home.peers() {
        if p.cfg.server.port == home.cfg.server.port {
            problems.push(format!("instances '{}' and '{}' both use port {}", home.name(), p.name(), p.cfg.server.port));
        }
        if !p.cfg.api.bind.is_empty() && p.cfg.api.bind == home.cfg.api.bind {
            problems.push(format!("instances '{}' and '{}' both serve the API on {}", home.name(), p.name(), p.cfg.api.bind));
        }
        if p.cfg.addons.client != home.cfg.addons.client || p.cfg.addons.server != home.cfg.addons.server {
            problems.push(format!("instances '{}' and '{}' share a CS2 install but not [addons] (MultiAddonManager has one config per install)", home.name(), p.name()));
        }
    }
    if home.cfg.api.bind.is_empty() && home.cfg.extensions.values().any(|e| e.enabled) {
        problems.push("extensions need the HTTP API, but [api] bind is empty: none will start".into());
    }
    if home.secret(&home.cfg.server.gslt).is_none() {
        ok.push("no GSLT (secrets/gslt): Steam logs the server in anonymously (fine for a private server; a GSLT gives it a lasting identity)".into());
    }
    for (name, e) in home.cfg.extensions.iter().filter(|(_, e)| e.enabled) {
        let prog = e.run.split_whitespace().next().unwrap_or("");
        if !crate::config::resolve(&home.root, prog).exists() {
            problems.push(format!("extension '{name}': {prog} not found"));
        }
    }
    if csrs_build::cargo::find(&home.cfg.plugins.cargo).is_none() {
        ok.push("no Rust toolchain: only prebuilt .so plugins can be used (csrs server install --rust)".into());
    }
    for l in &ok {
        println!("ok   {l}");
    }
    for l in home.cfg.ignored() {
        println!("note {l}");
    }
    for p in &problems {
        println!("FAIL {p}");
    }
    if problems.is_empty() { Ok(()) } else { Err(format!("{} problem(s)", problems.len())) }
}

fn install(root: &Path, inst: Option<&str>, rest: &[String]) -> Result<(), String> {
    let a = Args::parse(rest, &["package"]);
    if !root.join("csrs.toml").exists() {
        print!("{}", home::init(root, None, None)?);
    }
    let home = load(root, inst)?;
    home.make_dirs().map_err(|e| e.to_string())?;
    if unix_request(&home.control_socket(), "GET", path::STATUS, None).is_ok() && !a.flag("force") {
        return Err("the supervisor is running: stop it first (or use `csrs server update` / `upgrade`), or pass --force".into());
    }
    let mut log = |l: &str| println!("{l}");
    if !a.flag("no-game") {
        crate::steam::install(&home, &mut log)?;
        println!("installing CS2 (app {}) into {} with SteamCMD; the first time downloads about 60 GB...", home.cfg.steamcmd.app, home.install.display());
        let mut last = std::time::Instant::now();
        crate::steam::app_update(&home, a.flag("validate"), &mut |l| {
            // Progress lines come many times a second.
            if !l.contains("Update state") || last.elapsed().as_secs() >= 5 {
                println!("  {l}");
                last = std::time::Instant::now();
            }
        })?;
        println!("CS2 {} installed", csrs_gamedata::patch_version(&home.game()).unwrap_or_default());
    }
    for c in crate::packages::ensure_game_packages(&home, &mut log)? {
        println!("installed {c}");
    }
    if let Some(p) = a.value("package") {
        let (v, prev) = crate::packages::install_csrs(&home, &std::fs::canonicalize(p).map_err(|e| format!("{p}: {e}"))?)?;
        println!("csrs {v} installed{}", prev.map(|p| format!(" (previous: {p})")).unwrap_or_default());
    } else if crate::packages::csrs_current(&home).is_none() {
        // A package next to this binary (a release tarball: csrs + package/).
        let exe = std::env::current_exe().ok();
        let beside = exe.as_ref().and_then(|e| e.parent()).map(|d| d.join("package")).filter(|p| csrs_ipc::layout::package::core(p).is_dir());
        match beside {
            Some(p) => {
                let (v, _) = crate::packages::install_csrs(&home, &p)?;
                println!("csrs {v} installed from {}", p.display());
            }
            None => return Err("no csrs package: pass --package <folder or .tar.gz> (build one with `make` in the csrs repository: build/package)".into()),
        }
    }
    crate::game::link(&home)?;
    if crate::game::patch_gameinfo(&home.csgo())? {
        println!("gameinfo.gi: added the Metamod line");
    }
    crate::game::write_addons_cfg(&home)?;
    if a.flag("rust") && csrs_build::cargo::find(&home.cfg.plugins.cargo).is_none() {
        println!("installing Rust (rustup, minimal profile) for building plugins...");
        let script = home.root.join(".rustup-init.sh");
        crate::steam::download("https://sh.rustup.rs", &script)?;
        let st = std::process::Command::new("sh").arg(&script).args(["-y", "--profile", "minimal"]).status().map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&script);
        if !st.success() {
            return Err("rustup failed".into());
        }
    }
    println!("\ndone. Start it with `csrs server --home {} run`, or for a service: `csrs server systemd`", home.root.display());
    Ok(())
}

/// `instance add`: another server of this home (from the same CS2 install).
fn instance_add(root: &Path, name: &str, port: Option<&str>, api: Option<&str>) -> Result<(), String> {
    let home = load(root, None)?;
    if !crate::config::valid_name(name) {
        return Err(format!("'{name}': letters, digits, - and _ only"));
    }
    if home.cfg.instance_names().iter().any(|n| n == name) {
        return Err(format!("there is already an instance '{name}'"));
    }
    let n = home.cfg.instance_names().len() as u16;
    let port: u16 = match port {
        Some(p) => p.parse().map_err(|_| format!("--port {p}: not a port"))?,
        None => home.cfg.server.port + n,
    };
    let api = api.map(str::to_string).unwrap_or_else(|| {
        let base: std::net::SocketAddr = home.cfg.api.bind.parse().unwrap_or_else(|_| crate::config::Api::default().bind.parse().expect("the default [api] bind is an address"));
        format!("{}:{}", base.ip(), base.port() + n)
    });
    let mut text = std::fs::read_to_string(&home.config_file).unwrap_or_default();
    text += &format!("\n# Another server from the same CS2 install (only what differs from above).\n[instances.{name}.server]\nport = {port}\n\n[instances.{name}.api]\nbind = \"{api}\"\n");
    csrs_util::fs::write_atomic(&home.config_file, text.as_bytes()).map_err(|e| e.to_string())?;
    let h = Home::load_instance(root, Some(name))?;
    h.make_dirs().map_err(|e| e.to_string())?;
    let _ = h.default_server_cfg(&format!("csrs {name}"));
    println!("instance '{name}': port {port}, API {api}, folder {}", h.instance.display());
    println!("start it: csrs server -i {name} run (or: csrs server -i {name} systemd)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args() {
        let a = Args::parse(&["--when".into(), "free".into(), "-f".into(), "map".into(), "pool".into()], &["when"]);
        assert_eq!(a.value("when"), Some("free"));
        assert!(a.flag("f"));
        assert_eq!(a.positional, vec!["map", "pool"]);
        let a = Args::parse(&["plugins/x".into(), "--".into(), "--nocapture".into(), "--when".into()], &["when"]);
        assert_eq!(a.positional, ["plugins/x"]);
        assert_eq!(a.rest, ["--nocapture", "--when"], "after --: passed on as typed");
        assert_eq!(a.value("when"), None);
    }

    /// `csrs server events` prints an event as the supervisor sends it.
    #[test]
    fn an_event_line() {
        let e: Event = serde_json::from_str(r#"{"seq":7,"time":0,"type":"server.crashed","instance":"main","body":{"plugin":"match"}}"#).unwrap();
        let line = event_line(&e);
        assert!(line.ends_with(r#"  #7     server.crashed           {"plugin":"match"}"#), "{line}");
    }

    /// docs/server-admin.md's commands table has every command of the
    /// usage, with its options.
    #[test]
    fn the_docs_table_has_every_command() {
        let docs = include_str!("../../../docs/server-admin.md");
        let words = |s: &str| -> Vec<String> { s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).filter(|w| !w.is_empty()).map(str::to_string).collect() };
        let cells: Vec<Vec<String>> = docs.lines().filter(|l| l.starts_with("| `") && !l.starts_with("| `[")).map(|l| words(l[2..].split(" | ").next().unwrap())).collect();
        let mut checked = 0;
        for line in USAGE.lines().filter(|l| l.strip_prefix("  ").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_lowercase()))) {
            for alternative in line.split(" | ").map(str::trim) {
                let w = words(alternative.split("  ").next().unwrap());
                let cell = cells.iter().find(|c| c[0] == w[0]).or_else(|| cells.iter().find(|c| c.contains(&w[0]))).unwrap_or_else(|| panic!("docs/server-admin.md: no row for `{}`", w[0]));
                for flag in w.iter().filter(|x| x.starts_with("--")) {
                    assert!(cell.contains(flag), "docs/server-admin.md: `{}` lacks {flag}", w[0]);
                }
                checked += 1;
            }
        }
        assert!(checked > 25, "only {checked} commands found in the usage");
    }

    #[test]
    fn status_reads_well() {
        let v = json!({"instance": "main", "detail": "running for 1h", "map": "de_dust2", "humans": 3, "bots": 0, "frame_ms": 15.6, "phase": "running",
            "pid": 7, "uptime": 3600, "last_frame_ago_ms": 3, "safe_mode": false, "vanilla": false, "start": {"reason": "fresh"},
            "versions": {"csrs": "0.1.0", "cs2": "1.41.8.8"}, "holds": [{"id": "live", "by": "match", "reason": "a match is live"}],
            "plugins": [{"key": "match", "state": "loaded"}, {"key": "x", "state": "error"}], "restarts": 2, "crashes": 0, "linked": true});
        let t = status_text(&serde_json::from_value(v).unwrap());
        assert!(t.contains("map de_dust2, 3 player(s)") && t.contains("hold: live by match") && t.contains("not: x (error)"), "{t}");
    }
}
