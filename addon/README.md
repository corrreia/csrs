# csrs UI kit addon

One Panorama layout that every csrs plugin draws on: publish it once, every
plugin gets on-screen UI. The server fills it through `csrs::ui` (see the main
README); this folder is only the client half.

## What's in it

| Component | Parts |
|---|---|
| Window | title/subtitle, back and close buttons, a 3-segment header switch, 6 tabs, 8 filter chips, a paragraph, 8 picture tiles (maps, weapons; or weapon cards), a board of 4 columns of 3 picture buttons, 10 list rows (picture, title, subtitle, meta, 2 buttons), 8 rows of 4 grid buttons (or two big ones), pager, footer. Accent colours, the two sides' looks, left/center/right, 3 widths |
| Status strip | badge, 4 text segments, hint (top centre) |
| Info panel | title, 8 key/value lines, a progress bar (side) |
| Toasts | 4 stacked notifications (bottom right) |
| Banner | big title + subtitle (upper centre), the side's emblem when themed |
| Prompt | a question with up to 5 clickable options with bars and counts (votes, confirmations); two options are two big tiles coloured by meaning |
| Blocks (in the window) | 10 rows of 6 cells laid out by the plugin (`Window::blocks`). Each cell has every part (picture, shade, glow, title, subtitle, badge, bar, check); its kind (`k-button`, `k-card`, `k-tile`, `k-text`, `k-heading`, `k-stat`, `k-bar`, `k-dial`, `k-image`, `k-chip`, `k-spacer`, `k-divider`) places them, and about 3,000 utility classes with Tailwind's names restyle it (`make_blocks.py` generates them; `ui_classes.txt` lists them for the core) |

| Overlays | three pools of 6 rows of 6 cells outside the window (`ui::Overlay`: `ov`, `ov1`, `ov2`), placed at a corner, an edge's middle or the centre (`ov-tl` .. `ov-br`), 320 to 960 px wide (`ov-w-s` .. `ov-w-xl`), bare or on a window's surface (`ov-panel`), themed like the window |
| Sizes | `hud-s`, `hud-l`, `hud-xl` on the root scale every part (85%, 115%, 130%, with `ui-scale`) for a player's own size setting |
| `csrs_brand.css` | the server's own look, loaded last so it wins over the kit and its utilities; empty here (see the file) |

With the blocks, a new screen needs no new copy of the addon: what it can
show is fixed here once (the kinds and the classes), and the server picks.
What still needs a republish: a new kind of part, a new colour or step on a
scale, an animation, a font or a picture. The blocks cost every player about
280 KB more stylesheet in the download, read once when the HUD loads, and the
finishes 1.2 MB (the VPK is about 1.9 MB).

The sides' looks (`.th-t`, `.th-ct` on the window, banner and prompt): T is
warm sand with heavy type and a dashed rule, CT steel blue with light wide
type and a clean rule; both put the side's emblem beside the title and
faintly in the window's corner. Everything they use is the game's own: the
emblems (`icons/t_logo`, `icons/ct_logo`, `icons/ui/*_logo_1c`), the check,
the Stratum2 fonts. The palettes are `THEMES` and `TONE_TILES` in
`make_layout.py`.

The looks (`ui::Look`, `.lk-<name>` on the window or an overlay) are whole
costumes for screens that shouldn't look like every other menu, in
`csrs_looks.css`: `lk-barcelos` (the painted rooster: the ranks), `lk-tower` (a
building at night: GunGame) and `lk-departures` (an airport's split-flap board
and boarding pass: the map vote). Each has parts, classes for its blocks and
rows (`.bk.lk-label`, `.bk.lk-flap`...), which `make_layout.py` adds to
`ui_classes.txt` by reading that file. A new look is a name in `LOOKS`
(`crates/csrs-abi/src/ui.rs`), one in `Look` (`crates/csrs/src/ui.rs`) and its
rules there. A copy of the addon without a look shows the kit's own.
Their pictures (`galo_*`, `torre_*`, `partidas_*`) are drawn for csrs; the
drawings are in `art/`.

What a copy of the addon older than these parts shows: the accent instead
of the look, plain tiles instead of cards, the list instead of two-option
tiles, and, drawn for it by the core, tabs instead of the header switch and
list rows instead of the board (`fb-tabs`, `fb-rows`, which this copy hides).

Pictures are sized by explicit sizes (`auto 100%`: the height of their box,
centred), never `contains`: in this HUD `contains` leaves the game's weapon
renders (512 x 384 bitmaps) at full size, cropped by the box.

The competitive rank emblems (`ic-r-1` .. `ic-r-18`) are the game's
`status_icons/skillgroup1` .. `skillgroup18`, about 2.6 times as wide as high.

Pictures are the game's own renders: every weapon, knife, grenade and glove
(`ic-w-<name>`) and the official maps' screenshots (`ic-m-<map>`).

Finishes on weapons (`Image::skin("ak47", 282, 0.2)`) are the game's own
pictures too, so they add only rules to the stylesheet. Which ones is
`skin_pictures.txt`, all guns, knives and gloves (gloves on `t_gloves`), at the
wears each comes in: `python3 tools/skin_pictures.py` writes it, then run
`make_layout.py`. Do it after a CS2 update with new skins. Each is three classes
together with the weapon's (`ic-w-ak47 sk-a2 sk-b82 sk-m`: the paint kit's
number in two halves and the wear), so thousands of them need about 120 of
the 1024 class names an entity can have. A finish that isn't in the player's
copy of the addon shows as the plain weapon.

## Files

| | |
|---|---|
| `panorama/styles/custom_game/csrs_brand.css` | a server's own rules, loaded after everything (empty in csrs's copy) |
| `vocab.json` | the kit's vocabulary: pool sizes, accents, tones, themes, picture lists. Written from `crates/csrs-abi/src/ui.rs` (`CSRS_WRITE_VOCAB=1 cargo test -p csrs-abi --features serde vocab_file`): change it there, then run `make_layout.py` |
| `vocab.py` | reads `vocab.json` for the two generators, with their shared helpers |
| `make_blocks.py` | the blocks' and the overlay's pools, the kinds' colours per accent and side, and the utility classes (used by `make_layout.py`, which also writes `ui_classes.txt`) |
| `make_layout.py` | generates `panorama/layout/custom_game/csrs_ui.xml` and `csrs_ui_gen.css` (icons, accents, bar steps). Edit this, not the generated files |
| `panorama/styles/custom_game/csrs_ui.css` | the look |
| `panorama/styles/custom_game/csrs_looks.css` | the looks: costumes for some windows and overlays |
| `art/*.svg` | the drawings behind the looks' pictures (render one at its own size to change its PNG) |
| `skin_pictures.txt` | the finishes with a picture, written by `tools/skin_pictures.py` |
| `build.ps1` | builds the addon on Windows with the Workshop Tools (Linux: `make addon`) |
| `panorama/images/custom_game/*.png` | your own pictures (see below); `csrs_sample.png` is the sample |
| `build_id.txt` | the build code of the generated files; the layout carries it, and `!uiversion` shows it on screen next to the code the server expects, to tell which copy of the addon a player's game has |

Checks before building: `csrs-core`'s tests fail if the layout loses an id or
variable the core draws, `tools/ci.sh` fails if running `make_layout.py`
changes the committed generated files, and [PanoramaHUD-Skills](https://github.com/Next-il/PanoramaHUD-Skills)'
`validate.py` catches CSS that Panorama would silently drop.

## Your own pictures

Put a PNG in `panorama/images/custom_game/` and run `python3 make_layout.py`
and `make addon`: the build compiles it into the addon (no Workshop Tools) and
the kit gets a class for it.

```
addon/panorama/images/custom_game/logo.png   ->  Image::custom("logo")      fills a tile, cropped
                                                 Image::custom_fit("logo")  shown whole, above the caption
```

Anywhere a plugin names a picture (tiles, menu entries, rows, choices) takes
it. In your own layout it is
`background-image: url("s2r://panorama/images/custom_game/logo_png.vtex")`.

What this kind of HUD shows, as tried in the game (2026-09-30, with test layouts since removed):

| Content | Works? |
|---|---|
| A picture shipped in the addon (compiled by our build) | **yes** (also in kit tiles, filling or shown whole) |
| A video the game itself ships: `background-image: url("file://{resources}/videos/linemap.webm")` | **yes**, only the game's own files. The kit has a class for ten short loops (`Image::video("speed_lines")`: `linemap`, `speed_lines`, `blue`, `red`, `purple`, `pink_ct`, `pink_t`, `digital_glitch`, `bonus`, `premier_loop`; the list is `GAME_VIDEOS` in `crates/csrs-abi/src/ui.rs`); seen playing in a kit tile too |
| A video shipped in the addon | no (the game plays its videos from loose files, not from an addon) |
| A picture by web address in a stylesheet, `url("https://...")` | no |
| A picture by web address in an `<Image src="https://...">` tag | no |
| A web page | no (the HUD only allows Panel, Label, Image and Button) |

The build refuses the ones that don't work (a video in the addon, a web
address in a stylesheet), so a mistake shows at build time and not as an empty
box on every player's screen.

Rules of the build:

- PNG only (8 bits per channel, not interlaced), at most 2048 px on a side.
- Names: lower-case letters, digits, `_` and `-`.
- The server can only switch between pictures the addon already has. A new
  picture means republishing the addon, and players see it after restarting
  the game (Panorama caches for the session).
- A server that wants its own pictures publishes its own build of this addon
  (its own Workshop item) and points `mm_client_extra_addons` at it.

### What it costs the players

Everything in the addon lands on every player's machine. Before adding
something, know what it does there:

| | What happens on the client |
|---|---|
| **Download** | The whole addon is downloaded when a player first joins and again after every republish. Pictures are stored almost uncompressed in it. A bigger addon is a slower first join for everyone. It stays in the player's Steam Workshop folder afterwards. |
| **Video memory** | A picture is kept uncompressed on the graphics card: width x height x 4 bytes. 256x256 is 0.25 MB, 1024x1024 is 4 MB, 2048x2048 is 16 MB, for as long as the HUD has it loaded. Use the size it is shown at, not the size it was drawn at. |
| **Frame rate** | Pictures cost nothing once loaded. A video (only the game's own can be used) is decoded on the CPU for as long as it is on screen, every frame, on every client that sees it: keep it off screen during rounds. |
| **Classes** | Each picture is one class, and one HUD entity can only ever name 1024 different classes. The kit already defines about 620 (the game's icons, weapons and maps); only the ones actually used count, but a few hundred custom pictures in use would hit the limit, silently. |
| **Content** | Players cannot turn single pictures off (nor the whole UI: menus only come in chat for who doesn't see windows). What you upload is also subject to the Steam Workshop rules and to copyright: only ship pictures you may distribute. |

## Looking at it without the game

`tools/panorama/preview.py` renders the kit in a browser, from real state:

```sh
# what a player's screen shows right now (any slot, bots included)
csrs server exec "cr_hudread panorama/layout/custom_game/csrs_ui.xml 3" > build/preview/states/hub.txt
python3 tools/panorama/preview.py addon --state build/preview/states/*.txt --assets build/preview/assets
```

One screen per state and aspect ratio (5:4 and 16:9) on one page; a state can
also be hand-written JSON (`{"classes": ["#win.open", ...], "vars": {...}}`).
It translates Panorama's layout model to flexbox/grid, so it is good for
spacing, sizes, states and hover/pressed styles; the game has the last word.
`tools/panorama/extract_assets.py` pulls the game images the stylesheet points
at out of a CS2 install (run it where the game is, e.g. on the server), so the
preview shows the real icons, weapons and map screenshots.

## Design rules

- The menu's window is centred with a minimum height: the hub, forms and
  short lists are one box in one place; only long lists grow past it.
- Tiles and grid buttons keep their size in four fixed columns.
- Text is at least 13px (12 real pixels at 1280x1024).
- What can be clicked answers client-side: hover and pressed styles, a short
  transition, the game's own menu sounds (`sound:` in the stylesheet).
- Only `opacity`, `transform`, `pre-transform-scale2d`, `position` and `clip`
  are animated; `@keyframes` on `transform` do not run in a
  `custom_hud_layout`, and `width`/`height`/`visibility` cannot be animated.
- Toasts and banners draw above the window (`z-index` among siblings).
- A tile or row with nothing behind it gets `.inert` from the server and does
  not light up or click: only what does something looks like a button.
- Nothing moves or grows out of its parent on hover: panels are clipped to
  their parent, so a tile lifted by 2px loses its top edge. Hover changes
  colour and border; pressing scales down, which stays inside. The one
  exception is weapon cards: their rows leave 6px of room above the cards,
  and a card lifts by 5px into it. A picture may swing and grow inside its
  own card (it is clipped there, where the render only has margin).

## Publishing (once, and after changes to these files)

On Linux, no Workshop Tools needed:

1. `make addon` compiles the addon into `build/csrs_ui/csrs_ui.vpk` with our own
   Panorama compiler (`tools/panorama`).
2. Log in to SteamCMD once by hand, so it caches the session:
   `steamcmd +login <account> +quit`.
3. `STEAM_USER=<account> make workshop` (or `tools/workshop_publish.sh "change note"`)
   uploads it as an update of the item. `WORKSHOP_ID` picks another item,
   `VISIBILITY=3` makes it unlisted.

SteamCMD is 32-bit. Without root, unpack Debian's `libc6` and `libgcc-s1` i386
packages into a folder and start `linux32/steamcmd` through that `ld-linux.so.2`,
with a copy of the loader inside `linux32/` (SteamCMD takes its install folder
from the running executable's path).

On Windows, `build.ps1` builds the same addon with the Workshop Tools (`-Cs2
"<install folder>"` if CS2 isn't in the default Steam library); publish it from
the tools.

## Delivering it to players

With [MultiAddonManager](https://github.com/Source2ZE/MultiAddonManager) (installed on the dev
server), in `cfg/multiaddonmanager/multiaddonmanager.cfg`:

```
mm_client_extra_addons "<workshop id>"
```

Players download it automatically when they connect (it is a client addon; the server
doesn't need it). The server log line `S2C_CONNECTION ... [addons:'...']` lists it.
Players who don't see the UI get menus in chat by themselves, after leaving a window
unclicked for 30 seconds; `!hud` brings windows back.

## Changing it

Only **add**: new ids, new classes, new components. Players keep the published
version until it is republished, and servers with older csrs keep using the old
ids, so renaming or removing breaks them. After republishing, restart the game to
see changes (Panorama caches layouts for the session).

`csrs_ui.css` rules worth knowing: everything is hidden as authored and shown by
the server with classes (`.on`, `.open`, `.active`, `.disabled`, `.struck`,
`.tone-*`, `.acc-*`, `.pos-*`, `.w-*`, `.p0`..`.p20`); no comma selectors, no
`@keyframes` on `transform`, bars use `clip` not `width`.
