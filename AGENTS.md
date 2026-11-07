# Working on csrs

csrs is a Rust framework for Counter-Strike 2 servers, shipped as one bundle:
a supervisor that runs the server (install, launch, watchdog, updates, builds,
API, events) and a core inside the game that loads Rust plugins. Read the
skill for what you are changing first:

| Changing | Read |
|---|---|
| a plugin (`plugins/`, `examples/plugins/`, a new game feature) | `.agents/skills/csrs-plugin/SKILL.md` |
| an extension (`extensions/`, `crates/csrs-ext`, a link to an outside service) | `.agents/skills/csrs-extension/SKILL.md` |
| csrs itself (core, shim, SDK, ABI, supervisor, link, gamedata, CLI) | `.agents/skills/csrs-core/SKILL.md` |

The docs are the reference:

- `docs/architecture.md`: how it works;
- `docs/writing-plugins.md`: the SDK;
- `docs/server-admin.md`: running a server;
- `docs/development.md`: building, testing, deploying;
- `docs/design-notes.md`: why.

`TODO.md` has what's next.

## Rules for every change

- **Uniformity first.** New features use the existing primitives (actions,
  the menu, the UI kit, settings, stores, events) the way the bundled
  plugins do.
- **Defaults for everything, everything configurable.** Optional
  integrations are extensions, never built in.
- **The game thread never waits.** Heavy work goes to the supervisor or to
  background threads.
- **The ABI between core and plugins is append-only.**
- **Text players see lives in `lang/en.toml` and `lang/pt.toml`.**
- **Tests:** `cargo test --workspace` and `cargo test -p csrs --features
  testing` (the SDK's fake-server tests); for plugins, `csrs check` and
  `csrs test`; for the supervisor end to end,
  `cargo test -p csrs-server --test supervisor`.
- **Git:** work on a branch. Ask before pushing, merging into `main`,
  publishing (crates.io, the Workshop) or anything else outside this machine
  and the dev server.
