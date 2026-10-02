# Plan: csrs below the server (the supervisor)

Status: proposal, 2026-10-02. Nothing here is built yet.

Today csrs only lives **inside** the game: Metamod loads `csrs.so`, and
everything around the process is held together by LinuxGSM (install, start,
tmux console), a cron script (`tools/cs2_update_watch.sh`), `make deploy` over
SSH and the manual steps in `docs/server-admin.md`.

This plan adds the other half: a **supervisor**, a normal Rust process that
owns the CS2 server process. It installs and updates the game, starts it,
watches it, restarts it, and keeps the things that must outlive a crash
(console, logs, HTTP API, notifications). The in-game half stays what it is.
Valve's binary is in the middle; we don't reimplement it.

```
 systemd (or docker, or a panel)
   └─ csrs server run                          the supervisor (new)
        │  SteamCMD: install / update CS2, Metamod, MultiAddonManager, csrs
        │  launch: args, env, gameinfo.gi, pty console, logs
        │  watchdog: exit → crash report → restart; hang → stack dump → restart
        │  restarts: scheduled, on update, on request; waits for holds; tells players
        │  HTTP API + (later) web panel, notifications
        │
        │  run/main.sock     messages both ways (background threads only)
        │  run/main.beat     heartbeat page (the game thread writes one counter)
        ▼
   cs2 (Valve)  ─►  Metamod  ─►  csrs.so  (today's core + plugins, unchanged model)
```

## 1. Decisions

Each with the recommendation; the ones marked **(ask)** are open questions in §13.

1. **The supervisor is optional.** The in-game core keeps working alone, as
   today. People on rented servers or game panels (Pterodactyl, hosting
   companies) don't control the process, and they must still be able to drop
   `addons/` in. The supervisor is the recommended way, not the only one. The
   core detects it by one environment variable (`CSRS_LINK`); without it,
   nothing changes.
2. **Keep Metamod.** The supervisor removes the pain that made a "standalone
   gameinfo.gi loader" attractive (it re-patches `gameinfo.gi` before every
   launch), and Metamod gives us KHook, coexistence with other Metamod plugins
   and MultiAddonManager, which delivers the UI addon to players. **Drop the
   standalone loader from the roadmap.**
3. **One binary.** `csrs` already exists (plugin author tool). Server
   commands become `csrs server …`. Someone setting up a server downloads one
   file. Plugin commands stay where they are (`csrs new|check|test|build`).
4. **The supervisor never touches game memory.** Anything that reads or
   writes the game stays in `csrs.so`. Anything that must outlive the
   process, or is about files, processes and the network, goes in the
   supervisor.
5. **The game thread never waits on the supervisor.** The core talks to it
   from a background thread; messages reach the game thread through the same
   per-frame queues the API uses today (`api::poll`). The heartbeat is one
   atomic store per frame into a shared page: no syscall, no lock.
6. **No root, ever.** The supervisor and the game run as one unprivileged
   user; the supervisor refuses to run as root. SteamCMD runs without root
   through a private i386 loader (the trick already used for Workshop uploads
   on playground: Debian's i386 `libc6` + `libgcc-s1` unpacked next to it).
   Installing the systemd unit is the only step that needs root, and the
   supervisor prints it rather than doing it.
7. **Linux only**, as already decided.
8. **tokio in the supervisor only** (child process, pty, sockets, HTTP,
   signals and timers all at once). The core keeps its threads.
9. **Replace LinuxGSM on the dev VM** once phase 1 works (keep its files a
   week for rollback, then remove).

## 2. What stays the same

- Plugins, the SDK, the C ABI, the plugin model, hot reload. A plugin written
  today runs unchanged under the supervisor.
- `cr_` commands, `crs_` settings, permissions, stores, the UI kit.
- A manual install (`addons/` copied into `game/csgo/`) keeps working.

New things for plugins are additions (§9): the host interface stays
append-only.

## 3. On-disk layout: the server home

Today everything lives inside the game install (`game/csgo/addons/csrs/`:
binaries, plugins, configs, data, 1 GB of build cache, logs, backups). A
`validate` or a reinstall of CS2 could take it with it, and two servers can't
share one game install.

Proposal: a **server home** owned by the server user, with the game as a
disposable part of it.

```
~/csrs/                              the server home (location: ask)
  csrs.toml                          supervisor settings (§4)
  steamcmd/                          SteamCMD + its private i386 loader
  game/                              CS2 (app 730). Disposable: `csrs server install` restores it
    csgo/addons/csrs     -> ../../../packages/csrs/current
    csgo/addons/metamod  -> ../../../packages/metamod/current      (+ metamod.vdf)
    csgo/addons/multiaddonmanager -> ../../../packages/multiaddonmanager/current
  packages/
    csrs/0.1.0+3e8eb08/              bin/ gamedata/ sdk/  (read-only once unpacked)
    csrs/current -> 0.1.0+3e8eb08    switching it never affects a running server
    metamod/2.0.0-dev+1472/
    multiaddonmanager/1.6.2/
  instances/main/                    everything that is yours; backed up
    plugins/ configs/ data/ backups/ cache/
    cfg/                             server.cfg, map cfgs  (game/csgo/cfg/csrs-main -> here)
    logs/                            csrs-*.log, console-*.log, supervisor-*.log, crash-*.txt
    reports/                         one report per CS2 build / csrs upgrade
  run/                               main.sock, main.beat, supervisor.sock (mode 0700)
```

The core's `Paths` splits in two:

- **install root** (`bin/`, `gamedata/`, `sdk/`): next to `csrs.so`, as today;
- **data root** (`plugins/`, `configs/`, `data/`, `cache/`, `logs/`, `backups/`):
  `$CSRS_DATA` when set, otherwise `addons/csrs/` (manual installs, unchanged).

`gamedata/gamedata.feed.json` (written at runtime) moves to the data root's
`cache/`, so packages stay read-only.

Versioned package directories are what make csrs upgrades safe: `csrs.so` is
pinned in memory, so the running server keeps the old files mapped while
`current` already points at the new ones; the next start loads the new one.

## 4. `csrs.toml`

```toml
# csrs supervisor. `csrs server check` validates this file.

[server]
name = "main"                      # instance name; `server` permission context
port = 27015
maxplayers = 16
map = "de_dust2"                   # first start; after a restart: the map that was running
args = ["+game_type", "0", "+game_mode", "1"]
# Secrets are read from files (mode 0600), never written into this file by csrs.
gslt_file = "secrets/gslt"         # +sv_setsteamaccount
web_api_key_file = "secrets/webapi" # -authkey (workshop maps)

[watchdog]
startup = "3m"                     # csrs must say hello within this
hang = "15s"                       # no frame for this long while running = hung
map_change = "5m"                  # map loads, workshop downloads
backoff = ["5s", "15s", "1m", "5m"]

[restart]
daily = "05:00"                    # only when empty; "" = never
max_hold = "3h"                    # plugins may delay restarts this long at most
notice = ["5m", "1m", "30s", "10s"] # what players are told before a planned restart

[updates]
check_every = "5m"
cs2 = "when_empty"                 # asap | when_empty | when_free (no holds)
max_wait = "2h"                    # then update anyway, with notices
csrs_broken = "vanilla"            # csrs doesn't load after an update: vanilla | stop

[versions]                         # pinned; `csrs server upgrade` changes them
metamod = "2.0.0-dev+1472"
multiaddonmanager = "1.6.2"

[api]
bind = "127.0.0.1:27080"           # same rules as today: a token for anything but loopback
# token_file = "secrets/api"

[notify]
# ntfy = "https://ntfy.sh/<topic>"
# webhook = "https://discord.com/api/webhooks/..."
```

Rule for what goes where: **the process, files and the network go in
`csrs.toml`; what happens in game stays in `configs/core.toml`.** Under the
supervisor, `api_bind` / `api_token` in core.toml are ignored (the core opens
no listener of its own) and `cr_` / `crs_` stay as they are.

## 5. Lifecycle and the watchdog

```
            install/update                     crash / killed / hung
  Stopped ───────────────► Starting ──hello──► Loaded ──ready──► Running ◄──┐
     ▲                        │                                │  ▲   │     │
     │                        │ no hello in `startup`          │  │   │ map change
     │                        ▼                                │  │   ▼     │
     │                  csrs didn't load:                      │  └─ ChangingMap
     │                  report; vanilla or stop                │      (longer limit)
     │                                                         │
     └──── exited ◄── Stopping ◄── Draining (notices, holds) ◄─┘  restart / update / stop
                         │ quit → 30 s → SIGTERM → 10 s → SIGKILL
```

| State | How the supervisor knows | Limit (default) | Then |
|---|---|---|---|
| Starting | process up, no `hello` yet | `startup` 3 min | "csrs didn't load" with the reason found in the console (Metamod not loaded, csrs failed and why); keep running vanilla or stop |
| Running | the heartbeat frame counter moves | `hang` 15 s | hang: dump the game thread's stack, kill, restart |
| ChangingMap | phase written by the core at level shutdown / init | `map_change` 5 min | same as a hang |
| Hibernating | phase written by the core (hook `ServerHibernationUpdate` in the shim) | none | (no frames run while hibernating) |
| Stopping | after `quit` | 30 s, then SIGTERM, 10 s, then SIGKILL | exited |

**Why a heartbeat page and not messages:** a heartbeat sent from a background
thread would keep coming while the game thread is stuck. The page is written
by the game thread itself, so a stuck game thread is exactly what it shows.
It also keeps working when the socket thread is stuck.

**Hang dumps without gdb:** `hello` carries the game thread's id. On a hang,
the supervisor sends `SIGABRT` to that thread (`tgkill`); csrs's crash handler
(`crash.rs`) already writes the faulting thread's backtrace and the plugin that
was running. If `gdb` is installed, `thread apply all bt` first, into the same
report.

**Crash loops** (§8.4) are handled by quarantine, safe mode and rollback, not
by restarting forever.

## 6. The link between the supervisor and the core

New crate `csrs-ipc`, used by both sides: message types (serde), framing,
the heartbeat page. No other dependencies.

- **Transport**: Unix socket `run/<instance>.sock`, path in `$CSRS_LINK`. The
  supervisor listens and the core connects (and reconnects if the supervisor
  restarts). Frames: `u32` length + JSON (a few messages a second at most;
  JSON can be read with `socat`).
- **Heartbeat page** `run/<instance>.beat`, 4 KiB, `mmap`ed by both:

```rust
#[repr(C)]
pub struct Beat {
    magic: u32, version: u32,
    pid: u32, game_tid: u32,
    frame: AtomicU64,        // +1 every game frame
    unix_ms: AtomicU64,      // time of the last frame
    phase: AtomicU32,        // loading | running | changing_map | hibernating | stopping
    humans: AtomicU32, bots: AtomicU32,
    seq: AtomicU32,          // seqlock for the map name below
    map: [u8; 64],
}
```

Core → supervisor:

| Message | When |
|---|---|
| `hello { pid, game_tid, csrs, abi, cs2_build }` | core loaded |
| `ready { plugins: [{key, state, reason}] }` | first plugin loads finished (compiled or failed) |
| `state { map, humans, bots }` | on change |
| `hold { id, plugin, reason }` / `release { id }` | a plugin delays restarts (§8.5) |
| `restart { when, reason, plugin }` | a plugin or admin asks for one |
| `reply { id, … }` | answers to requests below |

Supervisor → core:

| Message | What the core does |
|---|---|
| `welcome { instance, start, quarantined }` | remembers why this process started (§9), skips quarantined plugins |
| `notice { kind, at, reason }` | tells players (chat, center, UI banner), fires `#[on_restart_notice]` |
| `exec { id, line }` | runs a console line, replies with its output |
| `api { id, method, path, query, body }` | the router of today's `api.rs`, replies `{status, body}` (phase 5) |
| `check { id, what }` | `selftest`, `plugins`, `gamedata`: the update checks without parsing the console |
| `stopping { grace }` | `#[on_server_stopping]`, flush stores, reply, then the supervisor sends `quit` |
| `load { key, path }` | load a plugin the supervisor built (phase 6) |

## 7. Commands

```
csrs server init [--game <existing CS2 dir>] [dir]   make a server home (adopt an existing install)
csrs server install [--validate]                     SteamCMD, CS2, Metamod, MultiAddonManager, csrs
csrs server run                                      the supervisor, in the foreground (systemd runs this)
csrs server systemd                                  print the unit file (installing it needs root)
csrs server status                                   state, uptime, map, players, versions, holds, last crash
csrs server start | stop | restart [--now|--when-empty|--when-free] [--reason ..]
csrs server console                                  attach (like tmux attach; Ctrl-D detaches)
csrs server exec "<line>" ...                        run console lines, print their output
csrs server logs [-f] [--console|--csrs|--supervisor]
csrs server update [--check]                         CS2 update now (with the restart policy)
csrs server upgrade [csrs|metamod|mam] --from <dir|url> [--now]   new package version, restart per policy
csrs server rollback [csrs]                          previous package version
csrs server crashes | quarantine [list|release <plugin>]
csrs server check                                    csrs.toml, files, versions, ports, gameinfo.gi, offline gamedata check
```

They all talk to the running supervisor over `run/supervisor.sock`, except
`init`, `install`, `run`, `systemd` and `check`.

## 8. Features in detail

### 8.1 Install and adopt

- `init` writes `csrs.toml` and the home layout. `--game <dir>` adopts an
  existing CS2 install (the VM's 71 GB stay where they are or are moved, not
  downloaded again) and moves `addons/csrs/{plugins,configs,data,backups,logs}`
  into `instances/main/`.
- `install`: downloads SteamCMD from Valve, sets up the private i386 loader
  (fails with the exact `apt` line if neither it nor a system 32-bit libc can
  be used), `app_update 730` as anonymous, then Metamod, MultiAddonManager and
  the csrs package at the pinned versions, and the symlinks.
- Rust for plugin builds: `install --rust` runs rustup for the server user.

### 8.2 Launch

- Environment: `LD_LIBRARY_PATH=game/bin/linuxsteamrt64` (what LinuxGSM sets),
  `CSRS_DATA`, `CSRS_LINK`, `HOME`. Nothing else from the supervisor's own
  environment.
- Arguments: `-dedicated -port … -maxplayers … +map … +exec csrs-main/server.cfg`
  plus `args`, GSLT and Web API key from their files.
- Before every launch: put the Metamod line back into `gameinfo.gi` (CRLF
  kept), check the symlinks, check the package's gamedata offline (8.6).
- The game gets a pty (it reads its console from stdin and behaves as it does
  under tmux). Its own session, so stopping the supervisor's process group
  doesn't kill it before the graceful stop.

### 8.3 Console and logs

- Everything the game prints goes to `logs/console-<date>.log` (ANSI codes
  removed, 14 days kept) and a ring buffer for `logs -f` and the API.
- `console` attaches interactively; several people can watch, one types.
- `exec` writes the line and returns what the game printed in the next
  moments (what `tools/console.sh` does). Once linked, `exec` goes through the
  core instead; exact output capture through tier0's logging listeners is to
  be investigated (§12).
- The supervisor watches the console for lines it understands:
  `MasterRequestRestart` (Steam says the server is out of date), Metamod load
  errors, csrs load errors.

### 8.4 Crashes

On every unexpected exit:

1. `waitpid` gives the signal or exit code; the newest `logs/crash-*.txt`
   names the plugin that was running.
2. Restart after the backoff; the map that was running is passed as `+map`.
3. The core is told why it started (`welcome.start`) and plugins can read it (§9).

Crash loops:

| Pattern | Action |
|---|---|
| The same plugin named in 2 of the last 3 crashes within an hour | **quarantine** it: the core skips it (`cr_plugins list`: "quarantined after 2 crashes, see crash-….txt"), admins are notified; `csrs server quarantine release <plugin>` or `cr_plugins release <plugin>` |
| Crashes within an hour of a csrs upgrade | **roll back** to the previous csrs package, notify |
| 3 crashes in 10 minutes, no plugin named | **safe mode**: start with no plugins loaded |
| Still crashing in safe mode | start **vanilla** (no Metamod line in gameinfo.gi), notify. Players keep a server |
| An hour without a crash | counters reset |

### 8.5 Planned restarts, holds and notices

- Sources: `restart.daily`, CS2 updates, csrs upgrades, admins (`csrs server
  restart`, `cr_restart`, the API), plugins (`ctx.server().restart(...)`).
- When: `now`, `when_empty` (no humans), `when_free` (no holds).
- **Holds**: a plugin says "not now" with a reason (match: while a match is
  live). The supervisor waits for holds up to `max_hold`, then restarts
  anyway with notices. `status` lists the holds and who has them.
- **Notices**: before a planned restart players see a banner/chat message at
  each `notice` step ("Server restarts in 1 minute: CS2 update"), in their
  language; plugins get `#[on_restart_notice]`.
- After a planned restart the server comes back on the same map.

### 8.6 CS2 updates (replaces the LinuxGSM update and the cron watcher)

```
check (every 5 min: Steam Web API UpToDateCheck; console "MasterRequestRestart")
  └─ an update exists
       1. notify admins
       2. wait per `updates.cs2` (holds count for when_free), at most `max_wait`; notices to players
       3. graceful stop
       4. SteamCMD app_update 730
       5. gameinfo.gi; offline check of every signature (core + plugins' gamedata.json)
       6. start; wait for `ready`
       7. checks over the link: selftest, plugin states, gamedata (feed fixes, offsets)
       8. report → instances/main/reports/<build>.txt; summary → notify
       csrs doesn't load → `csrs_broken`: vanilla (default) or stop
```

- Clients on the new version can't join an old server, so updates shouldn't
  wait long; `max_wait` defaults to 2 h.
- The offline signature check moves from `tools/gamedata_check.py` to Rust,
  in a new crate `csrs-gamedata` (gamedata files, pattern parsing and search,
  the CounterStrikeSharp feed and its cache, ELF files on disk). The core
  uses the same crate for its in-memory scan, so both sides agree on what
  "matches exactly once" means. No Python on servers.
- This is where TODO.md's "unattended pipeline" (Stage 4) runs: the
  supervisor already produces the report and the notification it needs.

### 8.7 Upgrading csrs, Metamod and MultiAddonManager

- `upgrade --from <dir|url>` unpacks into `packages/<name>/<version>/`, checks
  it (files, ABI, offline gamedata against the installed CS2), points
  `current` at it, restarts per policy. The previous version is kept.
- After the restart: the same checks as an update. csrs doesn't load or
  crash loops → automatic rollback (8.4).
- For development, `make deploy` becomes: build the package, copy it to
  the VM, `csrs server upgrade csrs --from <dir> --now`.
- Later, when the repository is public: `--from` a GitHub release.

### 8.8 HTTP API and panel

- The listener moves into the supervisor (`[api]`, same auth rules as
  `api.rs` today: loopback without a token, 16+ character token otherwise, no
  browsers without a token).
- Plugin endpoints (`/api/<plugin>/…`) are forwarded to the core over the
  link; the routing code stays in the core (`api.rs` splits into "router" and
  "listener"; the listener stays for manual installs).
- New endpoints owned by the supervisor: `/api/supervisor` (state, versions,
  holds, crashes, updates), `restart`, `stop`, `start`, `update`, `logs`,
  `console` (WebSocket, later).
- While the game is down: `/api/server` answers with the state ("updating
  CS2, back in about a minute") and plugin endpoints return 503 with
  `Retry-After`.
- Later, a web panel served by the supervisor: status, live console,
  players, plugins, the action forms (from `/api/openapi.json`), crash
  reports, updates. Separate plan.

### 8.9 Plugin builds out of the game process

Today the core scans `plugins/` every second from the game thread and runs
cargo as a child of the game. Under the supervisor:

- the supervisor watches the instance's `plugins/` (inotify), builds with
  `csrs-build` (same packaging as today), and sends `load { key, path }`;
- the core only loads, unloads and reports, as it does when a build finishes
  today.

The game thread no longer stats files every second and rustc no longer
competes with the game from inside its process tree. Manual installs keep
today's path, so both live in `csrs-build` and the core picks one.

### 8.10 Crash recovery for matches

- `match` keeps its series state in its store (already journaled, so a crash
  loses nothing).
- With `start = crash` and a live match in its store: load the same map,
  wait for players, restore the last round backup
  (`mp_backup_restore_load_file`), keep the series. Requires
  `mp_backup_round_auto 1` and, with several instances, a per-instance
  `mp_backup_round_file`.
- Limit to state plainly in the docs: clients are disconnected by a crash and
  must reconnect themselves (the game offers a reconnect button). We can't
  pull them back.

### 8.11 Several servers on one machine (later)

- `[instances.<name>]` in `csrs.toml`, each with its port, cfg, data root
  and socket; one shared `game/` and `packages/`.
- One supervisor for all of them; `csrs server -i <name> …`.

### 8.12 Containers and panels (later)

- A Docker image with the supervisor as the entry point (`csrs server run`);
  CS2 in a volume. A Pterodactyl egg on top: the panel's console is the
  supervisor's stdin/stdout, passed through.

### 8.13 Notifications

ntfy and a generic webhook (Discord-compatible): crashes, quarantines,
rollbacks, update reports, "csrs didn't load". This replaces TODO.md's
"Watcher notifications" item.

## 9. For plugins: `csrs::server`

```rust
ctx.server().supervised() -> bool
ctx.server().start() -> &StartInfo
//   StartInfo { reason: Fresh | Planned { reason } | Crash { report, plugin } | Hang | Update { from, to },
//               previous_map: Option<String>, uptime_before: Option<Duration> }
ctx.server().restart(When::WhenEmpty, "map pool changed")?;   // Err(NotSupervised) without a supervisor
ctx.server().hold("live", "a match is live")?;                // host-owned, survives reloads, released on unload
ctx.server().release("live");

#[on_restart_notice]  fn notice(ctx: &mut Ctx, n: &RestartNotice) { … }   // at, reason, kind
#[on_server_stopping] fn stopping(ctx: &mut Ctx) { … }                  // last chance to save, tell players
```

- `restart` and `hold` need a new manifest capability, `server.restart`.
- Holds follow the stateless model: they belong to the host, keyed by
  plugin and id, like timers.
- Admin actions in the core: `cr_restart [now|empty|free] [reason]`,
  `cr_server` (status from the supervisor), as actions (console, chat, menu, API).

## 10. Repository changes

You said nothing is off limits, so this includes cleanup that isn't strictly
about the supervisor.

### New

| What | Contents |
|---|---|
| `crates/csrs-ipc` | messages, framing, heartbeat page; no dependencies beyond serde/libc |
| `crates/csrs-server` | the supervisor (library; `csrs-cli` wires `csrs server`) |
| `crates/csrs-gamedata` | gamedata files, patterns, feed + cache, on-disk ELF scan; from `csrs-core/src/gamedata.rs`, the pattern part of `memory.rs`, and `tools/gamedata_check.py` |
| `crates/csrs-server/tests/fakegame` | a fake `cs2` that speaks the link and can be told to crash, hang, ignore `quit`, print `MasterRequestRestart`: the watchdog's tests run in CI without CS2 |
| `examples/plugins/chaos` | `cr_chaos segv|abort|hang <s>|panic`: for testing the watchdog on the VM. Never in default installs |

### Changed

| What | Change |
|---|---|
| `csrs-core` | `Paths` split (install root / `CSRS_DATA`); `link.rs` (socket thread + heartbeat); `api.rs` split into router and listener; quarantine in the plugin manager; holds; `server` host functions |
| `shim/` | `ServerHibernationUpdate` hook (phase in the heartbeat) |
| `csrs-abi`, `csrs`, `csrs-macros` | `csrs::server`, `#[on_restart_notice]`, `#[on_server_stopping]`, capability `server.restart` (append-only) |
| `csrs-cli` | `server` subcommands; described as "csrs: plugins and servers" |
| `Makefile` | `deploy` = package + `csrs server upgrade` on the VM |
| `tools/uitest.py` | `csrs server exec` / `logs` instead of tmux, LinuxGSM's log path and SSH log tailing |
| `docs/getting-started.md` | starts with `csrs server init` + `install`; the manual install moves to `server-admin.md` ("without the supervisor") |

### Deleted

| What | Replaced by | When |
|---|---|---|
| `PLAN.md` as it is | `docs/architecture.md` (how csrs works now) + `TODO.md` (what's next). The current file mixes dated status logs with the original design: §8 lists crates that don't exist (`csrs-sys`, `csrs-gamedata` as planned, `csrs-proto`, `xtask`, `docker/`), the examples still use `css_`, "Not done yet" lists contradict the status. The research notes and sources move to `docs/design-notes.md` | phase 0 |
| "Standalone gameinfo.gi loader" (roadmap) | the supervisor patches `gameinfo.gi` | phase 0 |
| `tools/console.sh` | `csrs server exec` | phase 1 |
| `tools/cs2_update_watch.sh`, `/etc/cron.d/csrs-watch` on the VM | 8.6 | phase 3 |
| `tools/gamedata_check.py`, `tools/test_gamedata_check.py` | `csrs-gamedata` (with the same tests) | phase 3 |
| `tools/fix_sdk_manifests.py` | packaging in `csrs-build` (Rust), since `csrs server upgrade` checks packages too | phase 3, optional |
| LinuxGSM on the VM | the supervisor under systemd | a week after phase 1 |
| VM leftovers: `addons/counterstrikesharp.log`, `/root/cs2-mods-staging` (CSS backup from 2026-09-28) | — | whenever you say |

Not worth changing: crate names (`csrs-core` is fine), the plugin layout, the
`csrs` CLI's existing commands.

## 11. Phases

Each phase ends with something running on the VM and a "done when". Sizes are
rough, in working days.

### Phase 0: cleanup and spikes (1–2 days)

- PLAN.md → `docs/architecture.md` + TODO.md; drop the standalone loader.
- Spikes on the VM, each answering one unknown from §12, results written
  into this file.

**Done when:** every unknown in §12 has an answer or a fallback.

### Phase 1: `csrs server run` replaces LinuxGSM (4–6 days)

- `csrs-server`: `csrs.toml`, the home layout, `init --game` (adopt),
  launch (env, args, gameinfo.gi, pty), logs, restart with backoff, graceful
  stop, `status/start/stop/restart/console/exec/logs`, `systemd`.
- Core: `CSRS_DATA` (data root split). Nothing else in the core yet.
- `fakegame` tests in CI.
- VM: adopt the existing install, stop LinuxGSM, run under systemd.
  `tools/console.sh` and `uitest.py` moved to `csrs server exec`.

**Done when:** the VM has run under the supervisor for 48 h; `kill -9`,
`cr_chaos segv` and a reboot all come back on their own; `uitest.py` passes.

### Phase 2: the link (4–5 days)

- `csrs-ipc`; core `link.rs` (hello, ready, state, heartbeat, phases incl.
  hibernation); supervisor hang detection and `tgkill` dumps; startup check
  ("csrs didn't load" + reason); graceful stop through `stopping`; `exec` and
  `check` over the link.
- `csrs::server` v1: `supervised`, `start`, `restart`, holds, the two events;
  `cr_restart`, `cr_server`. Notices to players.

**Done when:** `cr_chaos hang 60` is detected within 15 s, the report has
the game thread's stack and the plugin's name, and the server is back;
`csrs server restart --when-free` waits for a match hold and players see the
notices.

### Phase 3: installs, updates, upgrades (5–7 days)

- SteamCMD without root; `install`; Metamod and MultiAddonManager as
  pinned packages; csrs packages, `upgrade`, `rollback`.
- `csrs-gamedata` (core moved onto it; Python checker deleted).
- Update detection, policy, flow, reports; notifications.
- Delete the cron watcher.

**Done when:** a fresh Debian VM goes from nothing to a running csrs server
with `csrs server init && csrs server install` (plus the printed systemd
step); a real CS2 update on the dev VM goes through unattended with a
report and a notification; upgrading to a csrs build that fails to load
rolls back by itself.

### Phase 4: crashes that fix themselves (3–4 days)

- Crash classification, quarantine, safe mode, vanilla fallback, rollback on
  upgrade crashes.
- `StartInfo` to plugins; same-map restarts; `match` crash recovery.

**Done when:** a plugin that crashes the server on map start is quarantined
after the second crash and the server stays up with everything else; a live
match survives `cr_chaos segv` with the score and series restored.

### Phase 5: API in the supervisor (3–4 days)

- Listener in the supervisor, plugin routes over the link, supervisor
  endpoints, answers while the game is down.

**Done when:** `curl /api/server` answers during a restart; `uitest.py`
passes against the supervisor's API; manual installs still have the
in-game listener.

### Phase 6: plugin builds out of the game process (2–3 days)

- inotify watch + builds in the supervisor, `load` over the link.

**Done when:** hot reload is as fast as today or faster and the csrs log has
no `slow` lines from plugin scanning.

### Later

Several instances (8.11), the Docker image and Pterodactyl egg (8.12), the web
panel (8.8), upgrading the supervisor without stopping the game (pass the pty
and socket to the new process: systemd's file descriptor store or re-exec).

## 12. Unknowns to settle first (phase 0 spikes)

| Question | How to find out | If the answer is bad |
|---|---|---|
| Does `cs2 -dedicated` under a plain pty (no tmux) take console input and exit cleanly on `quit`? | a 50-line Rust program on the VM | stdin pipe; or commands only through the core |
| Do game frames run while hibernating? Does `ServerHibernationUpdate` fire? | `sv_hibernate_when_empty 1`, empty server, watch the frame counter | force `sv_hibernate_when_empty 0` (already recommended) |
| Does `tgkill(game thread, SIGABRT)` give a crash report with the game thread's stack? | `cr_chaos hang`, then the signal by hand | gdb when installed; otherwise a report without the stack |
| What does the parent see when CS2 crashes (signal, exit code, delays from the game's own crash handler)? | `cr_chaos segv` under the spike program | time-based detection |
| `UpToDateCheck`: which version format (`PatchVersion` from `steam.inf`), and how soon after a release it says "outdated" compared to SteamCMD's build id | compare at the next CS2 update | SteamCMD `app_info_print` every 15 min |
| Can SteamCMD update while the server runs (does it replace files or write into them)? | inode check across a real update | always stop first (v1 does this anyway; the question only matters for shorter downtime) |
| Can the core capture exactly what one console command printed (tier0 logging listener)? | shim experiment | the time window, as `console.sh` does today |
| Where does CS2 write round backups, and does `mp_backup_round_file` take a path? | a match on the VM | per-instance prefix only |

## 13. Questions for you

1. **Where does the server home live by default?** I'd use `~/csrs` for the
   server user (on the VM: `/home/cs2server/csrs`, with the game moved into
   it rather than downloaded again).
2. **Default CS2 update policy.** I'd use `when_empty`, at most 2 h, holds
   respected inside that window.
3. **When csrs doesn't load after an update:** run vanilla CS2 and notify
   (my recommendation: players keep a server), or stop?
4. **Notifications:** ntfy (phone) or a Discord webhook first?
5. **LinuxGSM on the VM:** remove it a week after phase 1, as in §1?
