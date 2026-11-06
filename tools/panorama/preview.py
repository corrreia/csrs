#!/usr/bin/env python3
"""Renders the csrs UI kit in a browser, with real state, to look at it without the game.

    python3 tools/panorama/preview.py addon --state build/preview/states/*.txt -o build/preview/index.html

A state file is either the console output of `cr_hudread <layout> <slot>` (the demo
plugin: what a player's screen shows right now on the server) or JSON `{"classes": ["#win.open",
...], "vars": {"w_title": "Menu", ...}}`. Every state becomes one screen per aspect
ratio (5:4 and 16:9 by default), all on one page.

Panorama is not a browser, so this is a translation: the stylesheet's layout
properties (flow-children, fit-children, fill-parent-flow, horizontal/vertical-align,
position, visibility: collapse) become custom properties that a small script turns
into flexbox/grid, and the rest (colours, borders, fonts, transitions, :hover) is
plain CSS. Good for judging spacing, hierarchy, sizes, states and motion; fonts are
stand-ins and game images are only shown if extracted into --assets. The game has
the last word.
"""
from __future__ import annotations

import argparse
import html
import json
import os
import pathlib
import re
import sys
import xml.etree.ElementTree as ET

# Properties the script lays out with (never inherited: each panel has its own).
LAYOUT_PROPS = {
    "--flow": "none", "--ha": "left", "--va": "top", "--w": "fit", "--h": "fit", "--wf": "1", "--hf": "1",
    "--vis": "visible", "--tx": "0px", "--ty": "0px",
}

TRANSITION_NAMES = {"position": "translate", "pre-transform-scale2d": "scale", "clip": "clip-path", "brightness": "filter", "saturation": "filter", "wash-color": "filter", "blur": "filter"}


def _gradient(value: str) -> str:
    m = re.match(r"gradient\(\s*linear\s*,\s*([\d.]+)%\s+([\d.]+)%\s*,\s*([\d.]+)%\s+([\d.]+)%\s*,(.*)\)\s*$", value, re.S)
    if not m:
        return "linear-gradient(#444, #222)"
    x1, y1, x2, y2 = (float(m.group(i)) for i in range(1, 5))
    stops = []
    for kind, args in re.findall(r"(from|to|color-stop)\(\s*([^()]*)\)", m.group(5)):
        if kind == "from":
            stops.append((0.0, args.strip()))
        elif kind == "to":
            stops.append((100.0, args.strip()))
        else:
            pos, colour = (a.strip() for a in args.split(",", 1))
            stops.append((float(pos) * (100 if float(pos) <= 1 else 1), colour))
    stops.sort(key=lambda s: s[0])
    direction = "to right" if x2 > x1 and y2 == y1 else "to left" if x2 < x1 and y2 == y1 else "to top" if y2 < y1 else "to bottom"
    return f"linear-gradient({direction}, {', '.join(f'{c} {p:g}%' for p, c in stops)})"


def _size(axis: str, value: str) -> str:
    """width/height: fit-children, fill-parent-flow( n ), or a length."""
    var, factor, prop = ("--w", "--wf", "width") if axis == "w" else ("--h", "--hf", "height")
    v = value.strip()
    if v == "fit-children":
        return f"{var}: fit; {prop}: auto"
    m = re.match(r"fill-parent-flow\(\s*([\d.]+)\s*\)", v)
    if m:
        return f"{var}: fill; {factor}: {m.group(1)}; {prop}: auto"
    if v == "100%":
        # Fills the parent even when the parent's own size comes from its children.
        return f"{var}: full; {prop}: 100%"
    return f"{var}: fixed; {prop}: {v}"


def translate_decl(prop: str, value: str, assets: dict[str, str]) -> str:
    """One Panorama declaration as web CSS ('' = nothing to show for it)."""
    p, v = prop.strip().lower(), value.strip()
    if p == "flow-children":
        return f"--flow: {v}"
    if p == "horizontal-align":
        return f"--ha: {v}"
    if p == "vertical-align":
        return f"--va: {v}"
    if p == "width":
        return _size("w", v)
    if p == "height":
        return _size("h", v)
    if p == "visibility":
        return f"--vis: {v}"
    if p == "position":
        parts = v.split()
        return f"--tx: {parts[0]}; --ty: {parts[1] if len(parts) > 1 else '0px'}"
    if p == "x":
        return f"--tx: {v}"
    if p == "y":
        return f"--ty: {v}"
    if p == "clip":
        m = re.match(r"rect\(\s*([^,]+),\s*([^,]+),\s*([^,]+),\s*([^)]+)\)", v)
        if m:
            top, right, bottom, left = (x.strip() for x in m.groups())
            return f"clip-path: inset({top} calc(100% - {right}) calc(100% - {bottom}) {left})"
        return ""
    if p == "background-size":
        return f"background-size: {v.replace('contains', 'contain')}"
    if p == "background-image":
        m = re.match(r'url\(\s*"?(s2r://[^")]+)"?\s*\)', v)
        if m:
            local = assets.get(m.group(1))
            if local:
                return f'background-image: url("{local}")'
            # Not extracted: a quiet placeholder so tiles still read as pictures.
            return "background-image: linear-gradient(135deg, #ffffff26, #ffffff0a); --placeholder: 1"
        if v.startswith("gradient("):
            return f"background-image: {_gradient(v)}"
        return f"background-image: {v}"
    if p == "background-color" and v.startswith("gradient("):
        # Panorama's gradient replaces the colour and ignores background-size.
        return f"background-color: transparent; background-image: {_gradient(v)}; background-size: 100% 100%"
    if p == "box-shadow":
        m = re.match(r"(inset\s+|fill\s+|hollow\s+)?(#[0-9a-fA-F]+)\s+(.*)", v)
        if m:
            nums = m.group(3).split()
            if len(nums) >= 3:
                nums[2] = nums[2].lstrip("-")
            return f"box-shadow: {'inset ' if (m.group(1) or '').strip() == 'inset' else ''}{' '.join(nums)} {m.group(2)}"
        return ""
    if p == "text-shadow":
        nums = v.split()
        colour = next((n for n in nums if n.startswith("#")), "#000")
        lens = [n for n in nums if n.endswith("px")][:3]
        return f"text-shadow: {' '.join(lens)} {colour}"
    if p == "text-overflow":
        # Truncates only what doesn't fit the label's box: a Label still wraps
        # (and grows) unless it also has `white-space: nowrap`, as in the game.
        return "text-overflow: ellipsis; overflow: hidden" if ("ellipsis" in v or "shrink" in v) else ""
    if p == "overflow":
        first = v.split()[0]
        return "overflow: " + {"noclip": "visible", "clip": "hidden", "squish": "hidden", "scroll": "auto"}.get(first, "visible")
    if p == "font-family":
        if "mono" in v.lower():
            return "font-family: 'JetBrains Mono', 'DejaVu Sans Mono', monospace"
        if "condensed" in v.lower():
            return "font-family: 'Barlow Condensed', 'DejaVu Sans Condensed', sans-serif; font-weight: 500"
        return "font-family: 'Barlow', 'DejaVu Sans', sans-serif"
    if p == "font-weight":
        return "font-weight: " + {"black": "900", "bold": "700", "medium": "500", "light": "300", "thin": "200"}.get(v, "400")
    if p == "background-img-opacity":
        # The web has no opacity for a background picture alone: a faint
        # picture is left out rather than drawn at full strength.
        return "--img-opacity: " + v
    if p == "pre-transform-scale2d":
        return f"scale: {v.replace(',', ' ')}"
    if p == "brightness":
        return f"filter: brightness({v})"
    if p == "saturation":
        return f"filter: saturate({v})"
    if p in ("world-blur", "background-blur"):
        m = re.search(r"([\d.]+)", v)
        return f"backdrop-filter: blur({float(m.group(1)) * 2 if m else 4}px)"
    if p == "transition-property":
        return "transition-property: " + ", ".join(TRANSITION_NAMES.get(n.strip(), n.strip()) for n in v.split(","))
    if p in ("sound", "sound-out", "wash-color", "img-shadow", "opacity-mask", "ui-scale", "tooltip-position"):
        return ""
    return f"{p}: {v}"


def translate_css(text: str, assets: dict[str, str]) -> str:
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    # file://{resources}/... has braces inside a string: keep them out of the rule splitter.
    text = text.replace("{resources}", "%7Bresources%7D")
    out = []
    for selector, body in re.findall(r"([^{}]+)\{([^{}]*)\}", text):
        sel = selector.strip()
        if not sel or sel.startswith("@"):
            continue
        # Ids may repeat on the page (one stage per state), so they become attributes.
        sel = re.sub(r"#([A-Za-z_][\w-]*)", r'[data-id="\1"]', sel)
        # A state can force a hover look: "#tile1.pv-hover" (a screenshot has no mouse).
        if ":hover" in sel:
            sel = f"{sel}, {sel.replace(':hover', '.pv-hover')}"
        decls = []
        faint = re.search(r"background-img-opacity\s*:\s*0?\.", body) is not None
        for d in body.split(";"):
            if ":" not in d:
                continue
            prop, value = d.split(":", 1)
            if faint and prop.strip() == "background-image":
                continue
            t = translate_decl(prop, value, assets)
            if t:
                decls.append(t)
        out.append(f"{sel} {{ {'; '.join(decls)} }}")
    return "\n".join(out)


def render_node(node: ET.Element, out: list[str]) -> None:
    if node.tag not in ("Panel", "Label", "Button", "Image"):
        return
    attrs = [f'class="pn pn-{node.tag.lower()} {html.escape(node.get("class", ""))}"']
    if node.get("id"):
        attrs.append(f'data-id="{html.escape(node.get("id"))}"')
    if node.get("hittest") == "false":
        attrs.append('data-nohit="1"')
    text = node.get("text", "")
    m = re.fullmatch(r"\{s:([^}]+)\}", text.strip())
    if m:
        attrs.append(f'data-var="{html.escape(m.group(1))}"')
        text = ""
    out.append(f"<div {' '.join(attrs)}>{html.escape(text)}")
    for child in node:
        render_node(child, out)
    out.append("</div>")


def rust_string(s: str) -> str:
    """The inside of a Rust `{:?}` string literal, unescaped."""
    simple = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", "\\": "\\", '"': '"', "'": "'"}

    def one(m: re.Match) -> str:
        e = m.group(1)
        return chr(int(e[2:-1], 16)) if e.startswith("u{") else simple.get(e, e)

    return re.sub(r"\\(u\{[0-9a-fA-F]+\}|.)", one, s)


def parse_dump(text: str, slot: int | None = None) -> dict | None:
    """One slot's block of a HUD dump (`cr_hudread` of the demo plugin,
    `cr_uitest_read` of the uitest plugin): {"classes", "vars", "capture", "slots"}.
    The first block, or `slot`'s; None if there is none."""
    for m in re.finditer(r"hud slot (\d+) begin(?: \(slots: (\d+)\))?[^\n]*\n(.*?)hud slot \1 end", text, re.S):
        if slot is not None and int(m.group(1)) != slot:
            continue
        state = {"classes": [], "vars": {}, "capture": False, "slots": int(m.group(2) or 0)}
        for line in m.group(3).splitlines():
            line = line.strip()
            if line.startswith("on: "):
                state["classes"] += line[4:].split()
            elif line.startswith("capture = "):
                state["capture"] = line.endswith("true")
            else:
                v = re.match(r'var (\w+) = "(.*)"$', line)
                if v:
                    state["vars"][v.group(1)] = rust_string(v.group(2))
        return state
    return None


def parse_state(text: str) -> dict:
    """A HUD dump or JSON -> {"classes": [...], "vars": {...}}."""
    text = text.strip()
    if text.startswith("{"):
        d = json.loads(text)
        return {"classes": d.get("classes", []), "vars": d.get("vars", {})}
    d = parse_dump(text) or {"classes": [], "vars": {}}
    return {"classes": d["classes"], "vars": d["vars"]}


SCRIPT = r"""
const FLEX = {left: 'flex-start', top: 'flex-start', center: 'center', middle: 'center', right: 'flex-end', bottom: 'flex-end'};
const GRID = {left: 'start', top: 'start', center: 'center', middle: 'center', right: 'end', bottom: 'end'};

function applyState(stage, state) {
  for (const el of stage.querySelectorAll('[data-var]')) el.textContent = state.vars[el.dataset.var] ?? '';
  for (const c of state.classes) {
    const m = /^#([^.]+)\.(.+)$/.exec(c);
    if (!m) continue;
    for (const el of stage.querySelectorAll(`[data-id="${m[1]}"]`)) el.classList.add(m[2]);
  }
}

// Panorama's layout model on top of flexbox (flow-children) and a one-cell grid (no flow: children overlap).
function layout(stage) {
  const all = [...stage.querySelectorAll('.pn')];
  const info = new Map();
  for (const el of all) {
    const cs = getComputedStyle(el);
    const g = n => cs.getPropertyValue(n).trim();
    info.set(el, {flow: g('--flow'), ha: g('--ha'), va: g('--va'), w: g('--w'), h: g('--h'), wf: g('--wf'), hf: g('--hf'), vis: g('--vis'), tx: g('--tx'), ty: g('--ty')});
  }
  for (const el of all) {
    const i = info.get(el), s = el.style;
    const parent = info.get(el.parentElement);
    const pflow = parent ? parent.flow : 'none';
    const label = el.classList.contains('pn-label');
    s.display = i.vis === 'collapse' ? 'none' : label ? 'block' : (i.flow === 'down' || i.flow === 'right') ? 'flex' : 'grid';
    s.flexDirection = i.flow === 'down' ? 'column' : 'row';
    s.translate = `${i.tx} ${i.ty}`;
    s.pointerEvents = el.dataset.nohit ? 'none' : 'auto';
    // Reset what an earlier pass set.
    s.flex = ''; s.alignSelf = ''; s.justifySelf = ''; s.gridArea = ''; s.minWidth = ''; s.minHeight = ''; s.width = ''; s.height = '';
    if (pflow === 'right') {
      s.flex = i.w === 'fill' ? `${i.wf} 1 0px` : '0 0 auto';
      if (i.w === 'fill') s.minWidth = '0';
      if (i.h === 'fill' || i.h === 'full') { s.alignSelf = 'stretch'; s.height = 'auto'; }
      else s.alignSelf = FLEX[i.va] || 'flex-start';
    } else if (pflow === 'down') {
      s.flex = i.h === 'fill' ? `${i.hf} 1 0px` : '0 0 auto';
      if (i.h === 'fill') s.minHeight = '0';
      if (i.w === 'fill' || i.w === 'full') { s.alignSelf = 'stretch'; s.width = 'auto'; }
      else s.alignSelf = FLEX[i.ha] || 'flex-start';
    } else {
      s.gridArea = '1 / 1';
      if (i.w === 'fill' || i.w === 'full') { s.justifySelf = 'stretch'; s.width = 'auto'; }
      else s.justifySelf = GRID[i.ha] || 'start';
      if (i.h === 'fill' || i.h === 'full') { s.alignSelf = 'stretch'; s.height = 'auto'; }
      else s.alignSelf = GRID[i.va] || 'start';
    }
  }
}

for (const stage of document.querySelectorAll('.stage')) {
  applyState(stage, STATES[stage.dataset.state]);
  layout(stage);
  // Classes toggled by hand in devtools, or hover-driven changes of layout properties.
  new MutationObserver(() => layout(stage)).observe(stage, {subtree: true, attributes: true, attributeFilter: ['class']});
}
"""

PAGE_CSS = """
* { box-sizing: border-box; margin: 0; padding: 0; }
body { background: #15181d; color: #cfd6dd; font: 13px/1.4 'Barlow', 'DejaVu Sans', sans-serif; padding: 16px; }
h2 { font: 600 14px 'Barlow', sans-serif; color: #9aa4ae; margin: 18px 0 8px; letter-spacing: .5px; }
.shots { display: flex; flex-wrap: wrap; gap: 14px; align-items: flex-start; }
figure { margin: 0; }
figcaption { color: #6b7580; font-size: 11px; margin-top: 4px; }
.frame { overflow: hidden; border: 1px solid #2a3038; position: relative; }
.stage { position: relative; height: 1080px; transform-origin: 0 0; overflow: hidden;
  /* A stand-in for the game world behind the HUD: mid-tones with some structure. */
  background:
    radial-gradient(900px 500px at 70% 35%, #c9b38a55, transparent 70%),
    radial-gradient(700px 600px at 20% 70%, #4e6a5a88, transparent 70%),
    linear-gradient(180deg, #7d95ad 0%, #a7b3b8 38%, #8a8272 39%, #5d5a50 100%); }
.stage { display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); }
.pn { position: relative; color: #ffffff; min-width: 0; min-height: 0; background-repeat: no-repeat;
  grid-template: minmax(0, 1fr) / minmax(0, 1fr); }
.pn-label { white-space: pre-wrap; }
.pn-button { cursor: pointer; }
"""


def build(addon: pathlib.Path, states: list[tuple[str, dict]], aspects: list[tuple[str, float, float]], scale: float, assets: dict[str, str]) -> str:
    layout = addon / "panorama/layout/custom_game/csrs_ui.xml"
    root = ET.fromstring(layout.read_text())
    css = []
    for inc in root.iter("include"):
        name = (inc.get("src") or "").rsplit("/", 1)[-1].replace(".vcss_c", ".css")
        f = addon / "panorama/styles/custom_game" / name
        if f.exists():
            css.append(translate_css(f.read_text(), assets))
    body: list[str] = []
    for child in root:
        render_node(child, body)
    markup = "".join(body)
    props = "\n".join(f"@property {n} {{ syntax: '*'; inherits: false; initial-value: {v}; }}" for n, v in LAYOUT_PROPS.items())
    out = ["<!doctype html><meta charset='utf-8'><title>csrs UI preview</title>",
           "<link rel='preconnect' href='https://fonts.googleapis.com'>",
           "<link href='https://fonts.googleapis.com/css2?family=Barlow:wght@400;500;600&family=Barlow+Condensed:wght@400;500;600&family=JetBrains+Mono&display=swap' rel='stylesheet'>",
           f"<style>{props}\n{PAGE_CSS}\n{chr(10).join(css)}</style>"]
    for i, (name, _) in enumerate(states):
        out.append(f"<h2>{html.escape(name)}</h2><div class='shots'>")
        for label, ratio, shown in aspects:
            w = round(1080 * ratio)
            # "5:4>16:9": laid out at 5:4, stretched sideways to a 16:9 monitor.
            sx = scale * shown / ratio
            out.append(
                f"<figure><div class='frame' style='width:{round(w * sx)}px;height:{round(1080 * scale)}px'>"
                f"<div class='stage' data-state='{i}' style='width:{w}px;transform:scale({sx}, {scale})'>{markup}</div></div>"
                f"<figcaption>{html.escape(label)} · {w}×1080</figcaption></figure>"
            )
        out.append("</div>")
    out.append(f"<script>const STATES = {json.dumps([s for _, s in states])};\n{SCRIPT}</script>")
    return "\n".join(out)


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("addon", type=pathlib.Path, help="the addon folder (with panorama/)")
    ap.add_argument("--state", nargs="*", default=[], type=pathlib.Path, help="cr_hudread output (a HUD dump) or JSON state files")
    ap.add_argument("--aspect", nargs="*", default=["5:4", "16:9"],
                    help="aspect ratios to draw (default: 5:4 16:9); 5:4>16:9 is 5:4 stretched to a 16:9 monitor")
    ap.add_argument("--scale", type=float, default=0.6, help="size of each screen on the page (default 0.6)")
    ap.add_argument("--assets", type=pathlib.Path, help="folder with extracted game images and an index.json {s2r url: file}")
    ap.add_argument("-o", "--out", type=pathlib.Path, default=pathlib.Path("build/preview/index.html"))
    a = ap.parse_args(argv)
    states = [(f.stem, parse_state(f.read_text())) for f in a.state] or [("empty", {"classes": [], "vars": {}})]
    def ratio(text):
        x, y = text.split(":")
        return float(x) / float(y)

    aspects = []
    for asp in a.aspect:
        laid, _, shown = asp.partition(">")
        aspects.append((asp, ratio(laid), ratio(shown or laid)))
    assets: dict[str, str] = {}
    # The addon's own pictures are shown from their source files, copied next to
    # the page so it also works from a local web server.
    a.out.parent.mkdir(parents=True, exist_ok=True)
    for png in sorted((a.addon / "panorama/images").rglob("*.png")):
        rel = png.relative_to(a.addon).as_posix()
        copy = a.out.parent / "addon-images" / png.name
        copy.parent.mkdir(exist_ok=True)
        copy.write_bytes(png.read_bytes())
        assets["s2r://" + rel[:-4] + "_png.vtex"] = "addon-images/" + png.name
    if a.assets and (a.assets / "index.json").exists():
        for url, rel in json.loads((a.assets / "index.json").read_text()).items():
            # Relative to the page, so it works from a file and from a local web server.
            assets[url] = os.path.relpath((a.assets / rel).resolve(), a.out.parent.resolve())
    a.out.parent.mkdir(parents=True, exist_ok=True)
    a.out.write_text(build(a.addon, states, aspects, a.scale, assets))
    print(a.out)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
