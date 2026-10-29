# Contributing to csrs

csrs is a Rust framework for Counter-Strike 2 dedicated servers and the
supervisor that runs them. It builds and runs on Linux only.

## Build and test

[docs/development.md](docs/development.md) has the requirements, the layout,
the build, the dev loop and every kind of test. The short version:

```sh
git clone --recurse-submodules https://github.com/corrreia/csrs
tools/ci.sh                 # everything CI checks: workspace tests, every plugin's csrs check / csrs test, the Python tools
make                        # the C++ shim and the package (needs the submodules)
```

For a plugin, `target/debug/csrs check plugins/<name>` and
`target/debug/csrs test plugins/<name>` (after `cargo build -p csrs-cli`). For
the supervisor end to end, `cargo test -p csrs-server --test supervisor`.
Anything that needs CS2 itself goes on a test server of your own
(`local.mk`, see the dev loop in docs/development.md).

## Changes

Work on a branch and open a pull request against `main`. CI runs on every PR,
forks included. Keep commits small and say in the PR what you tested and what
still needs a server with players.

The rules every change follows (from [AGENTS.md](AGENTS.md)):

- New features use what csrs already has (actions, the menu, the UI kit,
  settings, stores, events) the way the bundled plugins do.
- Everything has a default and everything is configurable. Optional
  integrations are extensions, never built in.
- The game thread never waits. Heavy work goes to the supervisor or to a
  background thread.
- The ABI between the core and plugins is append-only.
- Text players see lives in `lang/en.toml` and `lang/pt.toml` (the plugin's,
  or `crates/csrs-core/lang/` for the core). Add it to both.

Coding agents should read AGENTS.md and the skill it points to for the part
they change.

## Code from elsewhere

Don't copy GPL code into csrs. CounterStrikeSharp, CS2Fixes and similar
projects are references only. Code ported from a permissively licensed
project keeps its notice and gets a line in [THIRD_PARTY.md](THIRD_PARTY.md).

Security problems go through [SECURITY.md](SECURITY.md), not issues.
