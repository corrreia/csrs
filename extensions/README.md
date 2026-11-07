# csrs extensions

Programs that react to what happens on a csrs server. Each one runs as its own
process, started and restarted by the supervisor (`[extensions.<name>]` in
`csrs.toml`), receives the supervisor's events and may call its API. A broken
extension can't take the server or the supervisor down.

| Extension | What |
|---|---|
| [csrs-webhook](csrs-webhook) | POST each event to a URL (JSON, or your own template) |
| [csrs-discord](csrs-discord) | Discord messages: crashes, updates, quarantines, match results |
| [csrs-ntfy](csrs-ntfy) | phone notifications through ntfy |
| [csrs-alertmanager](csrs-alertmanager) | Prometheus Alertmanager alerts |
| [csrs-prometheus](csrs-prometheus) | a `/metrics` exporter |
| [csrs-panel](csrs-panel) | a web panel: status, console, events, plugins, crashes, every plugin action |

## Writing one

With the `csrs-ext` crate (`crates/csrs-ext`):

```rust
#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Config {
    prefix: String,
}

fn main() {
    let (client, cfg): (csrs_ext::Client, Config) = csrs_ext::start();
    csrs_ext::stop(client.run(&["server.crashed", "match.ended"], |event| {
        csrs_ext::log(&format!("{}{}: {}", cfg.prefix, event.kind, event.body));
        Ok(()) // Err(..) = tried again a few times, then skipped
    }));
}
```

The types passed to `run` are the extension's default: what the admin lists
in `events` for it in csrs.toml wins (`from_start = true` there: a first run
starts from the oldest event the supervisor keeps).

`run` reconnects by itself and continues after the last event it handled
(stored in the extension's state folder), so every event is delivered at
least once. `csrs_ext::summary::describe(&event)` gives a title, text,
fields and severity for every event type csrs publishes (and the body of
those plugins publish), so notifiers say the same thing.
Other languages: `GET /api/events?since=<seq>&types=<globs>` is a plain
server-sent events stream (see the crate docs).
