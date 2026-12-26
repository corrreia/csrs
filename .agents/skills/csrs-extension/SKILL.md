---
name: csrs-extension
description: Write, change or review a csrs extension, a separate program the supervisor runs that reacts to server events or calls the API (notifications, alerting, metrics, a web panel, bots). Use for anything in extensions/ or crates/csrs-ext, or when someone wants csrs to talk to an outside service.
---

# Writing a csrs extension

An extension is its own process, started and restarted by the supervisor. It
never runs inside the game, so a broken one can't take the server or the
supervisor down. Integrations (Discord, ntfy, Prometheus, a panel) are always
extensions, never built into the supervisor. The references are
`extensions/README.md`, `docs/server-admin.md` ("Events and extensions",
"The HTTP API") and the docs of `crates/csrs-ext`.

## Plugin or extension?

| It needs... | Write a |
|---|---|
| the game: players, entities, chat, the HUD, game events, a frame-accurate reaction | plugin (the `csrs-plugin` skill) |
| the outside world: HTTP to a service, a web page, metrics, a phone notification; or to keep running while the game is down | extension |
| both | a plugin that publishes events (`ctx.events().publish`) or offers actions, plus an extension that reacts to them or calls them |

## The primitives

| Primitive | What it is for |
|---|---|
| `let (client, cfg): (Client, Config) = csrs_ext::start()` | every `main` starts with it: the client from what the supervisor passes (the API address, the extension's token, its name, the instance, its config and its state folder; `csrs_ipc::event::env`) and the `config` table as your struct; a setup error is logged and exits 2. `csrs_ext::stop(err)` ends it after `run` (exit 1, the supervisor restarts it); `.or_exit()` for other setup steps |
| `client.run(&["server.crashed", "match.*"], \|event\| ..)` | the event loop: server-sent events from `/api/events`, reconnects by itself and continues after the last event handled (kept in the state folder), so every event arrives at least once. Return `Err` to have it retried a few times. The admin's `events = [...]` in csrs.toml wins over the types passed here; `from_start = true` there starts a first run from the oldest event kept |
| `Event` | `kind` (`server.crashed`, `match.ended`...), `seq`, `body`; helpers `text`, `number`, `flag`, `lookup("a.b")`, `plugin()`, `map()`, `reason()`, `report()`, `namespace()`; `body_as::<event::ServerCrashed>()` and the other body structs, `event::kind::*` for the types csrs publishes |
| `csrs_ext::summary::describe(&event)` | title, text, fields and severity for every event type, so all notifiers say the same thing; the only place severity is decided (alert levels, who gets pinged, the panel's colours). Add new event types there, not in each extension. `summary::NOTABLE`: the types notifiers subscribe to by default |
| `client.config::<T>()` | the `config = {...}` table from csrs.toml as your struct (`#[serde(default)]`, a default for everything) |
| `client.secret("key")` / `optional_secret("key")` | a config value that names a file in `secrets/`: tokens, webhook URLs, passwords. The extension sees only the files its `config` names. Never put secrets in csrs.toml itself |
| `client.load_state::<T>(name)` / `save_state` | a JSON file in the state folder, written atomically; one that can't be read is set aside, never overwritten |
| `csrs_ext::http::Http`, `with_retries`, `Reply::into_result("Service")` | calls to outside services: retries 429/5xx as the service asks (`Retry-After`), within a time budget; a non-2xx answer as an error. A configurable method is an `http::Method` in the config struct, so a bad one stops the extension at start |
| `csrs_ext::server::{listen, serve}` | a small HTTP server for extensions that listen (metrics, a panel) |
| `client.get` / `client.post` / `status` / `hold` / `release` | the API, limited to the token's scopes; its paths are `csrs_ext::api::*`; `status()` is the typed `csrs_ext::status::Status` |
| `csrs_ext::log` | a line in the supervisor's log under the extension's name (the supervisor adds the name) |
| `csrs_ext::glob` | the same glob matching the supervisor uses for event types (it lives in `csrs-ipc`) |

Scopes for `allow` (`csrs_ext::api::SCOPES`): `events`, `status`, `actions`
(or `actions:<plugin>.*`), `hold`, `restart`, `console` and `admin`. Ask for
the fewest that work.

Event types: `csrs_ipc::event::kind` lists every one csrs publishes (the
supervisor's `server.*`, `csrs.not_loaded`, `plugin.quarantined`,
`restart.*`, `update.*`, `upgrade.*`, `gamedata.fixed`, `backup.created`;
from the game `player.*`, `map.started`, `plugin.loaded` / `plugin.failed`)
with its body struct; plugins publish `<plugin>.<kind>` with bodies of their own.

## Rules

- **Modular.** One extension does one job. If it needs a supervisor feature,
  add an API route (see the `csrs-core` skill) rather than special-casing the
  extension in the supervisor.
- **Every setting has a default.** Document each one in the extension's
  README with a csrs.toml example. Secrets come from files in `secrets/`.
- **Safe by default.** Anything that listens (like `csrs-panel`) binds to
  loopback by default and refuses to start on a public address without a
  password. One that forwards to the API with its own scoped token (the panel)
  needs a password even on loopback (other local accounts could use the token
  otherwise) unless explicitly told not to, and answers only its own page
  (Host, Origin, a custom header).
- **At-least-once delivery.** Make handling an event twice harmless, or
  dedupe by `seq`.
- **Small and std-first.** The bundled extensions use `ureq`, `serde` and std
  threads, with no async runtime. Release builds strip debug info
  (`[profile.release]` in the workspace Cargo.toml).

## Workflow

1. Copy the closest one in `extensions/`: `csrs-webhook` (the smallest),
   `csrs-ntfy`, `csrs-discord`, `csrs-prometheus` (it serves HTTP) or
   `csrs-panel` (a web UI proxying the API).
2. Add it to the workspace `members` in `Cargo.toml` with a
   `[profile.release.package.csrs-<name>]` block like the others, write its
   `README.md`, and add a row to the table in `extensions/README.md`.
3. Build it with `cargo build --release -p csrs-<name>` and run its tests with
   `cargo test -p csrs-<name>`.
4. On the dev server, copy the binary to
   `/home/cs2server/csrs/extensions/csrs-<name>` and add
   `[extensions.<name>]` to csrs.toml with `run`, `events`, `allow` and
   `config`. Then check that `csrs server extensions` shows it running and
   `csrs server logs` shows its lines. `csrs server events -f` shows what it
   receives.
5. To test without the real service, point it at a local listener (for
   example `nc -l` or a tiny HTTP server on the VM). Say what still needs the
   real service: a Discord webhook, an ntfy topic, and so on.
