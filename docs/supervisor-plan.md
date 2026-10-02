# Plan: csrs below the server (the supervisor)

Status: **built** (2026-10-02), on branch `supervisor`. Below is the plan as it
was agreed (revised twice on 2026-10-02; second review: csrs is one bundle).
How it works now: [architecture](architecture.md); how to run it:
[server-admin](server-admin.md).

## Built, and where it differs from this plan

All phases (0–6) are implemented: crates/csrs-ipc (the link), crates/csrs-server
(`csrs server ...`), crates/csrs-gamedata, crates/csrs-ext and the five
extensions, the core's `link.rs`, the SDK's `csrs::server`, and the match
plugin's hold and crash recovery. The dev VM was rebuilt on it (LinuxGSM and
the cron watcher removed).

Different from the plan:

- **std threads, not tokio.** One thread owns the supervisor's state; the
  pty, the link, HTTP connections and background jobs are threads that send it
  events. The HTTP server is the small hand-written one the core had, moved.
- **Plugin folder watching is a 1 s poll** on the supervisor's builder thread,
  not inotify. It is off the game thread, which was the point.
- **`+servercfgfile csrs-<name>/server.cfg`** instead of `+exec`: CS2 runs it at
  every map start.
- **The console's `exec`** writes to the pty and returns what the game printed
  during `--wait` seconds, or until a line with `--until` text appears. It
  doesn't go through the core (the planned `exec` link message was never used
  and is removed; exact capture through tier0's logging listeners wasn't tried).
- **Builds before a start don't block**: the supervisor waits in a `building`
  state (answering requests) until the builder reports back or
  `[plugins] timeout` passes.
- **A csrs upgrade that doesn't load** (no `hello` within `startup`) is rolled
  back too, not only one that crashes.
- `[updates.csrs]` decides when an upgrade restarts the server (unless
  `upgrade --when` says otherwise), with its `max_wait`.
- **Upgrading the supervisor without stopping the game** (a "later" item) is
  built: `csrs server reload` re-executes the binary in the same process; the
  pty and the game's pid are handed over, the core reconnects and sends its
  holds and state again, and plugins whose build didn't change aren't loaded
  again. `make deploy-supervisor` uses it.
- **A Docker image** (`docker/Dockerfile`, a "later" item): the supervisor is the
  entry point, CS2 and the instance live in a volume; the console on
  stdin/stdout (`CSRS_CONSOLE_STDIO`); a Pterodactyl egg
  (`docker/pterodactyl-egg.json`). Not built or run yet (no Docker access on the
  dev machine).
- **Several servers from one install** (a "later" item): `[instances.<name>]`
  overrides, one supervisor process per instance, CS2 updates coordinated
  through a lock on the install (the updater waits until the others stopped),
  csrs upgrades passed on. Tested on the dev VM with two servers (a coordinated
  update: the second stopped by its policy, waited, both came back).
- **A release channel** (a "later" item): `[updates.csrs] channel`, a manifest
  with version, url and sha256 (`make release`). Packages carry the supervisor
  binary and the supervisor runs that one, so an upgrade (from the channel or
  by hand) updates both halves: the supervisor re-executes into the new binary
  first, then restarts the game. Tested on the dev VM against a local channel.
- **A web panel** (a "later" item) as an extension: csrs-panel (status,
  players, plugins, crashes, live console and events, every plugin action as a
  form; Basic auth). Tried on the dev VM in a browser.
- Extensions shipped: csrs-webhook, csrs-discord, csrs-ntfy,
  csrs-alertmanager, csrs-prometheus. An extension receives the event types
  its `events` in csrs.toml lists (config `types` overrides them).
- Unix socket paths are limited to about 100 characters: a long home needs a
  shorter `[paths] run` (the supervisor says so).

The unknowns of §13, and what the live tests on the dev VM (CS2 1.41.8.8) showed:

| Question | Answer |
|---|---|
| CS2 under a plain pty | works: console input, `quit` (graceful stop in 2 s); `tools/uitest.py` passes 27/27 through `csrs server exec` |
| Steam's UpToDateCheck | takes `PatchVersion` from `steam.inf` as is (`1.41.8.8`) |
| `servercfgfile` | exists in CS2 |
| Frames while hibernating, `ServerHibernationUpdate` | no frames while hibernating; the hook fires both ways; the supervisor shows `hibernating` and doesn't restart (a false hang on waking was found and fixed: a phase change restarts the hang clock) |
| Hang dumps | `cr_chaos hang 60`: caught 15 s after the last frame; gdb wrote every thread's stack (`hang-*.txt`; the VM has `ptrace_scope = 0`, and the game now allows its supervisor's children to attach under Yama 1); then SIGABRT to the game thread: csrs's report named the plugin and `chaos.rs:42` |
| What the parent sees on a crash | the signal; csrs's report names the plugin; the supervisor symbolizes it right after (`chaos.rs:33`) |
| SteamCMD while the server runs | not needed: the server is always stopped first |
| `mp_backup_round_file` | match's prefix works: `match_<id>_roundNN.txt` in `game/csgo/` |

Verified live on the dev VM:

- crash → restart on the same map; the same plugin twice → **quarantined**
  (everything else loaded); `quarantine release` loads it again;
- hang → dump → restart with reason `hang`;
- **holds**: `restart --when free` waited for a plugin's hold and restarted
  right after its release;
- a **CS2 update**, end to end (an older `PatchVersion` faked in steam.inf):
  planned for an empty server, graceful stop, SteamCMD (validate), offline
  gamedata check, start, live checks (selftest, gamedata, plugins), report
  `RESULT: ok`, `update.finished`; the API answered 503 + state meanwhile;
- a **csrs upgrade** (`make deploy`): report ok; a **broken package** (csrs.so not
  an ELF): Metamod's failure seen in 7 s, rolled back, restarted, report with
  the problems, `upgrade.rolled_back`;
- **match recovery**: a live match (bots) crashed with `cr_chaos segv` came back
  at its last round backup (1-0, round 2), paused, still holding restarts;
- **supervisor reload**: same game pid, linked again, no plugin reloaded;
  a config change (extensions) applied by a reload without touching the game;
- **extensions**: csrs-webhook (to a local receiver), csrs-alertmanager (firing
  on the crash, resolved on `server.started`, quarantine alert), csrs-prometheus
  (`/metrics`, crash and restart counters).

Not verified yet: safe mode and the vanilla fallback on the real game (only
against the fake game), restart notices as players see them (needs a person in
game), csrs-discord and csrs-ntfy against the real services, the private i386
loader for SteamCMD on a system without 32-bit libraries (unit-tested), the
Docker image.

---

Today csrs only lives **inside** the game: Metamod loads `csrs.so`, and
everything around the process is held together by LinuxGSM (install, start,
tmux console), a cron script (`tools/cs2_update_watch.sh`), `make deploy` over
SSH and the manual steps in `docs/server-admin.md`.

This plan adds the other half: a **supervisor**, a normal Rust process that
owns the CS2 server process. It installs and updates the game, starts it,
watches it, restarts it, builds the plugins, and keeps what must outlive a
crash (console, logs, the HTTP API, the event stream extensions listen to).
Valve's binary is in the middle; we don't reimplement it.

**csrs becomes one bundle**: the supervisor and the in-game framework are one
product with one version, one release and one install. `csrs.so` is always
started by its supervisor. Splitting them again later stays possible because
they only meet at one documented, versioned boundary (§9).

This is a design for csrs, not a copy of how the dev server is set up today.
The dev server is a test box: it gets rebuilt from scratch with the
supervisor (§11).

```
 systemd (or docker, or a panel)
   └─ csrs server run                          the supervisor
        │  SteamCMD: install / update CS2, Metamod, MultiAddonManager, csrs
        │  plugin builds (before launch and on change), gamedata check, backups
        │  launch: args, env, gameinfo.gi, pty console, logs
        │  watchdog: exit → crash report → restart; hang → stack dump → restart
        │  restarts: scheduled, on update, on request; waits for holds; tells players
        │  HTTP API, event log ──► extensions (Discord, ntfy, Alertmanager, metrics, yours)
        │
        │  run/main.sock     messages both ways (background threads only)
        │  run/main.beat     heartbeat page (the game thread writes one counter)
        ▼
   cs2 (Valve)  ─►  Metamod  ─►  csrs.so  (today's core + plugins, unchanged model)
```

## 1. Principles

1. **Built-in: what keeps the server alive. Extensions: everything that
   reacts to it.** The watchdog, restarts, updates and rollback are in the
   supervisor, because they have to work when everything else is broken.
   Notifications, alerting, metrics, chat bridges, uploads, dashboards are
   **extensions** (§7): separate programs that receive events and call the
   API. csrs ships some of them; anyone can write more. The supervisor has no
   Discord code, no ntfy code, no Alertmanager code.
2. **Everything has a default and everything can be changed.** Paths,
   policies, timeouts, thresholds, launch arguments. A `csrs.toml` that is
   empty (or missing) is a working setup: every key has a documented default,
   `csrs server config` prints the effective configuration with each value's
   origin (default / file), and `csrs server check` refuses invalid values
   with the reason.
3. **One bundle** (§2). Everything that doesn't need game memory leaves
   the game process; what stays inside is what only the game can do.
4. **Keep Metamod.** The supervisor re-adds the `gameinfo.gi` line before
   every launch, which was the reason for a "standalone loader". Metamod
   gives KHook, coexistence with other Metamod plugins, and
   MultiAddonManager (which delivers the UI addon to players). The
   standalone loader comes off the roadmap.
5. **One binary.** `csrs server …` next to the plugin commands
   (`csrs new|check|test|build`).
6. **The supervisor never touches game memory, and the game thread never
   waits on the supervisor.** The core talks to it from a background thread;
   messages reach the game thread through the per-frame queues the API
   already uses. The heartbeat is one atomic store per frame.
7. **No root.** The supervisor and the game run as one unprivileged user;
   the supervisor refuses to run as root. SteamCMD runs without root through a
   private i386 loader (Debian's i386 `libc6` + `libgcc-s1` unpacked next to
   it, the way it already runs on playground). Installing the systemd unit
   is the only root step; the supervisor prints it.
8. **Linux only**, as already decided. **tokio in the supervisor only.**

## 2. One bundle: what it changes

Decided 2026-10-02: csrs is the supervisor plus the framework, together.
Servers where you can only upload `addons/` are not a target. A manual
install (copying `addons/` into `game/csgo/`) is no longer supported.

### Where each part lives

The rule: **the game process keeps only what needs the game's memory or its
thread.** Everything else runs in the supervisor, where it can't stall a
frame, can't be lost in a game crash, and can run while the game is down.

| Part | Today | In the bundle | Why |
|---|---|---|---|
| plugins, hot reload, permissions, stores, UI, actions, settings, menus, events, hooks | core | core | they touch the game |
| HTTP API **listener** | core (`api.rs`, a thread in the game) | supervisor | answers while the game is down; one place for auth; no sockets in the game |
| HTTP API **routes** for plugin actions | core | core, reached over the link | they run plugin code |
| plugin **folder watching** | core, every second **on the game thread** | supervisor (inotify) | nothing on the game thread |
| plugin **builds** (cargo) | core, a child of the game process | supervisor | rustc never competes from inside the game's process tree; plugins are **built before the game starts**, so a fresh server comes up with every plugin ready instead of compiling for minutes after the map loads; a build that fails is reported before a restart, not after |
| gamedata **feed** (downloads from gamedata.cssharp.dev) | core (`ureq` in the game) | supervisor, before launch, checked offline against the game files | no network code in the game; the core reads a prepared file |
| crash report **symbolization** (addr2line) | core, at the next start | supervisor, right after the crash | the report is complete when the event goes out |
| **backups** of stores, configs, permissions | core, once a day | supervisor, when stopped and daily (the stores' journal makes a running copy consistent) | also works while the game is down |
| console log, crash reports, update reports | LinuxGSM, core | supervisor | |

What the core loses: `api.rs`'s listener, `compile.rs`, the folder scan,
`backup.rs`, the feed client and `ureq`, `crash.rs`'s symbolizer. What it
gains: `link.rs` (and the heartbeat).

### The link may drop; the game never does

The supervisor restarts and upgrades itself sometimes. While the link is
down the core keeps the game running exactly as before: holds, events and
restart requests queue (bounded) and are sent when the supervisor is back;
plugin loads wait; nobody is kicked. The core doesn't reach for another
supervisor.

### Without a supervisor at all

If `csrs.so` is loaded without one (`CSRS_LINK` missing: someone ran the game
by hand, or a broken setup), it says so in the console and loads **no
plugins**. It doesn't half-work: a framework without its builds, API and
watchdog would just be a confusing different product.

### What we give up, honestly

- Rented servers and panels where you can't change how the server starts.
- A `csrs.so` that's useful on its own. If we ever want that back, the
  boundary is the link: a small "embedded supervisor" inside the core could
  answer it. Not planned.

## 3. What stays the same

- Plugins, the SDK, the C ABI, the plugin model, hot reload. A plugin written
  today runs unchanged in the bundle.
- `cr_` commands, `crs_` settings, permissions, stores, the UI kit.

New things for plugins are additions (§10); the host interface stays
append-only.

## 4. On-disk layout: the server home

Today everything lives inside the game install (`game/csgo/addons/csrs/`:
binaries, plugins, configs, data, 1 GB of build cache, logs, backups). A
reinstall of CS2 could take it with it, and two servers can't share one game
install.

The default layout (every path can be moved in `[paths]`, §5):

```
~/csrs/                              the server home (default: ~/csrs of the server user)
  csrs.toml
  steamcmd/                          SteamCMD + its private i386 loader
  game/                              CS2 (app 730). Disposable: `csrs server install` restores it
    csgo/addons/csrs     -> packages/csrs/current
    csgo/addons/metamod  -> packages/metamod/current     (+ metamod.vdf)
    csgo/addons/multiaddonmanager -> packages/multiaddonmanager/current
  packages/
    csrs/0.1.0+3e8eb08/              bin/ gamedata/ sdk/  (read-only once unpacked)
    csrs/current -> 0.1.0+3e8eb08    switching it never affects a running server
    metamod/2.0.0-dev+1472/
    multiaddonmanager/1.6.2/
  instances/main/                    everything that is yours; this is what you back up
    plugins/ configs/ data/ backups/ cache/
    cfg/                             server.cfg, map cfgs   (game/csgo/cfg/csrs-main -> here)
    extensions/                      extension state and config files
    logs/                            csrs-*.log, console-*.log, supervisor-*.log, crash-*.txt
    events/                          the event log (§7)
    reports/                         one per CS2 update / csrs upgrade
  secrets/                           GSLT, Web API key, API tokens (0600; never written into csrs.toml)
  run/                               sockets, heartbeat pages (0700)
```

The core's `Paths` splits in two:

- **install root** (`bin/`, `gamedata/`, `sdk/`): next to `csrs.so`, as today;
- **data root** (`plugins/`, `configs/`, `data/`, `cache/`, `logs/`, `backups/`):
  `$CSRS_DATA`, given by the supervisor. Nothing of yours lives in the game
  folder any more.

`gamedata/gamedata.feed.json` (written at runtime) moves to the data root's
`cache/`, so packages stay read-only. Versioned package folders are what make
upgrades safe: `csrs.so` is pinned in memory, so the running server keeps the
old files mapped while `current` already points at the new ones.

## 5. `csrs.toml`

Every key below shows its default; a missing key means the default.

```toml
[paths]                            # all relative to the server home unless absolute
game = "game"                      # point at an existing CS2 install to share or keep it
packages = "packages"
instances = "instances"
steamcmd = "steamcmd"              # or a system SteamCMD: "/usr/games/steamcmd"
secrets = "secrets"
run = "run"

[server]
name = "main"                      # instance name; `server` permission context
port = 27015
maxplayers = 16
map = "de_dust2"                   # first start; after a restart: the map that was running
restore_map = true                 # false: always start on `map`
args = []                          # anything else for the command line, e.g. ["+game_type", "0"]
gslt = "gslt"                      # file in secrets/ (+sv_setsteamaccount); missing file = none
web_api_key = "webapi"             # file in secrets/ (-authkey, for workshop maps)
env = {}                           # extra environment for the game

[watchdog]
startup = "3m"                     # csrs must say hello within this
hang = "15s"                       # no frame for this long while running = hung
map_change = "5m"                  # map loads, workshop downloads
stop_grace = "30s"                 # after `quit`, before SIGTERM; then 10 s before SIGKILL
backoff = ["5s", "15s", "1m", "5m"]
hang_dump = "auto"                 # auto (gdb if installed, else the crash handler) | gdb | signal | off

[crashes]
quarantine = { crashes = 2, of_last = 3, within = "1h" }   # same plugin named → skip it; "off" disables
rollback_after_upgrade = "1h"      # crashes this soon after a csrs upgrade → previous version; "off"
safe_mode = { crashes = 3, within = "10m" }                # no plugin named → start with no plugins; "off"
vanilla_fallback = true            # still crashing in safe mode → start CS2 without csrs/Metamod
reset_after = "1h"

[restart]
schedule = []                      # e.g. [{ at = "05:00", when = "empty" }]
max_hold = "3h"                    # plugins and extensions may delay a restart this long at most
notice = ["5m", "1m", "30s", "10s"]

[updates.cs2]
check_every = "5m"
policy = "when_empty"              # when_empty | asap | when_free (no holds) | window | manual
window = ""                        # policy = window: e.g. "04:00-07:00"
max_wait = "2h"                    # then update anyway, with notices; "" = wait forever
validate = false                   # SteamCMD validate on every update
if_csrs_broken = "vanilla"         # csrs doesn't load after the update: vanilla | stop

[updates.csrs]                     # same keys, for `csrs server upgrade` (and later: a release channel)
policy = "when_empty"

[versions]                         # pinned; `csrs server upgrade` changes them
metamod = "2.0.0-dev+1472"
multiaddonmanager = "1.6.2"

[api]
bind = "127.0.0.1:27080"           # same rules as today: a token for anything but loopback
# token = "api"                    # file in secrets/

[plugins]
watch = true                       # rebuild and reload on change
build_before_start = true          # every plugin built before the game starts
cargo = ""                         # default: ~/.cargo/bin/cargo, then PATH
strip = false                      # no debug info: smaller, but backtraces lose file:line
priority = "idle"                  # idle | low | normal: how builds compete with the game

[gamedata]
feed = "https://gamedata.cssharp.dev/latest.json"   # "" = never

[extensions.<name>]                # §7
```

Rule for what goes where: **the process, files, network and extensions go in
`csrs.toml`; what happens in game stays in `configs/core.toml`.** `api_bind`,
`api_token`, `cargo`, `strip_plugins`, `auto_reload` and `gamedata_feed` move
from core.toml to `csrs.toml` (`[api]`, `[plugins]`, `[gamedata]`).

## 6. Lifecycle and the watchdog

```
            install/update                     crash / killed / hung
  Stopped ───────────────► Starting ──hello──► Loaded ──ready──► Running ◄──┐
     ▲                        │                                │  ▲   │     │
     │                        │ no hello in `startup`          │  │   │ map change
     │                        ▼                                │  │   ▼     │
     │                  csrs didn't load:                      │  └─ ChangingMap
     │                  event + report; vanilla or stop        │      (longer limit)
     │                                                         │
     └──── exited ◄── Stopping ◄── Draining (notices, holds) ◄─┘  restart / update / stop
                         │ quit → stop_grace → SIGTERM → 10 s → SIGKILL
```

| State | How the supervisor knows | Limit | Then |
|---|---|---|---|
| Starting | process up, no `hello` yet | `startup` | "csrs didn't load" with the reason found in the console (Metamod not loaded, csrs failed and why); `if_csrs_broken` |
| Running | the heartbeat frame counter moves | `hang` | dump the game thread's stack, kill, restart |
| ChangingMap | phase written by the core at level shutdown / init | `map_change` | same as a hang |
| Hibernating | phase written by the core (`ServerHibernationUpdate` hook in the shim) | none | no frames run while hibernating |
| Stopping | after `quit` | `stop_grace`, SIGTERM, 10 s, SIGKILL | exited |

**Why a heartbeat page and not messages:** a heartbeat sent from a background
thread would keep coming while the game thread is stuck. The page is written
by the game thread itself, so a stuck game thread is exactly what it shows.

**Hang dumps without gdb:** `hello` carries the game thread's id. On a hang
the supervisor sends `SIGABRT` to that thread (`tgkill`); csrs's crash handler
already writes the faulting thread's backtrace and the plugin that was
running. With gdb installed (`hang_dump = "auto"`), all threads first.

**Crashes:** every unexpected exit is read (`waitpid`'s signal or code, the
newest `crash-*.txt` and the plugin it names), turned into an event, and
followed by a restart after the backoff, on the map that was running. Crash
loops go through `[crashes]`:

| Pattern (defaults) | Action |
|---|---|
| The same plugin named in 2 of the last 3 crashes within an hour | **quarantine**: the core skips it, `cr_plugins list` says why and links the report; `csrs server quarantine release <plugin>` / `cr_plugins release <plugin>` |
| Crashes within an hour of a csrs upgrade | **roll back** to the previous csrs package |
| 3 crashes in 10 minutes, no plugin named | **safe mode**: start with no plugins |
| Still crashing in safe mode | **vanilla**: CS2 without the Metamod line, so players keep a server |
| An hour without a crash | counters reset |

## 7. Extensions

Everything that reacts to the server, outside the watchdog's job:
notifications, alerting, metrics, chat bridges, backups to remote storage,
match results to a website, a tournament system holding restarts.

### Why separate programs

The supervisor is the one part that has to keep working when everything
else fails. Third-party code doesn't run inside it: an extension is its own
process, so a broken Discord bot can't take the watchdog down, and an
extension can be written in any language. Rust authors get a small crate.

### What an extension gets

- **Events**: a stream of everything that happened, in order, each with a
  sequence number, a time, a type and a JSON body.
- **The API**: the same HTTP API as everyone (plugin actions, server status,
  restart, holds), limited by what the extension is allowed (below).

### Events

Two sources, one log (`instances/<name>/events/`, rotated; default 7 days):

| Source | Types (examples) |
|---|---|
| the supervisor | `server.starting`, `server.started`, `server.stopped`, `server.crashed {signal, report, plugin}`, `server.hung {report}`, `csrs.not_loaded {reason}`, `plugin.quarantined`, `restart.scheduled {at, reason, by}`, `restart.held {by, reason}`, `update.available {from, to}`, `update.finished {report, ok}`, `upgrade.rolled_back`, `backup.created {path}` |
| the core and plugins (over the link) | `player.connected`, `player.disconnected`, `map.started`, `plugin.loaded`, `plugin.failed`, and whatever plugins publish: `ctx.events().publish("match.ended", &result)` becomes `match.ended` (namespaced by the plugin) |

Delivery is at least once: an extension tells where it got to, and after a
restart (its own or the supervisor's) it continues from there. That's why
there is a log and not only a live feed: a crash notification must not be
lost because the notifier was restarting at the same moment.

### Two ways to run one

1. **Managed**: declared in `csrs.toml`; the supervisor starts it, restarts it
   with a backoff, gives it its config and a token, and shows it in `status`.

   ```toml
   [extensions.discord]
   run = "extensions/csrs-discord"          # a program (path or command line)
   events = ["server.*", "update.*", "plugin.quarantined", "match.ended"]
   allow = ["events"]                        # what its token may do (below)
   config = { webhook = "discord-webhook" }  # passed as JSON; names of files in secrets/

   [extensions.alerts]
   run = "extensions/csrs-alertmanager"
   events = ["server.crashed", "server.hung", "csrs.not_loaded", "update.finished"]
   config = { url = "http://alertmanager:9093" }
   ```

2. **External**: anything with a token connects to `GET /api/events?since=<seq>`
   (server-sent events) and calls the API. For things that run elsewhere.

### What an extension may do

Its token carries scopes, set in `csrs.toml` (`allow`): `events` (read the
stream; `events:server.*` for some of it), `status`, `actions` /
`actions:match.*` (call plugin actions), `hold` (delay restarts), `restart`,
`console` (run console lines: everything). A managed extension with no
`allow` can only read events.

### What csrs ships

In the repository's `extensions/`, each a small separate program built on
`csrs-ext`:

| Extension | What |
|---|---|
| `csrs-webhook` | POST each event (JSON, or a template) to a URL |
| `csrs-discord` | Discord webhook messages: crashes, updates, match results |
| `csrs-ntfy` | phone notifications through ntfy |
| `csrs-alertmanager` | Prometheus Alertmanager alerts (`/api/v2/alerts`), resolved when the server is back |
| `csrs-prometheus` | a `/metrics` exporter: up, players, frame time, restarts, crashes, plugin states |

`crates/csrs-ext` is the Rust client: connect (managed or external), typed
events for everything above, resume from the last sequence, call actions.
A Discord notifier is about 50 lines on top of it.

**Naming:** "extensions" rather than "add-ons", because `addons/` is
already the game's folder (Metamod, csrs) and `addon/` is the UI addon.

## 8. Features in detail

### 8.1 Install and adopt

- `init` writes the home layout and a `csrs.toml` with nothing in it but
  comments (defaults apply). `--game <dir>` adopts an existing CS2 install
  (moved, or left in place via `[paths] game`); `--import <addons/csrs>`
  moves plugins, configs and data from an old csrs install (like the dev
  server's) into the instance.
- `install`: SteamCMD from Valve, the private i386 loader (or the exact `apt`
  line if that can't work), `app_update 730` as anonymous, Metamod and
  MultiAddonManager at the pinned versions, the csrs package, the symlinks.
  `--rust` installs rustup for the server user (plugins built from source).

### 8.2 Launch

- Environment: `LD_LIBRARY_PATH=<game>/bin/linuxsteamrt64`, `CSRS_DATA`,
  `CSRS_LINK`, `HOME`, `[server] env`. Nothing else from the supervisor's own
  environment.
- Command line: `-dedicated -port … -maxplayers … +map … +exec csrs-<name>/server.cfg`,
  the GSLT and Web API key from `secrets/`, then `args`.
- Before every launch: the Metamod line in `gameinfo.gi` (CRLF kept), the
  symlinks, gamedata (8.10), plugin builds (8.9).
- The game gets a pty (it reads its console from stdin, as under tmux) and
  its own session, so stopping the supervisor's process group doesn't kill it
  before the graceful stop.

### 8.3 Console and logs

- Everything the game prints goes to `logs/console-<date>.log` (ANSI codes
  removed, 14 days kept by default) and a ring buffer for `logs -f` and the API.
- `console` attaches interactively; several people can watch, one types.
- `exec` writes a line and returns what the game printed (through the core
  once it is linked).
- The supervisor recognises some console lines: `MasterRequestRestart`
  (Steam says the server is out of date), Metamod and csrs load errors.

### 8.4 Planned restarts, holds and notices

- Sources: `[restart] schedule`, CS2 updates, csrs upgrades, admins
  (`csrs server restart`, `cr_restart`, the API), plugins, extensions with
  `restart`.
- When: `now`, `when_empty` (no humans), `when_free` (no holds), `at <time>`.
- **Holds**: a plugin or extension says "not now" with a reason (match: while
  a match is live; a tournament system: until the bracket finishes). The
  supervisor waits up to `max_hold`, then restarts with notices. `status`
  lists the holds and who has them.
- **Notices** at each `notice` step, in the player's language; plugins get
  `#[on_restart_notice]`.
- After a planned restart the server comes back on the same map
  (`restore_map`).

### 8.5 Crash recovery for matches

- `match` keeps its series in its store (journaled: a crash loses nothing).
- With `start = crash` and a live match in the store: the same map, wait for
  players, restore the last round backup (`mp_backup_restore_load_file`),
  keep the series. Needs `mp_backup_round_auto 1` and, with several
  instances, a per-instance `mp_backup_round_file`.
- Limit, stated in the docs: a crash disconnects clients and they reconnect
  themselves (the game offers a reconnect button).

### 8.6 CS2 updates

```
check (every check_every: Steam Web API UpToDateCheck; console "MasterRequestRestart")
  └─ update.available
       1. wait per `policy` (when_empty by default), at most `max_wait`; notices to players
       2. graceful stop
       3. SteamCMD app_update 730 (validate if set)
       4. gameinfo.gi; offline check of every signature (core + plugins' gamedata.json)
       5. start; wait for `ready`
       6. checks over the link: selftest, plugin states, gamedata (feed fixes, offsets)
       7. report → reports/<build>.txt; update.finished {report, ok}
       csrs doesn't load → `if_csrs_broken`
```

- `manual` only publishes `update.available`; an admin runs
  `csrs server update`.
- Clients on the new version can't join an old server, which is why
  `max_wait` has a default.
- The offline signature check moves from `tools/gamedata_check.py` to Rust,
  in a new crate `csrs-gamedata` (gamedata files, pattern parsing and search,
  the CounterStrikeSharp feed and its cache, ELF files on disk). The core
  uses the same crate for its in-memory scan, so both agree on what "matches
  exactly once" means. No Python on servers.
- TODO.md's "unattended pipeline" builds on this: the report and the event
  are what it needs.

### 8.7 Upgrading csrs, Metamod and MultiAddonManager

- `upgrade --from <dir|url>` unpacks into `packages/<name>/<version>/`, checks
  it (files, ABI, offline gamedata against the installed CS2), points
  `current` at it, restarts per `[updates.csrs]`. Previous versions are kept
  (default: 3).
- After the restart, the same checks as an update; failure to load or a crash
  loop rolls back (§6).
- For development, `make deploy` becomes: build the package, copy it to the
  VM, `csrs server upgrade csrs --from <dir> --now`.

### 8.8 HTTP API

- The listener is the supervisor's (`[api]`, the same auth rules as today:
  loopback without a token, 16+ characters otherwise, no browsers without a
  token). The core's listener is deleted.
- Plugin routes (`/api/<plugin>/…`, `/api/openapi.json`) are forwarded to the
  core over the link; the router stays in the core.
- Supervisor routes: `/api/supervisor` (state, versions, holds, crashes,
  updates, extensions, plugin builds), `restart`, `stop`, `start`, `update`,
  `hold`, `logs`, `events` (server-sent events), `console`.
- While the game is down, `/api/server` answers with the state ("updating
  CS2") and plugin routes answer 503 with `Retry-After`.
- A web panel is a later, separate plan (it can be an extension too).

### 8.9 Plugin builds and watching

- The supervisor watches the instance's `plugins/` (inotify), builds with
  `csrs-build` (the same packaging as today, at `[plugins] priority`), and
  sends `load { key, path }`; the core loads, unloads and reports, as it does
  when a build finishes today.
- Before every start, all plugins are built (`build_before_start`); the game
  starts with them ready. `csrs server status` shows builds in progress and
  errors; `cr_plugins` still shows them in game.
- Failed builds keep the running version, as today.
- `csrs server plugins build|list|errors` from the shell.

### 8.10 Gamedata before launch

- Before launch the supervisor checks every signature (core and plugins)
  against the game files on disk, takes missing ones from the feed only if
  they match exactly once, and writes the result to the instance's cache with
  where each one came from. The core reads that file and verifies again in
  memory (cheap), with no network.

### 8.11 Several servers on one machine (later)

`[instances.<name>]` with their own port, cfg, data root and socket; one
shared `game/` and `packages/`; one supervisor; `csrs server -i <name> …`.

### 8.12 Containers and panels (later)

A Docker image with the supervisor as its entry point; CS2 in a volume. A
Pterodactyl egg on top: the panel's console is the supervisor's
stdin/stdout, passed through.

## 9. The link between the supervisor and the core

New crate `csrs-ipc`, used by both sides: message types (serde), framing, the
heartbeat page.

- **Transport**: Unix socket `run/<instance>.sock`, path in `$CSRS_LINK`. The
  supervisor listens, the core connects and reconnects. Frames: `u32` length +
  JSON (a few messages a second at most; readable with `socat`).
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
    seq: AtomicU32,          // seqlock for the map name
    map: [u8; 64],
}
```

Core → supervisor:

| Message | When |
|---|---|
| `hello { pid, game_tid, csrs, abi, cs2_build }` | core loaded |
| `ready { plugins: [{key, state, reason}] }` | first plugin loads finished |
| `state { map, humans, bots }` | on change |
| `event { type, body }` | core events and what plugins publish (§7) |
| `hold { id, plugin, reason }` / `release { id }` | a plugin delays restarts |
| `restart { when, reason, plugin }` | a plugin or an in-game admin asks for one |
| `reply { id, … }` | answers to requests |

Supervisor → core:

| Message | What the core does |
|---|---|
| `welcome { instance, start, quarantined }` | remembers why it started; skips quarantined plugins |
| `notice { kind, at, reason }` | tells players; fires `#[on_restart_notice]` |
| `exec { id, line }` | runs a console line, replies with its output |
| `api { id, method, path, query, body }` | today's router, replies `{status, body}` |
| `check { id, what }` | `selftest`, `plugins`, `gamedata` |
| `stopping { grace }` | `#[on_server_stopping]`, flush stores, reply; then `quit` |

## 10. For plugins: `csrs::server` and `csrs::events`

```rust
ctx.server().start() -> &StartInfo
//   reason: Fresh | Planned { reason } | Crash { report, plugin } | Hang | Update { from, to }
//   previous_map, uptime_before
ctx.server().restart(When::Empty, "map pool changed")?;  // queued while the link is down
ctx.server().hold("live", "a match is live")?;           // host-owned like timers; released on unload
ctx.server().release("live");
ctx.events().publish("match.ended", &result)?;          // → extensions as `match.ended`

#[on_restart_notice]  fn notice(ctx: &mut Ctx, n: &RestartNotice) { … }
#[on_server_stopping] fn stopping(ctx: &mut Ctx) { … }
```

- New manifest capabilities: `server.restart` (restart, hold) and
  `events.publish`.
- In-game admin actions: `cr_restart [now|empty|free] [reason]`,
  `cr_server` (supervisor status, holds, last crash, extensions).

## 11. Repository and dev server changes

You said nothing is off limits, so this includes cleanup that isn't strictly
about the supervisor.

### New

| What | Contents |
|---|---|
| `crates/csrs-ipc` | link messages, framing, heartbeat page |
| `crates/csrs-server` | the supervisor (a library; `csrs-cli` wires `csrs server`) |
| `crates/csrs-ext` | the extension client (§7) |
| `crates/csrs-gamedata` | gamedata files, patterns, feed + cache, on-disk ELF scan; from `csrs-core/src/gamedata.rs`, the pattern part of `memory.rs`, and `tools/gamedata_check.py` |
| `extensions/` | `csrs-webhook`, `csrs-discord`, `csrs-ntfy`, `csrs-alertmanager`, `csrs-prometheus` |
| `crates/csrs-server/tests/fakegame` | a fake `cs2` that speaks the link and can crash, hang, ignore `quit`, print `MasterRequestRestart`: the watchdog's tests run in CI without CS2 |
| `examples/plugins/chaos` | `cr_chaos segv|abort|hang <s>|panic`, for testing the watchdog on the VM; never in default installs |

### Changed

| What | Change |
|---|---|
| `csrs-core` | data root from `CSRS_DATA`; `link.rs`; no plugins without a link; `api.rs` keeps the router only; quarantine; holds; events; reads prepared gamedata; loads what the supervisor built |
| `shim/` | `ServerHibernationUpdate` hook |
| `csrs-abi`, `csrs`, `csrs-macros` | `csrs::server`, `csrs::events`, the two handler kinds, the capabilities (append-only) |
| `csrs-cli` | `server` subcommands |
| `csrs-build` | used by the supervisor for plugin builds (no longer by the core) |
| configs | `api_*`, `cargo`, `strip_plugins`, `auto_reload`, `gamedata_feed` move from core.toml to `csrs.toml` |
| `Makefile` | `deploy` = package + `csrs server upgrade` on the VM |
| `tools/uitest.py` | `csrs server exec` / `logs` instead of tmux, LinuxGSM's log path, SSH log tailing |
| `docs/` | getting started is `csrs server init` + `install`; the manual install steps (Metamod line, copying `addons/`) are deleted |

### Deleted

| What | Replaced by | When |
|---|---|---|
| `PLAN.md` as it is | `docs/architecture.md` (how csrs works now) + `TODO.md` (what's next); research notes and sources → `docs/design-notes.md`. The current file mixes dated status logs with the original design, lists crates that don't exist (`csrs-sys`, `csrs-proto`, `xtask`, `docker/`), uses the old `css_` names, and its "not done" lists contradict its status | phase 0 |
| "Standalone gameinfo.gi loader" (roadmap) | the supervisor | phase 0 |
| `tools/console.sh` | `csrs server exec` | phase 1 |
| `tools/cs2_update_watch.sh` and its cron job | §8.6 | phase 1 on the VM (the watcher goes with LinuxGSM), code in phase 4 |
| "Watcher notifications" (TODO.md) | extensions | phase 3 |
| `tools/gamedata_check.py`, `tools/test_gamedata_check.py` | `csrs-gamedata` (same tests) | phase 4 |
| `tools/fix_sdk_manifests.py` | packaging in `csrs-build` | phase 4, optional |
| the core's HTTP listener (`api.rs`: socket, request parsing, auth) | the supervisor's listener | phase 2 |
| `csrs-core/src/compile.rs`, the folder scan in `plugins.rs` | the supervisor's builds and watching | phase 6 |
| `csrs-core/src/backup.rs` | the supervisor's backups | phase 6 |
| the feed client in `gamedata.rs`, `ureq` in the core | gamedata prepared before launch | phase 4 |
| the symbolizer in `crash.rs` | the supervisor, right after the crash | phase 5 |

### The dev server

It's a test box, so no migration care: in phase 1 it's cleared and rebuilt
with the supervisor. LinuxGSM, its config and tmux setup, the cron watcher,
`/root/cs2-mods-staging` (the CounterStrikeSharp backup), the
`counterstrikesharp.log` leftover and the old `addons/csrs` layout all go.
Only the CS2 files are kept in phase 1 (moved into the server home, to avoid
a 60 GB download on a disk with ~30 GB free). In phase 4 the game is deleted
and installed again with `csrs server install`, to test the real path from
nothing. `/root/AGENTS.md` is rewritten for the new layout.

## 12. Phases

Each ends with something running on the VM and a "done when". Sizes are
rough, in working days.

### Phase 0: cleanup and spikes (1–2 days)

- PLAN.md → `docs/architecture.md` + TODO.md; the standalone loader dropped.
- Spikes on the VM for every unknown in §13; results written into this file.

**Done when:** every unknown has an answer or a fallback.

### Phase 1: `csrs server run`, the VM rebuilt on it (4–6 days)

- `csrs-server`: `csrs.toml` with defaults, `config`, `check`, the home layout,
  `init` (`--game`, `--import`), launch, logs, restart with backoff,
  graceful stop, `status/start/stop/restart/console/exec/logs`, `systemd`.
- Core: `CSRS_DATA`.
- `fakegame` tests in CI.
- VM: cleared and rebuilt (§11); `uitest.py` on `csrs server exec`.

**Done when:** the VM runs under the supervisor for 48 h; `kill -9`,
`cr_chaos segv` and a reboot all come back by themselves; `uitest.py` passes.

### Phase 2: the link and the API (5–7 days)

- `csrs-ipc`; core `link.rs` (hello, ready, state, heartbeat, phases incl.
  hibernation, queueing while the link is down); no plugins without a link;
  hang detection and dumps; "csrs didn't load"; graceful stop; `exec` and
  `check` over the link.
- The API listener in the supervisor, plugin routes over the link,
  supervisor routes, answers while the game is down; the core's listener
  deleted.
- `csrs::server` v1, `cr_restart`, `cr_server`, notices.

**Done when:** `cr_chaos hang 60` is caught within 15 s with the game
thread's stack and the plugin's name in the report, and the server is back;
`csrs server restart --when-free` waits for a match hold, and players see the
notices; `curl /api/server` answers during a restart; `uitest.py` passes
against the supervisor's API; restarting the supervisor alone doesn't
disturb a game in progress.

### Phase 3: events and extensions (3–4 days)

- The event log, `/api/events`, scoped tokens, managed extensions (start,
  restart, config, `status`); `csrs::events::publish`.
- `csrs-ext` and the first extensions: `csrs-webhook`, `csrs-discord`,
  `csrs-ntfy`.

**Done when:** a crash on the VM reaches Discord and a phone; killing the
notifier while the server crashes still delivers the message once it's back;
`match.ended` from the match plugin reaches the webhook.

### Phase 4: installs, updates, upgrades (5–7 days)

- SteamCMD without root; `install`; Metamod, MultiAddonManager and csrs as
  pinned packages; `upgrade`, `rollback`.
- `csrs-gamedata` (core moved onto it; the Python checker deleted);
  gamedata prepared before launch, the feed client and `ureq` out of the core.
- CS2 update detection, every `policy`, the flow, reports, events.

**Done when:** the VM's game is deleted and `csrs server install` brings back
a working server; a real CS2 update goes through unattended with a report and
a notification; upgrading to a csrs build that fails to load rolls back by
itself.

### Phase 5: crashes that fix themselves (3–4 days)

- Quarantine, safe mode, vanilla fallback, rollback on upgrade crashes, each
  as configured in `[crashes]`; `StartInfo`; same-map restarts; `match`
  crash recovery; symbolized reports right after the crash.

**Done when:** a plugin that crashes the server on map start is quarantined
after the second crash and the server stays up with everything else; a live
match survives `cr_chaos segv` with score and series restored.

### Phase 6: plugin builds out of the game, and the rest of the extensions (4–5 days)

- Watching and builds in the supervisor, `build_before_start`, `load` over
  the link; `compile.rs`, the folder scan and `backup.rs` deleted from the
  core; backups in the supervisor.
- `csrs-alertmanager`, `csrs-prometheus`.

**Done when:** a fresh start has every plugin loaded within seconds of the
map loading; hot reload is as fast as today or faster; the csrs log has no
`slow` lines from plugin scanning; an Alertmanager alert fires on a hang and
resolves when the server is back.

### Later

Several instances (8.11), the Docker image and Pterodactyl egg (8.12), a web
panel, upgrading the supervisor without stopping the game (pass the pty and
socket to the new process), a csrs release channel for `[updates.csrs]`.

## 13. Unknowns to settle first (phase 0 spikes)

| Question | How to find out | If the answer is bad |
|---|---|---|
| Does `cs2 -dedicated` under a plain pty (no tmux) take console input and exit cleanly on `quit`? | a 50-line Rust program on the VM | stdin pipe; or commands only through the core |
| Do game frames run while hibernating? Does `ServerHibernationUpdate` fire? | `sv_hibernate_when_empty 1`, empty server, watch a frame counter | force `sv_hibernate_when_empty 0` (already recommended) |
| Does `tgkill(game thread, SIGABRT)` give a crash report with the game thread's stack? | a hang, then the signal by hand | gdb when installed; otherwise a report without the stack |
| What does the parent see when CS2 crashes (signal, exit code, delays from the game's own crash handler)? | `cr_chaos segv` under the spike program | time-based detection |
| `UpToDateCheck`: which version format (`PatchVersion` from `steam.inf`), and how soon it says "outdated" compared to SteamCMD's build id | compare at the next CS2 update | SteamCMD `app_info_print` every 15 min |
| Can SteamCMD update while the server runs? | inode check across a real update | always stop first (v1 does anyway) |
| Can the core capture exactly what one console command printed (tier0 logging listener)? | shim experiment | the time window, as `console.sh` does today |
| Where does CS2 write round backups; does `mp_backup_round_file` take a path? | a match on the VM | per-instance prefix only |

## 14. Decided (2026-10-02)

- **csrs is one bundle**: supervisor + framework, one version and one install;
  `csrs.so` loads no plugins without its supervisor; servers where you can
  only upload `addons/` are not a target. Splitting later stays possible at
  the link (§2).
- Everything configurable with defaults (§1.2, §5); `~/csrs` is the default
  home.
- CS2 updates: configurable `policy`, default `when_empty`.
- Notifications, alerting and similar are extensions, not built in (§7).
- The dev server can be cleared and rebuilt freely (§11).
