# Design notes

Why csrs is built the way it is. These are the original research and
decisions (2026-09-28), kept for the reasoning, with notes where things went
differently. How it works today: [architecture](architecture.md); the
supervisor's own plan: [supervisor-plan.md](supervisor-plan.md).

The goal: a CounterStrikeSharp-style framework where plugins are **native
Rust**, written as **stateless handlers** (like Cloudflare Workers / AWS
Lambda), dropped into a folder (one file is enough), **hot-reloaded** on save,
and gated by a **Paper/LuckPerms-style permission system**. Since 2026-10-02
it is also the program that installs, runs and watches the server (the
supervisor): one bundle.

## Requirements (2026-09-28)

| # | Requirement | Priority |
|---|---|---|
| R1 | Server-side framework for CS2 dedicated servers, core written in Rust | must |
| R2 | Permission system with dotted nodes (`plugin.category.action`), wildcards, negation, groups — like Paper + LuckPerms | must |
| R3 | Plugins loaded at runtime from a folder (like CSS loads DLLs from `plugins/`) | must |
| R4 | Hot reload without restarting the server | want |
| R5 | "One file = one mod": drop `slay.rs` in and it becomes a plugin | want |
| R6 | Plugins behave like stateless functions (Workers/Lambda style); state lives in host-owned storage | want |
| R7 | Reuse C/C++ libraries where they help (SDK types, hooks, signatures) | allowed |

## Decisions and why (2026-09-28)

1. **Native plugins, not WebAssembly.**
   - The plugin/host boundary is a versioned C ABI, so plugins can be built with any rustc version.
   - Plugins get the whole crate ecosystem (`sqlx`, `reqwest`, `tokio`…).
   - Engine access is plain pointer + offset: ~2 ns per call vs ~200 ns for a wasm component call.
   - The host doesn't have to wrap every engine feature.
   - Given up: sandboxing and crash isolation. A segfaulting plugin takes down the server, same as CSS today.
   - WebAssembly stays possible later for untrusted plugins. The handler/descriptor model below maps directly onto WIT.
2. **Stateless handler model.** A plugin is a table of named handler functions. Everything a plugin
   remembers lives in host-owned stores. Timers and async results refer to handlers **by name**, not by closure.
   This is what makes native hot reload safe: after a swap, nothing in the host points into the old
   library's code or memory.
3. **Thin C++ shim + Rust core, loaded by Metamod.**
   - Nobody has shipped a pure-Rust Metamod plugin.
   - These are far easier from C++: the Metamod `ISmmPlugin` export, **KHook** (Metamod's shared hook manager,
     also used by CSS and cs2kz), the C++ listener interfaces, `ConCommand`/`CConVar<T>`, and protobuf objects.
   - Everything else is Rust. The shim is roughly 1.5–2.5k LOC.
   - A standalone loader without Metamod (a gameinfo.gi proxy, as SwiftlyS2 and ModSharp do) was dropped
     on 2026-10-02: the supervisor puts the Metamod line back into gameinfo.gi before every start, and Metamod
     brings KHook and MultiAddonManager (which delivers the UI addon).
4. **Handling the dlclose/TLS problem** ([rust#59629](https://github.com/rust-lang/rust/issues/59629)).
   glibc pins a `.so` in memory while it has pending thread-local destructors, and our plugins run on the
   game thread, which never exits. Three layers of defence:
   1. Every build is loaded under a **unique filename** (`slay-<hash>.so`), so the new code always loads even
      if the old copy is pinned.
   2. The SDK routes game-thread TLS destructor registrations into a plugin-local list and runs them at unload.
      Worker threads are joined before unload, so their destructors run normally.
   3. Worst case, the old copy stays mapped but inert (a few MB until restart). This is detected and logged.

   Proven before anything else was built on it (1,500 reloads, flat memory). What finally made old copies
   unmap was linking plugins with `-Bsymbolic`, so libstd's TLS-destructor and pthread-key registrations bind
   to the SDK's hooks.
5. **Permissions follow LuckPerms semantics.** Paper itself has no wildcards; `plugin.*`, `*`, negation,
   weights and contexts all come from LuckPerms. Unregistered nodes are denied by default.
6. **Few signatures.** CSS's `gamedata.json` has had 81 commits since 2023-11. We resolve schema fields by name
   at runtime, find vtables through RTTI, and check signatures against the on-disk binaries (the supervisor, before every start)
   so other plugins' hooks don't break our patterns. A missing signature disables a feature; it does not crash the server.

7. **One bundle: the supervisor and the framework** (2026-10-02). Below the
   server, a supervisor installs CS2 and Metamod, starts the game, watches it
   (a heartbeat the game thread writes, crash reports), restarts and updates
   it, builds the plugins and serves the API; above it, the framework runs the
   plugins. Rented servers where you can only upload `addons/` are not a
   target. Everything that doesn't need the game's memory left the game
   process. Details: [supervisor-plan.md](supervisor-plan.md).
8. **Names** (2026-10-01): commands people run are `cr_<command>` (chat
   `!command`); plugin settings are `crs_<plugin>_<setting>` console variables.
9. **Linux only.** Windows servers are not a goal (2026-10-02).

## Build and toolchain

- The shim is plain C++ built by `make` against `s2sdk` (cs2 branch) and
  `metamod-source` (+ KHook) submodules, with
  `-D_GLIBCXX_USE_CXX11_ABI=0 -DMETA_IS_SOURCE2 -DPLATFORM_64BITS`, and linked
  with the core's Rust staticlib into `csrs.so` (only `CreateInterface`
  exported).
- Engine-owned allocations (CUtl containers, strings the engine frees) go
  through tier0 `g_pMemAlloc`; Rust keeps its own allocator.
- Plugins are built with `panic = "unwind"`, and every handler is wrapped in
  `catch_unwind`: a panic is logged and the handler returns an error.
- Explicitly **not** used: `s2binlib` (GPL: its ideas were reimplemented),
  `abi_stable` (stalled, never unloads; the C ABI is small enough to write by
  hand), funchook/DynoHook/asmjit (KHook replaces them), wasmtime (deferred:
  a wasm tier for untrusted plugins could reuse the descriptor/handler model).

## Risks (2026-09-28, with what was done)

| Risk | Mitigation |
|---|---|
| Old plugin copies stay pinned in memory (rust#59629) | Unique filenames (reload always works); SDK TLS-destructor routing; leak detection + logging; proven in Phase 0 before building on it |
| A plugin crash takes down the server | `catch_unwind` on every handler; lifetimes stop entity pointers escaping; documented as a trusted-code model like CSS; optional wasm tier later |
| Dangling references after reload | Host owns all registrations and copies all strings; timers and async results go through named handlers; per-plugin runtime joined before unload |
| CS2 updates break signatures and vtable offsets | Few sigs, RTTI vtables, schema by name, feature-gated sigs; the supervisor checks every signature after each CS2 update and takes broken ones from CounterStrikeSharp's feed only if they match exactly once |
| Metamod / KHook API changes | All Metamod contact is inside the shim; the supervisor pins Metamod's version (`[versions]`) |
| State format changes between plugin versions | MessagePack with named fields + `#[serde(default)]`; a failed decode is reported and falls back to the default value |
| Compile times for `.rs` plugins | Shared target dir (SDK compiled once); builds run in the supervisor at idle priority, before the game starts |
| Server may not have Rust installed | Prebuilt `.so` works without it; `csrs build` CLI; clear error when `cargo` is missing |
| Licensing | Don't copy GPL code (CSS, s2binlib, CS2Fixes). s2sdk / metamod / KHook are fine. MIT since 2026-10-02 |

## Open questions from back then

1. Linux only: decided, yes.
2. License: decided 2026-10-02, MIT (`LICENSE`, `THIRD_PARTY.md`).
3. Coexisting with CounterStrikeSharp on one server: KHook makes it workable;
   not tested.
4. Name and prefixes: decided 2026-10-01 (`csrs`, `cr_`, `crs_`).

## Sources (selection)

- CounterStrikeSharp: https://github.com/roflmuffin/CounterStrikeSharp (KHook migration PR #1418)
- Metamod:Source `ISmmPlugin.h` / `ISmmAPI.h`: https://github.com/alliedmodders/metamod-source/tree/master/core
- KHook: https://github.com/Kenzzer/KHook
- s2sdk cs2 (hl2sdk's `cs2` branch until 2026-12-08) + manifests: https://github.com/alliedmodders/s2sdk/tree/cs2, https://github.com/alliedmodders/hl2sdk-manifests
- SwiftlyS2: https://github.com/swiftly-solution/swiftlys2 · ModSharp: https://github.com/Kxnrl/modsharp-public
- Rust prior art: https://github.com/Cryotheus/rust_source_sdk_2013, https://github.com/dollannn/counterstrikerust, https://github.com/asherkin/sm-ext-rs
- Schema dumper: https://github.com/GAMMACASE/Source2SchemaDumper
- dlclose/TLS issue: https://github.com/rust-lang/rust/issues/59629 · workaround write-up: https://kampffrosch94.github.io/posts/hotreloading_rust/
- hot-lib-reloader: https://github.com/rksm/hot-lib-reloader-rs
- Pumpkin's native→wasm reasoning (for the deferred wasm tier): https://blog.pumpkinmc.org/2026-05-11-why-wasm
- cargo script status: https://github.com/rust-lang/cargo/pull/16569
- LuckPerms wiki: https://luckperms.net/wiki (Advanced-Setup, Context, Weight, Tracks, Storage-types)
- Paper permissions: https://github.com/PaperMC/Paper/blob/main/paper-api/src/main/java/org/bukkit/permissions/PermissibleBase.java
- awesome-cs2: https://github.com/samyycX/awesome-cs2
