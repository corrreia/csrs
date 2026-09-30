"""Style compiler: synthetic checks and comparison with Valve's vcss_c files."""

import os
import unittest
import zlib

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import PROPHUNT_CSS, need_samples, read, sample_files, sample_path
from panorama import compiler, kv3, lz4, style
from panorama.resource import Block, PanoramaData, Resource

CSS = """/* header comment */

.a .b,
.c
{
\twidth: 100%;
\tbackground-color: rgba( 0, 0, 0, 0.88 );
\tbackground-image: url( "s2r://panorama/images/x_png.vtex" );
}
.d:hover { color: #fff; font-family: 'Arial Unicode MS'; }
@keyframes 'Spin'
{
\tfrom { opacity: 0; }
\tto { opacity: 1; }
}
"""


def chunks(c):
    m = c.source_map + [(len(c.text), 0, 0)]
    return [(c.text[m[i][0]:m[i + 1][0]].decode(), m[i][1], m[i][2]) for i in range(len(m) - 1)]


class StyleSyntheticTest(unittest.TestCase):
    def test_minify_and_map(self):
        c = style.compile_style(CSS)
        self.assertEqual(
            c.text.decode(),
            '.a .b,.c{width: 100%;background-color: rgba( 0, 0, 0, 0.88 );'
            'background-image: url("s2r://panorama/images/x_png.vtex");}'
            ".d:hover{color: #fff;font-family: 'Arial Unicode MS';}"
            "@keyframes 'Spin'{from{opacity: 0;}to{opacity: 1;}}")
        ch = chunks(c)
        self.assertEqual(ch[:6], [(".a .b,.c{", 3, 1), ("width:", 6, 2), (" ", 6, 8), ("100%", 6, 9), (";", 6, 2),
                                  ("background-color:", 7, 2)])
        self.assertIn(("rgba", 7, 20), ch)
        self.assertIn(("(", 7, 24), ch)
        self.assertIn(("0,", 7, 26), ch)
        self.assertIn(("url(", 8, 20), ch)
        self.assertIn(('"s2r://panorama/images/x_png.vtex"', 8, 25), ch)
        i = ch.index(("url(", 8, 20))
        self.assertEqual(ch[i + 2], (")", 8, 20))  # url's ")" maps back to "url("
        self.assertIn(("}", 3, 1), ch)
        self.assertIn(("@keyframes 'Spin'{", 11, 1), ch)
        self.assertEqual(ch[-1], ("}", 11, 1))
        self.assertEqual(c.references, ["panorama/images/x_png.vtex"])
        srma = c.srma()
        self.assertTrue(all(type(v) is kv3.Int32 for e in srma["DBITSLC"] for v in e))

    def test_reconstruct_round_trip(self):
        c = style.compile_style(CSS)
        again = style.compile_style(style.reconstruct_source(c.text, c.source_map))
        self.assertEqual((again.text, again.source_map), (c.text, c.source_map))

    def test_errors(self):
        bad = {
            ".a { color: red; ": "missing '}'",
            ".a { color red; }": "expected ':'",
            ".a { background-image: url(x.png); }": "quoted path",
            ".a { background-image: url(\"file://{images}/x.png\"); }": "s2r://",
            "@media screen { }": "unsupported at-rule",
            ".a { width: calc( 1px ; }": "unclosed '('",
            "} .a {}": "unexpected '}'",
            ".a { color: /* c */ red; }": "comments inside values",
        }
        for src, msg in bad.items():
            with self.assertRaises(style.StyleError, msg=src) as cm:
                style.compile_style(src, "t.css")
            self.assertIn(msg, str(cm.exception), src)


class StyleSampleTest(unittest.TestCase):
    def test_all_samples(self):
        """For every Valve stylesheet: a source built from its map compiles back to the
        same minified text, the same source map (SrMa buffers identical) and the same
        weak references."""
        for f in sample_files("*.vcss_c"):
            res = Resource.parse(read(f))
            text = PanoramaData.parse(res.block("DATA").data).data
            srma = kv3.decode(res.block("SrMa").data).root
            smap = [tuple(int(v) for v in e) for e in srma["DBITSLC"]]
            c = style.compile_style(style.reconstruct_source(text, smap), os.path.basename(f))
            self.assertEqual(c.text, text, f)
            self.assertEqual(c.source_map, smap, f)
            self.assertEqual(kv3.encode_buffers(c.srma())[:2], kv3.raw_buffers(res.block("SrMa").data), f)
            weak = [w.value for w in kv3.decode(res.block("RED2").data).root["m_WeakReferenceList"]]
            self.assertEqual(sorted(set(c.references)), weak, f)

    def test_prophunt_file_identical(self):
        """prophunt_info.vcss_c rebuilt by our compiler equals the Workshop Tools'
        file byte for byte, given the CRC of the (unavailable) original source."""
        need_samples(*PROPHUNT_CSS)
        raw = read(sample_path(*PROPHUNT_CSS))
        res = Resource.parse(raw)
        data = PanoramaData.parse(res.block("DATA").data)
        srma = kv3.decode(res.block("SrMa").data).root
        smap = [tuple(int(v) for v in e) for e in srma["DBITSLC"]]
        c = style.compile_style(style.reconstruct_source(data.data, smap))

        # the DATA CRC is crc32(source) ^ crc32(minified text); RED2 has crc32(source)
        src_crc = data.source_crc()
        red2 = kv3.decode(res.block("RED2").data).root
        self.assertEqual(red2["m_InputDependencies"][0]["m_nFileCRC"], src_crc)

        edit = compiler.red2("panorama/styles/custom_game/prophunt_info.css", src_crc, ".vcss",
                             compiler.STYLE_SPECIALS, c.references, "csgo_addons/prophunt")
        self.assertTrue(kv3.strict_equal(kv3.decode(kv3.encode(edit)).root, red2))
        if not lz4.have_hc():
            self.skipTest("byte comparison needs liblz4 (LZ4 HC like Valve)")
        ours = Resource(3, [
            Block("RED2", kv3.encode(edit)),
            Block("DATA", PanoramaData(src_crc ^ zlib.crc32(c.text), [], c.text).serialize()),
            Block("SrMa", kv3.encode(c.srma())),
        ]).serialize()
        self.assertEqual(ours, raw)

    def test_compile_style_resource(self):
        blob, refs = compiler.compile_style(CSS.encode(), "panorama/styles/custom_game/t.css", "csrs_ui")
        res = Resource.parse(blob)
        self.assertEqual([b.kind for b in res.blocks], ["RED2", "DATA", "SrMa"])
        self.assertEqual(res.version, 3)
        d = PanoramaData.parse(res.block("DATA").data)
        self.assertEqual(d.source_crc(), zlib.crc32(CSS.encode()))
        red2 = kv3.decode(res.block("RED2").data).root
        self.assertEqual([w.value for w in red2["m_WeakReferenceList"]], ["panorama/images/x_png.vtex"])
        self.assertEqual(red2["m_InputDependencies"][0]["m_nFileCRC"], zlib.crc32(CSS.encode()))


if __name__ == "__main__":
    unittest.main()
