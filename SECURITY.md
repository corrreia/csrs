# Security

Report a vulnerability privately with GitHub's private vulnerability
reporting (this repository's **Security** tab, **Report a vulnerability**).
Don't open a public issue for it. Say which version (`csrs server status`
prints it), how to reproduce it, and what an attacker gets.

csrs is early, so expect an answer in days, not hours. Fixes go into `main`;
there are no maintained release branches yet.

## In scope

- **The supervisor's HTTP API** (`[api]` in csrs.toml, docs/server-admin.md).
  Without an admin token it has no authentication by design. It then only
  listens on a loopback address (the default bind is `127.0.0.1:27080`) and
  refuses requests from web browsers (an `Origin` header) and for other host
  names. A public bind needs an admin token of 16 or more characters, and
  every request then needs it; extension tokens get only their scopes. A way
  past any of that is in scope.
- **The link** between the supervisor and the core (crates/csrs-ipc, a Unix
  socket) and the supervisor's control socket (`run/supervisor.sock`, used by
  `csrs server ...`). Another local user reaching either is in scope, and so
  is a message that crashes or takes over the other side.
- **Plugin capabilities, as documented.** They make what a plugin does
  visible and catch mistakes. They are not a sandbox. A plugin is native code
  inside the game server and can do anything the server process can
  (docs/writing-plugins.md, "Capabilities"). A plugin escaping its declared
  capabilities through csrs's own functions is a bug worth reporting; a
  malicious plugin you installed is not a csrs vulnerability.
- Secrets the supervisor keeps in `secrets/` (the GSLT, the Web API key,
  tokens) leaking into logs, events, the API or crash reports.

## Out of scope

CS2, Metamod:Source and MultiAddonManager themselves (report those upstream),
and what an admin can do with the permissions they were given.
