"""PNG -> .vtex_c: the PNG reader, the container, and (with samples) Valve's own files."""

import os
import shutil
import struct
import tempfile
import unittest
import zlib

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import need_samples, sample_path
from panorama import compiler, kv3, lz4, texture
from panorama.resource import Resource


def make_png(width, height, channels, rows, colour, filters=None, extra=b""):
    """A PNG with the given colour type, applying one PNG filter per line
    (`filters[y]`, 0-4) the way an encoder would."""
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    stride = width * channels
    raw = bytearray()
    prev = bytes(stride)
    for y in range(height):
        line = rows[y]
        f = (filters or [0] * height)[y]
        out = bytearray(stride)
        for i in range(stride):
            a = line[i - channels] if i >= channels else 0
            b = prev[i]
            c = prev[i - channels] if i >= channels else 0
            if f == 0:
                pred = 0
            elif f == 1:
                pred = a
            elif f == 2:
                pred = b
            elif f == 3:
                pred = (a + b) >> 1
            else:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if pa <= pb and pa <= pc else b if pb <= pc else c
            out[i] = (line[i] - pred) & 255
        raw += bytes((f,)) + out
        prev = line
    ihdr = struct.pack(">IIBBBBB", width, height, 8, colour, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + extra + chunk(b"IDAT", zlib.compress(bytes(raw))) + chunk(b"IEND", b"")


def chunk(kind, body):
    return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))


def picture(width, height):
    """RGBA test pixels: colour and alpha both vary."""
    px = bytearray()
    for y in range(height):
        for x in range(width):
            px += bytes(((x * 7) & 255, (y * 5) & 255, (x * y) & 255, (x * 3 + y * 11) & 255))
    return bytes(px)


def blocks(compiled):
    size = struct.unpack_from("<I", compiled, 0)[0]
    return Resource.parse(compiled[:size]), compiled[size:]


class PngTests(unittest.TestCase):
    def test_every_line_filter(self):
        w, h = 13, 10
        rgba = picture(w, h)
        rows = [rgba[y * w * 4:(y + 1) * w * 4] for y in range(h)]
        png = make_png(w, h, 4, rows, 6, filters=[0, 1, 2, 3, 4, 4, 3, 2, 1, 0])
        self.assertEqual(texture.read_png(png), (w, h, rgba))

    def test_colour_types(self):
        w, h = 5, 4
        rgb = [bytes((x * 40, y * 60, 200)) for y in range(h) for x in range(w)]
        rows = [b"".join(rgb[y * w:(y + 1) * w]) for y in range(h)]
        got = texture.read_png(make_png(w, h, 3, rows, 2, filters=[1, 2, 3, 4]))[2]
        self.assertEqual(got, b"".join(p + b"\xff" for p in rgb))
        # Grey with alpha.
        ga = [bytes((x * 50, 255 - y * 60)) for y in range(h) for x in range(w)]
        rows = [b"".join(ga[y * w:(y + 1) * w]) for y in range(h)]
        got = texture.read_png(make_png(w, h, 2, rows, 4))[2]
        self.assertEqual(got, b"".join(bytes((p[0], p[0], p[0], p[1])) for p in ga))
        # Palette with a transparent entry.
        pal = bytes((255, 0, 0, 0, 255, 0, 0, 0, 255))
        rows = [bytes((x + y) % 3 for x in range(w)) for y in range(h)]
        extra = chunk(b"PLTE", pal) + chunk(b"tRNS", bytes((0, 128)))
        got = texture.read_png(make_png(w, h, 1, rows, 3, extra=extra))[2]
        table = [bytes((255, 0, 0, 0)), bytes((0, 255, 0, 128)), bytes((0, 0, 255, 255))]
        self.assertEqual(got, b"".join(table[v] for row in rows for v in row))

    def test_write_png_round_trip(self):
        rgba = picture(40, 9)
        self.assertEqual(texture.read_png(texture.write_png(40, 9, rgba)), (40, 9, rgba))

    def test_refuses_what_it_cannot_read(self):
        with self.assertRaisesRegex(texture.TextureError, "not a PNG"):
            texture.read_png(b"GIF89a" + bytes(40))
        sixteen = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 16, 6, 0, 0, 0))
        with self.assertRaisesRegex(texture.TextureError, "16 bits"):
            texture.read_png(sixteen)
        interlaced = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 6, 0, 0, 1))
        with self.assertRaisesRegex(texture.TextureError, "interlac"):
            texture.read_png(interlaced)


class ContainerTests(unittest.TestCase):
    def compile(self, width, height):
        rgba = picture(width, height)
        return rgba, texture.compile_texture(texture.write_png(width, height, rgba), "panorama/images/custom_game/t.png", "my_addon")

    def test_layout_of_the_data_block(self):
        rgba, compiled = self.compile(200, 120)
        res, tail = blocks(compiled)
        self.assertEqual((res.header_version, res.version, [b.kind for b in res.blocks]), (12, 1, ["RED2", "DATA"]))
        d = res.block("DATA").data
        version, flags = struct.unpack_from("<HH", d, 0)
        width, height, depth, fmt, mips, picmip, extra_off, extra_count = struct.unpack_from("<HHHBBIII", d, 20)
        self.assertEqual((version, flags, width, height, depth, fmt, mips, picmip), (1, 0x8, 200, 120, 1, 28, 1, 0))
        self.assertEqual((extra_off, extra_count, len(d)), (8, 2, 1104))
        # The two extras, exactly where Valve's one-mip BGRA textures have them.
        self.assertEqual(d[40:64].hex(), "01000000140000000004000004000000080400000c000000")
        flag, sizes_off, count, size = struct.unpack_from("<IIII", d, 1088)
        self.assertEqual((flag, sizes_off, count, size), (1, 8, 1, len(tail)))
        # The pixels: one LZ4 block of BGRA.
        bgra = lz4.decompress(tail, 200 * 120 * 4)
        self.assertEqual((bgra[2], bgra[1], bgra[0], bgra[3]), tuple(rgba[:4]))
        self.assertEqual(texture.decode_texture(compiled), (200, 120, rgba))

    def test_pixels_follow_the_lz4_mode(self):
        """`build_addon.py --lz4` reaches textures as it reaches KV3 blocks."""
        old = lz4.MODE
        try:
            lz4.MODE = "fast"
            rgba, compiled = self.compile(200, 120)
            _res, tail = blocks(compiled)
            bgra = lz4.decompress(tail, 200 * 120 * 4)
            self.assertEqual(tail, lz4.compress(bgra))
            lz4.MODE = "no such mode"
            with self.assertRaises(lz4.LZ4Error):
                self.compile(200, 120)
        finally:
            lz4.MODE = old

    def test_small_pictures_are_stored_raw(self):
        rgba, compiled = self.compile(48, 48)
        res, tail = blocks(compiled)
        flag, _off, _count, size = struct.unpack_from("<IIII", res.block("DATA").data, 1088)
        self.assertEqual((flag, size, len(tail)), (0, 48 * 48 * 4, 48 * 48 * 4))
        self.assertEqual(texture.decode_texture(compiled), (48, 48, rgba))

    def test_average_colour(self):
        rgba = bytes((255, 0, 0, 255)) * 8 + bytes((0, 0, 255, 0)) * 8
        data, _ = texture.texture_data(4, 4, rgba)
        r, g, b, a = struct.unpack_from("<4f", data, 4)
        self.assertEqual((round(r, 3), g, round(b, 3), round(a, 3)), (0.5, 0.0, 0.5, 0.5))

    def test_fallback_is_a_small_copy(self):
        # Left half red, right half blue and half transparent.
        w, h = 64, 64
        rgba = b"".join((bytes((255, 0, 0, 255)) if x < 32 else bytes((0, 0, 255, 128))) for y in range(h) for x in range(w))
        bits = texture.fallback_bits(w, h, rgba)
        self.assertEqual(len(bits), 1024)
        small = texture.decode_dxt5(bits, 8, 8)
        self.assertEqual(small[0:4], bytes((255, 0, 0, 255)))
        r, g, b, a = small[(16 * 32 + 31) * 4:(16 * 32 + 32) * 4]
        self.assertTrue(r < 8 and b > 247 and abs(a - 128) <= 1, (r, g, b, a))

    def test_edit_info(self):
        _, compiled = self.compile(16, 16)
        res, _ = blocks(compiled)
        red2 = kv3.decode(res.block("RED2").data).root
        deps = red2["m_AdditionalInputDependencies"]
        self.assertEqual([d["m_RelativeFilename"] for d in deps], ["panorama/images/custom_game/t.png", "panorama/images/custom_game/t.txt"])
        self.assertEqual({d["m_SearchPath"] for d in deps}, {"csgo_addons/my_addon"})
        self.assertEqual([s["m_String"] for s in red2["m_SpecialDependencies"]][0], "Texture Compiler Version")

    def test_names_and_limits(self):
        self.assertEqual(texture.compiled_name("panorama/images/custom_game/logo.png"), "panorama/images/custom_game/logo_png.vtex_c")
        self.assertEqual(texture.resource_name("panorama/images/custom_game/logo.png"), "s2r://panorama/images/custom_game/logo_png.vtex")
        big = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 4096, 8, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes((4096 * 4 + 1) * 8))) + chunk(b"IEND", b"")
        with self.assertRaisesRegex(texture.TextureError, "too large"):
            texture.compile_texture(big, "panorama/images/custom_game/big.png", "a")


class AddonTests(unittest.TestCase):
    def addon(self, css, files):
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d)
        os.makedirs(os.path.join(d, "panorama/layout/custom_game"))
        os.makedirs(os.path.join(d, "panorama/styles/custom_game"))
        with open(os.path.join(d, "panorama/layout/custom_game/a.xml"), "w") as f:
            f.write('<root><styles><include src="s2r://panorama/styles/custom_game/a.vcss_c" /></styles><Panel class="x" /></root>')
        with open(os.path.join(d, "panorama/styles/custom_game/a.css"), "w") as f:
            f.write(css)
        for rel, data in files.items():
            os.makedirs(os.path.dirname(os.path.join(d, rel)), exist_ok=True)
            with open(os.path.join(d, rel), "wb") as f:
                f.write(data)
        return d

    def test_images_are_built(self):
        png = texture.write_png(8, 8, picture(8, 8))
        css = '.x { background-image: url("s2r://panorama/images/custom_game/logo_png.vtex"); }\n'
        css += '.y { background-image: url("file://{resources}/videos/linemap.webm"); }\n'
        d = self.addon(css, {"panorama/images/custom_game/logo.png": png})
        out = compiler.compile_addon(d, "a", log=lambda *_: None)
        self.assertEqual(texture.decode_texture(out["panorama/images/custom_game/logo_png.vtex_c"])[:2], (8, 8))
        # The stylesheet names the picture as a resource; a game video passes through.
        style = Resource.parse(out["panorama/styles/custom_game/a.vcss_c"])
        refs = [w.value for w in kv3.decode(style.block("RED2").data).root["m_WeakReferenceList"]]
        self.assertEqual(refs, ["panorama/images/custom_game/logo_png.vtex"])

    def test_what_the_game_does_not_show_is_refused(self):
        # Both were tried in game and do not render: say so at build time.
        d = self.addon('.z { background-image: url("https://example.com/banner.png"); }\n', {})
        with self.assertRaisesRegex(Exception, "web addresses are not loaded"):
            compiler.compile_addon(d, "a", log=lambda *_: None)
        d = self.addon(".x { width: 1px; }\n", {"panorama/videos/custom_game/intro.webm": b"\x1aE\xdf\xa3fake"})
        with self.assertRaisesRegex(compiler.CompileError, "videos cannot be shipped"):
            compiler.compile_addon(d, "a", log=lambda *_: None)

    def test_a_missing_picture_is_an_error(self):
        d = self.addon('.x { background-image: url("s2r://panorama/images/custom_game/nope_png.vtex"); }\n', {})
        with self.assertRaisesRegex(compiler.CompileError, "nope_png.vtex.*not in the addon"):
            compiler.compile_addon(d, "a", log=lambda *_: None)

    def test_other_image_formats_are_refused(self):
        d = self.addon(".x { width: 1px; }\n", {"panorama/images/custom_game/photo.jpg": b"\xff\xd8\xff"})
        with self.assertRaisesRegex(compiler.CompileError, "only PNG"):
            compiler.compile_addon(d, "a", log=lambda *_: None)


class ValveSampleTests(unittest.TestCase):
    """Against Valve's own one-mip BGRA texture (not in the repo)."""

    SAMPLE = ("panorama", "images", "backgrounds", "single-finger-print_psd.vtex_c")

    def test_same_header_as_valve(self):
        need_samples(*self.SAMPLE)
        with open(sample_path(*self.SAMPLE), "rb") as f:
            valve = f.read()
        width, height, rgba = texture.decode_texture(valve)
        res, _ = blocks(valve)
        theirs = res.block("DATA").data
        ours, _ = texture.texture_data(width, height, rgba)
        self.assertEqual(len(ours), len(theirs))
        self.assertEqual(ours[:4], theirs[:4])
        self.assertEqual(ours[20:64], theirs[20:64])
        self.assertEqual(ours[1088:1100], theirs[1088:1100])
        for a, b in zip(struct.unpack_from("<4f", ours, 4), struct.unpack_from("<4f", theirs, 4)):
            self.assertAlmostEqual(a, b, places=3)


if __name__ == "__main__":
    unittest.main()
