# csrs-alertmanager

Sends alerts to a Prometheus [Alertmanager](https://prometheus.io/docs/alerting/latest/alertmanager/),
which routes them wherever you already page people (email, PagerDuty,
Opsgenie, Slack...).

```toml
[extensions.alerts]
enabled = true
run = "extensions/csrs-alertmanager"
allow = ["events"]
config = { url = "http://alertmanager:9093", labels = { team = "cs2" } }
```

## Alerts

| Alert | Severity | Fires on | Resolved by |
|---|---|---|---|
| `CS2ServerCrashed` | critical | `server.crashed` | `server.started` |
| `CS2ServerHung` | critical | `server.hung` | `server.started` |
| `CsrsNotLoaded` | critical | `csrs.not_loaded` | `server.started` |
| `CS2UpdateFailed` | critical | `update.finished` with `ok: false` | `update.finished` with `ok: true` |
| `CsrsPluginQuarantined` (label `plugin`) | warning | `plugin.quarantined` | expires after `quarantine_hours` |
| `CsrsUpgradeRolledBack` (label `package`) | critical | `upgrade.rolled_back` | expires after `rollback_hours` |

The severity is the event's in `csrs_ext::summary` (what every notifier
uses). Every alert has the labels `alertname`, `severity`, `service="csrs"`,
`instance` (the csrs instance) and your `labels`; annotations `summary` and
`description`. Firing alerts are resent every `resend` seconds; resolved ones
are sent with `endsAt` = now, again with every batch until Alertmanager takes
them. Active and unsent resolved alerts are kept in the extension's state folder, so restarting it doesn't lose them (a file it can't read is set
aside, not overwritten).

## Config

| Key | Default | |
|---|---|---|
| `url` | | Alertmanager's address (required) |
| `token` | `""` | name of a secret file with a bearer token, if Alertmanager sits behind auth |
| `resend` | `60` | seconds between resends of firing alerts |
| `labels` | `{}` | extra labels on every alert |
| `generator_url` | `""` | `generatorURL` of the alerts (e.g. a dashboard) |
| `quarantine_hours` | `24` | |
| `rollback_hours` | `6` | |
