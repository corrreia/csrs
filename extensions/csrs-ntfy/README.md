# csrs-ntfy

Phone notifications through [ntfy](https://ntfy.sh): install the ntfy app,
subscribe to a topic, and get pushed when the server crashes, freezes, gets
updated or csrs doesn't load.

A topic on ntfy.sh is public to whoever knows its name, so pick a long random
one and keep it in `secrets/`:

```sh
head -c 18 /dev/urandom | base64 | tr -d '/+=' > secrets/ntfy-topic
```

```toml
[extensions.ntfy]
enabled = true
run = "extensions/csrs-ntfy"
allow = ["events"]
config = { topic = "ntfy-topic" }
```

## Config

| Key | Default | |
|---|---|---|
| `server` | `https://ntfy.sh` | your own ntfy server, if you run one |
| `topic` | | name of the secret file with the topic (required) |
| `token` | `""` | name of a secret file with an access token (for protected topics) |
| `click` | `""` | URL opened when the notification is tapped |
| `skip_fresh_starts` | `true` | no notification for a plain first start |

The events it gets by default: crashes, hangs, starts, `server.not_started`,
`csrs.not_loaded`, quarantines, restarts, updates, upgrades; `events` in its
`[extensions.<name>]` entry chooses others.
Priority follows severity: crash, freeze, failed update = 5 (urgent);
warnings = 4; back up / updated = 3; everything else = 2.
