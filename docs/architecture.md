# How csrs works

csrs is one bundle with two halves:

- **the supervisor** (`csrs server run`, crates/csrs-server): a normal Rust
  process that owns the CS2 process. It installs and updates the game, builds
  the plugins, starts the game on a pseudo-terminal, watches it, restarts it,
  keeps the console and logs, serves the HTTP API and runs extensions;
- **the core** (`csrs.so`: a C++ shim linked with crates/csrs-core), loaded by
  Metamod inside the game. It loads the plugins and gives them the game:
  commands, events, entities, permissions, stores, timers, the UI kit.

Valve's binary is in the middle; csrs doesn't reimplement any of it. The two
halves meet only at **the link** (crates/csrs-ipc), which is versioned, so they
could be split again later.

```
 systemd
   └─ csrs server run                          the supervisor
        │  SteamCMD: CS2, Metamod, MultiAddonManager; csrs packages
        │  plugin builds (before a start and on change), gamedata check, backups
        │  launch: args, env, gameinfo.gi, pty console, logs
        │  watchdog: exit → crash report → restart; hang → stack dump → restart
        │  restarts: scheduled, on update, on request; holds; notices
        │  HTTP API, event log ──► extensions (separate programs)
        │
        │  run/<name>.sock    messages both ways (JSON frames)
        │  run/<name>.beat    heartbeat page (the game thread writes it)
        ▼
   cs2 ─► Metamod ─► csrs.so (shim + core) ─► plugins (native .so)
```

## Where each part lives

The rule: the game process keeps only what needs the game's memory or its
thread; everything else runs in the supervisor, where it can't stall a frame,
isn't lost in a game crash and runs while the game is down.

| Part | Lives in |
|---|---|
| plugins, hot reload, permissions, stores, UI kit, actions, settings, menus, events, hooks | core |
| HTTP API listener and its auth | supervisor |
| HTTP API routes for plugin actions (`/api/<plugin>/...`, the plugin part of `/api/openapi.json`) | core, reached over the link (the supervisor adds its own routes to the OpenAPI description) |
| watching `plugins/` and building plugins (cargo) | supervisor |
| gamedata: signatures checked against the files, fixes from the feeds | supervisor, before launch and every `[gamedata] recheck` while some are broken (the core reads the result and checks it again in memory, for itself and for each plugin's own `gamedata.json`) |
| crash reports | written by the core's signal handler; symbolized by the supervisor |
| backups | supervisor |
| console, logs, event log, extensions | supervisor |

## The link

**Transport**: a Unix socket. The supervisor listens on the path it passes in
`$CSRS_LINK`; the core connects from a background thread and reconnects when
the supervisor restarts. Each message is a little-endian `u32` length and JSON
(`FromCore`, `ToCore` in crates/csrs-ipc). The game thread never waits on it:
messages out are queued (kept while the link is down), messages in are handled
on the game thread once per frame.

**The heartbeat page**: a 4 KiB file (`$CSRS_BEAT`) both processes map. The
game thread adds one to a frame counter every frame; the supervisor reads it.
A heartbeat sent from a background thread would keep coming while the game
thread is stuck; this one can't. The page also carries the game thread's id
(for hang dumps), the phase (loading, running, changing map, hibernating,
stopping; the shim hooks `ServerHibernationUpdate`) and the player counts
(for supervisors before the counts came only with `state`).
Every field is a single atomic, so a game that dies mid-write can't leave the
supervisor waiting on it; both sides refuse a page of another version.

| Core → supervisor | When |
|---|---|
| `hello` | connected: pid, game thread id, csrs and ABI version, CS2 build |
| `plugins` | the first plugin loads finished (`ready`), and on every change |
| `state` | map or players changed (where the supervisor takes the player counts from) |
| `event` | core events and what plugins publish |
| `hold` / `release` | a plugin delays planned restarts |
| `restart` | a plugin or an in-game admin asks for one |
| `build` / `unquarantine` | `cr_plugins load/reload/release` |
| `reply` | the answer to a request |

| Supervisor → core | What the core does |
|---|---|
| `welcome` | remembers why this process started (`StartInfo`) and the quarantined plugins |
| `notice` / `notice_cancelled` | tells players (chat, center) and runs `#[on_restart_notice]` |
| `api` | runs the route, replies with status and JSON |
| `check` | `selftest`, `gamedata`, `plugins` (after updates and upgrades) |
| `stopping` | runs `#[on_server_stopping]`, flushes stores, replies |
| `load` / `unload` / `build` | loads a built plugin, unloads a deleted one, shows build state |
| `quarantined` | unloads newly quarantined plugins, asks for released ones |
| `status` | the supervisor's status (`csrs_ipc::status::Status`, the JSON of `GET /api/supervisor`), every 5 s (`cr_server`, `ctx.server().status()`) |

The game is started with `$CSRS_DATA` (the instance folder) as the core's data
root. Without `$CSRS_LINK` the core loads no plugins.

## On disk

```
~/csrs/                     the server home
  csrs.toml                 the supervisor's settings
  cs2/game/{bin,csgo}       CS2; csgo/addons/csrs -> packages/csrs/current/addons/csrs
  packages/csrs/<version>/  addons/csrs/{bin,gamedata,sdk}, addons/metamod/csrs.vdf, VERSION
  instances/<name>/         plugins/ configs/ data/ cache/ logs/ backups/ cfg/ events/ reports/
  secrets/  run/  steamcmd/
```

The core's paths split in two: the **install root** (`addons/csrs`, a link to
the package: `bin/`, `gamedata/`, `sdk/`) and the **data root**
(`$CSRS_DATA`). What both sides know about these files (the instance folder,
where a plugin's store and settings are, backup names, the package layout,
the crash report format) is stated once, in `csrs_ipc::layout`. Package versions sit side by side: `csrs.so` stays pinned in
memory while running, so switching `current` never affects the running
server; the next start loads the new one. Details: [server-admin.md](server-admin.md#the-server-home).

## The supervisor inside

One thread owns all state (`supervisor::Sup`, split by feature into
`supervisor/{process,core_link,planner,updates,handoff,requests,status,state}.rs`).
Everything else sends it events over a channel: the game's output (a thread
reads the pty), the game's exit (a thread waits on the child), link messages,
API and control-socket requests, background jobs (update checks, SteamCMD,
builds, the preflight with its gamedata scan, package installs, backups, gdb
dumps). The main loop never waits on any of them. Every 250 ms it does its
periodic work: heartbeat and hang checks, the stop sequence, planned restarts
and notices, schedules, update checks, extensions, backups. std threads
throughout, no async runtime.

The API's routes are one table (`routes.rs`: method, path, scopes, handler,
description): it decides who may call each route and generates the
supervisor's half of `/api/openapi.json`. Every other `/api/...` path is the
core's, forwarded over the link.

- **Starting**: `[plugins] build_before_start` builds everything first (the
  supervisor stays responsive meanwhile, state `building`), then the
  preflight on a job thread: the package links, the Metamod line in
  `gameinfo.gi`, MultiAddonManager's cfg, gamedata. The game gets a pty of its own, its own
  session, a clean environment (`LD_LIBRARY_PATH`, `$CSRS_*`) and
  `+servercfgfile csrs-<name>/server.cfg`.
- **Watching**: no `hello` within `startup` → `csrs.not_loaded`; the frame
  counter standing still for `hang` while running (or `map_change` while a map
  loads) → hang: gdb dump if available, `SIGABRT` to the game thread
  (`tgkill`) so the crash handler writes its stack, SIGKILL if it doesn't end.
- **Exits**: a planned stop goes to what was planned next (restart, update,
  stay stopped, exit); an exit with code 0 is restarted at once; a crash or
  hang is recorded, the crash-loop rules run (quarantine, rollback, safe mode,
  vanilla) and the restart waits for the backoff.
- **Builds**: a builder thread polls `plugins/` once a second, waits until a
  changed source stops changing, builds with crates/csrs-build (the same
  packaging as `csrs build`, `--locked` with the plugin's Cargo.lock, at idle
  priority), copies the library to `cache/built/<name>.so` and sends `load`.
  After a reconnect it sends every good build again.

## The core inside

### Plugin binary contract

- A plugin `.so` exports **one** symbol: `csrs_plugin_entry(host: *const HostApi, id: u32) -> *const PluginDescriptor`
  (plus optional `csrs_plugin_manifest` and `csrs_plugin_build`, read before
  any plugin code runs).
- **`HostApi`** is a `#[repr(C)]` table of `extern "C"` functions. It starts
  with `size` and `version` and is append-only (`ABI_VERSION` = 2). Each
  plugin gets its own copy, in which the functions of capabilities its
  manifest doesn't declare are replaced by refusing stubs.
- **`PluginDescriptor`**: name, version, author, declared permissions, and a
  handler table `{ kind, name, permission, usage, fn }`. Every handler has the
  signature `extern "C" fn(call: *mut RawCall) -> i32`; the SDK generates typed
  wrappers and wraps each one in `catch_unwind`.
- The host copies every string and all metadata; it keeps only the handler
  table, rebuilt on each load.
- Event arguments and entity pointers are valid only during the call; to keep
  an entity, plugins store an `EntityRef` (index + serial).

### Threading

- Engine access happens only on the game thread; `Ctx` and entity types are
  `!Send`.
- A plugin that uses async gets its own tokio runtime inside the plugin, shut
  down and joined before unload. Results come back with
  `ctx.post("handler", payload)`, queued for the next frame.
- The core has one queue of work for the start of the next frame
  (`state::later`): what players ask for (commands, menu picks, UI clicks,
  so a slow plugin costs a slow frame instead of a kick), plugins' `post`s and
  `run_command`s, and console lines logged on other threads. Work on the game
  thread over `log::SLOW_MS` (half a tick) is logged, the host's and plugin
  handlers' alike.

### Load, hot reload, unload

```
the supervisor sends load { key, lib, source }
  [game thread, next frame]
    1. copy to cache/loaded/<key>-<stamp>-<n>.so; dlopen; read the manifest;
       check dependencies and the csrs version; call the entry; check the ABI
       └─ any failure: the old version keeps running, the error is reported
    2. old: Unload handlers, shutdown (threads joined), its game-thread TLS
       destructors run
    3. host: drop old registrations (`plugins::plugin_gone`, the one place
       every per-plugin registry lets go), register the new handler table,
       timers find their handlers again by name
    4. new: Load handlers (with `is_reload()`)
    5. dlclose the old copy; /proc/self/maps tells if it stayed mapped
```

- Every build is loaded under a unique file name, so the new code always
  loads even if an old copy is pinned.
- Plugins are linked with `-Bsymbolic`, so libstd's thread-local destructor and
  pthread-key registrations bind to the SDK's hooks: destructors registered on
  the game thread run at unload and glibc really unmaps old copies (1,500
  reloads with flat memory and one mapped copy).
- Dependencies decide load order; a missing or wrong-version required
  dependency keeps a plugin from loading, with the reason; a required plugin
  can't be unloaded by hand.
- Each plugin the supervisor told about has one state besides the version it
  runs (`plugins::Lifecycle`: found, compiling, failed, blocked, unloaded by
  an admin); `cr_plugins` and `/api/plugins` show it.
- A plugin can't be called by a name csrs uses where plugin names go:
  `csrs`, `core` (the core's gamedata), the core's API routes (`server`,
  `plugins`, `openapi.json`) and the namespaces of csrs's events (`server`,
  `player`, `plugin`, `map`, `update`...). Such a plugin is blocked, with the
  reason.
- A button a plugin draws may run the host's `@csrs:` actions only for that
  plugin (its actions, groups, its tile) or to move around the menu; one that
  names another plugin's handler or answers the host's own forms is refused.

### State

| API | Lifetime | Backed by |
|---|---|---|
| `ctx.kv()` | survives reloads; lost on restart | host memory |
| `ctx.store()` | survives restarts | journaled JSON file in the plugin's `data/` |
| `ctx.player(p).data()` | until disconnect | host memory |
| config (`#[derive(csrs::Config)]`) | `config.toml` in the plugin folder + `crs_<plugin>_<setting>` console variables | file |
| `ctx.schedule_*` | survives reloads | host scheduler, by handler name |
| `ctx.server()` | per process | the supervisor (start info, restarts, holds) |

Values are serialized with MessagePack (named fields), so a new plugin version
reads what the old one wrote (`#[serde(default)]` for new fields).

### Permissions

LuckPerms semantics (crates/csrs-perms, pure Rust): dotted nodes, `*` only as
a whole last segment, `-node` = false, groups with weights and inheritance,
contexts (`server`, `map`, ...), expiry, meta (`immunity`). Resolution per
(player, contexts), cached: the user's own nodes, then parent groups
depth-first by weight, then `default`; first match wins; an exact node beats
any wildcard, the most specific wildcard wins otherwise; then the
plugin-declared default (`true`, `false`, `op`, `not_op`); otherwise deny.
The server console passes every check.

### Engine surface

| Area | How | Where |
|---|---|---|
| Lifecycle | `Load/Unload`, level init/shutdown, `GameFrame`, `ServerHibernationUpdate` | shim |
| Players | ClientConnect / PutInServer / Disconnect hooks; controller = slot + 1, pawn by handle | shim hooks → core |
| Entities | `IEntityListener`; entity list walk; handle ↔ pointer | shim + core |
| Schema | field offsets by name at runtime, networked-field state changes | shim traversal, core cache, generated SDK classes |
| Events | listeners + a pre-hook on `FireEvent` (manager found through `LoadEventsFromFile`) | shim + core |
| Commands | `ConCommand`s, `DispatchConCommand` hook for listeners, chat triggers | shim + core |
| ConVars | create, read, write, replicate to one client | shim |
| Usermessages | protobuf encoded in Rust, posted by the shim | shim + core |
| Misc | CheckTransmit, TakeDamage, entity outputs, traces, sounds, voice, custom HUD | gamedata signatures / vtables |
| Gamedata | `gamedata.json` (signatures + offsets), RTTI vtable lookup, on-disk and in-memory pattern scans (crates/csrs-gamedata) | supervisor + core |

### Schema and events codegen

`tools/schemagen/gen.py` turns a schema dump (`schema/server.json`, about 750
classes and 540 enums) and the game's event files into the SDK's generated
classes, enums and typed events (`crates/csrs/src/schema/`,
`crates/csrs/src/events.rs`). The event files (`core`, `game` and
`mod.gameevents`) are Valve's, so they are not in the repository. `gen.py`
downloads them from SteamTracking/GameTracking-CS2 at a pinned commit into
`schema/gameevents/` (ignored by git) and checks each file's hash. Only event
names, key names and key types go into the generated code. Offsets are never baked in: each field is looked
up by name through the host at first use and cached; setters on networked
fields notify the engine.

## Crash handling

The core installs handlers for SIGSEGV, SIGBUS, SIGILL, SIGFPE and SIGABRT.
The handler only does async-signal-safe things (everything is prepared in
advance, shared state is only *tried*) and writes `logs/crash-<time>.txt`: the
signal, the plugin whose handler was running on that thread, a backtrace, the
versions, the loaded plugins and the last log lines; then the signal goes on
to the previous handler. The supervisor reads the report when the process
ends, symbolizes it with `addr2line`, applies the crash-loop rules and tells
the next process why it started (`welcome.start`).

## Events and extensions

The supervisor keeps an event log (numbered, in daily JSON-lines files) of its
own events and those the core forwards. Extensions read it from
`GET /api/events?since=<seq>` (server-sent events) and continue where they
stopped, so nothing is lost when an extension restarts. A managed extension is
a separate process the supervisor starts with its own token (scoped by
`allow`), its config as JSON and a state folder; crates/csrs-ext is the client
library the bundled extensions (`extensions/`) are written with. The event
wire format, the types csrs publishes with their bodies, the type filter and
the environment an extension gets live in `csrs_ipc::event`, so the
supervisor, the core and the extensions share one definition.

## The bundle and instances

A csrs package (`make package`: `addons/`, `VERSION`, and the `csrs` binary)
is both halves at one version. The supervisor runs the binary of the package
in use (re-executing into it at start and after an upgrade, in the same
process, so the game keeps running), so installing a package, by hand or from
`[updates.csrs] channel`, updates the supervisor and, at the next game start,
the core. Several instances (`[instances.<name>]`) share one CS2 install and
the packages; each has its own supervisor process; a lock file on the install
(`.csrs-update.lock`) makes one of them update CS2 while the others are
stopped.

## Repository layout

```
shim/                C++: the Metamod plugin object, KHook hooks, hl2sdk glue
crates/csrs-core     the core: plugin manager, commands, events, perms, stores, scheduler, UI kit, link
crates/csrs-ipc      the link: messages, framing, the heartbeat page
crates/csrs-server   the supervisor (csrs server ...)
crates/csrs-gamedata gamedata files, patterns, on-disk checks, the CounterStrikeSharp feed
crates/csrs-abi      everything core and plugins agree on: the C ABI, the UI, action, settings and
                     supervisor (StartInfo, notices, server requests) wire formats, capabilities,
                     languages, command splitting and refusals, HUD clicks, chat colours,
                     player selectors
crates/csrs          the plugin SDK
crates/csrs-macros   #[action], #[command], #[event], ... proc macros
crates/csrs-perms    the permission engine
crates/csrs-build    plugin manifests and packaging (shared by the supervisor and `csrs build`)
crates/csrs-cli      the `csrs` binary: plugin tools + `csrs server`
crates/csrs-ext      the extension client
crates/csrs-util     helpers every crate shares: atomic files, set-aside loading, time, durations
extensions/          csrs-webhook, csrs-discord, csrs-ntfy, csrs-alertmanager, csrs-prometheus
gamedata/            the core's signatures and offsets
addon/               the csrs_ui Panorama addon (client side of the UI kit)
plugins/             match, practice, inventory, admin
examples/plugins/    demo, stress, econ, showcase, uitest, hello.rs, chaos.rs
tools/               schemagen, panorama compiler, uitest.py, ci.sh
```

Why things are the way they are: [design notes](design-notes.md). The plan the
supervisor was built from: [supervisor-plan.md](supervisor-plan.md).
