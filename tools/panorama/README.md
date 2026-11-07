# tools/panorama: Panorama compiler for Linux

Compiles the csrs UI addon (`addon/panorama`) into the files CS2 clients load,
without Valve's Windows-only Workshop Tools, and packs them into a
Workshop-style single-file VPK. Python 3.8+, standard library only.

```
make addon
# same as:
python3 tools/panorama/build_addon.py addon -o build/csrs_ui/csrs_ui.vpk --out-dir build/csrs_ui/game

python3 tools/panorama/build_addon.py dump build/csrs_ui/csrs_ui.vpk          # entries + checksums
python3 tools/panorama/build_addon.py dump build/csrs_ui/csrs_ui.vpk --entry panorama/layout/custom_game/csrs_ui.vxml_c
python3 tools/panorama/build_addon.py dump some.vcss_c [--json]               # header, blocks, KV3, CSS
```

`panorama/layout/**/*.xml` becomes `.vxml_c`, `panorama/styles/**/*.css` becomes
`.vcss_c`, at the same paths. The VPK also gets the `addoninfo.txt` that
`addon/build.ps1` writes (`--no-addoninfo` leaves it out). `--name` sets the
addon name recorded in the files (default `csrs_ui`).

LZ4: Valve compresses with LZ4 HC level 12. If the system has liblz4
(`liblz4.so.1`, loaded through ctypes) the tool does the same and its output
matches Valve's byte for byte; otherwise it uses a pure-Python LZ4 compressor
(standard LZ4 blocks, somewhat bigger: 5% to 80% per buffer on the samples;
any LZ4 decoder reads both).
`--lz4 fast|hc` forces one.

## Files

| file | |
|---|---|
| `build_addon.py` | CLI: build, dump/decompile |
| `compiler.py` | source -> vxml_c / vcss_c (RED2 contents, block set) |
| `layout.py` | XML -> LaCo syntax tree; LaCo -> XML printer |
| `style.py` | CSS -> minified CSS + source map |
| `kv3.py` | binary KV3 decode (v1-v5, LZ4) and encode (v5) |
| `lz4.py` | LZ4 block decoder, LZ4_compress_default port, optional liblz4 HC; `MODE` (`--lz4`) |
| `texture.py` | PNG -> `_png.vtex_c` (the addon's own images), and back |
| `resource.py` | resource container, Panorama DATA block |
| `vpk.py` | VPK v2 reader/verifier, single-file writer |
| `preview.py` | renders the UI kit in a browser from real HUD states, without the game |
| `extract_assets.py` | pulls the game images the kit's stylesheets use out of a CS2 install (for `preview.py`) |
| `test_*.py`, `testutil.py` | tests and their helpers (samples, blocks) |

## The formats

**Resource (`*_c`)**: u32 size, u16 header version 12, u16 type version (3),
u32 8, u32 block count, then 12-byte entries (4-char type, offset relative to
the field, size). Blocks start on 16-byte boundaries, zero padded.
vxml_c = `RED2 DATA LaCo`, vcss_c = `RED2 DATA SrMa`.

**DATA**: u32 CRC, u16 image count + images (name, u16 w, u16 h, u32 CRC),
then the data: minified CSS for vcss_c, nothing for vxml_c. The CRC is
`crc32(source) ^ crc32(data)` (so for layouts just the source's CRC). The
image list names images whose *source* the compiler had (in an addon: the
addon's own `.svg`/`.png`); game images only appear in RED2.

**RED2** (KV3): input files with CRCs, compiler version identifiers
(`CompilePanorama`: layout compiler 16, style compiler 11, preprocessor 0 for
addons), and `m_WeakReferenceList`: every `s2r://` path used (includes,
`url(...)`, `<Image src>`), sorted, with the `resource_name` flag. See
`compiler.py` for every field.

**LaCo** (KV3): the layout's syntax tree, `{m_AST: {m_pRoot: node}}`, nodes
`{eType, name, child|vecChildren, sourceLineColumn}` with `eType` ROOT, STYLES,
INCLUDE, PANEL, PANEL_ATTRIBUTE, PANEL_ATTRIBUTE_VALUE, REFERENCE_COMPILED.
`sourceLineColumn` is `[line, column]` (Int32) of the element name, 1-based,
one column per character (tabs too). Details in `layout.py`.

**SrMa** (KV3): `{DBITSLC: [[offset in minified text, line, column], ...]}`,
one entry per token. Minification rules in `style.py`.

**KV3 v5**: header + two LZ4 buffers (strings and auxiliary values; object
sizes, value lanes, type bytes). `kv3.py` describes the layout, including the
two header fields VRF leaves unnamed (we worked them out: root + object members;
typed-array items + empty arrays).

**VPK**: v2, tree + embedded data (archive index 0x7FFF), archive MD5
section (1 MiB pieces, marked like Valve's single-file paks), the 48-byte
MD5 section (tree, archive section, whole file), no signature. `vpk.py` has
the details and where each convention comes from.

## How it was verified

Against files compiled by Valve: the Workshop Tools' output for a community
`custom_hud_layout` addon (`prophunt_info.vxml_c` / `.vcss_c`, 2026-09-28), 12
stock CS2 layouts/styles, and the Workshop Tools' VPK directory for that addon.
These are not in the repo; the tests that need them read the folder in
`CSRS_PANORAMA_SAMPLES` and skip otherwise.

```
CSRS_PANORAMA_SAMPLES=/path/to/samples python3 -m unittest discover tools/panorama
```

- KV3: all 29 KV3 blocks of the samples decode; decode -> encode -> decode
  gives the same tree with the same types; our encoder produces the same
  uncompressed buffers and header counts byte for byte; with LZ4 HC 12 the
  re-encoded blocks are identical to Valve's.
- Containers: every sample parses and re-serializes byte for byte.
- Styles: for each of the 6 sample stylesheets, a source rebuilt from its
  source map compiles back to the same minified text, source map (SrMa buffers
  identical) and weak references. `prophunt_info.vcss_c` rebuilt with our
  compiler is identical to the Workshop Tools' file, all 62496 bytes (given the
  CRC of the original source, which we do not have).
- Layouts: the stock `customhuds.vxml_c` reprinted at its recorded positions
  compiles to the identical LaCo tree (and bytes). `prophunt_info.vxml_c`
  (836 elements): identical tree apart from positions; 788 positions match
  and the other 48 are all on 8 lines where the original source used the
  8-characters-shorter `file://{images}/...svg` form for an image that comes
  earlier on the line (the test checks exactly that). Its RED2, rebuilt by our
  compiler, is identical to Valve's.
- VPK: our reader verifies the Workshop Tools' directory file (tree, MD5
  sections); ours round-trip through our reader and the independent
  `vpkread.py`; corruption is detected.
- The real addon: compiles, every block decodes and round-trips, and the
  files have the template's block set, versions, RED2 key layout, compiler
  identifiers and argument dependencies.

## Known limits

- Accepted input is the subset csrs uses: `<root>`, `<styles><include
  src="s2r://..."/>`, panels `Panel Label Image Button` and a list of common
  attributes (`layout.py`: `PANEL_TYPES`, `PANEL_ATTRIBUTES`; extend as
  needed; Valve stores any tag/attribute the same way). No `<scripts>`,
  `<snippets>`, text content, `file://` references, line breaks inside
  attribute values. CSS: rules, `@keyframes`, `@import`; `url()` must be
  `s2r://` (or a non-image `file://`, kept as is).
- Images: the addon's own are PNGs under `panorama/images/`
  (lower-case names, no spaces), compiled to `_png.vtex_c` (`texture.py`);
  other formats are refused, and so is a reference to an addon image that
  isn't there. Game images are referenced by their compiled path
  (`s2r://panorama/images/..._png.vtex` / `.vsvg`). Videos can't be shipped
  (the game only plays its own).
- No Panorama preprocessor (`panorama/preprocessor_config.txt`), which an
  addon does not have anyway.
- Not verifiable from the samples (behaviour chosen, documented in code):
  whether Valve inserts a space after `:` when the source has none, collapsing
  of several spaces inside CSS values, the uncompressed-block cut-off (Valve
  stores KV3 blocks of 100 and 169 bytes raw and compresses from 549; we use
  256), and whether columns count characters or bytes for non-ASCII sources.
- Not tested on a real client from here: the proof is equality with Valve's
  own output above, not a game run.
