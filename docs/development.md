# Developing csrs

Working on csrs itself: the repository, building, testing, CI, and how hot
reload works. How the pieces fit together: [architecture](architecture.md).

## Layout

```
shim/                C++ Metamod plugin object + KHook hooks + s2sdk glue
crates/csrs-core     the core in the game: plugin manager, commands, events, perms, stores, scheduler, UI kit, link
crates/csrs-ipc      the link between supervisor and core: messages, framing, the heartbeat page; the
                     files, events, status and API paths both sides know
crates/csrs-server   the supervisor (`csrs server ...`): install, launch, watchdog, updates, builds, API, extensions
crates/csrs-gamedata gamedata files, signature patterns, on-disk checks of the game's binaries, the feed
crates/csrs-abi      everything core and plugins agree on: the C ABI (#[repr(C)], versioned), the UI,
                     action, settings and supervisor (StartInfo, notices, server requests) wire
                     formats, capabilities, languages, command splitting, HUD clicks
crates/csrs          the plugin SDK (what plugins depend on)
crates/csrs-macros   #[action], #[command], #[event], #[handler], ... proc macros
crates/csrs-perms    the permission engine (pure Rust, unit tested)
crates/csrs-build    plugin manifests and packaging (the supervisor and `csrs build` share it)
crates/csrs-cli      the `csrs` binary: plugin tools + `csrs server`
crates/csrs-ext      the client library extensions are written with
crates/csrs-util     helpers every crate shares: atomic files, set-aside loading, time, durations
extensions/          csrs-webhook, csrs-discord, csrs-ntfy, csrs-alertmanager, csrs-prometheus, csrs-panel
gamedata/            the core's vtable offsets / signatures that change with CS2 updates
addon/               the csrs_ui Panorama addon (client side of the UI kit)
plugins/             match, practice, admin, inventory, ranks, rtv, fun, shop, missions, tags and the
                     game modes (retakes, executes, deathmatch, arena, gungame, kz, surf, bhop)
examples/plugins/    demo (cargo project), stress (reload test), econ, showcase, uitest, uitour, hello.rs, chaos.rs
tools/               ci.sh, uitest.py, the Panorama compiler, schemagen, the upstream watch, the public check
```

## Building

Requirements: Rust (rustup), g++ and make. The two SDKs csrs is built against
are submodules in `third_party/`, pinned to the commits it was tested with:

| Submodule | What for |
|---|---|
| `third_party/s2sdk` ([alliedmodders/s2sdk](https://github.com/alliedmodders/s2sdk), branch `cs2`) | engine headers, protobufs and libraries for the C++ shim |
| `third_party/metamod-source` ([alliedmodders/metamod-source](https://github.com/alliedmodders/metamod-source), with its own submodules: KHook, amtl, manifests) | the Metamod plugin API and the hooking library |

```sh
make            # -> build/package/ (addons/{metamod/csrs.vdf, csrs/...} + VERSION)
make cli        # -> target/release/csrs
```

The package contains `csrs.so`, the gamedata, the SDK sources the supervisor
builds plugins with, and `VERSION` (`<crate version>+<commit>`, `.dirty` with
uncommitted changes). The supervisor installs it as a version of its own
(`csrs server upgrade --from build/package`).

## The dev loop

The deploy targets and `tools/uitest.py` reach a test server over SSH as
root. Name it in `local.mk` at the top of the repository, which git ignores
and both read (uitest through `make -s print-deploy`):

```make
DEPLOY_HOST = root@my-test-server
```

There is no default, so the deploy targets stop with a message until it is
set (or passed, as in `make deploy DEPLOY_HOST=...`). The server runs the
supervisor as `cs2server` under systemd (instance `main`, unit `csrs-main`,
home `/home/cs2server/csrs`); `DEPLOY_USER`, `DEPLOY_INSTANCE`, `DEPLOY_UNIT`
and `DEPLOY_HOME` in `local.mk` (or the environment, for uitest) change those. `export STEAM_USER = <account>` there saves typing
it for `make workshop`.

```sh
make deploy             # package → the VM → csrs server upgrade (the server restarts with it; WHEN=now|empty|free)
make deploy-supervisor  # the csrs binary → csrs server reload (the game keeps running)
make deploy-all         # both: stops the supervisor, installs both, starts it again
```

On the server, root unpacks each upload into a fresh directory only it can
write (`mktemp -d`), installs `/usr/local/bin/csrs` from there and removes it
afterwards; the server user only reads the package from it, and the copy of
the binary in the server user's home is written as that user (`runuser`).
`tools/test_deploy.py` runs the targets against stubs to check this.

A change to the core or the shim needs `make deploy`; a change to the
supervisor needs `make deploy-supervisor` (or `deploy-all` when the link
protocol changed); a plugin is copied into `instances/main/plugins/` and the
supervisor rebuilds and reloads it.

On the server: `runuser -l cs2server -c "csrs server status"` (and `logs -f`,
`console`, `exec <line>`, `crashes`, `events -f`...).

## Testing

| What | How |
|---|---|
| Unit tests | `cargo test --workspace`, and `cargo test -p csrs --features testing` for the SDK's fake server (`tools/ci.sh` runs both); alone, csrs-abi's tests need its features: `cargo test -p csrs-abi --features serde` |
| The supervisor, end to end without CS2 | `cargo test -p csrs-server --test supervisor`: a real supervisor on a temporary home with a fake `cs2` (`crates/csrs-server/fakegame/`) that speaks the link and can crash, hang, hold restarts and publish events. It covers start and link, the console, forwarded API routes, the event stream, crash → restart with the reason, quarantine, hang detection, holds and `free`/`empty` restarts, stop/start, shutdown |
| Plugins | `csrs check` / `csrs test` (the fake host in `csrs::testing`) |
| A live server | `tools/uitest.py` (below) |
| The watchdog on a live server | the `chaos` plugin (below) |

**`tools/uitest.py`** checks a live server end to end, the way a player would
use it, with the fixtures of the `uitest` plugin (`examples/plugins/uitest`:
one action per shape of form, views, every kind of menu tile, a window with
every kit component; inert until the runner arms it):

```sh
tools/uitest.py              # menu, forms, views, commands page, kit, HTTP API
tools/uitest.py --modes      # also practice / match mode (only when nobody is playing)
tools/uitest.py -k inline -v # one check, showing every click
```

It runs console commands through `csrs server exec` over SSH, opens the menu
for an empty player slot, presses buttons with `cr_uiclick`, reads back what
the HUD entity holds for that slot and checks what each action was called
with. It also checks the csrs log for errors during the run, and ends with the
list of things only a person in game can check.

**`!uitour`** (the `uitour` plugin, `examples/plugins/uitour`) is for that
person: it shows each part of the kit, says what should be there, takes "good"
or "bad" and what is wrong in chat, and ends with a report (also in the log and
in `cr_uitour_report`). Run it once per shape of screen: `!uitour 5:4 stretched`.

**`examples/plugins/chaos.rs`** breaks the server on purpose (only on a test
server): copy it into `instances/main/plugins/`, then from the console
`cr_chaos segv` (a crash in a plugin), `cr_chaos abort`, `cr_chaos hang 60`
(no frames: the supervisor dumps and restarts), `cr_chaos restart [when]`,
`cr_chaos hold` / `release`.

`tools/stress-reload.sh N [home] [user] [instance]` (run on the server as root) hot-reloads the
`stress` example N times through `csrs server exec` and reports memory and
mapped copies (1,500 reloads kept RSS flat with a single mapped copy).

`make release` writes `build/release/csrs-<version>.tar.gz` and `latest.json`
(`tools/release_manifest.py`) for `[updates.csrs] channel` (`RELEASE_URL=` if the tarball is served somewhere
else than next to the manifest).

**A release on GitHub**: set the version in `Cargo.toml`, merge, and push the tag
`v<version>`. `.github/workflows/release.yml` builds it and attaches the package,
the `csrs` program and `latest.json`. Run by hand it only builds.

## Containers

`docker/Dockerfile` builds an image with the `csrs` binary and the package
(`make cli package` first); its entry point (`docker/entrypoint.sh`) makes the
server home in the volume on the first start, installs or updates CS2 and the
packages, and runs the supervisor. `CSRS_API_TOKEN`, `CSRS_GSLT` and
`CSRS_RUST=1` set it up. Not built or run yet.

## Continuous integration

`tools/ci.sh` (also `.github/workflows/ci.yml`) builds the workspace, runs the
unit tests (the supervisor's fake-game test included), runs `csrs check` and
`csrs test` on every bundled and example plugin and on the plugins `csrs new`
makes (a folder and `--file`, without warnings), checks that `addon/make_layout.py`
leaves the addon's generated files as committed, and the Python tools' tests
(every `tools/**/test_*.py`).
Not covered: the C++ shim and anything needing CS2 (`tools/uitest.py` on the
dev server; the supervisor checks every CS2 update itself and writes a
report).

It also runs `tools/public_check.py`, which fails on keys and tokens, private
network addresses and home directories in the tracked files, except the
conventional server homes (`/home/cs2server`, `/home/steam`, the
containers'). A deliberate example passes with `public-check: ok` in a
comment on its line; examples use `192.0.2.x` (RFC 5737) for addresses.

`.github/workflows/upstream-watch.yml` runs `tools/upstream_watch.py` daily
(or by hand from the Actions tab): CS2's version and patch notes, the latest
Metamod and MultiAddonManager (against our defaults in `crates/csrs-server/pinned.toml`),
CounterStrikeSharp's releases and gamedata, s2sdk, and Inventory Simulator
(`plugins/inventory` is a port of it, so its commits are fixes to consider).
It keeps one open issue, "Upstream watch", whose body shows where each one
is, and opens an issue per change (label `upstream`; a source that moves again
while its issue is open gets a comment there). It only reads back issues
opened by the workflow or a maintainer. Then Claude (the workflow's
`triage` job, `CLAUDE_CODE_OAUTH_TOKEN`) takes each one. It reads the issue
from what `upstream_watch.py --show` prints: the body and only the comments of
the workflow and maintainers (anyone can comment on an issue; the others are
left out), and its shell tools are limited to git, `cargo`, `csrs`,
`tools/ci.sh` and the `gh` commands it needs (no `curl` or `python3`). It closes the issue
when csrs needs nothing, opens a PR that closes it, or labels it `needs-human`
(anything needing CS2, the dev server or a player). It never merges. Run the
workflow by hand with an issue number to triage that one again; `@claude` in
an issue or PR from someone with write access asks it directly (`claude.yml`;
only those people can start it, but once started it reads the whole thread,
other people's comments included, so ask it only on threads you trust),
and every PR from a branch of this repository gets a review
(`claude-code-review.yml`; a fork's PR gets CI only). `--dry-run` prints
instead of writing; to add a source, add a line to `WATCH`.

Gone: `tools/console.sh` (now `csrs server exec`), `tools/cs2_update_watch.sh`
and its cron job (the supervisor's update handling),
`tools/gamedata_check.py` (crates/csrs-gamedata; its tests moved with it).

## How hot reload works

1. The supervisor builds the new version and sends `load`. The core loads it
   from a unique file name and validates it first.
2. The old version's `#[on_unload]` handlers run, its background threads are
   joined, its thread-local destructors run, its commands/events are
   unregistered and the library is `dlclose`d. `cr_plugins list` reports how
   many plugin libraries are still mapped.
3. The new version is registered and `#[on_load]` runs with `is_reload()`.

Plugins are linked with `-Bsymbolic` so libstd's thread-local-destructor and
pthread-key registrations bind to the SDK's own hooks: destructors registered
on the game thread run at unload and the plugin's pthread keys are deleted,
which lets glibc really unmap each old copy (otherwise every reload would leak
a copy and a pthread key, and the process aborts after ~1,000 reloads).

Host-owned state (stores, pending timers, holds) is untouched, and timers
find their handler by name in the new version.
