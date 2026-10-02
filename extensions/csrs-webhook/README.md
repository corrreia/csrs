# csrs-webhook

Sends every matching event to an HTTP endpoint: your own service, a chat
system's incoming webhook, an automation tool.

```toml
[extensions.webhook]
enabled = true
run = "extensions/csrs-webhook"
events = ["server.*", "update.*", "match.ended"]
allow = ["events"]
config = { url = "my-webhook" }        # a file in secrets/ holding the URL
```

## Config

| Key | Default | |
|---|---|---|
| `url` | | name of the secret file with the URL |
| `url_value` | | the URL itself, when it isn't secret (instead of `url`) |
| `method` | `POST` | `POST`, `PUT` or `PATCH` |
| `headers` | `{}` | extra headers, e.g. `{ "X-Source" = "csrs" }` |
| `header_secrets` | `{}` | header name → secret file name, e.g. `{ "Authorization" = "hook-auth" }` |
| `template` | `""` | the body; empty sends the event as JSON (below) |
| `content_type` | `application/json` | content type of a templated body |
| `timeout` | `15` | seconds per request |
| `types` | `["*"]` | event types (globs); usually set with `events` instead |

Without a template the body is the event plus a summary:

```json
{"seq": 12, "time": 1790953445123, "type": "server.crashed", "instance": "main",
 "body": {"plugin": "match", "signal": "SIGSEGV ..."},
 "summary": {"title": "Server crashed", "text": "...", "severity": "critical",
             "fields": [{"name": "plugin", "value": "match"}]}}
```

## Templates

Placeholders: `{type}`, `{instance}`, `{seq}`, `{time}` (Unix ms),
`{time_iso}`, `{title}`, `{text}`, `{severity}`, `{message}` (text and
`label: value` lines), `{body}` (the body as JSON), `{body.<path>}` (one
field; strings without quotes). `{json:<name>}` inserts the value
JSON-encoded, for templates that are JSON. `{{` and `}}` are literal braces.

```toml
config = { url = "slack", template = '{{"text": {json:message}}}' }
```

Failed requests (no answer, 429, 5xx) are retried; an event that still can't
be delivered after a few attempts is skipped and logged.
