#!/usr/bin/env python3
"""Generates the csrs UI kit layout and its generated stylesheet.

    python3 make_layout.py

Writes
  panorama/layout/custom_game/csrs_ui.xml        the component pools (ids, {s:...} slots)
  panorama/styles/custom_game/csrs_ui_gen.css    icon classes and accent palettes
The hand-written look is panorama/styles/custom_game/csrs_ui.css.

The pool sizes and ids are the contract with csrs-core's ui.rs (its tests parse the XML).
Only ever ADD to this file: players keep the published addon until it is republished,
so renaming an id breaks every server running an older csrs.
"""
import pathlib
import re
import struct

HERE = pathlib.Path(__file__).parent

TABS, CHIPS, TILES, ROWS, ROW_ACTIONS = 6, 8, 8, 10, 2
GRID_ROWS, GRID_COLS = 8, 4
STATUS_SEGS, INFO_LINES, TOASTS, VOTE_OPTS = 4, 8, 4, 5
BAR_STEPS = 20  # bars move in 5% steps (classes p0..p20)

WEAPONS = """ak47 aug awp bayonet bizon c4 cz75a deagle decoy elite famas fiveseven flashbang g3sg1 galilar glock
healthshot hegrenade hkp2000 incgrenade knife knife_t knife_butterfly knife_canis knife_cord knife_css knife_falchion
knife_flip knife_gut knife_gypsy_jackknife knife_karambit knife_kukri knife_m9_bayonet knife_outdoor knife_push
knife_skeleton knife_stiletto knife_survival_bowie knife_tactical knife_twinblade knife_ursus knife_widowmaker m249
m4a1 m4a1_silencer mac10 mag7 molotov mp5sd mp7 mp9 negev nova p250 p90 revolver sawedoff scar20 sg556 smokegrenade
ssg08 taser tec9 ump45 usp_silencer xm1014""".split()
GLOVES = ["ct_gloves", "t_gloves"]
MAPS = """ar_baggage ar_pool_day ar_shoots ar_shoots_night cs_italy cs_office cs_shelter de_ancient de_ancient_night
de_anubis de_boulder de_cache de_debris de_dust2 de_eldorado de_fachwerk de_inferno de_mirage de_nuke de_overpass
de_poseidon de_train de_vertigo random""".split()
# Stock SVG icons (panorama/images/icons/ui/<name>.vsvg), listed in ui_icons.txt.
UI_ICONS = [l.strip() for l in (HERE / "ui_icons.txt").read_text().splitlines() if l.strip()]
# Videos the game ships as loose files (panorama/videos/<name>.webm): the only
# videos this HUD plays. Short loops that work as a moving background.
GAME_VIDEOS = "linemap speed_lines blue red purple pink_ct pink_t digital_glitch bonus premier_loop".split()
ACCENTS = {
    "teal": "#5fb8a4", "blue": "#4f9ae6", "orange": "#f08c3a", "red": "#e0524b",
    "purple": "#9b7ae0", "green": "#7cc56a", "gold": "#e3b341", "grey": "#9aa4ae",
}

def lbl(var, cls, id_=None):
    i = f' id="{id_}"' if id_ else ""
    return f'<Label{i} class="{cls}" text="{{s:{var}}}" />'

def window():
    o = []
    o.append('<Panel id="win" class="ui-win" hittest="true">')
    o.append('\t<Panel class="ui-head">')
    o.append('\t\t<Button id="win_back" class="ui-back"><Label class="ui-glyph" text="&#x2039;" /></Button>')
    o.append('\t\t<Panel class="ui-head-text">' + lbl("w_title", "ui-title") + lbl("w_sub", "ui-sub") + '</Panel>')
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
    o.append('\t<Panel id="w_tiles" class="ui-tiles">')
    for r in range(TILES // 4):
        o.append('\t\t<Panel class="ui-tile-row">')
        for c in range(4):
            i = r * 4 + c
            o.append(f'\t\t\t<Button id="tile{i}" class="ui-tile"><Panel id="tile{i}_img" class="ui-tile-img" />'
                     f'{lbl(f"tgl{i}", "ui-tile-glyph", f"tile{i}_gl")}'
                     f'<Panel class="ui-tile-shade" />{lbl(f"ti{i}", "ui-tile-title")}{lbl(f"ts{i}", "ui-tile-sub")}'
                     f'<Panel class="ui-tile-x" /></Button>')
        o.append('\t\t</Panel>')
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
    return [f'<Panel id="banner" class="ui-banner" hittest="false">{lbl("bn_t", "ui-banner-title")}{lbl("bn_s", "ui-banner-sub")}</Panel>']

def vote():
    o = ['<Panel id="vote" class="ui-vote" hittest="true">', '\t' + lbl("v_q", "ui-vote-q")]
    for i in range(VOTE_OPTS):
        o.append(f'\t<Button id="vopt{i}" class="ui-vopt"><Panel id="vopt{i}_bar" class="ui-vopt-bar" />'
                 f'{lbl(f"vo{i}", "ui-vopt-lbl")}{lbl(f"vc{i}", "ui-vopt-count")}</Button>')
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
	</styles>
	<Panel class="ui-screen" hittest="false">
		<Panel id="ui" class="ui-root" hittest="false">
{indent(status(), 3)}
{indent(banner(), 3)}
{indent(info(), 3)}
{indent(toasts(), 3)}
{indent(vote(), 3)}
{indent(window(), 3)}
			<Label id="build" class="ui-build" text="csrs ui @BUILD@" hittest="false" />
		</Panel>
	</Panel>
</root>
'''
XML_PATH = HERE / "panorama/layout/custom_game/csrs_ui.xml"

css = ["/* Generated by make_layout.py: icon classes, bar steps and accent palettes. */", ""]
for w in WEAPONS + GLOVES:
    name = w if w in GLOVES else f"weapon_{w}"
    css.append(f'.ic-w-{w} {{ background-image: url("s2r://panorama/images/econ/weapons/base_weapons/{name}_png.vtex"); }}')
for m in MAPS:
    css.append(f'.ic-m-{m} {{ background-image: url("s2r://panorama/images/map_icons/screenshots/1080p/{m}_png.vtex"); }}')
for n in UI_ICONS:
    css.append(f'.ic-i-{n} {{ background-image: url("s2r://panorama/images/icons/ui/{n}.vsvg"); }}')
for v in GAME_VIDEOS:
    css.append(f'.ic-v-{v} {{ background-image: url("file://{{resources}}/videos/{v}.webm"); }}')
# The addon's own pictures: panorama/images/custom_game/<name>.png -> class ic-c-<name>
# (`Image::custom("<name>")` in plugins). The addon build compiles them.
CUSTOM = sorted((HERE / "panorama/images/custom_game").glob("*.png"))
for f in CUSTOM:
    if not re.fullmatch(r"[a-z0-9_-]{1,40}", f.stem):
        raise SystemExit(f"{f.name}: image names are lower-case letters, digits, _ and - (at most 40)")
    css.append(f'.ic-c-{f.stem} {{ background-image: url("s2r://panorama/images/custom_game/{f.stem}_png.vtex"); }}')
    # Filling a tile ("cover") by hand: the tile is 128 high and a quarter of the
    # window wide, so its shape depends on the window's width class. A picture
    # narrower than the tile is scaled to the tile's width instead of its height.
    pw, ph = struct.unpack(">II", f.read_bytes()[16:24])
    for prefix, tile_w in (("", 145.5), (".w-s ", 101.9), (".w-l ", 198.9)):
        size = "auto 100%" if pw / ph >= tile_w / 128 else "100% auto"
        css.append(f".ui-win{prefix.strip() and '.' + prefix.strip()[1:]} .ui-tile-img.ic-c-{f.stem}:not(.fit) {{ background-size: {size}; }}")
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
    ]
(HERE / "panorama/styles/custom_game/csrs_ui_gen.css").write_text("\n".join(css) + "\n")

# The build id: a short code for exactly this set of files, written into the
# layout (a label the server can show, bottom left) and into build_id.txt.
# A player's game keeps the addon it loaded until it is restarted, so "which
# copy does this client have" is the first question when something looks
# wrong; `!uilab` shows the label and says which code the server expects.
import zlib
crc = zlib.crc32(xml.encode())
crc = zlib.crc32("\n".join(css).encode(), crc)
crc = zlib.crc32((HERE / "panorama/styles/custom_game/csrs_ui.css").read_bytes(), crc)
for f in sorted(list((HERE / "panorama/images").rglob("*.png")) + list((HERE / "panorama/videos").rglob("*.webm"))):
    crc = zlib.crc32(f.read_bytes(), crc)
BUILD = "%08x" % crc
XML_PATH.write_text(xml.replace("@BUILD@", BUILD))
(HERE / "build_id.txt").write_text(BUILD + "\n")
print(f"wrote csrs_ui.xml and csrs_ui_gen.css ({len(CUSTOM)} custom image(s)), build {BUILD}")

# ---------------------------------------------------------------------------
# The lab: one tiny layout per kind of content this HUD can show, side by side
# with `!uilab` (demo plugin), each in its own layout so that one the game
# refuses cannot take the others (or the kit) down with it. Tried in game on
# 2026-09-30 (addon/README.md has the table): a picture compiled by our build
# and a video the game ships both render; a video packed in the addon, and
# pictures named by web address (in a stylesheet or an Image tag) do not.
# ---------------------------------------------------------------------------
LAB = [
    # (caption, the picture panel, its background rule)
    ("1 custom image", '<Panel class="lab-pic" />', 'background-image: url("s2r://panorama/images/custom_game/csrs_sample_png.vtex");'),
    ("2 game video", '<Panel class="lab-pic" />', 'background-image: url("file://{resources}/videos/linemap.webm");'),
]
for n, (caption, panel, rule) in enumerate(LAB, 1):
    (HERE / f"panorama/layout/custom_game/csrs_lab_{n}.xml").write_text(f'''<!-- csrs lab experiment {n}. Generated by make_layout.py. -->
<root>
	<styles>
		<include src="s2r://panorama/styles/custom_game/csrs_lab_{n}.vcss_c" />
	</styles>
	<Panel class="lab-screen" hittest="false">
		<Panel id="lab" class="lab" hittest="false">
			{panel}
			<Label class="lab-cap" text="{caption}" />
		</Panel>
	</Panel>
</root>
''')
    (HERE / f"panorama/styles/custom_game/csrs_lab_{n}.css").write_text(f'''/* csrs lab experiment {n}: {caption}. Generated by make_layout.py. */

.lab-screen
{{
	width: 100%;
	height: 100%;
	z-index: 99998;
}}

/* A dark box with a caption: if the box shows and the picture does not, the
   layout loaded and this kind of picture is not supported. */
.lab
{{
	visibility: collapse;
	width: 236px;
	horizontal-align: left;
	vertical-align: top;
	margin-left: {40 + (n - 1) * 250}px;
	margin-top: 150px;
	flow-children: down;
	padding: 8px;
	background-color: #0e1116f5;
	border: 1px solid #ffffff33;
	border-radius: 4px;
}}

.lab.on {{ visibility: visible; }}

.lab-pic
{{
	width: 220px;
	height: 124px;
	background-color: #2a3340;
	{rule or "/* the picture comes from the Image tag */"}
	background-size: contains;
	background-position: 50% 50%;
	background-repeat: no-repeat;
}}

.lab-cap
{{
	margin-top: 6px;
	color: #ffffff;
	font-family: Stratum2 Medium Condensed;
	font-size: 17px;
	letter-spacing: 0.6px;
	text-transform: uppercase;
}}
''')
print(f"wrote {len(LAB)} lab layouts")
