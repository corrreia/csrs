"""PNG -> compiled Panorama texture (`<name>_png.vtex_c`), without the Workshop Tools.

The output is the form Valve's own UI images take most often when they have
transparency (e.g. `panorama/images/backgrounds/single-finger-print`):

    resource (header v12, version 1)
      RED2   what it was compiled from (KV3)
      DATA   texture header: BGRA8888, one mip, flags NO_LOD
             extra 1: a 32x32 DXT5 copy of the picture, shown until the real one is loaded
             extra 4: whether the mip is LZ4-compressed, and its size
    then, after the resource: the mip itself, BGRA pixels (one LZ4 block from 128x128 up)

Only PNG is read (8 bits per channel, not interlaced), with the standard
library alone. Pixels are stored uncompressed on the GPU: a picture costs
width x height x 4 bytes of video memory on every client that shows it.
"""
from __future__ import annotations

import struct
import zlib

from . import kv3, lz4
from .resource import Block, Resource

TEXTURE_RESOURCE_VERSION = 1
FORMAT_BGRA8888 = 28
FLAG_NO_LOD = 0x8
EXTRA_FALLBACK_BITS = 1
EXTRA_COMPRESSED_MIP_SIZE = 4
FALLBACK_SIZE = 32  # pixels; 8x8 DXT5 blocks = 1024 bytes

# Pixel data of at least this many bytes is LZ4-compressed (128x128 and up).
COMPRESS_FROM = 64 * 1024

# The biggest side a picture may have. 2048x2048 is 16 MB of video memory
# uncompressed; UI pictures have no business being larger.
MAX_DIMENSION = 2048


class TextureError(ValueError):
    pass


# ---------------------------------------------------------------------------
# PNG
# ---------------------------------------------------------------------------

def png_size(data: bytes) -> tuple[int, int]:
    if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        raise TextureError("not a PNG file")
    return struct.unpack(">II", data[16:24])


def read_png(data: bytes) -> tuple[int, int, bytes]:
    """Decodes a PNG to (width, height, RGBA bytes)."""
    width, height = png_size(data)
    depth, colour, _comp, _filter, interlace = struct.unpack(">BBBBB", data[24:29])
    if depth != 8:
        raise TextureError("PNG has %d bits per channel; save it with 8" % depth)
    if interlace:
        raise TextureError("interlaced PNGs are not supported; save it without interlacing")
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}.get(colour)
    if channels is None:
        raise TextureError("unknown PNG colour type %d" % colour)
    idat, palette, trns = [], b"", b""
    pos = 8
    while pos + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + length]
        if kind == b"IDAT":
            idat.append(body)
        elif kind == b"PLTE":
            palette = body
        elif kind == b"tRNS":
            trns = body
        elif kind == b"IEND":
            break
        pos += 12 + length
    try:
        raw = zlib.decompress(b"".join(idat))
    except zlib.error as e:
        raise TextureError("PNG data is damaged (%s)" % e)
    stride = width * channels
    if len(raw) != (stride + 1) * height:
        raise TextureError("PNG data has the wrong size")

    # Undo the per-line filters.
    out = bytearray(stride * height)
    prev = bytearray(stride)
    for y in range(height):
        ftype = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        if ftype == 1:
            for i in range(channels, stride):
                line[i] = (line[i] + line[i - channels]) & 255
        elif ftype == 2:
            for i in range(stride):
                line[i] = (line[i] + prev[i]) & 255
        elif ftype == 3:
            for i in range(stride):
                left = line[i - channels] if i >= channels else 0
                line[i] = (line[i] + ((left + prev[i]) >> 1)) & 255
        elif ftype == 4:
            for i in range(stride):
                a = line[i - channels] if i >= channels else 0
                b = prev[i]
                c = prev[i - channels] if i >= channels else 0
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        elif ftype != 0:
            raise TextureError("PNG uses an unknown line filter (%d)" % ftype)
        out[y * stride:(y + 1) * stride] = line
        prev = line

    n = width * height
    rgba = bytearray(b"\xff" * (n * 4))
    if colour == 6:
        rgba[:] = out
    elif colour == 2:
        rgba[0::4], rgba[1::4], rgba[2::4] = out[0::3], out[1::3], out[2::3]
        if len(trns) >= 6:  # one colour is transparent
            key = bytes((trns[1], trns[3], trns[5]))
            for i in range(n):
                if out[i * 3:i * 3 + 3] == key:
                    rgba[i * 4 + 3] = 0
    elif colour == 0:
        rgba[0::4] = rgba[1::4] = rgba[2::4] = out
        if len(trns) >= 2:
            key = trns[1]
            rgba[3::4] = bytes(0 if v == key else 255 for v in out)
    elif colour == 4:
        rgba[0::4] = rgba[1::4] = rgba[2::4] = out[0::2]
        rgba[3::4] = out[1::2]
    else:  # palette
        if not palette:
            raise TextureError("PNG has no palette")
        table = [bytes(palette[i * 3:i * 3 + 3]) + bytes((trns[i] if i < len(trns) else 255,)) for i in range(len(palette) // 3)]
        try:
            rgba[:] = b"".join(table[v] for v in out)
        except IndexError:
            raise TextureError("PNG uses a colour outside its palette")
    return width, height, bytes(rgba)


def write_png(width: int, height: int, rgba: bytes) -> bytes:
    def chunk(kind: bytes, body: bytes) -> bytes:
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    stride = width * 4
    raw = b"".join(b"\0" + rgba[y * stride:(y + 1) * stride] for y in range(height))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


# ---------------------------------------------------------------------------
# The 32x32 DXT5 fallback
# ---------------------------------------------------------------------------

def _shrink(width: int, height: int, rgba: bytes, size: int) -> list[tuple[int, int, int, int]]:
    """The picture squeezed to size x size (area average; colour weighted by
    alpha so transparent pixels don't darken edges)."""
    out = []
    for y in range(size):
        y0 = y * height // size
        y1 = max(y0 + 1, (y + 1) * height // size)
        for x in range(size):
            x0 = x * width // size
            x1 = max(x0 + 1, (x + 1) * width // size)
            r = g = b = a = 0
            count = (y1 - y0) * (x1 - x0)
            for yy in range(y0, y1):
                row = rgba[(yy * width + x0) * 4:(yy * width + x1) * 4]
                for i in range(0, len(row), 4):
                    al = row[i + 3]
                    r += row[i] * al
                    g += row[i + 1] * al
                    b += row[i + 2] * al
                    a += al
            if a:
                out.append((r // a, g // a, b // a, a // count))
            else:
                # Fully transparent: keep the (unweighted) colour of the first pixel.
                i = (y0 * width + x0) * 4
                out.append((rgba[i], rgba[i + 1], rgba[i + 2], 0))
    return out


def _565(c: tuple[int, int, int]) -> int:
    return ((c[0] * 31 + 127) // 255) << 11 | ((c[1] * 63 + 127) // 255) << 5 | ((c[2] * 31 + 127) // 255)


def _from565(v: int) -> tuple[int, int, int]:
    return ((v >> 11) * 255 // 31, ((v >> 5) & 63) * 255 // 63, (v & 31) * 255 // 31)


def _dxt5_block(px: list[tuple[int, int, int, int]]) -> bytes:
    """One 4x4 block: interpolated alpha, then a DXT1 colour block."""
    alphas = [p[3] for p in px]
    a0, a1 = max(alphas), min(alphas)
    if a0 == a1:
        alpha_bits = 0
    else:
        ramp = [a0, a1] + [((7 - i) * a0 + i * a1) // 7 for i in range(1, 7)]
        alpha_bits = 0
        for i, a in enumerate(alphas):
            best = min(range(8), key=lambda k: abs(ramp[k] - a))
            alpha_bits |= best << (3 * i)
    # Colour end points: the brightest and the darkest pixel.
    lum = lambda p: p[0] * 299 + p[1] * 587 + p[2] * 114
    c0, c1 = _565(max(px, key=lum)[:3]), _565(min(px, key=lum)[:3])
    if c0 < c1:
        c0, c1 = c1, c0
    colour_bits = 0
    if c0 != c1:
        p0, p1 = _from565(c0), _from565(c1)
        pal = [p0, p1, tuple((2 * a + b) // 3 for a, b in zip(p0, p1)), tuple((a + 2 * b) // 3 for a, b in zip(p0, p1))]
        for i, p in enumerate(px):
            best = min(range(4), key=lambda k: sum((pal[k][j] - p[j]) ** 2 for j in range(3)))
            colour_bits |= best << (2 * i)
    return bytes((a0, a1)) + alpha_bits.to_bytes(6, "little") + struct.pack("<HHI", c0, c1, colour_bits)


def fallback_bits(width: int, height: int, rgba: bytes) -> bytes:
    small = _shrink(width, height, rgba, FALLBACK_SIZE)
    out = bytearray()
    for by in range(FALLBACK_SIZE // 4):
        for bx in range(FALLBACK_SIZE // 4):
            out += _dxt5_block([small[(by * 4 + y) * FALLBACK_SIZE + bx * 4 + x] for y in range(4) for x in range(4)])
    return bytes(out)


def decode_dxt5(data: bytes, blocks_w: int, blocks_h: int) -> bytes:
    """DXT5 blocks -> RGBA (used by the tests and the asset extractor)."""
    out = bytearray(blocks_w * 4 * blocks_h * 4 * 4)
    for by in range(blocks_h):
        for bx in range(blocks_w):
            blk = data[(by * blocks_w + bx) * 16:(by * blocks_w + bx) * 16 + 16]
            a0, a1 = blk[0], blk[1]
            abits = int.from_bytes(blk[2:8], "little")
            if a0 > a1:
                ramp = [a0, a1] + [((7 - i) * a0 + i * a1) // 7 for i in range(1, 7)]
            else:
                ramp = [a0, a1] + [((5 - i) * a0 + i * a1) // 5 for i in range(1, 5)] + [0, 255]
            c0, c1, cbits = struct.unpack("<HHI", blk[8:16])
            p0, p1 = _from565(c0), _from565(c1)
            pal = [p0, p1, tuple((2 * a + b) // 3 for a, b in zip(p0, p1)), tuple((a + 2 * b) // 3 for a, b in zip(p0, p1))]
            for i in range(16):
                x, y = i % 4, i // 4
                o = ((by * 4 + y) * blocks_w * 4 + bx * 4 + x) * 4
                out[o:o + 4] = bytes(pal[(cbits >> (2 * i)) & 3]) + bytes((ramp[(abits >> (3 * i)) & 7],))
    return bytes(out)


# ---------------------------------------------------------------------------
# The resource
# ---------------------------------------------------------------------------

def _compress(data: bytes) -> bytes:
    return lz4.compress_hc(data) if lz4.have_hc() else lz4.compress(data)


def texture_data(width: int, height: int, rgba: bytes) -> tuple[bytes, bytes]:
    """(the DATA block, the pixel data that follows the resource)."""
    n = width * height
    if len(rgba) != n * 4:
        raise TextureError("pixel data has the wrong size")
    bgra = bytearray(rgba)
    bgra[0::4], bgra[2::4] = rgba[2::4], rgba[0::4]
    # Like Valve's files: small pictures are stored as they are, larger ones as one LZ4 block.
    compressed = len(bgra) >= COMPRESS_FROM
    mip = _compress(bytes(bgra)) if compressed else bytes(bgra)
    # Average colour and alpha, 0..1 (what Valve's compiler writes as "reflectivity").
    reflectivity = [sum(rgba[c::4]) / (255.0 * n) for c in range(4)]

    header = struct.pack("<HH4fHHHBBI", 1, FLAG_NO_LOD, *reflectivity, width, height, 1, FORMAT_BGRA8888, 1, 0)
    # Extra data: a table of (type, offset from the offset field, size), then the payloads.
    table_at = len(header) + 8
    fallback_at = table_at + 2 * 12
    sizes_at = fallback_at + 1024
    table = struct.pack("<III", EXTRA_FALLBACK_BITS, fallback_at - (table_at + 4), 1024)
    table += struct.pack("<III", EXTRA_COMPRESSED_MIP_SIZE, sizes_at - (table_at + 12 + 4), 12)
    data = header + struct.pack("<II", 8, 2) + table + fallback_bits(width, height, rgba)
    # compressed or not, the sizes start 8 bytes after this field, one mip.
    data += struct.pack("<III", 1 if compressed else 0, 8, 1) + struct.pack("<I", len(mip))
    return data, mip


def _edit_info(rel: str, source_crc: int, search_path: str) -> dict:
    """RED2 of a Panorama image, as Valve's texture compiler writes it."""
    def arg(name, kind, fingerprint=None, default=None):
        return {
            "m_ParameterName": name,
            "m_ParameterType": kind,
            "m_nFingerprint": kv3.Int64(0) if fingerprint is None else kv3.UInt32(fingerprint),
            "m_nFingerprintDefault": kv3.Int64(0) if default is None else kv3.UInt32(default),
        }

    def special(name, fingerprint, user=kv3.Int64(0)):
        return {"m_String": name, "m_CompilerIdentifier": "CompileTexture", "m_nFingerprint": fingerprint, "m_nUserData": user}

    base = rel.rsplit(".", 1)[0]
    return {
        "m_InputDependencies": [],
        "m_AdditionalInputDependencies": [
            {"m_RelativeFilename": rel, "m_SearchPath": search_path, "m_nFileCRC": kv3.UInt32(source_crc), "m_bOptional": False, "m_bFileExists": True, "m_bIsGameFile": False},
            {"m_RelativeFilename": base + ".txt", "m_SearchPath": search_path, "m_nFileCRC": kv3.Int64(0), "m_bOptional": True, "m_bFileExists": False, "m_bIsGameFile": False},
        ],
        "m_ArgumentDependencies": [
            arg("___OverrideInputData___", "BinaryBlobArg"),
            arg("etc", "IntArg"),
            arg("fast", "IntArg"),
            arg("final", "IntArg"),
            arg("maxcompiledtextureres", "FloatArg"),
            arg("maxmipsize", "FloatArg", 1233125376, 1233125376),
            arg("minmipsize", "FloatArg"),
            arg(rel, "ImageArg"),
            arg(rel, "BinaryBlobArg"),
        ],
        "m_SpecialDependencies": [
            special("Texture Compiler Version", kv3.UInt32(11)),
            special("Texture Compiler Version Image Dilate Color", kv3.Int64(1)),
            special("Texture Compiler Version Mip None", kv3.Int64(1)),
            special("Texture Encode Quality", kv3.Int64(1), kv3.UInt32(3)),
        ],
        "m_AdditionalRelatedFiles": [],
        "m_ChildResourceList": [],
        "m_WeakReferenceList": [],
        "m_SearchableUserData": {"IsChildResource": kv3.Int64(1)},
        "m_SubassetReferences": None,
        "m_SubassetDefinitions": None,
    }


def compiled_name(rel: str) -> str:
    """panorama/images/x/logo.png -> panorama/images/x/logo_png.vtex_c"""
    base, ext = rel.rsplit(".", 1)
    return "%s_%s.vtex_c" % (base, ext.lower())


def resource_name(rel: str) -> str:
    """What a stylesheet calls it: s2r://panorama/images/x/logo_png.vtex"""
    return "s2r://" + compiled_name(rel)[:-2]


def compile_texture(source: bytes, rel: str, addon: str) -> bytes:
    """One PNG as a `.vtex_c`."""
    try:
        width, height, rgba = read_png(source)
    except TextureError as e:
        raise TextureError("%s: %s" % (rel, e))
    if max(width, height) > MAX_DIMENSION:
        raise TextureError("%s: %dx%d is too large (the limit is %d on a side)" % (rel, width, height, MAX_DIMENSION))
    data, mip = texture_data(width, height, rgba)
    res = Resource(TEXTURE_RESOURCE_VERSION, [
        Block("RED2", kv3.encode(_edit_info(rel, zlib.crc32(source), "csgo_addons/" + addon))),
        Block("DATA", data),
    ])
    return res.serialize() + mip


def decode_texture(compiled: bytes) -> tuple[int, int, bytes]:
    """A `.vtex_c` written by `compile_texture` (or Valve's BGRA8888 / RGBA8888
    ones with one compressed or raw mip chain) back to (width, height, RGBA)."""
    size, _hver, _ver, table_off, count = struct.unpack_from("<IHHII", compiled, 0)
    pos, start = 8 + table_off, None
    for _ in range(count):
        kind, off, _bsize = struct.unpack_from("<4sII", compiled, pos)
        if kind == b"DATA":
            start = pos + 4 + off
        pos += 12
    if start is None:
        raise TextureError("no DATA block")
    width, height, _depth, fmt, mips = struct.unpack_from("<HHHBB", compiled, start + 20)
    if fmt not in (FORMAT_BGRA8888, 4):
        raise TextureError("texture format %d is not handled" % fmt)
    tail = compiled[size:]
    sizes, compressed = None, False
    extra = start + 32 + struct.unpack_from("<I", compiled, start + 32)[0]
    for i in range(struct.unpack_from("<I", compiled, start + 36)[0]):
        kind, off, _size = struct.unpack_from("<III", compiled, extra + i * 12)
        if kind == EXTRA_COMPRESSED_MIP_SIZE:
            at = extra + i * 12 + 4 + off
            flag, mips_off, n = struct.unpack_from("<III", compiled, at)
            sizes = struct.unpack_from("<%dI" % n, compiled, at + 4 + mips_off)
            compressed = flag == 1
    want = width * height * 4
    if compressed and sizes:
        # Mips are stored smallest first; the sizes are listed largest first.
        pixels = lz4.decompress(tail[sum(sizes[1:]):sum(sizes)], want)
    else:
        pixels = tail[len(tail) - want:]
    if len(pixels) != want:
        raise TextureError("unexpected amount of pixel data")
    out = bytearray(pixels)
    if fmt == FORMAT_BGRA8888:
        out[0::4], out[2::4] = pixels[2::4], pixels[0::4]
    return width, height, bytes(out)
