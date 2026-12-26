---
name: csrs-core
description: Change csrs itself: the core inside the game (crates/csrs-core, the C++ shim), the plugin SDK and ABI (crates/csrs, csrs-abi, csrs-macros), the supervisor (crates/csrs-server), the link (crates/csrs-ipc), gamedata, builds or the CLI. Use for anything outside plugins/ and extensions/, for a new primitive plugins need, or for a bug in how csrs runs the server.
---

# Contributing to the csrs core

csrs is one bundle with two halves that meet at a versioned link. Read
`docs/architecture.md` before a change that crosses a boundary,
`docs/development.md` for building, testing and deploying, and
`docs/design-notes.md` for why things are the way they are.

```
systemd └─ csrs server run (supervisor, crates/csrs-server)
              │ run/<name>.sock: u32 length + JSON frames (crates/csrs-ipc)
              │ run/<name>.beat: heartbeat page the game thread bumps
              ▼
           cs2 ─► Metamod ─► csrs.so = shim/ (C++) + crates/csrs-core ─► plugins (.so, crates/csrs SDK)
```

## Where a change goes

The game process keeps only what needs the game's memory or its thread.
Everything else runs in the supervisor, where it can't stall a frame, isn't
lost in a crash, and keeps running while the game is down.

| Change | Lives in |
|---|---|
| a game hook, a vtable call or a signature | `shim/` (+ `gamedata/gamedata.json`), surfaced to the core through `csrs_shim.h` / `ffi.rs` |
| something plugins call | `crates/csrs-abi` (`HostApi`, a function **appended last**), `crates/csrs-core/src/host.rs` (`h_*`), the SDK wrapper in `crates/csrs`, the fake in `crates/csrs/src/testing.rs` (`t_*`) |
| a new handler kind or attribute | `HandlerKind` in csrs-abi, the macro in `crates/csrs-macros`, its dispatch in the core |
| the menu, generated forms, the UI kit | `crates/csrs-core/src/{hub,flow,actions}.rs`, `ui.rs` (entry points) and `ui/render.rs` (drawing); the wire format and the kit's vocabulary (pools, accents, tones, pictures) in `csrs-abi/src/ui.rs`, written to `addon/vocab.json` for the addon's generators; client side in `addon/` |
| plugin loading, hot reload, dependencies, capabilities | `crates/csrs-core/src/plugins.rs` (one `Lifecycle` per plugin; a new per-plugin registry lets go of a plugin in `plugin_gone`); manifests in `crates/csrs-build`, the build-info text in `csrs_abi::manifest::Build` |
| permissions | `crates/csrs-perms` (pure Rust) |
| process control, crashes, restarts, updates, builds, backups, API, events, extensions | `crates/csrs-server` (one main-loop thread owns `Sup`, everything else sends it events) |
| a supervisor ↔ core message | `FromCore` / `ToCore` in `crates/csrs-ipc`, handled in `csrs-core/src/link.rs` and `csrs-server/src/supervisor/` |
| a file both sides know, an event type, the supervisor's status, what extensions get | `crates/csrs-ipc` (`layout`, `event`, `status`, `api`) |
| an API route | its path in `csrs_ipc::api` (the CLI, other instances and extensions call it by that name), its row in `csrs-server/src/routes.rs` (method, path, scopes, handler, description: auth and `/api/openapi.json` come from it) and its handler in `api.rs`; plugin routes come from actions |
| gamedata checks and the feed | `crates/csrs-gamedata` |

## Invariants: break one and something breaks in production

- **The game thread never waits.** A link message out is queued, a message in
  is handled once per frame. Disk, network and builds belong in the
  supervisor or on a background thread; work for the next frame goes through
  the one queue, `state::later`, and what players ask for through
  `requests::ask`, which limits it. More than about 240 ms spent on one
  client's messages kicks that client (`NETWORK_DISCONNECT_OVERFLOW`). Watch
  the `slow:` warnings (`log::Timed`).
- **The ABI is append-only.** Add `HostApi` functions at the end and keep
  `ABI_VERSION` unless you change a layout. Plugins check
  `size >= size_of::<HostApi>()`, so a plugin built with a newer SDK refuses
  to load on an older core instead of calling garbage. Never grow `RawCall`
  or other structs plugins read: put new information behind a new host
  function. Wire formats (msgpack/JSON) use `#[serde(default)]` on new fields.
- **The supervisor's main loop never blocks.** SteamCMD, cargo, gdb and HTTP
  calls run on job threads that report back through events.
- **Shutdown is not unload.** When csrs unloads at server shutdown the game
  world may already be gone: `ctx.is_shutdown()` (`plugins::shutting_down()`
  in the core) tells plugins not to touch it.
- **Everything has a default and is configurable** (`config.rs` in the
  supervisor, the settings structs, `menu.toml`). Integrations are
  extensions, never built into the supervisor.
- **One implementation per concept.** For example, `csrs_ipc::glob` is the
  only event glob, and the supervisor and csrs-ext both use it. Don't copy
  helpers between crates.
- **Saved data can't be lost.** Store writes are journaled, files are written
  atomically (`write_atomic`), and an unreadable store is set aside, never
  overwritten.

## Workflow

```sh
cargo build -p csrs-core && cargo test -p csrs-core           # the core
cargo test -p csrs-server --test supervisor                    # supervisor end to end, with fakegame
cargo test -p csrs-abi --features serde                        # the ABI crate alone (its modules are behind features)
cargo test --workspace                                         # every crate (tools/ci.sh is what CI runs)
cargo test -p csrs --features testing                          # the SDK's fake-server tests (not in --workspace)
make                                                           # csrs.so + package (needs the third_party submodules)
```

To deploy to the dev server (see `docs/development.md` and the VM notes):

| Changed | Command |
|---|---|
| core or shim | `make deploy WHEN=now` (the game restarts) |
| supervisor | `make deploy-supervisor` (the game keeps running) |
| the link protocol | `make deploy-all` |

Plugins on the VM are separate copies, so sync them after an SDK change.
Then check `csrs server status`, `logs`, `crashes` and `plugins`;
`tools/uitest.py` runs the end-to-end menu checks.

- Unit-test pure logic next to it. Shim functions don't link in test
  binaries, so pass values in (like `hub::fold` takes its folder titles)
  instead of calling the shim from tested code.
- A regression test must fail on the old code. When a test only simulated a
  path (for example `cr_uiclick` once skipped the real click entry point),
  route the simulation through the real path.
- Update the docs in the same change: `architecture.md` for structure,
  `writing-plugins.md` for SDK primitives, `server-admin.md` for settings
  and commands, the plan's "Built" section for the supervisor.
- Commits go on a branch, never straight to `main`. Ask before pushing,
  merging or publishing anything (crates.io, the Workshop).
