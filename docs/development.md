# Developing csrs

Working on csrs itself: the repository, building, testing, CI, and how the
core works inside.

## Layout

```
shim/                C++ Metamod plugin object + KHook hooks + hl2sdk glue
crates/csrs-core     the host: plugin manager, commands, events, perms, stores, scheduler, UI kit
crates/csrs-abi      the C ABI between host and plugins (#[repr(C)], versioned) + UI wire format
crates/csrs          the plugin SDK (what plugins depend on)
crates/csrs-macros   #[command], #[event], #[handler], ... proc macros
crates/csrs-perms    the permission engine (pure Rust, unit tested)
gamedata/            vtable offsets / signatures that change with CS2 updates
addon/               the csrs_ui Panorama addon (client side of the UI kit)
plugins/             match, practice, inventory
examples/plugins/    demo (cargo project), stress (reload test), econ, showcase, hello.rs
```

## Building

Requirements: Rust (rustup), g++ and make. The two SDKs csrs is built against
are git submodules in `third_party/`, pinned to the commits it was tested with:

| Submodule | What for |
|---|---|
| `third_party/hl2sdk-cs2` ([alliedmodders/hl2sdk](https://github.com/alliedmodders/hl2sdk), branch `cs2`) | engine headers, protobufs and libraries for the C++ shim |
| `third_party/metamod-source` ([alliedmodders/metamod-source](https://github.com/alliedmodders/metamod-source), with its own submodules: KHook, amtl, manifests) | the Metamod plugin API and the hooking library |

```sh
git clone --recurse-submodules <this repo>
# or, in an existing clone:
git submodule update --init --recursive

make            # -> build/package/addons/{metamod/csrs.vdf, csrs/...}
make deploy     # copies build/package/addons into DEPLOY_HOST:DEPLOY_PATH
```

The package contains `csrs.so`, the gamedata, and the SDK sources used to
compile `.rs` plugins on the server.

## Testing a running server

`tools/uitest.py` checks a live server end to end, the way a player would use
it, with the fixtures of the `uitest` plugin (`examples/plugins/uitest`: one
action per shape of form, views, every kind of menu tile, a window with every
kit component; inert until the runner arms it):

```sh
tools/uitest.py              # menu, forms, views, commands page, kit, HTTP API
tools/uitest.py --modes      # also practice / match mode (only when nobody is playing)
tools/uitest.py -k inline -v # one check, showing every click
```

It opens the menu for an empty player slot, presses buttons with
`cr_uiclick`, reads back what the HUD entity holds for that slot (the classes
and texts a client would be sent) and checks what each action was called
with. It also checks the server log for errors during the run, and ends with
the list of things only a person in game can check (what the client draws,
typing in chat, `!bot`).

## Continuous integration

`tools/ci.sh` (also `.github/workflows/ci.yml`) builds the workspace, runs the
unit tests, runs `csrs check` and `csrs test` on every bundled and example
plugin, and the Python tools' tests. Not covered: the C++ shim and anything
needing CS2 (`tools/uitest.py` and the update watcher below, on the dev server).

## Development

`tools/console.sh "cr_plugins list" "cr_selftest"` sends console commands to
the dev server (LinuxGSM) and prints the output. `tools/stress-reload.sh N`
(run on the server) hot-reloads the `stress` example N times and reports memory
and mapped copies; 1,500 reloads keep RSS flat with a single mapped copy.

## How hot reload works

1. The new build is loaded from a unique file name and validated first.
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

Host-owned state (stores, pending timers) is untouched, and timers find
their handler by name in the new version.
