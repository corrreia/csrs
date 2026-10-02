# csrs-discord

Discord messages for what happens on the server: crashes (with the plugin
that was running), freezes, csrs not loading, quarantined plugins, planned
restarts, CS2 updates and their checks, upgrades and rollbacks, match results.

1. In Discord: channel settings → Integrations → Webhooks → New Webhook → copy URL.
2. Put the URL in a file in the server's `secrets/` folder, e.g. `secrets/discord`.
3. In `csrs.toml`:

```toml
[extensions.discord]
enabled = true
run = "extensions/csrs-discord"
allow = ["events"]
config = { webhook = "discord", mention = "123456789012345678" }
```

## Config

| Key | Default | |
|---|---|---|
| `webhook` | | name of the secret file with the webhook URL (required) |
| `mention` | `""` | pinged for serious events: a role id, `here`, `everyone`, or a raw mention (`<@user id>`) |
| `mention_on` | `["server.crashed", "server.hung", "csrs.not_loaded", "upgrade.rolled_back"]` | event types that ping |
| `username` | `csrs` | the webhook's display name |
| `avatar_url` | `""` | |
| `skip_fresh_starts` | `true` | no "server is up" message after a plain first start (still sent after a crash, update or planned restart) |
| `types` | crashes, hangs, starts, `csrs.not_loaded`, quarantines, restarts, updates, upgrades, `match.ended` | event types (globs) |

Messages are embeds coloured by severity (red: crash, freeze, failed update;
orange: warnings; green: back up, updated; blue: everything else).
Discord's rate limits are respected (it waits as long as Discord asks).
