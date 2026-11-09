# csrs-panel

A web panel for the server: state, map, players, versions, planned restarts
and holds, plugins (rebuild one), crashes and quarantined plugins (release,
clear), the live console (type commands), the live event log, and every
plugin action as a form (the same ones as chat, console, `!menu` and the API).
Start, stop, restart (now / when empty / when free), cancel, check for a CS2
update, back up.

```toml
[extensions.panel]
run = "extensions/csrs-panel"
allow = ["admin"]                         # what the panel may do (it uses its own token)
config = { bind = "127.0.0.1:8090", password = "panel" }  # a file in secrets/ holding the password
```

It asks for the password (HTTP Basic auth, any user name works). On
`127.0.0.1` it is for this machine only: open it through an SSH tunnel. To open
it from elsewhere, bind another address:

```toml
config = { bind = "0.0.0.0:8090", password = "panel" }
```

Without a password it doesn't start, unless it listens on loopback and you
say so: then **every account and program on this machine can use the panel,
with all its token's scopes** (with `allow = ["admin"]`: the console, start,
stop, upgrades, the configuration), even when the API itself needs a token.
Only for a machine nobody else uses:

```toml
config = { bind = "127.0.0.1:8090", no_password = true }
```

## Config

| Key | Default | |
|---|---|---|
| `bind` | `127.0.0.1:8090` | where it listens |
| `password` | | name of the secret file with the password (HTTP Basic auth); needed unless `no_password` |
| `no_password` | `false` | run without a password; loopback `bind` only, and every local account may then use the panel |
| `title` | the instance name | the page's title |
| `hosts` | `[]` | host names it answers to besides `localhost` / `127.0.0.1` / `[::1]` (a reverse proxy's public name); empty: its `bind` address's own, or any with `0.0.0.0` |

The page talks only to the panel, which passes `/api/...` requests on to the
supervisor with the panel's token. It passes on only what its own page sends:
requests for another host name (DNS rebinding), from another site (`Origin`)
and `/api/...` requests without the page's `X-Csrs-Panel: 1` header get a 403.
Behind a reverse proxy, give the proxy's public name in `hosts` and have the
proxy pass the browser's `Host` on (Caddy does; nginx needs
`proxy_set_header Host $http_host;`):

```toml
config = { bind = "127.0.0.1:8090", password = "panel", hosts = ["panel.example.com"] }
```

A smaller `allow` gives a smaller panel:
`["status", "events"]` is a read-only one, `["status", "events", "restart",
"actions:match.*"]` lets people restart and run match actions only.

Plain HTTP: put it behind a TLS reverse proxy (or an SSH tunnel) when it is
reachable from the internet.
