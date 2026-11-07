//! `csrs server ...`: the supervisor's command line. Most commands talk to the
//! running supervisor over its control socket (`run/<name>.ctl`); `init`,
//! `install`, `run`, `systemd`, `config` and `check` work without one.

use std::io::BufRead;
use std::path::Path;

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
                let state = match unix_request(&h.control_socket(), "GET", "/api/supervisor", None) {
                    Ok((_, v)) => format!("{} ({})", v["detail"].as_str().unwrap_or(""), v["map"].as_str().unwrap_or("-")),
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
            let v = call(&home, "GET", "/api/supervisor", None)?;
            if a.flag("json") {
                println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                print!("{}", status_text(&v));
            }
            Ok(())
        }
        "start" => say_call(&root, inst, "POST", "/api/supervisor/start", json!({})),
        "stop" => say_call(&root, inst, "POST", "/api/supervisor/stop", json!({"reason": rest.join(" ")})),
        "cancel" => say_call(&root, inst, "POST", "/api/supervisor/cancel", json!({})),
        "restart" => {
            let a = Args::parse(rest, &["when", "in"]);
            say_call(&root, inst, "POST", "/api/supervisor/restart", json!({"when": a.value("when").unwrap_or("now"), "in": a.value("in").unwrap_or(""), "reason": a.positional.join(" ")}))
        }
        "update" => {
            let a = Args::parse(rest, &[]);
            say_call(&root, inst, "POST", "/api/supervisor/update", json!({"check": a.flag("check")}))
        }
        "upgrade" => {
            let a = Args::parse(rest, &["from", "when"]);
            let from = a.value("from").ok_or("upgrade needs --from <package folder or .tar.gz>")?;
            let from = std::fs::canonicalize(from).map_err(|e| format!("{from}: {e}"))?;
            say_call(&root, inst, "POST", "/api/supervisor/upgrade", json!({"from": from.display().to_string(), "when": a.value("when").unwrap_or("")}))
        }
        "rollback" => say_call(&root, inst, "POST", "/api/supervisor/rollback", json!({})),
        "backup" => say_call(&root, inst, "POST", "/api/supervisor/backup", json!({})),
        "reload" => say_call(&root, inst, "POST", "/api/supervisor/reload", json!({})),
        "hold" => {
            let id = rest.first().ok_or("hold <id> <reason>")?;
            say_call(&root, inst, "POST", "/api/supervisor/hold", json!({"id": id, "reason": rest[1..].join(" ")}))
        }
        "release" => say_call(&root, inst, "POST", "/api/supervisor/release", json!({"id": rest.first().ok_or("release <id>")?})),
        "quarantine" => match rest.first().map(String::as_str) {
            Some("release") => say_call(&root, inst, "POST", "/api/supervisor/quarantine/release", json!({"plugin": rest.get(1).ok_or("quarantine release <plugin>")?})),
            _ => {
                let v = call(&load(&root, inst)?, "GET", "/api/supervisor/crashes", None)?;
                print_list(&v["quarantined"], |q| format!("{}  since {}  ({}; report {})", q["plugin"].as_str().unwrap_or(""), crate::util::timestamp(q["since"].as_u64().unwrap_or(0)), q["reason"].as_str().unwrap_or(""), q["report"].as_str().unwrap_or("")), "no quarantined plugins");
                Ok(())
            }
        },
        "crashes" if rest.first().map(String::as_str) == Some("clear") => say_call(&root, inst, "POST", "/api/supervisor/crashes/clear", json!({})),
        "crashes" => {
            let v = call(&load(&root, inst)?, "GET", "/api/supervisor/crashes", None)?;
            print_list(&v["crashes"], |c| {
                let plugin = c["plugin"].as_str().filter(|p| !p.is_empty()).map(|p| format!(", plugin '{p}'")).unwrap_or_default();
                format!("{}  {} {}{plugin}, after {}  {}", crate::util::timestamp(c["time"].as_u64().unwrap_or(0)), c["kind"].as_str().unwrap_or(""), c["signal"].as_str().unwrap_or(""), csrs_util::duration::compact(std::time::Duration::from_secs(c["uptime"].as_u64().unwrap_or(0))), c["report"].as_str().unwrap_or(""))
            }, "no crashes recorded");
            print_list(&v["quarantined"], |q| format!("quarantined: {} ({})", q["plugin"].as_str().unwrap_or(""), q["reason"].as_str().unwrap_or("")), "");
            if v["safe_mode"] == true {
                println!("the next start is in SAFE MODE (no plugins)");
            }
            if v["vanilla"] == true {
                println!("the next start is VANILLA CS2 (no csrs)");
            }
            Ok(())
        }
        "extensions" => {
            let v = call(&load(&root, inst)?, "GET", "/api/supervisor/extensions", None)?;
            print_list(&v["extensions"], |e| {
                let state = if e["running"] == true { format!("running (pid {}, up {})", e["pid"], csrs_util::duration::compact(std::time::Duration::from_secs(e["uptime"].as_u64().unwrap_or(0)))) } else { format!("NOT running: {}", e["error"].as_str().filter(|s| !s.is_empty()).or(e["last_exit"].as_str()).unwrap_or("")) };
                format!("{}  {state}  restarts {}", e["name"].as_str().unwrap_or(""), e["restarts"])
            }, "no extensions configured ([extensions.<name>] in csrs.toml)");
            Ok(())
        }
        "plugins" => {
            let home = load(&root, inst)?;
            if rest.first().map(String::as_str) == Some("build") {
                return say_call(&root, inst, "POST", "/api/supervisor/plugins/build", json!({"key": rest.get(1).ok_or("plugins build <name>")?}));
            }
            let v = call(&home, "GET", "/api/supervisor/plugins", None)?;
            print_list(&v["plugins"], |p| {
                let err = p["error"].as_str().map(|e| format!("\n    {}", e.lines().take(6).collect::<Vec<_>>().join("\n    "))).unwrap_or_default();
                // The build, then what the game made of it (a good build can still fail to load).
                let game = match (p["game"].as_str(), p["game_reason"].as_str().unwrap_or("")) {
                    (Some(g), "") => format!(", {g}"),
                    (Some(g), why) => format!(", {g}: {why}"),
                    (None, _) => String::new(),
                };
                format!("{}  build {}{game}{err}", p["key"].as_str().unwrap_or(""), p["state"].as_str().unwrap_or(""))
            }, "no plugins in plugins/");
            Ok(())
        }
        "exec" => {
            let a = Args::parse(rest, &["wait", "until"]);
            if a.positional.is_empty() {
                return Err("exec <console line>...".into());
            }
            let wait: f64 = a.value("wait").and_then(|w| w.parse().ok()).unwrap_or(1.5);
            let v = call(&load(&root, inst)?, "POST", "/api/supervisor/exec", Some(json!({"lines": a.positional, "wait": wait, "until": a.value("until")})))?;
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
                let f = home.logs().join(format!("supervisor-{}.log", csrs_util::time::local_now().compact_date()));
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                let lines: Vec<&str> = text.lines().collect();
                for l in &lines[lines.len().saturating_sub(n)..] {
                    println!("{l}");
                }
                return Ok(());
            }
            let v = call(&home, "GET", &format!("/api/supervisor/logs?n={n}"), None)?;
            for l in v["lines"].as_array().into_iter().flatten() {
                println!("{}", l.as_str().unwrap_or(""));
            }
            if a.flag("f") || a.flag("follow") {
                unix_stream(&home.control_socket(), "/api/supervisor/console", |_, d| {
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
            let v = call(&home, "GET", &format!("/api/events/recent?n={n}&types={}", csrs_ipc::url::encode(types)), None)?;
            for e in v["events"].as_array().into_iter().flatten() {
                println!("{}", event_line(e));
            }
            if a.flag("f") || a.flag("follow") {
                unix_stream(&home.control_socket(), &format!("/api/events?types={}", csrs_ipc::url::encode(types)), |_, d| {
                    if let Ok(e) = serde_json::from_str::<Value>(d) {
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

fn print_list(v: &Value, f: impl Fn(&Value) -> String, empty: &str) {
    match v.as_array() {
        Some(a) if !a.is_empty() => {
            for x in a {
                println!("{}", f(x));
            }
        }
        _ if !empty.is_empty() => println!("{empty}"),
        _ => {}
    }
}

fn event_line(e: &Value) -> String {
    let t = e["time"].as_u64().unwrap_or(0) / 1000;
    format!("{}  #{:<5} {:<24} {}", crate::util::timestamp(t), e["seq"], e["type"].as_str().unwrap_or(""), e["body"])
}

pub fn status_text(v: &Value) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let mut out = format!("{}: {}\n", s("instance"), s("detail"));
    if let Some(map) = v["map"].as_str() {
        out += &format!("  map {map}, {} player(s), {} bot(s)", v["humans"], v["bots"]);
        if let Some(ms) = v["frame_ms"].as_f64() {
            out += &format!(", {ms:.1} ms/frame");
        }
        out += &format!(", phase {}\n", s("phase"));
    }
    let ver = &v["versions"];
    out += &format!(
        "  csrs {}{}, CS2 {} (build {}), Metamod {}, MultiAddonManager {}\n",
        ver["csrs"].as_str().unwrap_or("-"),
        ver["csrs_previous"].as_str().map(|p| format!(" (previous {p})")).unwrap_or_default(),
        ver["cs2"].as_str().unwrap_or("-"),
        ver["cs2_build"].as_str().unwrap_or("-"),
        ver["metamod"].as_str().unwrap_or("-"),
        ver["multiaddonmanager"].as_str().unwrap_or("-")
    );
    if v["safe_mode"] == true {
        out += "  SAFE MODE: no plugins (after repeated crashes)\n";
    }
    if v["vanilla"] == true {
        out += "  VANILLA: CS2 without csrs (after repeated crashes)\n";
    }
    if let Some(p) = v["planned"].as_object() {
        out += &format!("  planned: {} ({}) {}, asked by {}\n", p["kind"].as_str().unwrap_or(""), p["when"].as_str().unwrap_or(""), p["reason"].as_str().unwrap_or(""), p["by"].as_str().unwrap_or(""));
    }
    if let Some(u) = v["update_available"].as_str() {
        out += &format!("  CS2 update available: {u}\n");
    }
    for h in v["holds"].as_array().into_iter().flatten() {
        out += &format!("  hold: {} by {}: {}\n", h["id"].as_str().unwrap_or(""), h["by"].as_str().unwrap_or(""), h["reason"].as_str().unwrap_or(""));
    }
    if let Some(plugins) = v["plugins"].as_array() {
        let loaded = plugins.iter().filter(|p| p["state"] == "loaded").count();
        out += &format!("  plugins: {loaded} loaded");
        let other: Vec<String> = plugins.iter().filter(|p| p["state"] != "loaded").map(|p| format!("{} ({})", p["key"].as_str().unwrap_or(""), p["state"].as_str().unwrap_or(""))).collect();
        if !other.is_empty() {
            out += &format!(", not: {}", other.join(", "));
        }
        out.push('\n');
    }
    for q in v["quarantined"].as_array().into_iter().flatten() {
        out += &format!("  QUARANTINED: {} ({})\n", q["plugin"].as_str().unwrap_or(""), q["reason"].as_str().unwrap_or(""));
    }
    if let Some(c) = v["last_crash"].as_object() {
        out += &format!("  last crash: {} {} {}\n", crate::util::timestamp(c["time"].as_u64().unwrap_or(0)), c["signal"].as_str().unwrap_or(""), c["plugin"].as_str().map(|p| if p.is_empty() { String::new() } else { format!("(plugin '{p}')") }).unwrap_or_default());
    }
    out += &format!("  restarts {}, crashes {} (recent), linked: {}\n", v["restarts"], v["crashes"], v["linked"]);
    out
}

fn console(home: &Home) -> Result<(), String> {
    let v = call(home, "GET", "/api/supervisor/logs?n=40", None)?;
    for l in v["lines"].as_array().into_iter().flatten() {
        println!("{}", l.as_str().unwrap_or(""));
    }
    eprintln!("-- connected to {}'s console; type commands, Ctrl-D leaves --", home.name());
    let sock = home.control_socket();
    std::thread::spawn(move || {
        let _ = unix_stream(&sock, "/api/supervisor/console", |_, d| {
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
        if let Err(e) = call(home, "POST", "/api/supervisor/exec", Some(json!({"lines": [line], "wait": 0}))) {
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
        if gi.contains(crate::game::METAMOD_LINE) {
            ok.push("gameinfo.gi has the Metamod line".into());
        } else {
            ok.push("gameinfo.gi lacks the Metamod line (it is added at every start)".into());
        }
        let (lines, missing) = crate::gamedata::prepare(&home);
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
    if unix_request(&home.control_socket(), "GET", "/api/supervisor", None).is_ok() && !a.flag("force") {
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
        let base: std::net::SocketAddr = home.cfg.api.bind.parse().or_else(|_| crate::config::Api::default().bind.parse()).unwrap_or_else(|_| ([127, 0, 0, 1], 27080).into());
        format!("{}:{}", base.ip(), base.port() + n)
    });
    let mut text = std::fs::read_to_string(&home.config_file).unwrap_or_default();
    text += &format!("\n# Another server from the same CS2 install (only what differs from above).\n[instances.{name}.server]\nport = {port}\n\n[instances.{name}.api]\nbind = \"{api}\"\n");
    csrs_util::fs::write_atomic(&home.config_file, text.as_bytes()).map_err(|e| e.to_string())?;
    let h = Home::load_instance(root, Some(name))?;
    h.make_dirs().map_err(|e| e.to_string())?;
    let cfg = h.cfg_dir().join("server.cfg");
    if !cfg.exists() {
        let _ = std::fs::write(&cfg, format!("// Runs at every map start (CS2's server.cfg for instance {name}).\nhostname \"csrs {name}\"\n"));
    }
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
    }

    #[test]
    fn status_reads_well() {
        let v = json!({"instance": "main", "detail": "running for 1h", "map": "de_dust2", "humans": 3, "bots": 0, "frame_ms": 15.6, "phase": "running",
            "versions": {"csrs": "0.1.0", "cs2": "1.41.8.8"}, "holds": [{"id": "live", "by": "match", "reason": "a match is live"}],
            "plugins": [{"key": "match", "state": "loaded"}, {"key": "x", "state": "failed"}], "restarts": 2, "crashes": 0, "linked": true});
        let t = status_text(&v);
        assert!(t.contains("map de_dust2, 3 player(s)") && t.contains("hold: live by match") && t.contains("not: x (failed)"), "{t}");
    }
}
