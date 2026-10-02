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
fn main() {
    let client = csrs_ext::Client::from_env().expect("started by the supervisor");
    let err = client.run(&["server.crashed", "match.ended"], |event| {
        csrs_ext::log(&format!("{}: {}", event.kind, event.body));
        Ok(()) // Err(..) = tried again a few times, then skipped
    });
    csrs_ext::log(&format!("stopped: {err}"));
}
```

The types passed to `run` are the extension's default: what the admin lists
in `events` for it in csrs.toml (and the config key `types`) wins.

`run` reconnects by itself and continues after the last event it handled
(stored in the extension's state folder), so every event is delivered at
least once. `csrs_ext::summary::describe(&event)` gives a title, text,
fields and severity for every event type, so notifiers say the same thing.
Other languages: `GET /api/events?since=<seq>&types=<globs>` is a plain
server-sent events stream (see the crate docs).
