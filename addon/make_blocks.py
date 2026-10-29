# PALETTE and the utility class names follow Tailwind CSS v3
# (https://github.com/tailwindlabs/tailwindcss), which is under this licence:
#
# MIT License
#
# Copyright (c) Tailwind Labs, Inc.
#
# Permission is hereby granted, free of charge, to any person obtaining a copy
# of this software and associated documentation files (the "Software"), to deal
# in the Software without restriction, including without limitation the rights
# to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
# copies of the Software, and to permit persons to whom the Software is
# furnished to do so, subject to the following conditions:
#
# The above copyright notice and this permission notice shall be included in all
# copies or substantial portions of the Software.
#
# THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
# IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
# FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
# AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
# LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
# OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
# SOFTWARE.

"""The window's blocks (Window::blocks): a pool of rows of cells that plugins
lay out and style themselves, and the utility classes that style them.

Used by make_layout.py. The utilities are Tailwind's names, written for
Panorama: the server can only switch classes on, so every value is a class
compiled in here, and csrs-core turns Tailwind spelling into these names
(`hover:bg-red-500` -> `hover-bg-red-500`, `bg-black/50` -> `bg-black-50`,
`p-0.5` -> `p-0_5`) and checks them against ui_classes.txt. Fractional
widths (`w-1/2`, `w-4/12`, `w-full`) become flow weights `fw-1`..`fw-60`
there, since Panorama shares a row by weight (fill-parent-flow), not by
percentage minus gaps.

Every utility rule is `.bkr .bk.<name>` (or `.ui-blocks .bkr.<name>` for a
row): one class more than the kinds, themes and accents, and later in the
file, so a utility always wins over the kit's own look.
"""

BLOCK_ROWS, BLOCK_COLS = 10, 6
# The overlays (ui::Overlay): blocks outside the window, anywhere on screen.
# Three at once (container id, prefix of its rows, cells and texts), each
# owned by one plugin's overlay.
OVERLAY_ROWS, OVERLAY_COLS = 6, 6
OVERLAY_POOLS = [("ov", "o"), ("ov1", "p"), ("ov2", "q")]
OVERLAY_PLACES = "tl t tr l c r bl b br".split()
OVERLAY_WIDTHS = {"s": 320, "m": 480, "l": 720, "xl": 960}
FLOW_UNITS = 60  # w-1/2 = fw-30, w-1/3 = fw-20, w-1/5 = fw-12, w-1/12 = fw-5

KINDS = "button card tile text heading stat bar dial image chip spacer divider".split()
CELL_TONES = "primary danger good bad warn info muted t ct".split()
STATES = "on active disabled inert has-img has-title has-sub has-badge".split()
BAR_STEPS = 20

# Tailwind's palette (v3).
PALETTE = {
    "slate": "f8fafc f1f5f9 e2e8f0 cbd5e1 94a3b8 64748b 475569 334155 1e293b 0f172a 020617",
    "gray": "f9fafb f3f4f6 e5e7eb d1d5db 9ca3af 6b7280 4b5563 374151 1f2937 111827 030712",
    "red": "fef2f2 fee2e2 fecaca fca5a5 f87171 ef4444 dc2626 b91c1c 991b1b 7f1d1d 450a0a",
    "orange": "fff7ed ffedd5 fed7aa fdba74 fb923c f97316 ea580c c2410c 9a3412 7c2d12 431407",
    "amber": "fffbeb fef3c7 fde68a fcd34d fbbf24 f59e0b d97706 b45309 92400e 78350f 451a03",
    "yellow": "fefce8 fef9c3 fef08a fde047 facc15 eab308 ca8a04 a16207 854d0e 713f12 422006",
    "lime": "f7fee7 ecfccb d9f99d bef264 a3e635 84cc16 65a30d 4d7c0f 3f6212 365314 1a2e05",
    "green": "f0fdf4 dcfce7 bbf7d0 86efac 4ade80 22c55e 16a34a 15803d 166534 14532d 052e16",
    "emerald": "ecfdf5 d1fae5 a7f3d0 6ee7b7 34d399 10b981 059669 047857 065f46 064e3b 022c22",
    "teal": "f0fdfa ccfbf1 99f6e4 5eead4 2dd4bf 14b8a6 0d9488 0f766e 115e59 134e4a 042f2e",
    "cyan": "ecfeff cffafe a5f3fc 67e8f9 22d3ee 06b6d4 0891b2 0e7490 155e75 164e63 083344",
    "sky": "f0f9ff e0f2fe bae6fd 7dd3fc 38bdf8 0ea5e9 0284c7 0369a1 075985 0c4a6e 082f49",
    "blue": "eff6ff dbeafe bfdbfe 93c5fd 60a5fa 3b82f6 2563eb 1d4ed8 1e40af 1e3a8a 172554",
    "indigo": "eef2ff e0e7ff c7d2fe a5b4fc 818cf8 6366f1 4f46e5 4338ca 3730a3 312e81 1e1b4b",
    "violet": "f5f3ff ede9fe ddd6fe c4b5fd a78bfa 8b5cf6 7c3aed 6d28d9 5b21b6 4c1d95 2e1065",
    "purple": "faf5ff f3e8ff e9d5ff d8b4fe c084fc a855f7 9333ea 7e22ce 6b21a8 581c87 3b0764",
    "fuchsia": "fdf4ff fae8ff f5d0fe f0abfc e879f9 d946ef c026d3 a21caf 86198f 701a75 4a044e",
    "pink": "fdf2f8 fce7f3 fbcfe8 f9a8d4 f472b6 ec4899 db2777 be185d 9d174d 831843 500724",
    "rose": "fff1f2 ffe4e6 fecdd3 fda4af fb7185 f43f5e e11d48 be123c 9f1239 881337 4c0519",
}
SHADES = [50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950]
# Shades that also get hover:/selected: versions and /opacity steps (the
# ones surfaces and accents are made of), to keep the stylesheet small.
VARIANT_SHADES = [400, 500, 600, 700, 800, 900]
# Shades with /opacity steps (tinted and dark surfaces).
ALPHA_SHADES = [500, 700, 800, 900, 950]
ALPHAS = [10, 20, 30, 50, 70, 90]
BW_ALPHAS = [5, 10, 15, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90, 95]


def _mix(a, b, t):
    """Colour a..b at t (0..1), as rrggbb."""
    pa = [int(a[i:i + 2], 16) for i in (0, 2, 4)]
    pb = [int(b[i:i + 2], 16) for i in (0, 2, 4)]
    return "".join("%02x" % round(x + (y - x) * t) for x, y in zip(pa, pb))


def side_palette(main, dark):
    """11 shades around a side's main colour (500), towards white and towards its dark."""
    up = [0.92, 0.82, 0.64, 0.44, 0.22]
    down = [0.2, 0.4, 0.6, 0.78, 0.9]
    return " ".join([_mix(main, "ffffff", t) for t in up] + [main] + [_mix(main, dark, t) for t in down])


def colours(themes):
    """name -> rrggbb for every colour utility: the palette, the sides, white and black."""
    pal = dict(PALETTE)
    for side, th in themes.items():
        pal[side] = side_palette(th["main"].lstrip("#"), th["bottom"].lstrip("#"))
    out = {"white": "ffffff", "black": "000000"}
    variant = {"white": "ffffff", "black": "000000"}
    alpha = {"white": "ffffff", "black": "000000"}
    for name, hexes in pal.items():
        for shade, h in zip(SHADES, hexes.split()):
            out[f"{name}-{shade}"] = h
            if shade in VARIANT_SHADES:
                variant[f"{name}-{shade}"] = h
            if shade in ALPHA_SHADES:
                alpha[f"{name}-{shade}"] = h
    return out, variant, alpha


def lbl(var, cls):
    return f'<Label class="{cls}" text="{{s:{var}}}" />'


def pool(p, rows, cols):
    """Rows `<p>r<r>` of cells `<p><r>_<c>`, texts `<p>t / <p>s / <p>b<r>_<c>`."""
    o = []
    for r in range(rows):
        cells = "".join(
            f'<Button id="{p}{r}_{c}" class="bk"><Panel id="{p}{r}_{c}_img" class="bk-img" /><Panel class="bk-shade" />'
            f'<Panel class="bk-glow" /><Panel class="bk-body">{lbl(f"{p}t{r}_{c}", "bk-title")}{lbl(f"{p}s{r}_{c}", "bk-sub")}</Panel>'
            f'{lbl(f"{p}b{r}_{c}", "bk-badge")}<Panel class="bk-track"><Panel class="bk-fill" /></Panel>'
            f'<Panel class="bk-dial"><Panel class="bk-dial-fill" /></Panel><Panel class="bk-check" /></Button>'
            for c in range(cols))
        o.append(f'\t<Panel id="{p}r{r}" class="bkr">{cells}</Panel>')
    return o


def xml():
    """The pool, inside the window (after its paragraph)."""
    return ['<Panel id="w_blocks" class="ui-blocks">'] + pool("b", BLOCK_ROWS, BLOCK_COLS) + ['</Panel>']


def overlay_xml():
    """The overlays' pools, on their own, outside the window."""
    o = []
    for cid, p in OVERLAY_POOLS:
        o += [f'<Panel id="{cid}" class="ui-blocks ui-ov" hittest="false">'] + pool(p, OVERLAY_ROWS, OVERLAY_COLS) + ['</Panel>']
    return o


def glow(col):
    return f"gradient( linear, 0% 100%, 0% 0%, from( {col}59 ), to( {col}00 ) )"


def look(accents, themes, tone_tiles):
    """The kinds' colours per accent and per side, the cells' tones, the overlay's places."""
    css = []
    # The overlay: where it sits (clear of the radar, scores, kill feed and
    # weapon list), how wide, and a window's surface when asked (`ov-panel`).
    places = {"tl": ("left", "top", "300px 0px 0px 24px"), "t": ("center", "top", "110px 0px 0px 0px"),
              "tr": ("right", "top", "260px 24px 0px 0px"), "l": ("left", "center", "0px 0px 0px 24px"),
              "c": ("center", "center", "0px"), "r": ("right", "center", "0px 24px 0px 0px"),
              "bl": ("left", "bottom", "0px 0px 260px 24px"), "b": ("center", "bottom", "0px 0px 150px 0px"),
              "br": ("right", "bottom", "0px 24px 260px 0px")}
    for k, (h, v, m) in places.items():
        css.append(f".ui-ov.ov-{k} {{ horizontal-align: {h}; vertical-align: {v}; margin: {m}; }}")
    for k, px in OVERLAY_WIDTHS.items():
        css.append(f".ui-ov.ov-w-{k} {{ width: {px}px; }}")
    for name, th in themes.items():
        body = f"gradient( linear, 0% 0%, 0% 100%, from( {th['top']}f2 ), to( {th['bottom']}f2 ) )"
        css.append(f".ui-ov.ov-panel.th-{name} {{ background-color: {body}; border: 1px solid {th['main']}40; border-top: 3px solid {th['main']}; }}")
    for name, col in accents.items():
        css.append(f".ui-ov.ov-panel.acc-{name} {{ border-top: 3px solid {col}; }}")
    css.append("")
    for name, col in accents.items():
        a = f".acc-{name}"
        css += [
            f"{a} .bk.active {{ border-color: {col}; }}",
            f"{a} .k-button.active {{ background-color: {col}33; }}",
            f"{a} .k-chip.active {{ background-color: {col}; }}",
            f"{a} .bk-fill {{ background-color: {col}; }}",
            f"{a} .bk-dial-fill {{ background-color: {col}; }}",
            f"{a} .bk-check {{ background-color: {col}; }}",
            f"{a} .bk-glow {{ background-color: {glow(col)}; }}",
            f"{a} .bk.tone-primary {{ background-color: {col}55; border-color: {col}; }}",
        ]
    css.append("")
    for name, th in themes.items():
        x, m = f".th-{name}", th["main"]
        for k in ("button", "card", "tile", "stat", "bar", "chip"):
            css.append(f"{x} .k-{k} {{ background-color: {th['panel']}; }}")
        css += [
            f"{x} .bk.active {{ border-color: {m}; }}",
            f"{x} .k-button.active {{ background-color: {m}33; }}",
            f"{x} .k-chip.active {{ background-color: {m}; }}",
            f"{x} .bk-fill {{ background-color: {m}; }}",
            f"{x} .bk-dial-fill {{ background-color: {m}; }}",
            f"{x} .bk-check {{ background-color: {m}; }}",
            f"{x} .bk-glow {{ background-color: {glow(m)}; }}",
            f"{x} .bk.tone-primary {{ background-color: {m}55; border-color: {m}; }}",
            f"{x} .bk-title {{ color: {th['light']}; }}",
            f"{x} .bk-sub {{ color: {th['muted']}; }}",
            f"{x} .k-heading .bk-title {{ color: {m}; }}",
            f"{x} .k-heading {{ border-color: {m}40; }}",
            f"{x} .k-stat .bk-title {{ color: {m}; }}",
        ]
    css.append("")
    # Tones: colours by meaning (the sides' too); `primary` is the accent's.
    tiles = dict(tone_tiles)
    tiles["danger"] = tiles["bad"]
    for name, (col, bg) in tiles.items():
        t = f".bk.tone-{name}"
        css += [
            f"{t} {{ background-color: gradient( linear, 0% 0%, 0% 100%, from( {bg} ), to( {bg}cc ) ); border-color: {col}66; }}",
            f"{t} .bk-glow {{ background-color: {glow(col)}; }}",
            f"{t} .bk-fill {{ background-color: {col}; }}",
            f"{t} .bk-dial-fill {{ background-color: {col}; }}",
            f".bk.tone-{name} .bk-title {{ color: {col if name not in themes else '#ffffff'}; }}",
        ]
    css.append("")
    for s in range(BAR_STEPS + 1):
        css.append(f".bk.bar-{s} .bk-fill {{ clip: rect( 0%, {s * 100 // BAR_STEPS}%, 100%, 0% ); }}")
    # The dial (k-dial) takes the same steps as a swept sector.
    for s in range(BAR_STEPS + 1):
        css.append(f".bk.bar-{s} .bk-dial-fill {{ clip: radial( 50% 50%, 0deg, {s * 360 // BAR_STEPS}deg ); }}")
    return css


def utilities(themes):
    """(css lines, cell utility names, row utility names)."""
    css, cell, row = [], [], []

    def u(name, decl, target=""):
        cell.append(name)
        css.append(f".bkr .bk.{name}{target} {{ {decl} }}")

    def r(name, decl, target=""):
        row.append(name)
        css.append(f".ui-blocks .bkr.{name}{target} {{ {decl} }}")

    def hover(name, decl, target=""):
        cell.append(name)
        css.append(f".bkr .bk.{name}:hover{target} {{ {decl} }}")

    def pressed(name, decl):
        cell.append(name)
        css.append(f".bkr .bk.{name}:active {{ {decl} }}")

    def sel(name, decl, target=""):
        cell.append(name)
        css.append(f".bkr .bk.{name}.active{target} {{ {decl} }}")

    # Spacing: Tailwind's scale, 1 = 4px; `p-0.5` is `p-0_5`.
    scale = {"0": 0, "px": 1, "0_5": 2, "1": 4, "1_5": 6, "2": 8, "2_5": 10, "3": 12, "3_5": 14, "4": 16, "5": 20, "6": 24,
             "7": 28, "8": 32, "10": 40, "12": 48, "14": 56, "16": 64, "20": 80, "24": 96}
    sides = {"": ["top", "right", "bottom", "left"], "x": ["left", "right"], "y": ["top", "bottom"],
             "t": ["top"], "r": ["right"], "b": ["bottom"], "l": ["left"]}
    for prop, short in (("padding", "p"), ("margin", "m")):
        for s, names in sides.items():
            for k, px in scale.items():
                u(f"{short}{s}-{k}", " ".join(f"{prop}-{n}: {px}px;" for n in names))
    for s in ("t", "b", "y"):
        for k, px in scale.items():
            r(f"m{s}-{k}", " ".join(f"margin-{n}: {px}px;" for n in sides[s]))
    for k, px in scale.items():
        r(f"gap-{k}", f"margin-left: {px}px;", " .bk")
        css.append(f".ui-blocks .bkr.gap-{k} .bk:first-child {{ margin-left: 0px; }}")
    r("justify-start", "horizontal-align: left;")
    r("justify-center", "width: fit-children; horizontal-align: center;")
    r("justify-end", "width: fit-children; horizontal-align: right;")
    for k, v in (("start", "top"), ("center", "center"), ("end", "bottom")):
        r(f"items-{k}", f"vertical-align: {v};", " .bk")

    # Sizes. Fractions are flow weights (the core converts w-1/2 and friends).
    for k in range(1, FLOW_UNITS + 1):
        u(f"fw-{k}", f"width: fill-parent-flow( {k} );")
    sizes = {"0": 0, "px": 1, "1": 4, "2": 8, "3": 12, "4": 16, "5": 20, "6": 24, "7": 28, "8": 32, "9": 36, "10": 40,
             "11": 44, "12": 48, "14": 56, "16": 64, "20": 80, "24": 96, "28": 112, "32": 128, "36": 144, "40": 160,
             "44": 176, "48": 192, "52": 208, "56": 224, "60": 240, "64": 256, "72": 288, "80": 320, "96": 384}
    for k, px in sizes.items():
        u(f"w-{k}", f"width: {px}px;")
        u(f"h-{k}", f"height: {px}px;")
        u(f"min-h-{k}", f"min-height: {px}px;")
    u("w-auto", "width: fit-children;")
    u("h-auto", "height: fit-children;")
    u("aspect-square", "height: width-percentage( 100% );")
    u("aspect-video", "height: width-percentage( 56.25% );")
    u("aspect-wide", "height: width-percentage( 50% );")

    # Colours.
    all_c, var_c, alpha_c = colours(themes)
    u("bg-transparent", "background-color: #00000000;")
    u("bg-none", "background-color: #00000000;")
    for name, h in all_c.items():
        u(f"bg-{name}", f"background-color: #{h};")
        u(f"text-{name}", f"color: #{h};", " .bk-title")
        css.append(f".bkr .bk.text-{name} .bk-sub {{ color: #{h}; }}")
        u(f"border-{name}", f"border-color: #{h};")
    for name, h in alpha_c.items():
        for a in (BW_ALPHAS if name in ("white", "black") else ALPHAS):
            u(f"bg-{name}-{a}", f"background-color: #{h}{round(a * 2.55):02x};")
    for name, h in var_c.items():
        u(f"img-tint-{name}", f"wash-color: #{h};", " .bk-img")
        hover(f"hover-bg-{name}", f"background-color: #{h};")
        hover(f"hover-text-{name}", f"color: #{h};", " .bk-title")
        hover(f"hover-border-{name}", f"border-color: #{h};")
        sel(f"sel-bg-{name}", f"background-color: #{h};")
        sel(f"sel-border-{name}", f"border-color: #{h};")
    for a in (10, 20, 30, 40, 50):
        hover(f"hover-bg-white-{a}", f"background-color: #ffffff{round(a * 2.55):02x};")
        hover(f"hover-bg-black-{a}", f"background-color: #000000{round(a * 2.55):02x};")

    # Borders and corners.
    u("border", "border-width: 1px; border-style: solid;")
    for w in (0, 2, 4, 8):
        u(f"border-{w}", f"border-width: {w}px; border-style: solid;")
    for s, side in (("t", "top"), ("r", "right"), ("b", "bottom"), ("l", "left")):
        u(f"border-{s}", f"border-{side}-width: 1px; border-style: solid;")
        for w in (0, 2, 4, 8):
            u(f"border-{s}-{w}", f"border-{side}-width: {w}px; border-style: solid;")
    u("border-solid", "border-style: solid;")
    u("border-dashed", "border-style: dashed;")
    radii = {"none": 0, "sm": 2, "": 4, "md": 6, "lg": 8, "xl": 12, "2xl": 16, "3xl": 24}
    for k, px in radii.items():
        u(f"rounded-{k}" if k else "rounded", f"border-radius: {px}px;")
    u("rounded-full", "border-radius: 50%;")
    for s, corners in (("t", ("top-left", "top-right")), ("b", ("bottom-left", "bottom-right")),
                       ("l", ("top-left", "bottom-left")), ("r", ("top-right", "bottom-right"))):
        for k, px in radii.items():
            u(f"rounded-{s}-{k}" if k else f"rounded-{s}", " ".join(f"border-{c}-radius: {px}px;" for c in corners))

    # Shadows, opacity, effects.
    shadows = {"sm": "0px 1px 2px 0px", "": "0px 2px 6px 0px", "md": "0px 4px 10px 0px", "lg": "0px 8px 20px 0px",
               "xl": "0px 14px 32px 0px", "2xl": "0px 24px 50px 0px"}
    for k, v in shadows.items():
        u(f"shadow-{k}" if k else "shadow", f"box-shadow: #00000099 {v};")
    u("shadow-none", "box-shadow: none;")
    u("shadow-inner", "box-shadow: inset #00000080 0px 2px 6px 0px;")
    for o in (0, 5, 10, 20, 25, 30, 40, 50, 60, 70, 75, 80, 90, 95, 100):
        u(f"opacity-{o}", f"opacity: {o / 100:g};")
        hover(f"hover-opacity-{o}", f"opacity: {o / 100:g};")
    for b in (50, 75, 90, 95, 100, 105, 110, 125, 150, 200):
        u(f"brightness-{b}", f"brightness: {b / 100:g};")
        hover(f"hover-brightness-{b}", f"brightness: {b / 100:g};")
    u("grayscale", "saturation: 0;")
    u("grayscale-0", "saturation: 1;")
    hover("hover-grayscale-0", "saturation: 1;")
    for s in (0, 50, 150, 200):
        u(f"saturate-{s}", f"saturation: {s / 100:g};")
    for s in (75, 90, 95, 100, 102, 105, 110, 125):
        u(f"scale-{s}", f"pre-transform-scale2d: {s / 100:g};")
        hover(f"hover-scale-{s}", f"pre-transform-scale2d: {s / 100:g};")
        pressed(f"active-scale-{s}", f"pre-transform-scale2d: {s / 100:g};")
    for d in (0, 75, 100, 150, 200, 300, 500, 700, 1000):
        u(f"duration-{d}", f"transition-duration: {d / 1000:g}s;")
    u("glow", "opacity: 0.6;", " .bk-glow")
    hover("hover-glow", "opacity: 1;", " .bk-glow")
    u("no-glow", "visibility: collapse;", " .bk-glow")
    u("blur-sm", "blur: gaussian( 2 );")
    u("blur", "blur: gaussian( 4 );")

    # Text (the title; the subtitle follows the colour and the alignment).
    sizes = {"xs": 13, "sm": 14, "base": 16, "lg": 18, "xl": 20, "2xl": 24, "3xl": 30, "4xl": 36, "5xl": 48, "6xl": 60}
    for k, px in sizes.items():
        u(f"text-{k}", f"font-size: {px}px;", " .bk-title")
        u(f"sub-{k}", f"font-size: {px}px;", " .bk-sub")
    for k, v in (("light", "light"), ("thin", "thin"), ("normal", "normal"), ("medium", "medium"), ("semibold", "bold"),
                 ("bold", "bold"), ("extrabold", "black"), ("black", "black")):
        u(f"font-{k}", f"font-weight: {v};", " .bk-title")
    for k, v in (("sans", "Stratum2"), ("condensed", "Stratum2 Medium Condensed"), ("mono", "Stratum2 Mono")):
        u(f"font-{k}", f"font-family: {v};", " .bk-title")
        css.append(f".bkr .bk.font-{k} .bk-sub {{ font-family: {v}; }}")
    u("uppercase", "text-transform: uppercase;", " .bk-title")
    u("lowercase", "text-transform: lowercase;", " .bk-title")
    u("normal-case", "text-transform: none;", " .bk-title")
    u("italic", "font-style: italic;", " .bk-title")
    u("not-italic", "font-style: normal;", " .bk-title")
    for k, px in (("tighter", -1), ("tight", -0.5), ("normal", 0), ("wide", 0.6), ("wider", 1.2), ("widest", 3)):
        u(f"tracking-{k}", f"letter-spacing: {px}px;", " .bk-title")
    u("truncate", "white-space: nowrap; text-overflow: ellipsis;", " .bk-title")
    u("wrap", "white-space: normal; text-overflow: clip;", " .bk-title")
    u("shrink", "text-overflow: shrink min( 11px ) ellipsis;", " .bk-title")
    for k in ("left", "center", "right"):
        u(f"text-{k}", f"text-align: {k};", " .bk-title")
        css.append(f".bkr .bk.text-{k} .bk-sub {{ text-align: {k}; }}")
    for k, v in (("top", "top"), ("center", "center"), ("bottom", "bottom")):
        u(f"content-{k}", f"vertical-align: {v};", " .bk-body")
    for k, px in (("1", 2), ("2", 4), ("3", 6), ("4", 8)):
        u(f"sub-mt-{k}", f"margin-top: {px}px;", " .bk-sub")

    # The picture.
    # `contains` doesn't scale the game's weapon renders in this HUD: fit by
    # height (the pictures are wider than tall) or by width, explicitly.
    u("img-contain", "background-size: auto 100%;", " .bk-img")
    u("img-fit-width", "background-size: 100% auto;", " .bk-img")
    u("img-cover", "background-size: auto 100%;", " .bk-img")
    u("img-fill", "background-size: 100% 100%;", " .bk-img")
    for k, v in (("top", "top"), ("center", "center"), ("bottom", "bottom")):
        u(f"img-{k}", f"vertical-align: {v};", " .bk-img")
    for k, v in (("left", "left"), ("right", "right"), ("middle", "center")):
        u(f"img-{k}", f"horizontal-align: {v};", " .bk-img")
    for k, px in sizes_img().items():
        u(f"img-h-{k}", f"height: {px}px;", " .bk-img")
        u(f"img-w-{k}", f"width: {px}px;", " .bk-img")
    u("img-w-full", "width: 100%;", " .bk-img")
    u("img-h-full", "height: 100%;", " .bk-img")
    for k, px in scale.items():
        u(f"img-mt-{k}", f"margin-top: {px}px;", " .bk-img")
    for o in (10, 20, 30, 50, 70, 100):
        u(f"img-opacity-{o}", f"opacity: {o / 100:g};", " .bk-img")
    u("img-grayscale", "saturation: 0;", " .bk-img")
    hover("hover-img-grayscale-0", "saturation: 1;", " .bk-img")
    for s in (105, 110, 120):
        hover(f"hover-img-scale-{s}", f"pre-transform-scale2d: {s / 100:g};", " .bk-img")
    css.append(".bkr .bk .bk-img { transition-property: pre-transform-scale2d, saturation, opacity; transition-duration: 0.16s; }")

    # Badge.
    for name, h in var_c.items():
        u(f"badge-{name}", f"background-color: #{h};", " .bk-badge")
    u("badge-left", "horizontal-align: left; margin-left: 6px;", " .bk-badge")
    u("badge-bottom", "vertical-align: bottom; margin-bottom: 6px;", " .bk-badge")
    return css, cell, row


def sizes_img():
    return {"4": 16, "5": 20, "6": 24, "8": 32, "10": 40, "12": 48, "14": 56, "16": 64, "20": 80, "24": 96, "28": 112,
            "32": 128, "40": 160}
