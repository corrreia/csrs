#!/usr/bin/env python3
"""Generates the csrs UI kit layout and its generated stylesheet.

    python3 make_layout.py

Writes
  panorama/layout/custom_game/csrs_ui.xml        the component pools (ids, {s:...} slots)
  panorama/styles/custom_game/csrs_ui_gen.css    icon classes and accent palettes
The hand-written look is panorama/styles/custom_game/csrs_ui.css.

The pool sizes, accents, tones, themes and picture lists come from vocab.json
(written from crates/csrs-abi/src/ui.rs); the ids are the contract with
csrs-core's ui renderer (its tests check every id it draws is here).
Only ever ADD to this file: players keep the published addon until it is republished,
so renaming an id breaks every server running an older csrs.
"""
import pathlib
import re
import struct
import sys

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import make_blocks  # noqa: E402
from vocab import PICTURE, POOLS, VOCAB, glow, keyed, lbl  # noqa: E402

HERE = pathlib.Path(__file__).parent

TABS, CHIPS, TILES, ROWS, ROW_ACTIONS = (POOLS[k] for k in ("tabs", "chips", "tiles", "rows", "row_actions"))
GRID_ROWS, GRID_COLS = POOLS["grid_rows"], POOLS["grid_cols"]
STATUS_SEGS, INFO_LINES, TOASTS, VOTE_OPTS = (POOLS[k] for k in ("status_segs", "info_lines", "toasts", "prompt_options"))
SWITCHES, COLUMNS, COLUMN_ITEMS, DUO = (POOLS[k] for k in ("switches", "columns", "column_items", "prompt_duo"))
TILES_PER_LINE = POOLS["tiles_per_line"]
BAR_STEPS = VOCAB["bar_steps"]  # bars move in steps (classes p0..p<BAR_STEPS>)

WEAPONS = VOCAB["weapon_pictures"]
GLOVES = VOCAB["glove_pictures"]
MAPS = VOCAB["map_pictures"] + [VOCAB["map_picture_placeholder"]]
# Stock SVG icons (panorama/images/icons/ui/<name>.vsvg), listed in ui_icons.txt.
UI_ICONS = [l.strip() for l in (HERE / "ui_icons.txt").read_text().splitlines() if l.strip()]
GAME_VIDEOS = VOCAB["game_videos"]
ACCENTS = keyed("accents", {
    "teal": "#5fb8a4", "blue": "#4f9ae6", "orange": "#f08c3a", "red": "#e0524b",
    "purple": "#9b7ae0", "green": "#7cc56a", "gold": "#e3b341", "grey": "#9aa4ae",
}, VOCAB["accents"])

T, CT = VOCAB["themes"]
# The sides' emblems, in colour (Image::team, the themes' marks).
FACTIONS = {T: "s2r://panorama/images/icons/t_logo.vsvg", CT: "s2r://panorama/images/icons/ct_logo.vsvg"}
# The sides' looks: colours, the header's rule (T rough and dashed, CT clean),
# and a faint emblem in the window's corner.
THEMES = {
    T: {"main": "#e3a04a", "light": "#f6ddb0", "muted": "#b49c7c", "top": "#2b1f11", "bottom": "#120d08",
        "panel": "#2a2016", "hover": "#3c2e1d", "rule": "2px dashed #e3a04a59",
        "watermark": "s2r://panorama/images/icons/ui/t_logo_1c.vsvg"},
    CT: {"main": "#6fa8dc", "light": "#e4f0ff", "muted": "#8ea8c2", "top": "#0f1c2b", "bottom": "#080e16",
         "panel": "#152232", "hover": "#1f3246", "rule": "1px solid #6fa8dc59",
         "watermark": "s2r://panorama/images/icons/ui/ct_logo_1c.vsvg"},
}
# Two-option prompt tiles by meaning, and the sides': (colour, tile background).
TONE_TILES = keyed("tones", {
    "good": ("#8fd694", "#1e3a24"), "bad": ("#ef7a72", "#3e1e1c"), "warn": ("#f0c05a", "#3a3018"),
    "info": ("#7fd4ff", "#163040"), "muted": ("#9aa4ae", "#1f252c"),
}, VOCAB["tones"])
TONE_TILES.update({side: (THEMES[side]["main"], bg) for side, bg in ((T, "#35260f"), (CT, "#13263b"))})

def window():
    o = []
    o.append('<Panel id="win" class="ui-win" hittest="true">')
    o.append('\t<Panel class="ui-head">')
    o.append('\t\t<Button id="win_back" class="ui-back"><Label class="ui-glyph" text="&#x2039;" /></Button>')
    o.append('\t\t<Panel class="ui-mark" hittest="false" />')
    o.append('\t\t<Panel class="ui-head-text">' + lbl("w_title", "ui-title") + lbl("w_sub", "ui-sub") + '</Panel>')
    sw = "".join(f'<Button id="sw{i}" class="ui-sw">{lbl(f"sw{i}", "ui-sw-lbl")}</Button>' for i in range(SWITCHES))
    o.append(f'\t\t<Panel id="w_switch" class="ui-switch">{sw}</Panel>')
    o.append('\t\t<Button id="win_close" class="ui-close"><Label class="ui-glyph" text="&#x2715;" /></Button>')
    o.append('\t</Panel>')
    o.append('\t<Panel id="w_tabs" class="ui-tabs">')
    for i in range(TABS):
        o.append(f'\t\t<Button id="tab{i}" class="ui-tab">{lbl(f"tab{i}", "ui-tab-lbl")}</Button>')
    o.append('\t</Panel>')
    o.append('\t<Panel id="w_chips" class="ui-chips">')
    for i in range(CHIPS):
        o.append(f'\t\t<Button id="chip{i}" class="ui-chip">{lbl(f"chip{i}", "ui-chip-lbl")}</Button>')
    o.append('\t</Panel>')
    o.append('\t' + lbl("w_text", "ui-text", "w_text"))
    # The blocks (Window::blocks): rows of cells styled by utility classes.
    o += ['\t' + l for l in make_blocks.xml()]
    o.append('\t<Panel id="w_tiles" class="ui-tiles">')
    for r in range(TILES // TILES_PER_LINE):
        o.append('\t\t<Panel class="ui-tile-row">')
        for c in range(TILES_PER_LINE):
            i = r * TILES_PER_LINE + c
            o.append(f'\t\t\t<Button id="tile{i}" class="ui-tile"><Panel id="tile{i}_img" class="ui-tile-img" />'
                     f'{lbl(f"tgl{i}", "ui-tile-glyph", f"tile{i}_gl")}'
                     f'<Panel class="ui-tile-shade" /><Panel class="ui-glow" />{lbl(f"ti{i}", "ui-tile-title")}{lbl(f"ts{i}", "ui-tile-sub")}'
                     f'<Panel class="ui-tile-x" /><Panel class="ui-check" /></Button>')
        o.append('\t\t</Panel>')
    o.append('\t</Panel>')
    # The board: columns of picture buttons (Window::columns).
    o.append('\t<Panel id="w_cols" class="ui-cols">')
    for c in range(COLUMNS):
        items = "".join(
            f'<Button id="colit{c}_{k}" class="ui-col-item"><Panel class="ui-glow" /><Panel id="colit{c}_{k}_img" class="ui-col-img" />'
            f'{lbl(f"cit{c}_{k}", "ui-col-it-title")}{lbl(f"cis{c}_{k}", "ui-col-it-sub")}</Button>'
            for k in range(COLUMN_ITEMS))
        o.append(f'\t\t<Panel id="col{c}" class="ui-col"><Panel class="ui-col-head">{lbl(f"ch{c}", "ui-col-title")}'
                 f'{lbl(f"cb{c}", "ui-col-badge", f"col{c}_b")}</Panel><Panel class="ui-col-items">{items}</Panel>'
                 f'{lbl(f"cs{c}", "ui-col-sub", f"col{c}_s")}</Panel>')
    o.append('\t</Panel>')
    o.append('\t<Panel id="w_list" class="ui-list">')
    for i in range(ROWS):
        acts = "".join(f'<Button id="row{i}_a{a}" class="ui-row-act">{lbl(f"ra{i}_{a}", "ui-row-act-lbl")}</Button>' for a in range(ROW_ACTIONS))
        o.append(f'\t\t<Panel id="row{i}" class="ui-row"><Button id="row{i}_hit" class="ui-row-hit">'
                 f'<Panel id="row{i}_ic" class="ui-ic" /><Panel class="ui-row-text">{lbl(f"r{i}", "ui-row-title")}{lbl(f"rs{i}", "ui-row-sub")}</Panel>'
                 f'{lbl(f"rm{i}", "ui-row-meta")}</Button>{acts}</Panel>')
    o.append('\t</Panel>')
    o.append('\t<Panel id="w_grid" class="ui-grid">')
    for r in range(GRID_ROWS):
        cells = "".join(f'<Button id="cell{r}_{c}" class="ui-cell">{lbl(f"c{r}_{c}", "ui-cell-lbl")}</Button>' for c in range(GRID_COLS))
        o.append(f'\t\t<Panel id="grow{r}" class="ui-grow">{lbl(f"gh{r}", "ui-grow-head", f"grow{r}_h")}<Panel class="ui-grow-cells">{cells}</Panel></Panel>')
    o.append('\t</Panel>')
    o.append('\t<Panel id="w_pager" class="ui-pager">'
             '<Button id="pg_prev" class="ui-pg-btn"><Label class="ui-glyph" text="&#x2039;" /></Button>'
             + lbl("w_page", "ui-pg-info") +
             '<Button id="pg_next" class="ui-pg-btn"><Label class="ui-glyph" text="&#x203a;" /></Button></Panel>')
    o.append('\t' + lbl("w_foot", "ui-foot", "w_foot"))
    o.append('</Panel>')
    return o

def status():
    segs = "".join(lbl(f"st{i}", "ui-st-seg", f"st{i}") for i in range(STATUS_SEGS))
    return [f'<Panel id="st" class="ui-st" hittest="false">{lbl("st_b", "ui-st-badge", "st_badge")}{segs}{lbl("st_h", "ui-st-hint", "st_hint")}</Panel>']

def info():
    o = ['<Panel id="info" class="ui-info" hittest="false">', '\t' + lbl("i_title", "ui-info-title", "i_title")]
    for i in range(INFO_LINES):
        o.append(f'\t<Panel id="il{i}" class="ui-info-line">{lbl(f"ik{i}", "ui-info-key")}{lbl(f"iv{i}", "ui-info-val")}</Panel>')
    o.append(f'\t<Panel id="ibar" class="ui-bar"><Panel class="ui-bar-track"><Panel id="ibar_fill" class="ui-bar-fill" /></Panel>{lbl("i_bar", "ui-bar-lbl")}</Panel>')
    o.append('</Panel>')
    return o

def toasts():
    o = ['<Panel id="toasts" class="ui-toasts" hittest="false">']
    for i in range(TOASTS):
        o.append(f'\t<Panel id="toast{i}" class="ui-toast"><Panel class="ui-toast-edge" /><Panel class="ui-toast-text">'
                 f'{lbl(f"tt{i}", "ui-toast-title")}{lbl(f"tx{i}", "ui-toast-msg")}</Panel></Panel>')
    o.append('</Panel>')
    return o

def banner():
    return [f'<Panel id="banner" class="ui-banner" hittest="false"><Panel class="ui-bn-mark" />'
            f'<Panel class="ui-bn-text">{lbl("bn_t", "ui-banner-title")}{lbl("bn_s", "ui-banner-sub")}</Panel></Panel>']

def vote():
    o = ['<Panel id="vote" class="ui-vote" hittest="true">',
         f'\t<Panel class="ui-vote-head"><Panel class="ui-vote-mark" />{lbl("v_q", "ui-vote-q")}</Panel>']
    for i in range(VOTE_OPTS):
        o.append(f'\t<Button id="vopt{i}" class="ui-vopt"><Panel id="vopt{i}_bar" class="ui-vopt-bar" />'
                 f'{lbl(f"vo{i}", "ui-vopt-lbl")}{lbl(f"vc{i}", "ui-vopt-count")}</Button>')
    # Two options: two big tiles instead of the list (same texts).
    duo = "".join(
        f'<Button id="vduo{i}" class="ui-duo-opt"><Panel class="ui-glow" /><Panel id="vduo{i}_ic" class="ui-duo-ic" />'
        f'{lbl(f"vo{i}", "ui-duo-lbl")}{lbl(f"vc{i}", "ui-duo-count")}'
        f'<Panel class="ui-duo-track"><Panel id="vduo{i}_bar" class="ui-duo-bar" /></Panel></Button>'
        for i in range(DUO))
    o.append(f'\t<Panel class="ui-duo">{duo}</Panel>')
    o.append('\t' + lbl("v_foot", "ui-vote-foot"))
    o.append('</Panel>')
    return o

def indent(lines, n):
    return "\n".join("\t" * n + l for l in lines)

xml = f'''<!-- csrs UI kit. Generated by make_layout.py: edit that, not this. -->
<root>
	<styles>
		<include src="s2r://panorama/styles/custom_game/csrs_ui.vcss_c" />
		<include src="s2r://panorama/styles/custom_game/csrs_ui_gen.vcss_c" />
		<include src="s2r://panorama/styles/custom_game/csrs_looks.vcss_c" />
		<include src="s2r://panorama/styles/custom_game/csrs_brand.vcss_c" />
	</styles>
	<Panel class="ui-screen" hittest="false">
		<Panel id="ui" class="ui-root" hittest="false">
{indent(status(), 3)}
{indent(banner(), 3)}
{indent(info(), 3)}
{indent(toasts(), 3)}
{indent(vote(), 3)}
{indent(window(), 3)}
{indent(make_blocks.overlay_xml(), 3)}
			<Label id="build" class="ui-build" text="csrs ui @BUILD@" hittest="false" />
		</Panel>
	</Panel>
</root>
'''
XML_PATH = HERE / "panorama/layout/custom_game/csrs_ui.xml"

css = ["/* Generated by make_layout.py: icon classes, bar steps and accent palettes. */", ""]
for w in WEAPONS + GLOVES:
    name = w if w in GLOVES else f"weapon_{w}"
    css.append(f'.ic-{PICTURE["weapon"]}{w} {{ background-image: url("s2r://panorama/images/econ/weapons/base_weapons/{name}_png.vtex"); }}')
# The game's own pictures of finishes (skin_pictures.txt, written by
# tools/skin_pictures.py): `ic-w-<weapon>` with the paint kit's number in two
# halves and the wear. See `skin_classes` in crates/csrs-abi/src/ui.rs.
SKINS = [l.split() for l in (HERE / "skin_pictures.txt").read_text().splitlines() if l and not l.startswith("#")]
for w, paint, name, looks in SKINS:
    a, b = divmod(int(paint), 100)
    for look in looks:
        wear = {"l": "light", "m": "medium", "h": "heavy"}[look]
        css.append(f'.ic-{PICTURE["weapon"]}{w}.sk-a{a}.sk-b{b}.sk-{look} {{ background-image: url("s2r://panorama/images/econ/default_generated/{name}_{wear}_png.vtex"); }}')
for m in MAPS:
    css.append(f'.ic-{PICTURE["map"]}{m} {{ background-image: url("s2r://panorama/images/map_icons/screenshots/1080p/{m}_png.vtex"); }}')
for n in UI_ICONS:
    css.append(f'.ic-{PICTURE["icon"]}{n} {{ background-image: url("s2r://panorama/images/icons/ui/{n}.vsvg"); }}')
for side, url in FACTIONS.items():
    css.append(f'.ic-{PICTURE["team"]}{side} {{ background-image: url("{url}"); }}')
# The game's competitive rank emblems, lowest first (`Image::rank`).
for n in range(1, VOCAB["rank_pictures"] + 1):
    css.append(f'.ic-{PICTURE["rank"]}{n} {{ background-image: url("s2r://panorama/images/econ/status_icons/skillgroup{n}_png.vtex"); }}')
for v in GAME_VIDEOS:
    css.append(f'.ic-{PICTURE["video"]}{v} {{ background-image: url("file://{{resources}}/videos/{v}.webm"); }}')
# The addon's own pictures: panorama/images/custom_game/<name>.png -> class ic-c-<name>
# (`Image::custom("<name>")` in plugins). The addon build compiles them.
CUSTOM = sorted((HERE / "panorama/images/custom_game").glob("*.png"))
for f in CUSTOM:
    if not re.fullmatch(r"[a-z0-9_-]{1,40}", f.stem):
        raise SystemExit(f"{f.name}: image names are lower-case letters, digits, _ and - (at most 40)")
    css.append(f'.ic-{PICTURE["custom"]}{f.stem} {{ background-image: url("s2r://panorama/images/custom_game/{f.stem}_png.vtex"); }}')
    # Filling a tile ("cover") by hand: the tile is 128 high and a quarter of the
    # window wide, so its shape depends on the window's width class. A picture
    # narrower than the tile is scaled to the tile's width instead of its height.
    pw, ph = struct.unpack(">II", f.read_bytes()[16:24])
    for prefix, tile_w in (("", 145.5), (".w-s ", 101.9), (".w-l ", 198.9)):
        size = "auto 100%" if pw / ph >= tile_w / 128 else "100% auto"
        css.append(f".ui-win{prefix.strip() and '.' + prefix.strip()[1:]} .ui-tile-img.ic-{PICTURE['custom']}{f.stem}:not(.fit) {{ background-size: {size}; }}")
css.append("")
for s in range(BAR_STEPS + 1):
    css.append(f".p{s} {{ clip: rect( 0%, {s * 100 // BAR_STEPS}%, 100%, 0% ); }}")
css.append("")
for name, col in ACCENTS.items():
    a = f".acc-{name}"
    css += [
        f"{a} .ui-tab.active {{ border-bottom: 2px solid {col}; background-color: {col}1a; }}",
        f"{a} .ui-chip.active {{ background-color: {col}; }}",
        f"{a} .ui-row.active {{ border-left: 3px solid {col}; }}",
        f"{a} .ui-cell.active {{ background-color: {col}33; border: 1px solid {col}; }}",
        f"{a} .ui-tile.active {{ border: 2px solid {col}; background-color: {col}1f; }}",
        f"{a} .ui-row-act.primary {{ background-color: {col}40; }}",
        f"{a} .ui-row-act.primary:hover {{ background-color: {col}66; }}",
        f"{a} .ui-cell.primary {{ background-color: {col}55; border: 1px solid {col}; }}",
        f"{a} .ui-cell.primary:hover {{ background-color: {col}88; }}",
        f"{a}.ui-win {{ border: 1px solid {col}55; }}",
        f"{a} .ui-title {{ color: #ffffff; }}",
        f"{a} .ui-st-badge {{ background-color: {col}; }}",
        f"{a} .ui-bar-fill {{ background-color: {col}; }}",
        f"{a} .ui-vopt-bar {{ background-color: {col}40; }}",
        f"{a}.ui-banner {{ border-bottom: 3px solid {col}; }}",
        f"{a} .ui-info-title {{ color: {col}; }}",
        f"{a} .ui-glow {{ background-color: {glow(col)}; }}",
        f"{a} .ui-check {{ background-color: {col}; }}",
        f"{a} .ui-col.active {{ border: 1px solid {col}aa; }}",
        f"{a} .ui-col-badge {{ background-color: {col}; }}",
        f"{a} .ui-col-item:not(.inert):hover {{ border: 1px solid {col}aa; }}",
        f"{a} .ui-sw.active {{ background-color: {col}; }}",
    ]
css.append("")
# The sides' looks (.th-t / .th-ct on the window, banner and prompt). After the
# accents, so a theme wins over the accent the plugin set for older addons.
for name, th in THEMES.items():
    x, m = f".th-{name}", th["main"]
    body = f"gradient( linear, 0% 0%, 0% 100%, from( {th['top']}f7 ), to( {th['bottom']}f7 ) )"
    mark = f'visibility: visible; background-image: url("{FACTIONS[name]}");'
    css += [
        f".ui-win{x} {{ background-color: {body}; border: 1px solid {m}40; border-top: 3px solid {m}; }}",
        f".ui-win{x} {{ background-image: url(\"{th['watermark']}\"); background-img-opacity: 0.05; }}",
        f".ui-win{x} .ui-mark {{ {mark} }}",
        f"{x} .ui-title {{ color: {th['light']}; }}",
        f"{x} .ui-sub {{ color: {th['muted']}; }}",
        f"{x} .ui-head {{ border-bottom: {th['rule']}; }}",
        f"{x} .ui-tab.active {{ border-bottom: 2px solid {m}; background-color: {m}1a; }}",
        f"{x} .ui-chip {{ background-color: {th['panel']}; }}",
        f"{x} .ui-chip.active {{ background-color: {m}; }}",
        f"{x} .ui-row {{ background-color: {th['panel']}; }}",
        f"{x} .ui-row.active {{ border-left: 3px solid {m}; background-color: {th['hover']}; }}",
        f"{x} .ui-row-act.primary {{ background-color: {m}40; }}",
        f"{x} .ui-row-act.primary:hover {{ background-color: {m}66; }}",
        f"{x} .ui-cell {{ background-color: {th['panel']}; }}",
        f"{x} .ui-cell:hover {{ background-color: {th['hover']}; }}",
        f"{x} .ui-cell.active {{ background-color: {m}33; border: 1px solid {m}; }}",
        f"{x} .ui-cell.primary {{ background-color: {m}55; border: 1px solid {m}; }}",
        f"{x} .ui-cell.primary:hover {{ background-color: {m}88; }}",
        f"{x} .ui-tile {{ background-color: {th['panel']}; }}",
        f"{x} .ui-tile:not(.inert):hover {{ background-color: {th['hover']}; border: 2px solid {m}aa; }}",
        f"{x} .ui-tile.active {{ border: 2px solid {m}; background-color: {m}1f; }}",
        f"{x} .ui-glow {{ background-color: {glow(m)}; }}",
        f"{x} .ui-check {{ background-color: {m}; }}",
        f"{x} .ui-col {{ background-color: {th['panel']}c8; }}",
        f"{x} .ui-col.active {{ border: 1px solid {m}aa; }}",
        f"{x} .ui-col-badge {{ background-color: {m}; }}",
        f"{x} .ui-col-item {{ background-color: {th['hover']}80; }}",
        f"{x} .ui-col-item:not(.inert):hover {{ border: 1px solid {m}aa; }}",
        f"{x} .ui-sw.active {{ background-color: {m}; }}",
        f"{x} .ui-pg-btn {{ background-color: {th['panel']}; }}",
        f"{x} .ui-vopt-bar {{ background-color: {m}40; }}",
        f".ui-banner{x} {{ background-color: {body}; border-bottom: 3px solid {m}; }}",
        f".ui-banner{x} .ui-bn-mark {{ {mark} }}",
        f"{x} .ui-banner-title {{ color: {th['light']}; }}",
        f"{x} .ui-banner-sub {{ color: {th['muted']}; }}",
        f".ui-vote{x} {{ background-color: {body}; border: 1px solid {m}40; border-top: 3px solid {m}; }}",
        f".ui-vote{x} .ui-vote-mark {{ {mark} }}",
        f"{x} .ui-vote-q {{ color: {th['light']}; }}",
    ]
css.append("")
# The big tiles of a two-option prompt, coloured by what the option means.
for name, (col, bg) in TONE_TILES.items():
    t = f".ui-duo-opt.tone-{name}"
    css += [
        f"{t} {{ background-color: gradient( linear, 0% 0%, 0% 100%, from( {bg} ), to( {bg}99 ) ); border: 1px solid {col}55; }}",
        f"{t}:hover {{ border: 1px solid {col}; }}",
        f"{t}.active {{ border: 2px solid {col}; }}",
        f"{t} .ui-glow {{ background-color: {glow(col)}; }}",
        f"{t} .ui-duo-bar {{ background-color: {col}; }}",
        f"{t} .ui-duo-lbl {{ color: {col if name not in THEMES else '#ffffff'}; }}",
    ]
    if name not in THEMES:
        # The game's icons are white: tint them (the sides' emblems keep their colours).
        css.append(f"{t} .ui-duo-ic {{ wash-color: {col}; }}")
css.append("")
# The blocks: the kinds' colours per accent and side, then the utilities, last
# so they win (see make_blocks.py).
css += make_blocks.look(ACCENTS, THEMES, TONE_TILES)
css.append("")
util_css, util_cell, util_row = make_blocks.utilities(THEMES)
css += util_css
# The looks' parts (csrs_looks.css), given to blocks and rows like utilities.
LOOKS_CSS = (HERE / "panorama/styles/custom_game/csrs_looks.css").read_text()
for name in VOCAB["looks"]:
    if f".lk-{name} " not in LOOKS_CSS:
        raise SystemExit(f"csrs_looks.css has no look {name}")
util_cell += re.findall(r"\.bk\.(lk-[a-z0-9-]+)", LOOKS_CSS)
util_row += re.findall(r"\.bkr\.(lk-[a-z0-9-]+)", LOOKS_CSS)
(HERE / "panorama/styles/custom_game/csrs_ui_gen.css").write_text("\n".join(css) + "\n")
# What the core may send to the blocks (it checks plugins' classes against it).
classes = ["# Generated by make_layout.py: the classes Window::blocks takes (csrs-core checks them).", "[cell]"]
classes += sorted(set(util_cell)) + ["[row]"] + sorted(set(util_row))
(HERE / "ui_classes.txt").write_text("\n".join(classes) + "\n")

# The build id: a short code for exactly this set of files, written into the
# layout (a label the server can show) and into build_id.txt.
# A player's game keeps the addon it loaded until it is restarted, so "which
# copy does this client have" is the first question when something looks
# wrong; `!uiversion` shows the label and says which code the server expects.
import zlib
crc = zlib.crc32(xml.encode())
crc = zlib.crc32("\n".join(css).encode(), crc)
crc = zlib.crc32((HERE / "panorama/styles/custom_game/csrs_ui.css").read_bytes(), crc)
crc = zlib.crc32((HERE / "panorama/styles/custom_game/csrs_looks.css").read_bytes(), crc)
crc = zlib.crc32((HERE / "panorama/styles/custom_game/csrs_brand.css").read_bytes(), crc)
for f in sorted(list((HERE / "panorama/images").rglob("*.png")) + list((HERE / "panorama/videos").rglob("*.webm"))):
    crc = zlib.crc32(f.read_bytes(), crc)
BUILD = "%08x" % crc
XML_PATH.write_text(xml.replace("@BUILD@", BUILD))
(HERE / "build_id.txt").write_text(BUILD + "\n")
print(f"wrote csrs_ui.xml and csrs_ui_gen.css ({len(CUSTOM)} custom image(s)), build {BUILD}")
