# Running a server

For server owners. csrs is one bundle: the **supervisor** (`csrs server ...`)
installs CS2, Metamod, MultiAddonManager and csrs, starts the game, watches
it, restarts it and updates it; the **framework** runs inside the game and
loads the plugins. Installing from nothing: [getting started](getting-started.md).
How the two halves work together: [architecture](architecture.md).

`csrs.so` only works under its supervisor: started by hand (without the
supervisor's `$CSRS_LINK`), it says so in the console and loads no plugins.

## The commands

`csrs server help` is the reference. All of them take `--home <dir>`
(default `~/csrs`, or `$CSRS_HOME`).

| Command | What it does |
|---|---|
| `init [--game <CS2 install>] [--import <old addons/csrs>]` | make a server home; use an existing CS2 install; take plugins, configs and data from an old install |
| `install [--package <dir\|.tar.gz>] [--validate] [--rust] [--no-game] [--force]` | SteamCMD, CS2, Metamod, MultiAddonManager, the csrs package, the `gameinfo.gi` line; `--rust` installs Rust for building plugins; `--force` even while the supervisor runs |
| `systemd [--user <name>]` | print a systemd unit (installing it is the one step that needs root) |
| `config` | every setting in effect, each marked `# default` unless csrs.toml sets it |
| `instances` | the servers of this home ([below](#several-servers-from-one-install)) and their state |
| `instance add <name> [--port <n>] [--api <addr:port>]` | another server from the same CS2 install (an `[instances.<name>]` section and its folder) |
| `check` | csrs.toml, the files, versions, gamedata (every signature checked against the game files) |
| `run` | the supervisor, in the foreground (systemd runs this; it refuses to run as root unless `CSRS_ALLOW_ROOT` is set) |
| `status [--json]` | state, map, players, frame time, versions, holds, planned restarts, plugins, last crash |
| `start` / `stop [reason]` | start or stop the game (a stopped server stays stopped until `start` or `restart`: across supervisor restarts, updates, upgrades and scheduled restarts; during a CS2 update both wait for it to finish) |
| `reload` | restart the supervisor itself (a new `csrs` binary, a changed csrs.toml): the game keeps running |
| `restart [--when now\|empty\|free] [--in 5m] [reason]` | plan a restart (below) |
| `cancel` | call off a planned restart or update |
| `console` | the game's console: watch it and type commands; Ctrl-D leaves |
| `exec <line>... [--wait <s>] [--until <text>]` | run console lines and print what they printed during `--wait` seconds (default 1.5), or until a line containing `<text>` |
| `logs [-f] [-n N] [--supervisor]` | the console's last lines (`-f` follows), or the supervisor's log |
| `events [-f] [-n N] [--types a.*,b]` | the event log (below) |
| `update [--check]` | update CS2 now, or only ask Steam |
| `upgrade --from <dir\|.tar.gz> [--when now\|empty\|free]` | install a csrs package; the server restarts with it (when: `[updates.csrs]` unless given) |
| `rollback` | back to the previous csrs version |
| `plugins [build <name>]` | plugin builds and their errors; build one again |
| `backup` | back up now (refused with `[backups] enabled = false`) |
| `crashes [clear]` | the crash history, quarantined plugins, safe mode; `clear` forgets it (the next start is normal again) |
| `quarantine release <plugin>` | let a quarantined plugin load again |
| `hold <id> <reason>` / `release <id>` | delay planned restarts / stop delaying them |
| `extensions` | managed extensions and their state |

Commands other than `init`, `install`, `run`, `systemd`, `config` and `check`
talk to the running supervisor through its control socket
(`run/<instance>.ctl`, only this user can open it). Unix socket paths are
limited to about 100 characters: a home deep in the file system needs a
shorter `[paths] run`.

`reload` replaces the supervisor process with its binary again (same process
id, so systemd doesn't notice): the game's console and process are handed
over, the core reconnects and sends its holds and state again, and plugins
whose build didn't change aren't loaded again. Use it after installing a new
`csrs` binary or changing csrs.toml (a planned restart and a report in
progress carry on, the admin's and extensions' holds stay, and a start
waiting after a crash keeps its reason and the rest of its backoff). Changes to the csrs package itself need `upgrade` (the game loads
`csrs.so` at start).

In game (permissions in brackets): `cr_restart [now|empty|free] [reason]`
(`csrs.server.restart`, default: when empty), `cr_server`
(`csrs.server.status`: how the server started, planned restarts, holds,
quarantined plugins).

## The server home

```
~/csrs/
  csrs.toml                     the supervisor's settings (below)
  cs2/                          CS2 (SteamCMD's install folder: game/bin, game/csgo)
  steamcmd/                     SteamCMD (+ a private 32-bit loader if the system has none)
  packages/csrs/<version>/      csrs packages; current -> one of them, previous -> the one before
  packages/metamod/, packages/multiaddonmanager/
  instances/main/               everything that is yours (back this up)
    plugins/                    the plugins (folders, .rs files, .so files)
    configs/                    core.toml, permissions.toml, menu.toml, command_overrides.toml, commands.toml, modes.toml, lang/
    data/                       stores of single-file plugins
    cfg/                        server.cfg (runs at every map start), map cfgs
    cache/                      plugin builds, prepared gamedata
    logs/                       console-*.log, supervisor-*.log, csrs-*.log, crash-*.txt, hang-*.txt (mode 0700)
    backups/<YYYYMMDD>/         daily backups (mode 0700)
    events/                     the event log (mode 0700)
    reports/                    one report per CS2 update and csrs upgrade (latest.txt) (mode 0700)
    extensions/<name>/          each extension's own folder
    supervisor-state.json       crash history, quarantine, last map
  secrets/                      one file per secret (GSLT, tokens, webhooks), mode 0700
  run/                          sockets and the heartbeat page
```

The game sees csrs through links the supervisor keeps in place:
`cs2/game/csgo/addons/csrs` points at `packages/csrs/current/addons/csrs`, and
`cs2/game/csgo/cfg/csrs-main` at `instances/main/cfg`. The CS2 folder is
disposable: `csrs server install` puts it back.

## csrs.toml

Every key has a default; an empty file is a working setup. `csrs server config`
prints all of them, `csrs server check` refuses bad values with the reason
(unknown keys are refused too, so typos don't go unnoticed). Durations are
written `"15s"`, `"5m"`, `"2h30m"`, `"1d"` (a bare number is seconds); `""`,
`"off"` or `"never"` turns a limit off: `startup` never gives up on csrs,
`stop_grace` waits for the game to quit by itself, `plugins.timeout` waits for
every build, `max_wait` waits as long as it takes. Keys an older csrs.toml may
still set but nothing reads (`[updates.cs2] channel`, `[updates.csrs] window`,
`validate`, `if_csrs_broken`, `[crashes.safe_mode] of_last`) load fine and
are noted by `csrs server check` and in the log.

| Section | Keys (default) |
|---|---|
| `[paths]` | `game` (`"cs2"`), `packages`, `instances`, `steamcmd`, `secrets`, `run`: relative to the home, or absolute (`game` can point at an existing install) |
| `[server]` | `name` (`"main"`: the instance, and the `server` permission context), `ip` (`"0.0.0.0"`), `port` (27015), `maxplayers` (16), `map` (`"de_dust2"`: the first start), `restore_map` (true: after a restart, the map that was running), `args` (`[]`: anything else for the command line), `gslt` (`"gslt"`: file in secrets/ with the Game Server Login Token), `web_api_key` (`"webapi"`: file in secrets/, `-authkey` for workshop maps), `env` (`{}`), `no_hibernation` (true: `sv_hibernate_when_empty 0`), `reload_empty_map` (`"2h"`: while empty, load the map again once it has run this long, below), `round_backups` (true: `-allow_round_backup_files`, which CS2 needs since 2026-10-14 to write the round backups match's `!restore` uses) |
| `[addons]` | `client` (`["3810441827"]`, the csrs UI addon: workshop items every player downloads), `server` (`[]`: items the server mounts), `extra` (more lines for MultiAddonManager's cfg) |
| `[watchdog]` | `startup` (`"3m"`: csrs must connect within this), `hang` (`"15s"`: no frame for this long = hung), `map_change` (`"5m"`: the limit while a map loads), `stop_grace` (`"30s"`: after `quit`, before SIGTERM), `backoff` (`["5s", "15s", "1m", "5m"]`: waits between restarts after crashes), `hang_dump` (`"auto"`: gdb if installed, then the crash handler; `"gdb"`, `"signal"`, `"off"`) |
| `[crashes]` | `quarantine` (`{ enabled = true, crashes = 2, of_last = 3, within = "1h", new_for = "1d" }`), `rollback_after_upgrade` (`"1h"`), `safe_mode` (`{ enabled = true, crashes = 3, within = "10m" }`), `vanilla_fallback` (true), `reset_after` (`"1h"`), `keep_reports` (50: crash reports and hang dumps kept, and crashes in the history) |
| `[restart]` | `schedule` (`[]`, e.g. `[{ at = "05:00", when = "empty", max_wait = "2h" }]`), `max_hold` (`"3h"`: how long holds may delay a restart), `notice` (`["5m", "1m", "30s", "10s"]`: what players are told before a planned restart) |
| `[updates.cs2]` | `check_every` (`"5m"`), `policy` (`"when_empty"`; `asap`, `when_free`, `window`, `manual`), `window` (`""`, for `policy = "window"`: `"04:00-07:00"`), `max_wait` (`"2h"`), `validate` (false), `if_csrs_broken` (`"vanilla"`: keep CS2 running without csrs; or `"stop"`) |
| `[updates.csrs]` | `policy` (`"when_empty"`; `asap`, `when_free`, `manual`) and `max_wait` (`"2h"`): when an upgrade restarts the server (`upgrade --when` overrides it); `channel` (`""`): a release manifest to install new versions from (below); `check_every` (`"5m"`) |
| `[versions]` | `metamod` (`"2.0.0-git1494"`), `multiaddonmanager` (`"1.7.5"`), `multiaddonmanager_runtime` (`"steamrt3"`): the versions csrs is tested with, pinned in crates/csrs-server/pinned.toml; `keep` (3 csrs versions kept) |
| `[steamcmd]` | `app` (730; the core looks up gamedata fixes by app 730's build), `beta` (`""`), `i386_debs` (Debian's i386 libc6 and libgcc-s1, for systems without 32-bit libraries), `download` (SteamCMD's tarball) |
| `[api]` | `bind` (`"127.0.0.1:27080"`; `""` = off), `token` (`""`: file in secrets/ with the admin token), `max_connections` (256: connections served at once, open event and console streams included; more are closed right away) |
| `[plugins]` | `watch` (true: rebuild and reload on change), `build_before_start` (true), `start_with_last_builds` (true: when every plugin has a build from before, start with those and rebuild behind; each hot-reloads when ready), `cargo` (`""`: ~/.cargo/bin/cargo, then PATH), `strip` (false: no debug info, smaller but backtraces lose file:line), `priority` (`"idle"`; `low`, `normal`: how builds compete with the game for the CPU), `timeout` (`"15m"`) |
| `[gamedata]` | `feed` (`"https://gamedata.cssharp.dev/latest.json"`; `""` = never; a gamedata file's own `feeds` are tried first), `recheck` (`"30m"`: while signatures are broken, look at the feeds again and reload the plugins that got fixes; csrs's own fixes restart the server when it's empty; `"off"`) |
| `[backups]` | `enabled` (true), `daily` (`"04:30"`), `keep_days` (7) |
| `[logs]` | `keep_days` (14), `events_keep_days` (7) |
| `[extensions.<name>]` | `enabled` (true), `run`, `events`, `allow`, `from_start` (false), `config`, `env` (below) |
| `[instances.<name>]` | another server from the same install: only what differs, e.g. `[instances.retake.server] port = 27016` (below) |

What happens in game stays in the instance's `configs/core.toml`: command
prefix and chat triggers, the `server` permission context, the UI kit, and
how much players may ask for. Each player may make `player_requests` (10) a
second and `player_burst` (20) at once (commands, menu picks, UI clicks); more
are skipped and they are told. Everybody's together start until they took
`player_frame_ms` (8) of a frame, the rest wait for the next ones. 0 turns a
limit off.
Secrets are always files in `secrets/`, never values in csrs.toml.

## Restarts, holds and notices

A restart can be asked for by an admin (`csrs server restart`, `cr_restart`,
the API), a schedule (`[restart] schedule`), a CS2 update, a csrs upgrade, a
plugin (`ctx.server().restart`) or an extension with the `restart` scope. It
happens:

- `now`: right away;
- `empty`: when no human is on;
- `free`: when nothing holds it.

`--in 5m` (or a schedule's `max_wait`, an update's `max_wait`) sets a deadline:
then it happens anyway. While people play, they are told at each `notice`
step ("Server restart in 1 min: ..."), in their language, and plugins get
`#[on_restart_notice]`. A `free` restart waits at most `[restart] max_hold`.

**Holds**: a plugin or extension says "not now" with a reason (the match plugin
holds while a match is running). `status` lists them; `hold`/`release` from
the shell. A hold older than `max_hold` expires.

Before stopping, the game gets a last word: plugins run `#[on_server_stopping]`,
stores are flushed, then `quit`; after `stop_grace` SIGTERM, 10 s later
SIGKILL. The server comes back on the map that was running (`restore_map`).

**Old maps**: the game's clock starts at 0 with the map and gets coarser the
longer it runs; on a map that had been running for 12 hours, animations looked
slow until it was loaded again. So when nobody has been on for 5 minutes, nothing
holds restarts and the map has run for `[server] reload_empty_map` (2 h), the
supervisor loads it again (`changelevel`, the server doesn't restart). It
doesn't happen on Workshop maps, which can't be loaded by name, or while the
server hibernates.

## CS2 updates

Every `check_every` the supervisor asks Steam whether the installed version
(`PatchVersion` in `steam.inf`) is still current; a `MasterRequestRestart` in
the console makes it ask at once. When an update is out:

1. the event `update.available`; the update is planned per `policy`
   (`when_empty` by default, at the latest after `max_wait`; `manual` only
   reports it: run `csrs server update`);
2. graceful stop, SteamCMD `app_update`, the Metamod line back into
   `gameinfo.gi`, every signature checked against the new files (broken ones
   taken from the file's own `feeds`, then `[gamedata] feed`, only if they
   match exactly once; still broken ones are looked for again every
   `[gamedata] recheck`, and the event `gamedata.fixed` says when some were);
3. start, then `cr_selftest`, the gamedata state and the plugin states over the
   link;
4. a report in `instances/main/reports/` (`latest.txt` points at the newest)
   and the event `update.finished` with `ok`.

If csrs doesn't load after the update, `if_csrs_broken` decides: keep CS2
running without it (`vanilla`, the default: players keep a server) or stop.

## Upgrades: csrs, Metamod, MultiAddonManager

```sh
csrs server upgrade --from build/package --when empty
```

unpacks the package as a new version in `packages/csrs/`, points `current` at
it (the running server keeps the old one mapped), checks the gamedata, and
restarts per `--when`; then the same checks and report as an update. If the
new version doesn't load, or crashes within `[crashes] rollback_after_upgrade`
(a server started with it: a crash of the one still running the old version
isn't counted against the upgrade), the supervisor goes back to the previous version by itself
(`upgrade.rolled_back`). `csrs server rollback` does it by hand.

Metamod and MultiAddonManager are pinned in `[versions]`: change the version
and run `csrs server install --no-game` (with the supervisor stopped).

**The bundle updates itself.** A csrs package carries the `csrs` binary it was
built with, and the supervisor always runs the binary of the package in use
(the `csrs` that systemd starts only launches it). After `upgrade`, the
supervisor first replaces itself with the new binary (like `reload`: the game
keeps running, the planned restart and the report carry over), then restarts
the game with the new `csrs.so`. With `CSRS_NO_BUNDLE=1` in its environment the
supervisor always runs the `csrs` it was started as (to try a local build).

**A release channel.** With `[updates.csrs] channel = "https://.../latest.json"`
the supervisor checks it every `check_every`. The manifest is
`{"version": "...", "url": "...", "sha256": "..."}` (`url` may be relative to
the manifest; `make release` writes both files into `build/release/`, and each
GitHub release has them: `.../releases/latest/download/latest.json`). A new
version is downloaded, its checksum checked, installed like `upgrade`, and the
server restarts with it per `policy` (`manual`: only the `upgrade.available`
event). A version that was rolled back from (after a failure or with
`csrs server rollback`) is never installed from the channel again;
`upgrade --from` still installs it on purpose.

## Several servers from one install

```sh
csrs server instance add retake --port 27016     # [instances.retake] in csrs.toml, instances/retake/
csrs server -i retake systemd > /etc/systemd/system/csrs-retake.service   # as root, then enable it
csrs server instances                            # every instance and its state
csrs server -i retake status                     # -i / --instance (or $CSRS_INSTANCE) picks one
```

An instance is everything in csrs.toml with `[instances.<name>]` on top (only
what differs: port, API address, map, policies, extensions). Each one has its
own supervisor process, folder (`instances/<name>/`: plugins, configs, data,
logs...), sockets and cfg, and they share the CS2 install and the packages.
`check` refuses two instances with the same port or API address, and
different `[addons]` on one install (MultiAddonManager has one config per
install).

Updates are coordinated through a lock on the install: the instance that
updates CS2 first asks the others to stop (each by its own `[updates.cs2]`
policy), waits until they did, runs SteamCMD, and they all start on the new
files; an instance that would start meanwhile waits. A csrs upgrade on one
instance (the package is shared) tells the others, which restart with it by
their own `[updates.csrs]` policy. The vanilla fallback changes the shared
`gameinfo.gi` while that instance starts; the others put the Metamod line back
at their next start.

## Containers and panels

`docker/Dockerfile` runs the supervisor as the container's entry point
(`docker/entrypoint.sh`: the server home in a volume, CS2 installed at the first
start). With `CSRS_CONSOLE_STDIO=1` (set by the entry point) the game's console
goes to stdout and lines on stdin are console commands, so `docker attach` and
panels like Pterodactyl (`docker/pterodactyl-egg.json`, which also passes
`SERVER_PORT`) show and drive it. Neither has been built or tried yet.

A web panel for the server is an extension: [csrs-panel](../extensions/csrs-panel/README.md).
It needs a password (`password`, a file in secrets/), even on loopback;
`no_password = true` runs it without one on a loopback `bind` only, and then
every account on the machine may use it with the panel token's scopes.
It answers only its own page: requests for another host name (DNS rebinding;
`hosts` adds a reverse proxy's name), from another site, or `/api/...` calls
without the page's `X-Csrs-Panel: 1` header get a 403.

## Crashes and hangs

When the game crashes (in a plugin, the core or the game), csrs's crash handler
writes `logs/crash-<time>.txt` first: the signal and address, **the plugin
whose code was running**, a backtrace, csrs and CS2 versions, the loaded
plugins and the last 100 log lines. The supervisor then adds a symbolized
backtrace (function and `file:line`, through `addr2line`), publishes
`server.crashed` and starts the server again after the `backoff`, on the same
map. Plugins can ask why their server started (`ctx.server().start()`); the
match plugin uses it to bring a running match back at its last round backup.

**Hangs**: the game thread bumps a counter on a shared page every frame. No
frame for `[watchdog] hang` (15 s; `map_change` while a map loads) means the
server is stuck: the supervisor dumps every thread with gdb if it is installed,
then sends SIGABRT to the game thread, so the crash handler writes that
thread's stack and the plugin that was running, and restarts it
(`server.hung`). While the server hibernates (empty, with
`no_hibernation = false`) no frames run and nothing is counted as a hang.

**Crash loops** (`[crashes]`, every rule can be turned off):

| Pattern (defaults) | What happens |
|---|---|
| the same plugin named in 2 of the last 3 crashes within an hour | it is **quarantined**: not loaded again, `cr_plugins list` says why; `csrs server quarantine release <plugin>` or `cr_plugins release <plugin>` |
| one crash that names a plugin whose code was installed or changed in the last day (`new_for`) | quarantined at once: a new plugin gets no second chance on a full server |
| crashes within an hour of a csrs upgrade | **rollback** to the previous csrs version |
| 3 crashes in 10 minutes, no plugin named | **safe mode**: the next start loads no plugins |
| still crashing in safe mode | **vanilla**: CS2 without Metamod and csrs |
| an hour without a crash | the counters reset; after `reset_after` in safe mode or vanilla the next start is a normal one |

`csrs server crashes` shows all of it; `cr_crashes` in the console lists the
reports. If csrs never connects after a start (`[watchdog] startup`), the
supervisor reports `csrs.not_loaded` with the reason it finds in the console
(Metamod not loaded, csrs failed to load).

## The HTTP API

The supervisor serves it on `[api] bind` (`127.0.0.1:27080`). Plugin routes go
to the game over the link; the supervisor's own routes answer even while the
game is down (`/api/server` then says why, and plugin routes answer 503).

**`GET /api/openapi.json` describes all of it** (OpenAPI 3.1): the
supervisor's routes (tags Supervisor and Events) and every plugin action (a
tag per plugin). The supervisor merges its routes into the plugin part the
game generates, and keeps that part, so the description stays complete while
the game is down.

Requests for plugin actions wait for the game's next frame (up to 15.6 ms at
64 ticks, plugin code only runs on the game thread); the supervisor's own
routes answer in a few milliseconds.

- **Plugin actions** (from the game): `GET /api`,
  `/api/server`, `/api/plugins`, `GET /api/<plugin>`, `POST /api/<plugin>/<action>`,
  `GET /api/<plugin>/<view>`. Calls run as the server console.
- **The supervisor**: `GET /api/supervisor` (status), `POST /api/supervisor/`
  `start`, `stop`, `restart` (`{"when", "in", "reason"}`), `cancel`, `update`
  (`{"check": true}`), `upgrade` (`{"from", "when"}`), `rollback`, `backup`,
  `reload`, `hold` / `release` (`{"id", "reason"}`), `exec` (`{"lines": [...], "wait", "until"}`),
  `quarantine/release` (`{"plugin"}`), `crashes/clear`, `plugins/build` (`{"key"}`),
  `peer-update` / `peer-upgraded` (between instances of one install);
  `GET /api/supervisor/crashes`, `extensions`, `plugins`, `logs?n=200`,
  `config`, `console` (server-sent events). `GET /api/openapi.json` describes
  every route with the scope it needs (`logs` and `console` read the console,
  so they need the `console` scope, like `exec`). A body that isn't JSON, or a value that
  isn't valid (`"when": "emtpy"`, `"in": "soon"`), is refused (400); a
  `restart` or `update` while CS2 is being updated or the server is starting
  is refused too (409).
- **Events**: `GET /api/events?since=<seq>&types=server.*,update.*` (server-sent
  events), `/api/events/last`, `/api/events/recent?n=50`.

A request must arrive within 30 seconds, its head (request line and headers)
within 16 KiB and 100 headers, its body within 4 MiB; anything else is refused
(400) before the token is looked at. At most `[api] max_connections` (256) are
served at once; more are closed right away.

Who may do what:

- without a token (`[api] token` empty): everything, but the API only listens
  on a loopback address and refuses web browsers (requests with an `Origin`)
  and other host names (DNS rebinding). Anything on this machine that can
  connect to `127.0.0.1` is the admin then: every local account and process,
  not just the server user (it can stop the server, run console lines, install
  packages). On a machine shared with other accounts, set a token. The
  extensions the supervisor runs are the exception: one that leaves its token
  out still gets only its scopes;
- with an admin token (16+ characters, in a file in `secrets/`): every request
  needs `Authorization: Bearer <token>`; only then may `bind` be a public
  address, and browsers may call it;
- an extension's token: only its scopes (below);
- the control socket (`csrs server ...`): everything.

## Events and extensions

Everything that happens goes into the event log
(`instances/main/events/`, kept `events_keep_days`), numbered: `server.starting`,
`server.started`, `server.stopped`, `server.crashed`, `server.hung`,
`server.not_started`, `csrs.not_loaded`, `plugin.quarantined`,
`restart.scheduled`, `restart.cancelled`, `restart.held`, `update.available`,
`update.finished`, `gamedata.fixed`, `upgrade.available`, `upgrade.finished`,
`upgrade.rolled_back`, `backup.created`,
from the game `player.connected`, `player.disconnected`, `map.started`,
`plugin.loaded`, `plugin.failed`, and what plugins publish as `<plugin>.<kind>`
(`match.ended`). `csrs server events -f` follows it.

An extension finds in its secrets folder only the files its `config` names
(those there when it starts). Scopes and secrets keep an honest extension to
what it needs; they are **not a sandbox**: it runs as the server's user, so
only run extensions you trust.

**Extensions** are separate programs that react to events and call the API:
notifications, alerting, metrics. A broken one can't take the supervisor down.
csrs ships `csrs-webhook`, `csrs-discord`, `csrs-ntfy`, `csrs-alertmanager`,
`csrs-prometheus` and `csrs-panel` ([extensions/README.md](../extensions/README.md), each with
its own README). Enable one in csrs.toml:

```toml
[extensions.discord]
enabled = true
run = "extensions/csrs-discord"            # the program, relative to the home
events = ["server.*", "update.*", "plugin.quarantined", "match.ended"]
allow = ["events"]                          # what its token may do
config = { webhook = "discord-webhook" }    # passed to it as JSON; names a file in secrets/
```

Build the program (`cargo build --release -p csrs-discord`) and copy it to
`~/csrs/extensions/csrs-discord`; `enabled = false` keeps an entry without running it. The
supervisor starts it with its token and config, restarts it with a backoff
when it exits, and shows it in `csrs server extensions`. Scopes for `allow`:
`events`, `status`, `actions` (or `actions:<plugin>.*`), `hold`, `restart`,
`console`, `admin` (a `restart` without `admin` doesn't start a server an admin
stopped: it is refused, 409). `events` decides which events it gets (globs; it overrides
what the extension asks for). An extension that remembers where it stopped in
the event log gets every event once it is back, even the ones from while it
was restarting; on its very first run it starts from now, or with
`from_start = true` from the oldest event the supervisor keeps. Programs that run elsewhere use an admin token and
`GET /api/events` the same way.

## Plugin management

The supervisor watches `instances/main/plugins/` (once a second), builds what
changed (source plugins with `[plugins] cargo`, at idle CPU priority) and tells
the game to load it: a hot reload. A build that fails keeps the running
version. Before every start all plugins are built first
(`build_before_start`), so the server comes up with them ready.

```
csrs server plugins               # each build (ok, building, failed with the compiler's error) and its state in the game
csrs server plugins build <name>  # build one again
```

In the game console:

```
cr_plugins list | info <name> | load <name> | unload <name> | reload [name] | errors [name] | release <name>
cr_selftest     # checks gamedata offsets/signatures, schema fields, entity system,
                # event manager and the usermessage pipeline
cr_help
```

`load`/`reload` ask the supervisor to build again; `unload` keeps a plugin
unloaded until its files change; `release` lets a quarantined plugin load.
`cr_plugins list` also shows plugins waiting for or blocked by their
dependencies, and `cr_plugins info <name>` the whole manifest. A plugin
can't be named like something of csrs's own (`csrs`, `core`, the core's API
routes `server`, `plugins`, `openapi.json`, the supervisor's `supervisor`
and `events`, or a namespace of csrs's events
such as `player`, `plugin`, `map`, `update`): it is blocked until renamed.
(These examples use the default `command_prefix` `cr_`; the hints csrs prints
use yours.)

## Permissions

`instances/main/configs/permissions.toml`, reloaded when it changes:

```toml
[groups.default]
permissions = ["hello.use"]

[groups.admin]
weight = 100
permissions = ["*"]
meta = { immunity = "100" }

[users.76561198000000000]
name = "someone"
parents = ["admin"]
permissions = ["-demo.slay", { key = "fun.fly", context = { map = "de_dust2" } }]
```

Resolution (LuckPerms rules): the user's own nodes, then groups depth-first
by weight, then the implicit `default` group; first match wins. An exact node
beats any wildcard; the most specific wildcard (`a.b.*` over `a.*` over `*`)
wins otherwise. Unset nodes fall back to the plugin-declared default
(`true`, `false`, `op` = has `csrs.op`, `not_op`), and anything else is denied.
The server console always passes.

Admin commands (console `cr_perms`, chat `!perms`):

```
cr_perms user <steamid|#slot|name> info | check <node> | set <node> [true|false] [map=x] [--temp 2h]
         | unset <node> | parent add|remove <group> | meta <key> <value>
cr_perms group <name> create | delete | info | set <node> ... | unset <node> | parent add|remove <g>
         | weight <n> | meta <key> <value>
cr_perms groups | tree [prefix] | reload | verbose on|off
```

`instances/main/configs/command_overrides.toml` changes the node a command
needs (`[commands] kick = "admin.kick.senior"`, `""` = everyone). An override
of a command's name or of one of its aliases applies to all of them and to the
action behind it wherever it runs or is listed: chat, console, the menu, UI
forms and `help`. `"shop.top" = "vip.top"` changes one plugin's command of
that name only.

### Commands several plugins have

Every plugin command also has a full name that always reaches it:
`!shop.top` in chat, `cr_run shop.top` in the console. The plain name (`!top`)
goes to the plugin whose game mode is running, then to the one
`instances/main/configs/commands.toml` names, otherwise to the first one
loaded that isn't a game mode:

```toml
[owner]
top = "ranks"        # !top is ranks'; the shop's stays at !shop.top
```

An edit applies within a second. `cr_plugins list` shows the names more than
one plugin has and who gets them, the log warns when such a plugin loads with
no choice made, and `csrs check <plugins folder>` finds them before you
install anything.

## Game modes

One game mode runs at a time. `!menu` > Game mode lists the installed ones,
says which one is running and has the button that stops it.

- **Maps.** Starting a mode from the menu on a map it isn't for (surf on
  de_dust2, retakes on a map without spawns) offers the mode's maps on the
  server. The one picked loads 5 seconds later, and the mode starts there.
  This needs the mode's own permission, not `admin.map`: someone who may start
  surf may change to a surf map. A typed command (`!surf`) acts on the running
  map, as before.
- **Votes.** While such a mode runs, rtv's votes offer its maps.
- **Modes that start by themselves.** surf, kz, bhop and arena start on their
  maps (`surf_`, `kz_`, `bhop_`, `am_`...); each has a setting to turn that off.
- **The mode to go back to.** Without one, a server that restarts, or leaves a
  surf map, is in no mode. `instances/main/configs/modes.toml`:

```toml
default = "retakes"    # a plugin's name; "" = none
```

It starts 12 seconds into every map when no other mode is running there.
Stopping it by hand lasts until the next map. An edit applies on the next map.
Its log line says why when it can't start (no spawns for this map).

CS2's own `game_type` / `game_mode` are something else: they pick Valve's
rules and cfg files when a map loads. csrs modes run on top of them, and
`+game_type 0 +game_mode 1` (competitive) in the supervisor's `args` is the
usual base.

## Plugin settings

Plugins keep their settings in `config.toml` in their folder (made with a
comment above every setting), and every plain setting is also a console
variable `crs_<plugin>_<setting>` for `server.cfg`, map cfgs and the console:

```
crs_match_knife_round 0        // in instances/main/cfg/server.cfg, a map cfg, or the console
cr_settings match              // current values, and which differ from config.toml
cr_settings match save         // write the current values into config.toml
cr_settings match reset        // back to config.toml's values
```

Values set from cfg files or the console last until the server restarts;
`config.toml` holds the starting values. Every plugin has a `chat_prefix`
setting, the text before its chat lines (`crs_retakes_chat_prefix
"{gold}[Retakes]{default}"`; `""` for none). Details: [writing plugins: settings](writing-plugins.md#settings-configtoml-and-crs_plugin_setting-for-servercfg).

## Backups and data safety

Plugin stores (`ctx.store()`: bans, lineups, match history...) are kept safe:
every change is appended to `store.journal` the moment it's made, so a crash
loses nothing (the journal is replayed at the next load); the full
`store.json` is written every few seconds, off the game thread, to a
temporary file, synced to disk and renamed over the old one (meanwhile the
changes it will hold wait in `store.journal.pending`; when the server stops,
the game waits for the write); a `store.json` that can't be read is kept aside
as `store.json.corrupt-<time>` (so is an unreadable `store.journal`) and the
newest backup is used instead of starting empty; if it can't even be moved,
the store is used from memory and never written until the file is fixed.
Failed writes are logged. Likewise a `permissions.toml` that can't be read is
never written over: `cr_perms` changes aren't saved until it reads again
(fix it, then `cr_perms reload`).

With `[backups] enabled` (the default) the supervisor backs up every day at
`[backups] daily` (and on `csrs server backup`): `instances/main/backups/<YYYYMMDD>/` gets every
plugin's `store.json` and `config.toml`, the daily copy of its SQLite database
if it has one (`<plugin>.data.db`; to go back to it, stop the server, delete
`data.db`, `data.db-wal` and `data.db-shm` in the plugin's data folder and put
it there as `data.db`), `permissions.toml` and the other
configs, the instance's cfg files and csrs.toml; `keep_days` (7) are kept.

## Logs

Only the server's user can read them: `logs/` is mode 0700 and the
supervisor's own logs 0600 (what was typed in the console, an
`rcon_password` too, lands in them). The supervisor sets these modes at every
start.

| File (in `instances/main/logs/`) | What |
|---|---|
| `console-<date>.log` | everything the game printed (and what was typed: `> line`) |
| `supervisor-<date>.log` | the supervisor: starts, stops, crashes, builds, updates, extensions' output |
| `csrs-<date>.log` | the framework inside the game |
| `crash-<time>.txt`, `hang-<time>.txt` | crash reports, gdb dumps of hangs |

Kept `[logs] keep_days` (14). Under systemd the supervisor's lines are also in
`journalctl -u csrs-main`.

## Security notes

- Permission checks use the SteamID a player connected with, before Steam has
  validated it (`PlayerAuthorized`); whether CS2 lets a client act under an ID
  it doesn't own in that window (or with Steam down, `sv_lan 1`, insecure
  mode) is unverified, so keep admin servers in secure mode.
- Every command the engine runs as the server console (slot -1) has csrs's
  full console authority, including `cr_perms`; whether a map (a
  `point_servercommand`, a map script) can queue such commands in CS2 is
  unverified, so only run maps you trust.

## Notes and limits

- A new `csrs.so` needs a server restart (it stays pinned in memory so it can
  be unloaded safely); `upgrade` does that restart for you. Plugins hot-reload
  without one. A new supervisor binary only needs `reload` (the game keeps
  running).
- Printing to bots is skipped (they have no network channel).
- Single-file plugins get `serde` (with `derive`) automatically.
- Linux only; Windows servers are not a goal.
- On-screen UI only renders for players who have the `csrs_ui` addon; plugins
  check `ui::enabled(p)` and fall back to chat menus.
