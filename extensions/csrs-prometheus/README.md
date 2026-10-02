# csrs-prometheus

A `/metrics` endpoint for Prometheus.

```toml
[extensions.prometheus]
enabled = true
run = "extensions/csrs-prometheus"
allow = ["events", "status"]
config = { bind = "127.0.0.1:9187" }
```

```yaml
# prometheus.yml
scrape_configs:
  - job_name: csrs
    static_configs: [{ targets: ["cs2-host:9187"] }]
```

## Metrics

Every metric has the label `server` (the csrs instance).

| Metric | Type | |
|---|---|---|
| `csrs_supervisor_reachable` | gauge | the last status poll reached the supervisor |
| `csrs_up` | gauge | the game server is running |
| `csrs_players{kind="human"\|"bot"}` | gauge | |
| `csrs_uptime_seconds` | gauge | how long the game process has been running |
| `csrs_frame_ms` | gauge | recent frame time, when the supervisor reports it |
| `csrs_plugins{state}` | gauge | plugins by state (`loaded`, `failed`, ...) |
| `csrs_info{csrs, cs2, ...}` | gauge | versions (always 1) |
| `csrs_crashes_total` | counter | `server.crashed` events |
| `csrs_hangs_total` | counter | `server.hung` events |
| `csrs_restarts_total` | counter | starts other than a plain first start |
| `csrs_updates_total{ok}` | counter | CS2 updates, by whether their checks passed |

Gauges come from `GET /api/supervisor` every `interval` seconds; counters
from the event stream, counted since the exporter started (Prometheus
handles the reset; use `increase()`).

## Config

| Key | Default | |
|---|---|---|
| `bind` | `127.0.0.1:9187` | where `/metrics` is served (no authentication: keep it on a private address) |
| `interval` | `15` | seconds between status polls |
