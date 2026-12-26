#!/usr/bin/env python3
"""Tests a running csrs server through its console and HTTP API.

    tools/uitest.py                 everything that doesn't disturb players
    tools/uitest.py --modes         also practice / match mode (changes the server's mode)
    tools/uitest.py -k inline       only the checks whose name contains "inline"
    tools/uitest.py --list          the checks

It needs the `uitest` plugin (examples/plugins/uitest) loaded on the server and
root SSH to the test server in DEPLOY_HOST. DEPLOY_HOST, DEPLOY_USER,
DEPLOY_HOME and DEPLOY_INSTANCE are what `make deploy` uses (local.mk, the
Makefile's defaults; docs/development.md); DEPLOY_* in the environment win.

How it works: the menu is opened for an EMPTY player slot (`cr_menu <slot>`),
buttons are pressed with `cr_uiclick <slot> <button>`, and what the HUD entity
then holds for that slot is read back with `cr_uitest_read <slot>`: the
classes and texts a client would be sent. So it checks everything up to the
wire, for a player with no special permissions. What it cannot check is what a
client draws (pictures, fonts, motion, sounds) and what needs a person (typing
in chat, a command typed without arguments, `!bot`): those are listed at the
end as things to look at in game.

No human is ever acted on: the player list is only looked at.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "panorama"))
from preview import parse_dump  # noqa: E402


def deploy_settings() -> dict[str, str]:
    """The DEPLOY_* settings as the Makefile resolves them; the environment's win."""
    given = ["%s=%s" % (k, v) for k, v in os.environ.items() if k.startswith("DEPLOY_")]
    out = subprocess.run(["make", "-s", "-C", os.path.join(HERE, ".."), "print-deploy"] + given, capture_output=True, text=True)
    if out.returncode != 0:
        sys.exit("make print-deploy failed:\n" + out.stderr)
    return dict(line.split("=", 1) for line in out.stdout.splitlines() if "=" in line)


DEPLOY = deploy_settings()
HOST = DEPLOY["DEPLOY_HOST"]
USER = DEPLOY["DEPLOY_USER"]
# The server runs under the csrs supervisor (csrs server run) in this home.
CSRS_HOME = DEPLOY["DEPLOY_HOME"]
INSTANCE = CSRS_HOME + "/instances/" + DEPLOY["DEPLOY_INSTANCE"]
CSRS_LOG_DIR = INSTANCE + "/logs"
PLUGINS_DIR = INSTANCE + "/plugins"
CSRS = DEPLOY["CSRS_REMOTE"]
# The instance's API (`[api] bind`), set once the server answers.
API = ""

with open(os.path.join(HERE, "..", "addon", "vocab.json")) as f:
    POOLS = json.load(f)["pools"]
TABS, CHIPS, TILES, ROWS, GRID_ROWS, GRID_COLS, TOASTS = (POOLS[k] for k in ("tabs", "chips", "tiles", "rows", "grid_rows", "grid_cols", "toasts"))


# ---------------------------------------------------------------------------
# The server
# ---------------------------------------------------------------------------

# One SSH connection for the whole run: a check does dozens of round trips.
CONTROL = os.path.join(os.environ.get("TMPDIR", "/tmp"), "csrs-uitest-%d" % os.getpid())
# Where curl leaves an answer on the server (one file per run).
ANSWER = "/tmp/csrs-uitest-%d.json" % os.getpid()
SSH = ["ssh", "-o", "BatchMode=yes", "-o", "ControlMaster=auto", "-o", "ControlPath=" + CONTROL, "-o", "ControlPersist=120", HOST]


def ssh(command: str, timeout: int = 60) -> str:
    out = subprocess.run(SSH + [command], capture_output=True, text=True, timeout=timeout)
    if out.returncode == 255:
        raise SystemExit("ssh %s: %s" % (HOST, out.stderr.strip()))
    if out.returncode != 0:
        print("  (on the server, exit %d: %s: %s)" % (out.returncode, command[:120], out.stderr.strip()[:300]), file=sys.stderr)
    return out.stdout


def log_lengths() -> dict[str, int]:
    """How many lines each of the csrs logs has (one file per day)."""
    out = ssh("cd %s && for f in csrs-*.log; do [ -f $f ] && echo $f $(wc -l < $f); done; true" % CSRS_LOG_DIR)
    return {name: int(n) for name, n in (line.split() for line in out.splitlines())}


def logged_since(before: dict[str, int]) -> list[str]:
    """What the csrs logs gained since `before`: also in a file that is new,
    as the day's first line can come during (or because of) the run."""
    lines = []
    for name, n in sorted(log_lengths().items()):
        start = before.get(name, 0)
        if n > start:
            lines += ssh("tail -n +%d %s/%s" % (start + 1, CSRS_LOG_DIR, name)).splitlines()
    return lines


def api_address() -> str:
    """`[api] bind` of the instance, from `csrs server config`."""
    section = None
    for line in ssh("%s config" % CSRS).splitlines():
        line = line.split("#", 1)[0].strip()
        if line.startswith("["):
            section = line
        elif section == "[api]" and line.startswith("bind"):
            return line.split("=", 1)[1].strip().strip('"')
    return ""


def console(*commands: str, until: str | None = None, wait: float = 0.4) -> str:
    """Runs console commands (through the supervisor) and returns what the
    console printed after them; with `until`, waits longer for that text."""
    args = " ".join(shlex.quote(c) for c in commands)
    if until:
        return ssh("%s exec %s --wait 4 --until %s" % (CSRS, args, shlex.quote(until)))
    return ssh("%s exec %s --wait %s" % (CSRS, args, wait))


def api(method: str, path: str, body: dict | None = None) -> tuple[int, dict]:
    cmd = "curl -s -m 10 -o %s -w '%%{http_code}' -X %s" % (ANSWER, method)
    if body is not None:
        cmd += " -H 'Content-Type: application/json' -d %s" % shlex.quote(json.dumps(body))
    cmd += " %s; echo; cat %s; rm -f %s" % (shlex.quote("http://%s/api%s" % (API, path)), ANSWER, ANSWER)
    out = ssh(cmd)
    code, _, text = out.partition("\n")
    try:
        return int(code.strip() or 0), json.loads(text)
    except ValueError:
        return int(code.strip() or 0), {"raw": text}


class State:
    """What the kit's HUD entity holds for the test slot."""

    def __init__(self, classes: set[str], texts: dict[str, str]):
        self.classes, self.texts = classes, texts

    def has(self, panel: str, cls: str) -> bool:
        return "#%s.%s" % (panel, cls) in self.classes

    def on(self, panel: str) -> bool:
        return self.has(panel, "on")

    def text(self, name: str) -> str:
        return self.texts.get(name, "")

    @property
    def open(self) -> bool:
        return self.has("win", "open")

    @property
    def title(self) -> str:
        return self.text("w_title") if self.open else ""

    @property
    def body(self) -> str:
        return self.text("w_text") if self.on("w_text") else ""

    def tabs(self) -> list[tuple[str, str, bool]]:
        return [("tab%d" % i, self.text("tab%d" % i), self.has("tab%d" % i, "active")) for i in range(TABS) if self.on("w_tabs") and self.on("tab%d" % i)]

    def chips(self) -> list[tuple[str, str]]:
        return [("chip%d" % i, self.text("chip%d" % i)) for i in range(CHIPS) if self.on("w_chips") and self.on("chip%d" % i)]

    def tiles(self) -> list[tuple[str, str]]:
        return [("tile%d" % i, self.text("ti%d" % i)) for i in range(TILES) if self.on("w_tiles") and self.on("tile%d" % i)]

    def rows(self) -> list[tuple[str, str]]:
        return [("row%d" % i, self.text("r%d" % i)) for i in range(ROWS) if self.on("w_list") and self.on("row%d" % i)]

    def cells(self) -> list[tuple[str, str]]:
        out = []
        for r in range(GRID_ROWS):
            if self.on("w_grid") and self.on("grow%d" % r):
                out += [("cell%d_%d" % (r, c), self.text("c%d_%d" % (r, c))) for c in range(GRID_COLS) if self.on("cell%d_%d" % (r, c))]
        return out

    def heads(self) -> list[str]:
        return [self.text("gh%d" % r) for r in range(GRID_ROWS) if self.on("w_grid") and self.on("grow%d" % r) and self.on("grow%d_h" % r)]

    def toasts(self) -> list[tuple[str, str, str]]:
        return [("toast%d" % i, self.text("tt%d" % i), self.text("tx%d" % i)) for i in range(TOASTS) if self.on("toast%d" % i)]

    def find(self, items: list[tuple], label: str) -> str | None:
        for item in items:
            if item[1].strip().lower() == label.lower():
                return item[0]
        return None


class Server:
    def __init__(self, slot: int, verbose: bool):
        self.slot, self.verbose = slot, verbose
        self.steps = 0

    def read(self, *before: str) -> State:
        """Runs console commands, then reads the slot's HUD state back."""
        self.steps += 1
        out = console(*before, "cr_uitest_read %d" % self.slot, until="hud slot %d end" % self.slot)
        d = parse_dump(out, self.slot)
        if d is None:
            raise RuntimeError("no answer from cr_uitest_read (is the uitest plugin loaded?)\n" + out[-600:])
        return State(set(d["classes"]), d["vars"])

    def click(self, *buttons: str) -> State:
        if self.verbose:
            print("      click", " ".join(buttons))
        # Clicks run on the next frame (like a player's own): press, then read
        # back in a second round trip.
        console(*["cr_uiclick %d %s" % (self.slot, b) for b in buttons])
        return self.read()

    def hub(self) -> tuple[str, State]:
        """Draws the hub for the slot; returns the console's listing of tiles and the state."""
        out = console("cr_menu %d" % self.slot, until="[csrs] Me:")
        return out, self.read()

    def calls(self) -> list[str]:
        _, d = api("GET", "/uitest/t_calls")
        return [r.get("title", "") for r in (d.get("view") or {}).get("rows", [])]


# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------

class Failed(Exception):
    pass


class Skipped(Exception):
    pass


CHECKS: list[tuple[str, object, bool]] = []


def check(name: str, modes: bool = False):
    def wrap(fn):
        CHECKS.append((name, fn, modes))
        return fn
    return wrap


def expect(cond, what: str):
    if not cond:
        raise Failed(what)


def eq(got, want, what: str):
    if got != want:
        raise Failed("%s: got %r, expected %r" % (what, got, want))


def sections(listing: str) -> dict[str, str]:
    """`cr_menu <slot>` prints one line per section: "[csrs] Play: Tile [plugin.id] | ..."."""
    return {m.group(1): m.group(2) for m in re.finditer(r"\[csrs\] ([^:\n]+): (.*\[[a-z0-9_]+\.[a-z0-9_-]+\].*)", listing)}


def labels(items) -> list[str]:
    return [i[1] for i in items]


def open_tab(s: Server, st: State, label: str) -> State:
    tab = st.find(st.tabs(), label)
    expect(tab, "no %r tab (tabs: %s)" % (label, labels(st.tabs())))
    return s.click(tab)


def hub_tile(s: Server, label: str, tab: str = "Play") -> tuple[State, str]:
    """The hub on `tab`, paged to where the tile is. Returns (state, tile id)."""
    _, st = s.hub()
    if st.tabs():
        st = open_tab(s, st, tab)
    for _ in range(6):
        tile = st.find(st.tiles(), label)
        if tile:
            return st, tile
        if not st.on("w_pager") or st.has("pg_next", "disabled"):
            break
        st = s.click("pg_next")
    raise Failed("no %r tile on the %s tab (last page: %s)" % (label, tab, labels(st.tiles())))


def open_forms(s: Server) -> State:
    _, tile = hub_tile(s, "UI test: forms")
    st = s.click(tile)
    eq(st.title, "Forms", "title of the group page")
    return st


def open_form(s: Server, title: str) -> State:
    """The form of one action of the "forms" group (it may be on page 2)."""
    st = open_forms(s)
    for _ in range(3):
        row = st.find(st.rows(), title)
        if row:
            return s.click(row + "_hit")
        expect(st.on("w_pager") and not st.has("pg_next", "disabled"), "no row %r in Forms (%s)" % (title, labels(st.rows())))
        st = s.click("pg_next")
    raise Failed("no row %r" % title)


def press(s: Server, st: State, label: str) -> State:
    cell = st.find(st.cells(), label)
    expect(cell, "no %r button (buttons: %s)" % (label, labels(st.cells())))
    return s.click(cell)


def last_call(s: Server) -> str:
    calls = s.calls()
    return calls[-1] if calls else ""


def toast(st: State, title: str) -> tuple[str, str, str]:
    for t in reversed(st.toasts()):
        if t[1] == title:
            return t
    raise Failed("no toast titled %r (toasts: %s)" % (title, [(t[1], t[2]) for t in st.toasts()]))


@check("arm the fixtures")
def _(s: Server):
    out = console("cr_uitest on", "cr_uitest reset", until="uitest armed")
    expect("uitest armed: true" in out, "cr_uitest on did not answer (plugin not loaded?): %s" % out[-200:])
    console("cr_uitest_clear %d" % s.slot)


@check("hub: which tiles an ordinary player gets, and where")
def _(s: Server):
    out, st = s.hub()
    listing = sections(out)
    flat = " | ".join(listing.values())
    ids = set(re.findall(r"\[([a-z0-9_]+\.[a-z0-9_-]+)\]", flat))
    for want in ("uitest.forms", "uitest.views", "uitest.t_toggle", "uitest.gallery", "uitest.me", "uitest.elsewhere", "csrs.commands", "csrs.hud"):
        expect(want in ids, "tile %s missing (got %s)" % (want, sorted(i for i in ids if i.startswith(("uitest", "csrs")))))
    # Hidden: needs a permission, or its action hides itself, or is not for the UI.
    for hidden in ("uitest.t_perm", "uitest.gated", "uitest.t_when", "uitest.t_hidden"):
        expect(hidden not in ids, "tile %s should not be there for an ordinary player" % hidden)
    expect("uitest.me" in listing.get("Me", ""), "the section=me tile is not in Me: %s" % listing.get("Me"))
    first = next(iter(listing))
    expect("uitest.elsewhere" in listing[first], "a tile of an unknown section should land in the first section (%s)" % first)
    expect(st.open and st.title == "Menu", "the hub window is not open (title %r)" % st.title)
    expect(len(st.tabs()) >= 2, "expected tabs for the sections with tiles: %s" % labels(st.tabs()))
    expect(st.has("ui", "winopen"), "the root is not marked winopen")


@check("hub: collecting the tiles stays fast (every plugin is asked on each open, on the game thread)")
def _(s: Server):
    out = console("cr_menu %d time 30" % s.slot, until="median")
    m = re.search(r"median ([0-9.]+) ms", out)
    expect(m, "cr_menu time did not answer: %s" % out[-200:])
    # About 5 ms with the bundled plugins on the dev server (15 ms before 2026-10-12).
    expect(float(m.group(1)) < 10, "collecting the menu's tiles takes %s ms (median); see 'slow: hub' in the csrs log for the slowest plugins" % m.group(1))


@check("hub: tile pictures (custom, fitted) and the inert class")
def _(s: Server):
    st, tile = hub_tile(s, "UI test: forms")
    expect(st.has(tile + "_img", "ic-c-csrs_sample"), "the forms tile has no custom picture class")
    expect(st.has(tile + "_img", "fit"), "Image::custom_fit should set .fit on the picture")
    expect(not st.has(tile, "inert"), "a tile with an action must not be inert")
    st, tile = hub_tile(s, "UI test: gallery")
    expect(st.has(tile + "_img", "ic-c-csrs_sample") and not st.has(tile + "_img", "fit"), "Image::custom should fill the tile (no .fit)")


@check("group page: rows, chat usage, paging")
def _(s: Server):
    st = open_forms(s)
    rows = labels(st.rows())
    eq(rows[:3], ["One choice", "One screen", "Player then number"], "first rows, in order")
    eq(len(rows), ROWS, "rows on the first page")
    eq(st.text("rm0"), "!t_choice <state>", "the chat command under the first row")
    expect(st.on("w_pager") and st.text("w_page") == "1 / 2", "pager: %r" % st.text("w_page"))
    st = s.click("pg_next")
    expect("Run and close" in labels(st.rows()), "page 2 rows: %s" % labels(st.rows()))
    st = s.click("win_back")
    eq(st.title, "Menu", "back from a group page")


@check("form: one choice runs on the click")
def _(s: Server):
    st = open_form(s, "One choice")
    eq(st.title, "One choice", "form title")
    eq(st.body, "State", "what is asked")
    eq(labels(st.cells()), ["on", "off"], "buttons")
    st = press(s, st, "on")
    eq(toast(st, "One choice")[2], "t_choice on", "toast")
    eq(last_call(s), "t_choice on", "recorded call")
    eq(st.title, "Forms", "back on the page it was started from")


@check("form: one screen (choose, change, deselect, run)")
def _(s: Server):
    before = len(s.calls())
    st = open_form(s, "One screen")
    eq(st.body, "Apply -, reason: -?", "the confirmation text before anything is chosen")
    eq(st.heads(), ["Length", "Reason (optional)", " "], "section headings")
    eq(labels(st.cells()), ["30m", "1d", "perm", "Type...", "Alpha", "Beta", "Type...", "One screen", "Cancel"], "buttons")
    run = st.find(st.cells(), "One screen")
    expect(st.has(run, "primary") and st.has(run, "disabled"), "the run button should be primary and disabled until Length is chosen")
    st = s.click(run)
    eq(len(s.calls()), before, "a disabled run button must not run anything")
    st = press(s, st, "1d")
    expect(st.has(st.find(st.cells(), "1d"), "active"), "the chosen button is not lit")
    eq(st.body, "Apply 1d, reason: -?", "text after choosing a length")
    expect(not st.has(run, "disabled"), "the run button is still disabled")
    st = press(s, st, "Beta")
    eq(st.body, "Apply 1d, reason: Beta?", "text after choosing a reason")
    st = press(s, st, "Beta")
    eq(st.body, "Apply 1d, reason: -?", "clicking the chosen one again takes it back")
    st = press(s, st, "perm")
    expect(st.has(st.find(st.cells(), "perm"), "active") and not st.has(st.find(st.cells(), "1d"), "active"), "changing a choice moves the light")
    st = press(s, st, "Alpha")
    st = s.click(run)
    eq(last_call(s), "t_inline perm Alpha", "recorded call")
    eq(toast(st, "One screen")[2], "t_inline perm Alpha", "toast")
    eq(st.title, "Forms", "back on the page it was started from")


@check("form: a default is already chosen")
def _(s: Server):
    st = open_form(s, "With a default")
    b = st.find(st.cells(), "b")
    expect(b and st.has(b, "active"), "the default is not lit (buttons %s)" % labels(st.cells()))
    eq(st.body, "Use mode b?", "confirmation text")
    s.click(st.find(st.cells(), "With a default"))
    eq(last_call(s), "t_default b", "recorded call")


@check("form: confirmation, cancel, danger")
def _(s: Server):
    before = len(s.calls())
    st = open_form(s, "Danger")
    eq(st.body, "Really do the dangerous thing?", "confirmation text")
    eq(labels(st.cells()), ["Danger", "Cancel"], "buttons")
    expect(st.has(st.find(st.cells(), "Danger"), "danger"), "a destructive action's button should be red")
    st = press(s, st, "Cancel")
    eq((st.title, len(s.calls())), ("Forms", before), "cancel goes back and runs nothing")
    st = open_form(s, "Danger")
    press(s, st, "Danger")
    eq(last_call(s), "t_danger", "recorded call")


@check("form: a failing action says so and stays")
def _(s: Server):
    st = open_form(s, "Fails")
    t = toast(st, "Fails")
    eq(t[2], "uitest: this one always fails", "the error text")
    expect(st.has(t[0], "tone-bad"), "a failure should be a red toast")
    eq(st.title, "Forms", "still on the page")


@check("form: close after success")
def _(s: Server):
    st = open_form(s, "Run and close")
    expect(not st.open, "the window should have closed (title %r)" % st.title)
    expect(not st.has("ui", "winopen"), "the root still says a window is open")
    eq(last_call(s), "t_close", "recorded call")


@check("form: an action that opens its own window keeps it up")
def _(s: Server):
    st = open_form(s, "Own window")
    eq(st.title, "UI test window", "the plugin's window, not the hub page again")
    expect(st.on("win_back"), "a back arrow to the hub")
    expect(not [t for t in st.toasts() if t[1] == "Own window"], "no Done toast over it: %s" % st.toasts())
    eq(last_call(s), "t_window", "recorded call")


@check("form: many choices get pages of buttons")
def _(s: Server):
    st = open_form(s, "Many choices")
    eq(labels(st.cells()), ["n%d" % i for i in range(1, 11)], "buttons")
    eq(st.body, "Number", "what is asked")
    press(s, st, "n7")
    eq(last_call(s), "t_many n7", "recorded call")


@check("form: choices with pictures are tiles")
def _(s: Server):
    st = open_form(s, "Picture tiles")
    eq(labels(st.tiles()), ["mirage", "inferno", "nuke"], "tiles")
    tile = st.find(st.tiles(), "inferno")
    expect(st.has(tile + "_img", "ic-m-de_inferno"), "the tile has no map picture class")
    expect("Type in chat" in labels(st.cells()), "presets can also be typed: %s" % labels(st.cells()))
    s.click(tile)
    eq(last_call(s), "t_tiles de_inferno", "recorded call")


@check("form: yes / no")
def _(s: Server):
    st = open_form(s, "Yes or no")
    eq(labels(st.cells()), ["Yes", "No"], "buttons")
    press(s, st, "Yes")
    eq(last_call(s), "t_bool true", "recorded call")


@check("form: computed choices appear when the form opens")
def _(s: Server):
    st = open_form(s, "Computed choices")
    eq(labels(st.cells()), ["RED", "GREEN", "BLUE"], "buttons (labels from the plugin)")
    press(s, st, "GREEN")
    eq(last_call(s), "t_dynamic green", "recorded call")


@check("form: free text asks for chat")
def _(s: Server):
    st = open_form(s, "Typed text")
    eq(st.body, "Text: type it in chat.", "what is asked")
    eq(labels(st.cells()), ["Type in chat"], "buttons")
    st = press(s, st, "Type in chat")
    expect(not st.open, "the window should step aside while the player types")
    eq(toast(st, "Type it in chat")[2], "Your next chat message is used as Text.", "the hint")


@check("form: player list (looked at, nobody is touched)")
def _(s: Server):
    st = open_form(s, "Player then number")
    _, server = api("GET", "/server")
    online = server.get("players", [])
    if not online:
        eq(st.body, "target: nobody is on the server.", "empty server text")
        return
    eq(sorted(labels(st.rows())), sorted(p["name"] for p in online)[:ROWS], "one row per player online")
    st = s.click("win_back")
    eq(st.title, "Forms", "back without choosing anyone")


@check("views: rows, buttons that start a form with a value filled in")
def _(s: Server):
    _, tile = hub_tile(s, "UI test: views")
    st = s.click(tile)
    eq(labels(st.rows()), ["Rows with buttons", "Empty list", "Recorded calls"], "views of the group")
    st = s.click(st.find(st.rows(), "Rows with buttons") + "_hit")
    eq(st.title, "Rows with buttons", "view title")
    eq(labels(st.rows()), ["Short", "Long", "Just a row"], "rows")
    expect(st.on("row0_a0") and st.text("ra0_0") == "Apply" and st.has("row0_a0", "primary"), "row 1 should have a primary Apply button")
    expect(st.has("row1_a0", "danger") and st.has("row1", "tone-bad"), "row 2: a red button and a red title")
    expect(not st.on("row2_a0"), "row 3 has no button")
    expect(st.has("row2_hit", "inert") and st.has("row0_hit", "inert"), "rows with nothing behind them should be inert")
    st = s.click("row0_a0")
    eq(st.title, "One screen", "the button opens the form")
    eq(st.body, "Apply 30m, reason: -?", "with the length already filled in")
    eq(st.heads(), ["Reason (optional)", " "], "only what is left is asked")
    st = s.click(st.find(st.cells(), "One screen"))
    eq(last_call(s), "t_inline 1800 -", "recorded call")
    eq(st.title, "Rows with buttons", "back on the view it was started from")
    st = s.click("win_back")
    eq(st.title, "Views", "back: the group")
    st = s.click(st.find(st.rows(), "Empty list") + "_hit")
    eq(st.body, "uitest: nothing here", "an empty view says so")
    st = s.click("win_back", "win_back")
    eq(st.title, "Menu", "back twice: the hub")


@check("commands page: every plugin, then its groups")
def _(s: Server):
    st, tile = hub_tile(s, "Commands", tab="Me")
    st = s.click(tile)
    eq(st.title, "Commands", "title")
    row = st.find(st.rows(), "UI test")
    expect(row, "the uitest plugin is not listed (%s)" % labels(st.rows()))
    st = s.click(row + "_hit")
    eq(st.title, "UI test", "plugin page title")
    eq(labels(st.rows()), ["Forms", "Visibility", "Views"], "its groups")
    eq(st.text("rs0"), "14 commands", "how many actions the Forms group has")
    st = s.click(st.find(st.rows(), "Visibility") + "_hit")
    eq(labels(st.rows()), ["Toggle the flag"], "Visibility for an ordinary player: no hidden, gated or switched-off action")
    st = s.click("win_back", "win_back", "win_back")
    eq(st.title, "Menu", "three times back: the hub")


@check("visibility: `when` follows the plugin's state; highlight goes first")
def _(s: Server):
    _, tile = hub_tile(s, "UI test: flag")
    s.click(tile)
    eq(last_call(s), "t_toggle true", "the flag is on")
    out, st = s.hub()
    expect("uitest.t_when" in out, "the tile of the action that was hidden should be there now")
    play = next(iter(sections(out).values()))
    expect("*UI test: flag" in play, "the highlighted tile should be marked in the listing: %s" % play)
    st, tile = hub_tile(s, "UI test: flag")
    expect(st.has(tile, "active"), "a highlighted tile should be lit")
    eq(st.text("ts" + tile[4:]), "on", "its subtitle follows the state")
    s.click(tile)
    eq(last_call(s), "t_toggle false", "the flag is off again")
    out, _ = s.hub()
    expect("uitest.t_when" not in out, "the tile should be gone again")


@check("kit: every component of a plugin's own window")
def _(s: Server):
    st = s.read("cr_uitest_gallery %d" % s.slot)
    eq(st.title, "UI test gallery", "window title")
    expect(st.has("win", "acc-blue"), "accent class")
    eq([(t[1], t[2]) for t in st.tabs()], [("First", True), ("Second", False)], "tabs")
    eq(labels(st.chips()), ["All", "Some"], "chips")
    expect(st.has("chip0", "active"), "the active chip")
    eq(labels(st.tiles()), ["Custom", "Whole", "Video", "Inert"], "tiles")
    expect(st.has("tile0_img", "ic-c-csrs_sample") and st.has("tile1_img", "fit") and st.has("tile2_img", "ic-v-speed_lines"), "tile picture classes")
    expect(st.has("tile3", "inert") and not st.has("tile0", "inert"), "only the tile without an action is inert")
    eq(labels(st.rows()), ["A row", "An inert row"], "rows")
    expect(st.on("row0_a0") and st.on("row0_a1") and st.has("row0_a1", "danger"), "row buttons")
    eq(st.heads(), ["Buttons"], "grid heading")
    eq(labels(st.cells()), ["Plain", "Danger"], "grid buttons")
    eq(st.text("w_page"), "1 / 3", "pager")
    expect(st.has("pg_prev", "disabled") and not st.has("pg_next", "disabled"), "pager ends")
    eq(st.text("w_foot"), "uitest gallery", "footer")
    expect(st.on("st") and st.text("st_b") == "TEST", "status strip")
    expect(st.on("info") and st.text("i_title") == "UI test" and st.has("ibar_fill", "p8"), "info panel with a 40% bar")
    eq(toast(st, "UI test")[2], "a toast", "toast")
    expect(st.on("banner") and st.text("bn_t") == "UI TEST", "banner")
    expect(st.on("vote") and st.text("v_q") == "A vote card?" and st.on("vopt0") and st.on("vopt1"), "vote card")
    for button, call in (("tile0", "t_click tile custom"), ("row0_a1", "t_click row two"), ("cell0_1", "t_click cell danger"), ("vopt0", "t_click vote yes"), ("chip1", "t_click chip some"), ("pg_next", "t_click page next")):
        s.click(button)
        eq(last_call(s), call, "click on %s" % button)
    before = len(s.calls())
    s.click("tile3", "row1_hit")
    eq(len(s.calls()), before, "inert tiles and rows do nothing")
    st = s.click("win_close")
    expect(not st.open, "the close button closes the window")
    st = s.read("cr_uitest_clear %d" % s.slot)
    expect(not st.on("st") and not st.on("info") and not st.on("vote"), "status, info and vote are taken down again")


@check("kit: sides' looks, cards, the board, two big options (and what older addons get)")
def _(s: Server):
    st = s.read("cr_uitest_themes %d" % s.slot)
    eq(st.title, "UI test themes", "window title")
    expect(st.has("win", "th-ct") and st.has("win", "acc-blue"), "the CT look, and the accent an older addon shows")
    expect(st.on("w_switch") and st.on("sw0") and st.on("sw1") and not st.on("sw2"), "the header switch")
    eq([(st.text("sw0"), st.has("sw0", "active")), (st.text("sw1"), st.has("sw1", "active"))], [("T", False), ("CT", True)], "switch segments")
    expect(st.has("win", "fb-tabs"), "the switch is also drawn as tabs for older addons")
    eq([(t[1], t[2]) for t in st.tabs()], [("T", False), ("CT", True)], "fallback tabs")
    expect(st.has("w_tiles", "cards"), "weapon tiles as cards")
    eq(labels(st.tiles()), ["AK-47", "M4A4"], "cards")
    expect(st.has("tile0", "active") and st.text("ts0") == "$2700 · Rifle", "the chosen card and its hover line")
    expect(st.on("w_cols") and st.on("col0") and st.on("col1") and not st.on("col2"), "two columns")
    eq((st.text("ch0"), st.text("ch1"), st.text("cs0")), ("Pistol round", "Full buy", "Kevlar"), "column texts")
    expect(st.has("col1", "active") and st.has("col1", "last") and not st.has("col0", "last"), "the lit column, the last one")
    expect(st.on("col1_b") and st.text("cb1") == "This round" and not st.on("col0_b"), "the badge")
    expect(st.on("colit1_0") and st.on("colit1_1") and not st.on("colit1_2") and st.text("cit1_1") == "Desert Eagle", "column pictures")
    expect(st.has("colit1_0_img", "ic-w-m4a1") and st.has("colit0_0", "inert") and not st.has("colit1_0", "inert"), "pictures, and the one without a click is inert")
    expect(st.has("win", "fb-rows"), "the board is also drawn as rows for older addons")
    eq(labels(st.rows()), ["USP-S", "M4A4", "Desert Eagle"], "fallback rows")
    eq(st.text("rs1"), "Full buy · Primary", "a fallback row says where it is from")
    expect(st.has("grow0", "duo") and st.has("cell0_0", "primary"), "two big buttons")
    eq(labels(st.cells()), ["Do it", "Cancel"], "the big buttons")
    # Banners queue: an earlier check's may still be up for a few seconds.
    for _ in range(12):
        if st.text("bn_t") == "RETAKE B":
            break
        time.sleep(1)
        st = s.read()
    expect(st.on("banner") and st.has("banner", "th-ct") and st.text("bn_t") == "RETAKE B", "a themed banner")
    expect(st.on("vote") and st.has("vote", "duo") and st.has("vote", "th-t"), "a two-option prompt: tiles, the T look")
    expect(st.has("vduo0", "tone-t") and st.has("vduo1", "tone-ct") and st.has("vduo0_ic", "ic-f-t") and st.on("vduo0_ic"), "the sides' colours and emblems")
    eq((st.text("vo0"), st.text("vo1")), ("Stay", "Switch"), "the options")
    for button, call in (("sw0", "t_click switch t"), ("tab1", "t_click switch ct"), ("tile1", "t_click card m4"), ("colit1_1", "t_click col deagle"),
                         ("row1_hit", "t_click col m4"), ("cell0_0", "t_click duo go"), ("vduo1", "t_click prompt switch"), ("vopt0", "t_click prompt stay")):
        s.click(button)
        eq(last_call(s), call, "click on %s" % button)
    before = len(s.calls())
    s.click("colit0_0", "row0_hit")
    eq(len(s.calls()), before, "a picture without a click (and its row) does nothing")
    # A plain window and prompt take the newer looks off again.
    st = s.read("cr_uitest_gallery %d" % s.slot)
    expect(not st.has("win", "th-ct") and not st.has("w_tiles", "cards") and not st.has("win", "fb-tabs") and not st.has("win", "fb-rows"), "the gallery is plain")
    expect(not st.on("w_cols") and not st.on("w_switch"), "no board, no switch")
    expect(st.has("vote", "duo") and not st.has("vote", "th-t") and not st.has("vduo0", "tone-t") and not st.on("vduo0_ic"), "two plain options: neutral tiles")
    s.read("cr_uitest_clear %d" % s.slot)


@check("kit: blocks (kinds, utility classes, row shares) and the overlay")
def _(s: Server):
    st = s.read("cr_uitest_blocks %d" % s.slot)
    eq(st.title, "UI test blocks", "window title")
    expect(st.on("w_blocks") and st.on("br0") and st.on("br3") and not st.on("br4"), "four rows of blocks")
    expect(st.has("b0_0", "k-heading") and st.text("bt0_0") == "Rifles", "a heading")
    expect(st.has("b1_0", "k-card") and st.has("b1_0", "active") and st.has("b1_0", "hover-bg-t-700"), "a card: kind, state, a hover: class")
    expect(st.has("b1_0_img", "ic-w-ak47") and st.text("bs1_0") == "$2700" and st.has("b1_0", "has-sub"), "its picture and line")
    expect(st.has("b1_1", "bg-black-50") and st.has("b1_1", "rounded-xl"), "Tailwind spelling: bg-black/50")
    expect(st.has("b1_0", "fw-30") and st.has("b1_1", "fw-30"), "two cards share the row")
    expect(st.has("b2_0", "fw-30") and st.has("b2_1", "k-spacer") and st.has("b2_1", "fw-30"), "w-1/2 alone: half, a spacer for the rest")
    expect(not st.has("b2_0", "nonsense"), "an unknown class is left out")
    expect(st.has("br3", "justify-center") and st.has("b3_0", "w-auto") and st.has("b3_0", "bar-12"), "a centred row: own widths; the bar at 60%")
    expect(st.has("win", "fb-blocks"), "older addons get the blocks as rows")
    expect(st.on("ov") and st.has("ov", "ov-tr") and st.has("ov", "ov-panel") and st.has("ov", "th-ct"), "the overlay: top right, a surface, the CT look")
    expect(st.on("or0") and st.has("o0_0", "k-stat") and st.text("ot0_0") == "1:12" and st.has("o0_0", "text-amber-300"), "its block")
    expect(st.on("ov1") and st.has("ov1", "ov-l") and st.has("p0_0", "k-dial") and st.has("p0_0", "bar-12") and st.text("pt0_0") == "0:35", "a second overlay (named) in its own slot: a dial at 60%")
    for button, call in (("b1_1", "t_click block galil"), ("b2_0", "t_click block half"), ("o0_0", "t_click overlay bomb")):
        s.click(button)
        eq(last_call(s), call, "click on %s" % button)
    before = len(s.calls())
    s.click("b0_0", "b2_1")
    eq(len(s.calls()), before, "a heading and a spacer do nothing")
    st = s.read("cr_uitest_clear %d" % s.slot)
    expect(not st.on("ov") and not st.on("ov1"), "the overlays are taken down again")


@check("api: specs, light listing, computed choices on request")
def _(s: Server):
    code, d = api("GET", "")
    expect(code == 200 and any(p["key"] == "uitest" and "t_inline" in p["actions"] for p in d["plugins"]), "uitest is not in the API index")
    code, d = api("GET", "/uitest")
    by = {a["name"]: a for a in d["actions"]}
    expect("t_hidden" in by, "an action hidden from the UI is still in the API")
    expect("t_when" not in by, "an action switched off by `when` is not in the API")
    item = by["t_dynamic"]["params"][0]
    eq((item["dynamic"], item["choices"]), (True, []), "computed choices are left out of listings")
    eq(by["t_inline"]["usage"], "t_inline <length> [reason...]", "usage line")
    code, d = api("GET", "/uitest/t_dynamic/spec")
    eq(d["params"][0]["choices"], ["red", "green", "blue"], "computed choices in the action's own spec")
    code, d = api("GET", "/openapi.json")
    expect(code == 200 and "/api/uitest/t_inline" in d["paths"], "OpenAPI lists the action (%s)" % [k for k in d.get("paths", {}) if "uitest" in k][:3])


@check("api: running actions, errors, views")
def _(s: Server):
    code, d = api("POST", "/uitest/t_inline", {"length": "1d", "reason": "two words"})
    eq((code, d["ok"], d["message"]), (200, True, "t_inline 86400 two words"), "named arguments")
    code, d = api("POST", "/uitest/t_inline", {"args": ["30m"]})
    eq(d["message"], "t_inline 1800 -", "positional arguments, optional one left out")
    code, d = api("POST", "/uitest/t_inline", {})
    expect(code == 422 and not d["ok"] and "length" in d["message"], "a missing argument: %s %s" % (code, d))
    code, d = api("POST", "/uitest/t_choice", {"state": "maybe"})
    expect(not d["ok"] and "must be one of" in d["message"], "a value outside the choices: %s" % d)
    code, d = api("POST", "/uitest/t_player", {"target": "#63", "amount": 5000})
    expect(not d["ok"], "an amount over the maximum (or a missing player) must be refused: %s" % d)
    code, d = api("GET", "/uitest/t_inline")
    eq(code, 405, "GET on something that changes things")
    code, d = api("GET", "/uitest/t_view")
    eq([r["title"] for r in d["view"]["rows"]], ["Short", "Long", "Just a row"], "a view through the API")
    code, d = api("POST", "/uitest/nope", {})
    eq(code, 404, "an action that doesn't exist")
    code, d = api("POST", "/uitest/t_perm", {})
    eq(d["message"], "t_perm", "the API runs as the console: permissions don't apply")


@check("modes: match mode and practice mode keep out of each other's way", modes=True)
def _(s: Server):
    def state():
        _, d = api("GET", "/match/matchstatus")
        return d["view"]["rows"][0]["fields"]["phase"]

    def post(plugin, action, body=None):
        code, d = api("POST", "/%s/%s" % (plugin, action), body or {})
        return d.get("ok"), d.get("message", "")

    expect(state() == "idle", "the match plugin is not idle (%s): run this when nothing is going on" % state())
    ok, msg = post("match", "forceready")
    expect(not ok and "Match mode is off" in msg, "ready-up needs match mode: %s" % msg)
    ok, msg = post("match", "matchmode")
    expect(ok and state() == "warmup", "match mode on: %s" % msg)
    try:
        ok, msg = post("practice", "prac")
        # Match mode is a running game mode: starting another one asks first (csrs::modes).
        expect(not ok and "Match" in msg, "practice must not start while match mode is on: %s" % msg)
        ok, msg = post("match", "matchmode")
        expect(not ok, "match mode can't be turned on twice")
    finally:
        ok, msg = post("match", "endmatch")
    expect(ok and state() == "idle", "end match mode: %s" % msg)
    ok, msg = post("practice", "prac")
    expect(ok, "practice mode on: %s" % msg)
    try:
        for action, body in (("matchmode", None), ("series", {"format": "bo3"}), ("veto", None), ("skipveto", {"maps": "de_mirage"})):
            ok, msg = post("match", action, body)
            expect(not ok and "Practice" in msg, "%s must be refused in practice mode: %s" % (action, msg))
        ok, msg = post("match", "forceready")
        expect(not ok and "Practice" in msg, "no ready-up in practice mode: %s" % msg)
        eq(state(), "idle", "the match plugin stays idle")
    finally:
        ok, msg = post("practice", "exitprac")
    expect(ok, "practice mode off: %s" % msg)


@check("manifest: undeclared capabilities are refused")
def _(s: Server):
    out = console("cr_uitest_caps", until="uitest-caps")
    expect("engine_convar=false own_convar=true" in out, "an engine convar must be refused, the plugin's own allowed: %s" % out.strip()[-200:])
    expect("uitest-caps-leaked" not in out, "server_command ran without the server_commands capability")
    out = console("cr_plugins info uitest", until="capabilities")
    expect("capabilities: none" in out, "cr_plugins info shows the (empty) capabilities: %s" % out.strip()[-300:])


@check("manifest: the bundled plugins' metadata")
def _(s: Server):
    code, d = api("GET", "/plugins")
    by = {p["key"]: p for p in d.get("plugins", [])}
    expect("match" in by and "admin" in by, "GET /api/plugins lists the plugins: %s" % sorted(by))
    m = by["match"]
    eq(m["state"], "loaded", "match state")
    expect("hooks" in (m["capabilities"] or []), "match declares hooks: %s" % m["capabilities"])
    expect("rtv" in by, "rtv is listed: %s" % sorted(by))
    dep = [x for x in by["rtv"]["dependencies"] if x["id"] == "match"]
    expect(dep and dep[0]["optional"], "rtv optionally uses match: %s" % by["rtv"]["dependencies"])
    eq(by["admin"]["authors"], "csrs", "admin's authors from Cargo.toml")
    eq(m["binary"], False, "match is installed as source")
    expect(m["sdk"] and m["api"] > 0 and m["rustc"].startswith("rustc"), "match records how it was built: %r %r %r" % (m["sdk"], m["api"], m["rustc"]))


# Throwaway single-file plugins for the dependency checks.
def dep_plugin(name: str, deps: str = "") -> str:
    block = "[package.metadata.csrs.dependencies]\n" + deps if deps else ""
    manifest = '[package]\nversion = "1.0.0"\n[package.metadata.csrs]\ncapabilities = []\n' + block
    body = "".join("//! %s\n" % l for l in ("```cargo", *manifest.strip().split("\n"), "```"))
    return body + 'use csrs::prelude::*;\nplugin! { name: "%s" }\n' % name


DEP_FILES = {
    "uitest_base": dep_plugin("uitest_base"),
    "uitest_needs": dep_plugin("uitest_needs", 'uitest_base = "1"\n'),
    "uitest_missing": dep_plugin("uitest_missing", 'uitest_nothere = "1"\n'),
    "uitest_oldver": dep_plugin("uitest_oldver", 'uitest_base = ">=2"\n'),
}


def put_plugins(files: dict[str, str]):
    script = "".join("cat > %s/%s.rs <<'CSRS_EOF'\n%sCSRS_EOF\n" % (PLUGINS_DIR, k, v) for k, v in files.items())
    ssh(script + "chown %s: %s/uitest_*.rs" % (USER, PLUGINS_DIR))


def plugin_states(until, what: str, timeout: float = 150) -> dict:
    """Polls GET /api/plugins until `until(by_key)` holds."""
    end = time.time() + timeout
    while True:
        _, d = api("GET", "/plugins")
        by = {p["key"]: p for p in d.get("plugins", [])}
        if until(by):
            return by
        if time.time() > end:
            raise Failed("%s: timed out; uitest_* plugins: %s" % (what, {k: (v["state"], v["reason"]) for k, v in by.items() if k.startswith("uitest_")}))
        time.sleep(2)


@check("manifest: dependencies (load order, refusals, unloading)")
def _(s: Server):
    st = lambda by, k: by.get(k, {}).get("state")
    try:
        put_plugins(DEP_FILES)
        by = plugin_states(lambda by: st(by, "uitest_needs") == "loaded" and st(by, "uitest_missing") == "blocked" and st(by, "uitest_oldver") == "blocked",
                           "a plugin loads after the one it needs; the others are refused")
        expect("not installed" in by["uitest_missing"]["reason"], "missing dependency reason: %s" % by["uitest_missing"]["reason"])
        expect("1.0.0 is loaded" in by["uitest_oldver"]["reason"], "wrong version reason: %s" % by["uitest_oldver"]["reason"])
        eq(by["uitest_base"]["required_by"], ["uitest_needs"], "required_by")
        out = console("cr_plugins unload uitest_base", until="uitest_base")
        expect("required by uitest_needs" in out, "unloading a plugin another one needs is refused: %s" % out.strip()[-200:])
        eq(st(plugin_states(lambda by: True, ""), "uitest_base"), "loaded", "still loaded after the refused unload")
        # Deleting it unloads what needs it; putting it back brings both back.
        ssh("rm -f %s/uitest_base.rs" % PLUGINS_DIR)
        by = plugin_states(lambda by: "uitest_base" not in by and st(by, "uitest_needs") == "blocked", "deleting a dependency unloads its dependents")
        expect("uitest_base" in by["uitest_needs"]["reason"], "why: %s" % by["uitest_needs"]["reason"])
        put_plugins({"uitest_base": DEP_FILES["uitest_base"]})
        plugin_states(lambda by: st(by, "uitest_base") == "loaded" and st(by, "uitest_needs") == "loaded", "a dependency coming back brings its dependents back")
    finally:
        ssh("rm -f %s/uitest_*.rs" % PLUGINS_DIR)
        plugin_states(lambda by: not any(k.startswith("uitest_") for k in by), "cleaning up the throwaway plugins")


@check("plugins: one whose on_load fails is reported failed, not loaded")
def _(s: Server):
    st = lambda by, k: by.get(k, {}).get("state")
    bad = dep_plugin("uitest_badload").replace(
        "plugin! {", "#[on_load]\nfn loaded(_ctx: &mut Ctx) -> Result<()> {\n    Err(Error::msg(\"refusing on purpose\"))\n}\nplugin! {")
    try:
        put_plugins({"uitest_badload": bad, "uitest_needsbad": dep_plugin("uitest_needsbad", 'uitest_badload = "1"\n')})
        by = plugin_states(lambda by: st(by, "uitest_badload") == "error" and st(by, "uitest_needsbad") == "blocked", "a failed on_load takes the plugin out")
        expect("on_load failed: refusing on purpose" in by["uitest_badload"]["reason"], "why: %s" % by["uitest_badload"]["reason"])
        expect("failed to load" in by["uitest_needsbad"]["reason"], "its dependent: %s" % by["uitest_needsbad"]["reason"])
        out = console("cr_plugins", until="plugin libraries")
        line = re.search(r"^\s+uitest_badload .*$", out, re.M)
        expect(line and "(error" in line.group(0), "cr_plugins shows it failed: %s" % (line.group(0) if line else out[-600:]))
    finally:
        ssh("rm -f %s/uitest_*.rs" % PLUGINS_DIR)
        plugin_states(lambda by: not any(k.startswith("uitest_") for k in by), "cleaning up the throwaway plugins")


@check("settings: cfg/console changes reach the plugin, last until restart, save writes them")
def _(s: Server):
    path = "%s/uitest/config.toml" % PLUGINS_DIR
    console("cr_uitest_settings", until="uitest-settings")  # forget earlier changes
    file = lambda: ssh("cat %s" % path)
    expect(re.search(r"^level = \d+$", file(), re.M), "config.toml made: %s" % file()[:200])
    start = re.search(r"^level = (\d+)", file(), re.M).group(1)
    try:
        out = console("cr_settings uitest", until="crs_uitest_level")
        expect("crs_uitest_level" in out and "passphrase" in out and "do-not-show" not in out, "listed, secret hidden: %s" % out[-400:])
        expect("crs_uitest_passphrase" not in console("find crs_uitest_pass", wait=1.0), "a secret is not a console variable")
        console("crs_uitest_level 7")
        time.sleep(2.5)  # the core looks once a second
        out = console("cr_uitest_settings", until="uitest-settings")
        expect("uitest-settings level=7 changes=[level=7" in out, "the plugin sees 7 and was told: %s" % out[-200:])
        expect(re.search(r"^level = %s$" % start, file(), re.M), "not written to config.toml: %s" % file()[-200:])
        out = console("cr_settings uitest save", until="uitest:")
        expect("saved" in out and re.search(r"^level = 7$", file(), re.M), "save writes it: %s / %s" % (out[-200:], file()[-120:]))
        # An edit of the file applies.
        ssh("sed -i 's/^level = 7$/level = 3/' %s" % path)
        time.sleep(2.5)
        out = console("cr_uitest_settings", until="uitest-settings")
        expect("level=3" in out, "an edit of config.toml applies: %s" % out[-200:])
    finally:
        ssh("sed -i -E 's/^level = [0-9]+$/level = %s/' %s" % (start, path))
        time.sleep(2.5)
        console("cr_uitest_settings", until="uitest-settings")


@check("disarm: nothing of the fixtures is left on the menu")
def _(s: Server):
    console("cr_uitest_clear %d" % s.slot, "cr_uitest off")
    out, st = s.hub()
    expect("uitest." not in out, "uitest tiles are still on the hub: %s" % out[-300:])
    _, d = api("GET", "/uitest")
    eq([a["name"] for a in d["actions"]], [], "the fixtures are gone from the API too")
    s.click("win_close")


NEEDS_EYES = [
    "pictures, fonts, colours, motion and sounds (what the client draws): a screenshot; `!uiversion` first, to know which copy of the addon it shows",
    "typing a value in chat after \"Type in chat\" (the form should come back with it)",
    "a command typed without its arguments (`!t_inline` with the fixtures armed) opens its form, and closes when done",
    "`!menu` a second time closes the menu",
    "the menu in the player's language (Portuguese client: Jogar / Eu / Comandos)",
    "`!bot` in practice mode: one bot, where you stand, no extra bot left over",
    "joining while a status strip or panel is up: it is there (and right) a couple of seconds after spawning",
]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("-k", help="only checks whose name contains this")
    ap.add_argument("--modes", action="store_true", help="also switch practice / match mode on and off (refused while a human is online unless --force)")
    ap.add_argument("--force", action="store_true", help="run --modes even with humans online")
    ap.add_argument("--slot", type=int, help="the empty slot to test on (default: the highest one the server has)")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("-v", "--verbose", action="store_true")
    a = ap.parse_args()
    if a.list:
        for name, _, modes in CHECKS:
            print(("  [modes] " if modes else "  ") + name)
        return 0
    if not HOST:
        print("DEPLOY_HOST is not set: the test server to reach over SSH, e.g. DEPLOY_HOST=root@my-test-server tools/uitest.py, or DEPLOY_HOST = root@my-test-server in local.mk")
        return 2
    global API
    API = api_address()
    if not API:
        print("the instance has no HTTP API ([api] bind in csrs.toml): uitest checks it too")
        return 2

    code, server = api("GET", "/server")
    if code != 200:
        print("the server's API does not answer (%s): is it running?" % code)
        return 2
    players = server.get("players", [])
    humans = [p for p in players if not p["bot"]]
    taken = {p["slot"] for p in players}
    # The HUD entity has one state per slot the server can have. Players take the
    # lowest free slot, so the highest one is the least likely to be joined into.
    d = parse_dump(console("cr_uitest_read 0", until="hud slot 0 end"))
    if d is None:
        print("no answer from cr_uitest_read: is the uitest plugin loaded (examples/plugins/uitest)?")
        return 2
    count = d["slots"]
    slot = a.slot if a.slot is not None else next((i for i in range(count - 1, 0, -1) if i not in taken), -1)
    if slot < 0 or slot >= count:
        print("no free player slot to test on (the server has %d)" % count)
        return 2
    if slot in taken:
        print("slot %d is taken" % slot)
        return 2
    print("server: map %s, %d human(s), %d bot(s); testing on empty slot %d" % (server.get("map"), len(humans), len(players) - len(humans), slot))
    log_before = log_lengths()

    s = Server(slot, a.verbose)
    passed = failed = skipped = 0
    started = time.time()
    always = ("arm the fixtures", "disarm: nothing of the fixtures is left on the menu")
    for name, fn, modes in CHECKS:
        if a.k and a.k.lower() not in name.lower() and name not in always:
            continue
        if modes and not a.modes:
            continue
        try:
            if modes and humans and not a.force:
                raise Skipped("a human is online (it would change their game); --force to run anyway")
            fn(s)
            passed += 1
            print("  PASS  %s" % name)
        except Skipped as e:
            skipped += 1
            print("  SKIP  %s: %s" % (name, e))
        except Failed as e:
            failed += 1
            print("  FAIL  %s\n        %s" % (name, e))
        except Exception as e:  # a broken check or server is a failure too, with what happened
            failed += 1
            print("  FAIL  %s\n        %s: %s" % (name, type(e).__name__, e))

    # What the server itself complained about while this ran.
    new = logged_since(log_before)
    # (The dependency checks' throwaway plugins are refused on purpose.)
    errors = [l for l in new if re.search(r"\berror\b|panick", l, re.I) and "'uitest_" not in l]
    slow = [l for l in new if "slow" in l]
    print("\nserver log during the run: %d error line(s), %d slow warning(s)" % (len(errors), len(slow)))
    for l in (errors + slow)[:12]:
        print("    " + l[:170])
    if errors:
        failed += 1
    print("\n%d passed, %d failed, %d skipped in %.0fs (%d console round trips)" % (passed, failed, skipped, time.time() - started, s.steps))
    if not a.k:
        print("\nNot checked here (needs a person in game):")
        for item in NEEDS_EYES:
            print("  - " + item)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
