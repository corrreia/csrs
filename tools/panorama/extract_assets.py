#!/usr/bin/env python3
"""Pulls the game images the UI kit's stylesheets point at out of a CS2 install,
as plain .svg / .png files, so preview.py can show real pictures.

    python3 extract_assets.py --game <.../game/csgo> --css <file.css>... -o <out dir>

Self-contained (standard library only), so it can run where the game is: the
dev server has the game files, this machine does not. It writes the images and
an index.json {s2r url: file}.

Handles what the kit uses: stock icons (.vsvg: the SVG text is inside), PNG
textures (map screenshots) and LZ4-compressed BGRA textures (weapon renders).
Map screenshots are taken from the 360p set whatever the stylesheet asks for.
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import struct
import sys
import zlib

FMT_PNG, FMT_RGBA, FMT_BGRA = 18, 4, 28


def read_dir(game: pathlib.Path) -> dict[str, tuple[int, int, int]]:
    """pak01_dir.vpk -> {path: (archive index, offset, length)}."""
    data = (game / "pak01_dir.vpk").read_bytes()
    sig, version, tree = struct.unpack_from("<III", data, 0)
    if sig != 0x55AA1234:
        raise SystemExit("not a VPK directory")
    pos = 28 if version == 2 else 12
    end = pos + tree
    entries = {}

    def cstr() -> str:
        nonlocal pos
        e = data.index(b"\0", pos)
        s = data[pos:e].decode("latin1")
        pos = e + 1
        return s

    while pos < end:
        ext = cstr()
        if not ext:
            break
        while True:
            path = cstr()
            if not path:
                break
            while True:
                name = cstr()
                if not name:
                    break
                _crc, preload, archive, offset, length, _term = struct.unpack_from("<IHHIIH", data, pos)
                pos += 18 + preload
                entries[f"{path}/{name}.{ext}"] = (archive, offset, length)
    return entries


def read_entry(game: pathlib.Path, entry: tuple[int, int, int]) -> bytes:
    archive, offset, length = entry
    with open(game / f"pak01_{archive:03d}.vpk", "rb") as f:
        f.seek(offset)
        return f.read(length)


def lz4_block(src: bytes) -> bytes:
    out = bytearray()
    i, n = 0, len(src)
    while i < n:
        token = src[i]
        i += 1
        lit = token >> 4
        if lit == 15:
            while True:
                x = src[i]
                i += 1
                lit += x
                if x != 255:
                    break
        out += src[i:i + lit]
        i += lit
        if i >= n:
            break
        offset = src[i] | (src[i + 1] << 8)
        i += 2
        match = token & 15
        if match == 15:
            while True:
                x = src[i]
                i += 1
                match += x
                if x != 255:
                    break
        match += 4
        start = len(out) - offset
        if offset >= match:
            out += out[start:start + match]
        else:
            for k in range(match):
                out.append(out[start + k])
    return bytes(out)


def png(width: int, height: int, rgba: bytes) -> bytes:
    def chunk(kind: bytes, body: bytes) -> bytes:
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    stride = width * 4
    raw = b"".join(b"\0" + rgba[y * stride:(y + 1) * stride] for y in range(height))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")


def data_block(res: bytes) -> tuple[int, int]:
    block_offset, count = struct.unpack_from("<II", res, 8)
    p = 8 + block_offset
    for _ in range(count):
        kind = res[p:p + 4]
        off, size = struct.unpack_from("<II", res, p + 4)
        if kind == b"DATA":
            return p + 4 + off, size
        p += 12
    raise ValueError("no DATA block")


def texture_png(res: bytes) -> bytes:
    """A .vtex_c as PNG bytes (its largest mip)."""
    start, _ = data_block(res)
    width, height, _depth, fmt, mips = struct.unpack_from("<HHHBB", res, start + 20)
    tail = res[struct.unpack_from("<I", res, 0)[0]:]
    if fmt == FMT_PNG:
        return tail[tail.index(b"\x89PNG"):]
    if fmt not in (FMT_RGBA, FMT_BGRA):
        raise ValueError(f"texture format {fmt} not handled")
    # Compressed mip sizes (extra data type 4), indexed by mip level; stored smallest first.
    sizes = None
    extra = start + 32 + struct.unpack_from("<I", res, start + 32)[0]
    for i in range(struct.unpack_from("<I", res, start + 36)[0]):
        kind, off, _size = struct.unpack_from("<III", res, extra + i * 12)
        if kind == 4:
            at = extra + i * 12 + 4 + off
            _flag, mips_off, n = struct.unpack_from("<III", res, at)
            sizes = struct.unpack_from(f"<{n}I", res, at + 4 + mips_off)
    if sizes:
        pixels = lz4_block(tail[sum(sizes[1:]):sum(sizes)])
    else:
        pixels = tail[len(tail) - width * height * 4:]
    if len(pixels) != width * height * 4:
        raise ValueError("unexpected texture size")
    if fmt == FMT_BGRA:
        b = bytearray(pixels)
        b[0::4], b[2::4] = pixels[2::4], pixels[0::4]
        pixels = bytes(b)
    return png(width, height, pixels)


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--game", type=pathlib.Path, required=True, help="the game's csgo folder (with pak01_dir.vpk)")
    ap.add_argument("--css", type=pathlib.Path, nargs="+", required=True)
    ap.add_argument("-o", "--out", type=pathlib.Path, required=True)
    a = ap.parse_args(argv)
    urls = sorted({u for f in a.css for u in re.findall(r's2r://[^"\')\s]+', f.read_text())})
    entries = read_dir(a.game)
    a.out.mkdir(parents=True, exist_ok=True)
    index, missing = {}, []
    for url in urls:
        path = url[len("s2r://"):]
        # Previews don't need 1080p screenshots.
        path = path.replace("/screenshots/1080p/", "/screenshots/360p/")
        entry = entries.get(path + "_c")
        if entry is None:
            missing.append(url)
            continue
        res = read_entry(a.game, entry)
        name = re.sub(r"[^a-z0-9_.-]", "_", path.rsplit("/", 2)[-2] + "__" + path.rsplit("/", 1)[-1].lower())
        try:
            if path.endswith(".vsvg"):
                body, ext = res[res.index(b"<svg"):res.rindex(b"</svg>") + 6], ".svg"
            else:
                body, ext = texture_png(res), ".png"
        except (ValueError, struct.error) as e:
            missing.append(f"{url} ({e})")
            continue
        file = name.rsplit(".", 1)[0] + ext
        (a.out / file).write_bytes(body)
        index[url] = file
    (a.out / "index.json").write_text(json.dumps(index, indent=0))
    print(f"{len(index)} images, {len(missing)} not extracted", file=sys.stderr)
    for m in missing[:20]:
        print("  missing:", m, file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
