# csrs UI kit addon

One Panorama layout that every csrs plugin draws on: publish it once, every
plugin gets on-screen UI. The server fills it through `csrs::ui` (see the main
README); this folder is only the client half.

## What's in it

| Component | Parts |
|---|---|
| Window | title/subtitle, back and close buttons, 6 tabs, 8 filter chips, a paragraph, 8 picture tiles (maps, weapons), 10 list rows (picture, title, subtitle, meta, 2 buttons), 6 rows of 4 grid buttons, pager, footer. Accent colours, left/center/right, 3 widths |
| Status strip | badge, 4 text segments, hint (top centre) |
| Info panel | title, 8 key/value lines, a progress bar (side) |
| Toasts | 4 stacked notifications (bottom right) |
| Banner | big title + subtitle (upper centre) |
| Prompt | a question with up to 5 clickable options with bars and counts (votes, confirmations) |

Pictures are the game's own renders: every weapon, knife, grenade and glove
(`ic-w-<name>`) and the official maps' screenshots (`ic-m-<map>`).

## Files

| | |
|---|---|
| `make_layout.py` | generates `panorama/layout/custom_game/csrs_ui.xml` and `csrs_ui_gen.css` (icons, accents, bar steps). Edit this, not the generated files |
| `panorama/styles/custom_game/csrs_ui.css` | the look |
| `build.ps1` | builds the addon on Windows with the Workshop Tools (Linux: `make addon`) |
| `panorama/images/custom_game/*.png` | your own pictures (see below); `csrs_sample.png` is the sample |
| `panorama/videos/custom_game/*.webm` | your own videos; `csrs_sample.webm` is the lab's test clip |

Checks before building: `csrs-core`'s tests fail if the layout loses an id or
variable the core draws, and [PanoramaHUD-Skills](https://github.com/Next-il/PanoramaHUD-Skills)'
`validate.py` catches CSS that Panorama would silently drop.

## Your own pictures and videos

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
A `.webm` in `panorama/videos/custom_game/` is packed as it is and used as
`background-image: url("file://{resources}/videos/custom_game/intro.webm")`.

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
| **Download** | The whole addon is downloaded when a player first joins and again after every republish. Pictures are stored almost uncompressed in it; a video at its file size. A bigger addon is a slower first join for everyone. It stays in the player's Steam Workshop folder afterwards. |
| **Video memory** | A picture is kept uncompressed on the graphics card: width x height x 4 bytes. 256x256 is 0.25 MB, 1024x1024 is 4 MB, 2048x2048 is 16 MB, for as long as the HUD has it loaded. Use the size it is shown at, not the size it was drawn at. |
| **Frame rate** | Pictures cost nothing once loaded. A video is decoded on the CPU for as long as it is on screen, every frame, on every client that sees it. Keep videos small (640x360 or less), short, without sound, and off screen during rounds. |
| **Classes** | Each picture is one class, and one HUD entity can only ever name 1024 different classes. The kit already defines about 620 (the game's icons, weapons and maps); only the ones actually used count, but a few hundred custom pictures in use would hit the limit, silently. |
| **Web addresses** | If a stylesheet names a picture by `https://` address (only if the lab below shows the game fetches them), every client downloads it from that host by itself. The host sees each player's IP address and when they are on the server; what it serves can change at any time without the addon changing, so nobody reviewed what players get; and when the host is slow or down the picture is simply missing. Do not point it at a host you do not control. |
| **Content** | Players cannot turn single pictures off (only the whole UI, with `!hud`). What you upload is also subject to the Steam Workshop rules and to copyright: only ship pictures you may distribute. |

### The lab

`make_layout.py` also writes five tiny layouts, `csrs_lab_1` to `csrs_lab_5`,
one experiment each (so one the game refuses cannot take the others down), and
`!uilab` in the demo plugin shows them side by side: a custom picture, a web
picture from a stylesheet, a game video, a custom video, and a web picture in
an `Image` tag. A dark box with its caption means the layout loaded; whether
the picture or video is in it is the answer for that kind of content. Results
go in the table below.

| Experiment | Result |
|---|---|
| 1 custom picture (compiled by our build) | not checked in game yet |
| 2 web picture, `background-image: url("https://...")` | not checked in game yet |
| 3 game video, `file://{resources}/videos/linemap.webm` | not checked in game yet |
| 4 custom video from the addon | not checked in game yet |
| 5 web picture, `<Image src="https://...">` | not checked in game yet |

## Looking at it without the game

`tools/panorama/preview.py` renders the kit in a browser, from real state:

```sh
# what a player's screen shows right now (any slot, bots included)
tools/console.sh "cr_hudread panorama/layout/custom_game/csrs_ui.xml 3" > build/preview/states/hub.txt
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
- Nothing moves or grows out of its parent on hover: panels are clipped to
  their parent, so a tile lifted by 2px loses its top edge. Hover changes
  colour and border; pressing scales down, which stays inside.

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
Players who don't see the UI type `!hud` and plugins fall back to chat menus.

## Changing it

Only **add**: new ids, new classes, new components. Players keep the published
version until it is republished, and servers with older csrs keep using the old
ids, so renaming or removing breaks them. After republishing, restart the game to
see changes (Panorama caches layouts for the session).

`csrs_ui.css` rules worth knowing: everything is hidden as authored and shown by
the server with classes (`.on`, `.open`, `.active`, `.disabled`, `.struck`,
`.tone-*`, `.acc-*`, `.pos-*`, `.w-*`, `.p0`..`.p20`); no comma selectors, no
`@keyframes` on `transform`, bars use `clip` not `width`.
