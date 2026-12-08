"""What changed upstream since the last run: CS2 itself, the tools the server
runs (Metamod, MultiAddonManager), the SDK and the code csrs ports.

Runs daily from .github/workflows/upstream-watch.yml. Keeps one open issue,
"Upstream watch": its body shows where everything is now (and the state, in a
hidden comment). Each change gets its own issue (labelled "upstream"), or a
comment on that source's issue if one is still open; the workflow then has
Claude triage each one. A source that can't be reached keeps its last value
and is named in the body.

  python3 tools/upstream_watch.py             # GITHUB_TOKEN, GITHUB_REPOSITORY
  python3 tools/upstream_watch.py --dry-run   # prints instead of writing
  python3 tools/upstream_watch.py --show N    # issue N for triage: trusted comments only
"""
import json, os, pathlib, re, sys, tomllib, urllib.error, urllib.request
from datetime import datetime, timezone

ROOT = pathlib.Path(__file__).resolve().parent.parent
MARKER = "upstream-watch-state"
TITLE = "Upstream watch"
LABEL = "upstream"
# Anyone can open an issue on a public repository, with the state marker or a
# source's title in it. Only these authors' issues are read back and triaged.
TRUSTED = {"OWNER", "MEMBER", "COLLABORATOR"}
BOT = "github-actions[bot]"

# (key, kind, what, why it matters to csrs)
WATCH = [
    ("cs2", "cs2", None, "game updates break signatures, offsets and engine interfaces"),
    ("cs2-news", "steam-news", 730, "the patch notes (new scripting and HUD classes came this way)"),
    ("metamod", "metamod", None, "the server runs it; compared with our default in crates/csrs-server/pinned.toml"),
    ("multiaddonmanager", "release", "Source2ZE/MultiAddonManager", "delivers the UI addon; compared with our default"),
    ("counterstrikesharp", "release", "roflmuffin/CounterStrikeSharp", "its fixes after an update show what moved"),
    ("cssharp-gamedata", "commits", ("roflmuffin/CounterStrikeSharp", "main", "configs/addons/counterstrikesharp/gamedata/gamedata.json"), "the core's gamedata feed"),
    ("s2sdk", "commits", ("alliedmodders/s2sdk", "cs2", None), "the engine headers the shim is built with (third_party/s2sdk)"),
    ("inventory-simulator", "commits", ("ianlucas/cs2-css-inventory-simulator", "main", None), "plugins/inventory is a port of it: its fixes are ours to copy"),
]


def get(url, token=None, raw=False):
    req = urllib.request.Request(url, headers={"User-Agent": "csrs-upstream-watch", "Accept": "application/vnd.github+json"})
    if token and url.startswith("https://api.github.com/"):
        req.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(req, timeout=30) as r:
        body = r.read().decode()
    return body if raw else json.loads(body)


PINNED = ROOT / "crates/csrs-server/pinned.toml"


def our_defaults():
    pinned = tomllib.loads(PINNED.read_text())
    return {k: pinned[k] for k in ("metamod", "multiaddonmanager")}


def read(kind, what, token):
    """Where a source is now: {"id": what changes, "text": one line, "link": ...}."""
    if kind == "cs2":
        r = get("https://api.steampowered.com/ISteamApps/UpToDateCheck/v1/?appid=730&version=0")["response"]
        version = re.search(r"([\d.]+)\s*$", r["message"]).group(1)
        return {"id": version, "text": f"CS2 {version}", "link": "https://steamdb.info/app/730/patchnotes/"}
    if kind == "steam-news":
        n = get(f"https://api.steampowered.com/ISteamNews/GetNewsForApp/v2/?appid={what}&count=1&feeds=steam_community_announcements&maxlength=0")["appnews"]["newsitems"][0]
        day = datetime.fromtimestamp(n["date"], timezone.utc).strftime("%Y-%m-%d")
        notes = re.sub(r"\[/?[a-z0-9*]+[^\]]*\]", "", n["contents"]).strip()
        return {"id": n["gid"], "text": f"{n['title']} ({day})", "link": n["url"], "notes": notes[:3000]}
    if kind == "metamod":
        name = get("https://mms.alliedmods.net/mmsdrop/2.0/mmsource-latest-linux", raw=True).strip()
        version = re.search(r"mmsource-(.+)-linux", name).group(1)
        return {"id": version, "text": f"Metamod {version}", "link": "https://www.metamodsource.net/downloads.php?branch=dev"}
    if kind == "release":
        r = get(f"https://api.github.com/repos/{what}/releases/latest", token)
        return {"id": r["tag_name"], "text": f"{r['tag_name']} ({r['published_at'][:10]})", "link": r["html_url"], "notes": (r.get("body") or "")[:1500]}
    if kind == "commits":
        repo, branch, path = what
        q = f"?sha={branch}&per_page=1" + (f"&path={path}" if path else "")
        c = get(f"https://api.github.com/repos/{repo}/commits{q}", token)[0]
        first = c["commit"]["message"].splitlines()[0]
        return {"id": c["sha"], "text": f"{c['sha'][:8]} {first} ({c['commit']['committer']['date'][:10]})", "link": c["html_url"]}
    raise ValueError(kind)


def commits_between(repo, base, head, path, token):
    """The commits from base to head (newest first) and the files they touch."""
    r = get(f"https://api.github.com/repos/{repo}/compare/{base}...{head}", token)
    files = [f["filename"] for f in r.get("files", [])]
    commits = [c for c in reversed(r["commits"])]
    if path:  # the compare covers the whole repository
        files = [f for f in files if f == path]
    return commits, files


def changes(old, new):
    """Keys whose id moved since the last run (a source that failed now isn't one)."""
    return [k for k, v in new.items() if v and k in old and old[k] and old[k]["id"] != v["id"]]


def describe(key, before, now, token):
    kind, what = next((k, w) for (n, k, w, _) in WATCH if n == key)
    lines = [f"### {key}: {before['text']} → [{now['text']}]({now['link']})"]
    if kind == "commits":
        repo, _, path = what
        try:
            commits, files = commits_between(repo, before["id"], now["id"], path, token)
            for c in commits[:15]:
                lines.append(f"- [`{c['sha'][:8]}`]({c['html_url']}) {c['commit']['message'].splitlines()[0]}")
            if len(commits) > 15:
                lines.append(f"- … and {len(commits) - 15} more")
            if files and not path:
                shown = ", ".join(f"`{f}`" for f in files[:20])
                lines.append(f"\nFiles: {shown}" + (f" and {len(files) - 20} more" if len(files) > 20 else ""))
        except Exception as e:
            lines.append(f"(couldn't list the commits: {e})")
    elif now.get("notes"):
        lines.append("\n" + "\n".join("> " + l for l in now["notes"].splitlines() if l.strip()))
    return "\n".join(lines)


def behind(state, defaults):
    """Our defaults that aren't the latest upstream."""
    out = []
    mm, mam = state.get("metamod"), state.get("multiaddonmanager")
    if mm and mm["id"] != defaults["metamod"]:
        out.append(f"Metamod: latest {mm['id']}, our default {defaults['metamod']}")
    if mam and mam["id"].lstrip("v") != defaults["multiaddonmanager"]:
        out.append(f"MultiAddonManager: latest {mam['id']}, our default {defaults['multiaddonmanager']}")
    return out


def render_body(state, failed, defaults, now):
    rows = "\n".join(
        f"| {key} | " + (f"[{state[key]['text']}]({state[key]['link']})" if state.get(key) else "–") + f" | {why} |"
        for (key, _, _, why) in WATCH
    )
    parts = [
        "Where csrs's upstreams are, checked daily by `tools/upstream_watch.py` "
        "(`.github/workflows/upstream-watch.yml`). "
        "Each change gets its own issue, labelled `upstream`.",
        f"\n| Source | Now | Why |\n|---|---|---|\n{rows}",
        f"\nLast checked {now}.",
    ]
    late = behind(state, defaults)
    if late:
        parts.append("\n**Behind:** " + "; ".join(late) + " (`crates/csrs-server/pinned.toml`).")
    if failed:
        parts.append("\n**Couldn't check:** " + "; ".join(f"{k} ({e})" for k, e in failed.items()))
    saved = json.dumps({k: {"id": v["id"], "text": v["text"], "link": v["link"]} for k, v in state.items()})
    # Upstream text (a commit message) could close the comment early.
    saved = saved.replace(">", "\\u003e")
    parts.append(f"\n<!-- {MARKER} {saved} -->")
    return "\n".join(parts)


def parse_state(body):
    m = re.search(rf"<!-- {MARKER} (.*?) -->", body or "", re.S)
    return json.loads(m.group(1)) if m else {}


class Issues:
    def __init__(self, repo, token, dry):
        self.base, self.token, self.dry = f"https://api.github.com/repos/{repo}/issues", token, dry

    def call(self, method, url, data):
        if self.dry:
            print(f"--- {method} {url} {data.get('title', '')}\n{data.get('body', data)}\n")
            return {}
        req = urllib.request.Request(url, data=json.dumps(data).encode(), method=method, headers={
            "User-Agent": "csrs-upstream-watch", "Accept": "application/vnd.github+json", "Authorization": f"Bearer {self.token}"})
        with urllib.request.urlopen(req, timeout=30) as r:
            return json.loads(r.read().decode())

    def open(self):
        if not self.token:
            return []
        return [i for i in get(f"{self.base}?state=open&per_page=100", self.token) if "pull_request" not in i and ours(i)]

    def label(self):
        """Creates the label once (422: it exists)."""
        try:
            self.call("POST", self.base.rsplit("/", 1)[0] + "/labels",
                      {"name": LABEL, "color": "c5def5", "description": "a change upstream (tools/upstream_watch.py)"})
        except urllib.error.HTTPError as e:
            if e.code != 422:
                raise


def ours(issue):
    return issue.get("author_association") in TRUSTED or (issue.get("user") or {}).get("login") == BOT


def render_issue(issue, comments):
    """Issue `issue` as the triage reads it: its title, its body and only the
    comments of trusted authors (anyone can comment on a public repository's
    issue). None when the issue itself isn't ours."""
    if not ours(issue):
        return None
    parts = [f"# #{issue['number']} {issue['title']}", issue.get("body") or ""]
    kept = [c for c in comments if ours(c)]
    for c in kept:
        parts.append(f"\n---\n{(c.get('user') or {}).get('login', '?')} ({c.get('created_at', '')[:10]}):\n\n{c.get('body') or ''}")
    if len(kept) < len(comments):
        parts.append(f"\n---\n({len(comments) - len(kept)} comment(s) by people outside the repository left out.)")
    return "\n".join(parts) + "\n"


def show(repo, token, number):
    """Prints issue `number` for triage (render_issue); fails when it isn't ours."""
    base = f"https://api.github.com/repos/{repo}/issues/{number}"
    comments, page = [], 1
    while True:
        batch = get(f"{base}/comments?per_page=100&page={page}", token)
        comments += batch
        if len(batch) < 100:
            break
        page += 1
    text = render_issue(get(base, token), comments)
    if text is None:
        sys.exit(f"issue #{number} wasn't opened by the workflow or a maintainer: not triaged")
    print(text, end="")


def source_title(key):
    return f"Upstream: {key} "


def report(issues, open_issues, key, now, text, tracker):
    """Opens the issue for a change, or adds it to that source's open one. Returns its number."""
    mine = next((i for i in open_issues if i["title"].startswith(source_title(key)) and i["number"] != tracker), None)
    if mine:
        issues.call("POST", f"{issues.base}/{mine['number']}/comments", {"body": "Moved again:\n\n" + text})
        return mine["number"]
    title = (source_title(key) + now["text"])[:200]
    footer = (f"\n\n---\nFrom the upstream watch (#{tracker}). Claude triages it: closes it if csrs needs "
              "nothing, or opens a PR that closes it; `needs-human` means a person has to look.")
    created = issues.call("POST", issues.base, {"title": title, "body": text + footer, "labels": [LABEL]})
    return created.get("number")


def main():
    dry = "--dry-run" in sys.argv
    token = os.environ.get("GITHUB_TOKEN")
    repo = os.environ.get("GITHUB_REPOSITORY", "corrreia/csrs")
    if "--show" in sys.argv:
        number = sys.argv[sys.argv.index("--show") + 1:][:1]
        if not number or not number[0].isdigit():
            sys.exit("--show needs an issue number")
        return show(repo, token, int(number[0]))
    if not token and not dry:
        sys.exit("GITHUB_TOKEN is not set (or use --dry-run)")
    issues = Issues(repo, token, dry)
    open_issues = issues.open()
    issue = next((i for i in open_issues if MARKER in (i.get("body") or "")), None)
    old = parse_state(issue["body"]) if issue else {}

    new, failed = {}, {}
    for (key, kind, what, _) in WATCH:
        try:
            new[key] = read(kind, what, token)
        except Exception as e:
            failed[key] = str(e)[:120]
            new[key] = old.get(key)
    moved = changes(old, new)
    state = {k: v for k, v in new.items() if v}
    now = datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    body = render_body(state, failed, our_defaults(), now)

    if not issue:
        created = issues.call("POST", issues.base, {"title": TITLE, "body": body})
        print(f"started watching ({len(state)} sources): {created.get('html_url', 'dry run')}")
        return
    reported = []
    if moved:
        issues.label()
        reported = [report(issues, open_issues, k, new[k], describe(k, old[k], new[k], token), issue["number"]) for k in moved]
    issues.call("PATCH", f"{issues.base}/{issue['number']}", {"body": body})
    # For the workflow's next job: the issues Claude should triage.
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a") as out:
            out.write(f"issues={json.dumps([n for n in reported if n])}\n")
    print(f"{len(moved)} change(s): {', '.join(moved) or 'none'}" + (f" (issues {reported})" if reported else "")
          + (f"; couldn't check {', '.join(failed)}" if failed else ""))


if __name__ == "__main__":
    main()
