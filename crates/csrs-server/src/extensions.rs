//! Managed extensions (`[extensions.<name>]`): separate programs the
//! supervisor starts, restarts with a backoff and gives a token with the
//! scopes in their `allow`. They read the event log and call the API; a
//! broken one can't take the supervisor down.
//!
//! The environment each gets is `csrs_ipc::event::env`. Its output (stdout
//! and stderr) goes to the supervisor's log under its name.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use csrs_ipc::api::SCOPE_EVENTS;
use csrs_ipc::event::{TypeFilter, env};
use csrs_ipc::status::{self, Extensions};
use serde_json::json;

use crate::config::Extension;
use crate::home::Home;
use crate::http::Caller;
use crate::supervisor::Shared;
use crate::util::log;

const BACKOFF: [u64; 5] = [2, 5, 15, 60, 300];

struct Ext {
    name: String,
    cfg: Extension,
    token: String,
    child: Option<Child>,
    started: Option<Instant>,
    next_start: Option<Instant>,
    failures: usize,
    last_exit: String,
    error: String,
}

pub struct Manager {
    exts: Vec<Ext>,
    api: String,
}

/// The URL extensions use for the API (a wildcard bind is reached on loopback).
fn api_url(bind: &str) -> String {
    match bind.parse::<std::net::SocketAddr>() {
        Ok(a) if a.ip().is_unspecified() => format!("http://127.0.0.1:{}", a.port()),
        Ok(a) => format!("http://{a}"),
        Err(_) => String::new(),
    }
}

impl Ext {
    /// It couldn't be started: tried again after the backoff.
    fn failed(&mut self, error: String) {
        log("error", &format!("extension '{}': {error}", self.name));
        self.error = error;
        self.failures += 1;
        self.next_start = Some(Instant::now() + Duration::from_secs(BACKOFF[self.failures.min(BACKOFF.len()) - 1]));
    }
}

/// The folder extension `name` finds its secrets in: links to the files in
/// secrets/ its `config` names, and to no other.
fn link_secrets(home: &Home, name: &str, config: &toml::Table) -> std::io::Result<PathBuf> {
    fn names<'a>(v: &'a toml::Value, out: &mut BTreeSet<&'a str>) {
        match v {
            toml::Value::String(s) => {
                out.insert(s);
            }
            toml::Value::Array(a) => a.iter().for_each(|v| names(v, out)),
            toml::Value::Table(t) => t.values().for_each(|v| names(v, out)),
            _ => {}
        }
    }
    // The folder is deleted and made again: it must be one of ours.
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(std::io::Error::other(format!("'{name}' can't be a folder's name: rename the extension")));
    }
    let dir = home.ext_secrets().join(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    let mut named = BTreeSet::new();
    config.values().for_each(|v| names(v, &mut named));
    // As `Client::secret_file` takes them: a file name, not a path.
    for n in named.into_iter().filter(|n| !n.is_empty() && !n.contains(['/', '\0']) && !n.starts_with('.')) {
        let file = std::path::absolute(home.secrets.join(n))?;
        if file.is_file() {
            std::os::unix::fs::symlink(file, dir.join(n))?;
        }
    }
    Ok(dir)
}

impl Manager {
    pub fn new(sh: &Shared) -> Manager {
        let mut exts = Vec::new();
        let mut tokens = sh.tokens.lock().unwrap_or_else(|p| p.into_inner());
        for (name, cfg) in &sh.home.cfg.extensions {
            if !cfg.enabled {
                continue;
            }
            let token = match crate::http::random_token() {
                Ok(t) => t,
                Err(e) => {
                    log("error", &format!("extension '{name}': no token for it ({e}: /dev/urandom); not started"));
                    exts.push(Ext { name: name.clone(), cfg: cfg.clone(), token: String::new(), child: None, started: None, next_start: None, failures: 0, last_exit: String::new(), error: format!("no token: {e}") });
                    continue;
                }
            };
            let mut scopes = cfg.allow.clone();
            if !cfg.events.is_empty() && !scopes.iter().any(|s| s == SCOPE_EVENTS) {
                scopes.push(SCOPE_EVENTS.into());
            }
            tokens.push((token.clone(), Caller { name: format!("ext:{name}"), scopes }));
            exts.push(Ext { name: name.clone(), cfg: cfg.clone(), token, child: None, started: None, next_start: Some(Instant::now()), failures: 0, last_exit: String::new(), error: String::new() });
        }
        Manager { exts, api: api_url(&sh.home.cfg.api.bind) }
    }

    pub fn start_all(&mut self, sh: &Shared) {
        if !self.exts.is_empty() && self.api.is_empty() {
            log("error", "extensions need the HTTP API ([api] bind); none started");
            for e in &mut self.exts {
                e.next_start = None;
                e.error = "the API is off".into();
            }
            return;
        }
        for i in 0..self.exts.len() {
            self.spawn(sh, i);
        }
    }

    fn spawn(&mut self, sh: &Shared, i: usize) {
        let api = self.api.clone();
        let e = &mut self.exts[i];
        e.next_start = None;
        if e.token.is_empty() {
            return;
        }
        let mut words = e.cfg.run.split_whitespace();
        let Some(prog) = words.next() else { return };
        let prog = crate::config::resolve(&sh.home.root, prog);
        let state = sh.home.ext_state(&e.name);
        let _ = std::fs::create_dir_all(&state);
        // Made again at every start: a secret added since is there then.
        let secrets = match link_secrets(&sh.home, &e.name, &e.cfg.config) {
            Ok(d) => d,
            Err(err) => {
                e.failed(format!("its secrets folder: {err}"));
                return;
            }
        };
        let config = serde_json::to_value(&e.cfg.config).unwrap_or(json!({}));
        let mut cmd = Command::new(&prog);
        cmd.args(words)
            .current_dir(&state)
            .env(env::API, &api)
            .env(env::TOKEN, &e.token)
            .env(env::NAME, &e.name)
            .env(env::CONFIG, config.to_string())
            .env(env::EVENTS, TypeFilter::new(&e.cfg.events).to_list())
            .env(env::STATE, &state)
            .env(env::SECRETS, &secrets)
            .env(env::INSTANCE, sh.home.name())
            .envs(&e.cfg.env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if e.cfg.from_start {
            cmd.env(env::FROM_START, "1");
        }
        match cmd.spawn() {
            Ok(mut child) => {
                log("info", &format!("extension '{}' started (pid {})", e.name, child.id()));
                for out in [child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
                    let name = e.name.clone();
                    std::thread::spawn(move || {
                        for l in BufReader::new(out).lines().map_while(Result::ok) {
                            log("ext", &format!("[{name}] {l}"));
                        }
                    });
                }
                e.child = Some(child);
                e.started = Some(Instant::now());
                e.error.clear();
            }
            Err(err) => {
                e.failed(format!("can't start {}: {err}", prog.display()));
            }
        }
    }

    pub fn tick(&mut self, sh: &Shared) {
        for i in 0..self.exts.len() {
            let e = &mut self.exts[i];
            if let Some(c) = &mut e.child
                && let Ok(Some(status)) = c.try_wait()
            {
                let ran = e.started.map(|t| t.elapsed()).unwrap_or_default();
                e.child = None;
                e.last_exit = crate::crashes::describe(&status);
                // Running a while resets the backoff.
                if ran > Duration::from_secs(600) {
                    e.failures = 0;
                }
                e.failures += 1;
                let wait = BACKOFF[e.failures.min(BACKOFF.len()) - 1];
                log("warn", &format!("extension '{}' exited ({}); starting it again in {wait}s", e.name, e.last_exit));
                e.next_start = Some(Instant::now() + Duration::from_secs(wait));
            }
            if e.child.is_none() && e.next_start.is_some_and(|t| Instant::now() >= t) && !self.api.is_empty() {
                self.spawn(sh, i);
            }
        }
    }

    pub fn stop_all(&mut self) {
        for e in &mut self.exts {
            if let Some(c) = &e.child {
                unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
            }
        }
        let until = Instant::now() + Duration::from_secs(3);
        for e in &mut self.exts {
            if let Some(mut c) = e.child.take() {
                while Instant::now() < until {
                    if let Ok(Some(_)) = c.try_wait() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    pub fn status(&self) -> Extensions {
        let extensions = self
            .exts
            .iter()
            .map(|e| status::Extension {
                name: e.name.clone(),
                running: e.child.is_some(),
                pid: e.child.as_ref().map(|c| c.id()),
                uptime: e.started.filter(|_| e.child.is_some()).map(|t| t.elapsed().as_secs()),
                restarts: e.failures as u64,
                last_exit: e.last_exit.clone(),
                error: e.error.clone(),
                events: e.cfg.events.clone(),
                allow: e.cfg.allow.clone(),
            })
            .collect();
        Extensions { extensions }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extension_gets_only_the_secrets_it_names() {
        let h = crate::home::temp_home("ext-secrets");
        std::fs::create_dir_all(&h.secrets).unwrap();
        for f in ["admin", "gslt", "hook", "nested", ".hidden"] {
            std::fs::write(h.secrets.join(f), f).unwrap();
        }
        std::fs::write(h.root.join("outside"), "x").unwrap();
        let cfg: toml::Table = toml::from_str("webhook = 'hook'\ntitle = 'My server'\nlater = 'later'\nn = 3\nup = '../outside'\ndot = '.hidden'\nmore = [{ token = 'nested' }]").unwrap();
        let listed = |d: &PathBuf| {
            let mut v: Vec<_> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        let dir = link_secrets(&h, "x", &cfg).unwrap();
        assert_eq!(listed(&dir), ["hook", "nested"]);
        // As the extension reads it.
        let client = csrs_ext::Client::new("http://x", "").with_secrets_dir(&dir).with_config(serde_json::to_value(&cfg).unwrap());
        assert_eq!(client.secret("webhook").unwrap(), "hook");
        assert!(client.secret_file("admin").is_err());
        // The next start: a file made since is there, one no longer named isn't. The secrets stay.
        std::fs::write(h.secrets.join("later"), "l").unwrap();
        let mut cfg = cfg;
        cfg.remove("webhook");
        assert_eq!(listed(&link_secrets(&h, "x", &cfg).unwrap()), ["later", "nested"]);
        for bad in ["..", ".", "", "../../secrets", "/tmp"] {
            assert!(link_secrets(&h, bad, &cfg).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read_to_string(h.secrets.join("hook")).unwrap(), "hook");
        std::fs::remove_dir_all(&h.root).ok();
    }

    #[test]
    fn urls() {
        assert_eq!(api_url("0.0.0.0:27080"), "http://127.0.0.1:27080");
        assert_eq!(api_url("127.0.0.1:1"), "http://127.0.0.1:1");
        assert_eq!(api_url(""), "");
    }
}
