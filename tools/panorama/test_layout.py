"""Layout compiler: synthetic checks and comparison with Valve's LaCo trees."""

import unittest
import zlib

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import PROPHUNT_XML, need_samples, read, sample_path
from panorama import compiler, kv3, layout, lz4
from panorama.resource import PanoramaData, Resource


def laco(path):
    return kv3.decode(Resource.parse(read(path)).block("LaCo").data).root


def strip_positions(n):
    if isinstance(n, dict):
        return {k: strip_positions(v) for k, v in n.items() if k != "sourceLineColumn"}
    if isinstance(n, list):
        return [strip_positions(x) for x in n]
    return n


def positioned(n, out=None):
    """(position, node) for every node with a position, in document order."""
    out = [] if out is None else out
    if isinstance(n, dict):
        if n.get("sourceLineColumn"):
            out.append(([int(x) for x in n["sourceLineColumn"]], n))
        for v in n.values():
            positioned(v, out)
    elif isinstance(n, list):
        for x in n:
            positioned(x, out)
    return out


SIMPLE = """<!-- comment -->
<root>
\t<styles>
\t\t<include src="s2r://panorama/styles/custom_game/x.vcss_c" />
\t</styles>
\t<Panel class="a" hittest="false">
\t\t<Label id="l" text="&#x2715; &amp; &lt;b&gt; it's" /><Image src="s2r://panorama/images/icons/ui/timer.vsvg" />
\t\t<Button><Label text="" /></Button>
\t\t<Panel />
\t</Panel>
</root>
"""


class LayoutSyntheticTest(unittest.TestCase):
    def test_shape_and_positions(self):
        c = layout.compile_layout(SIMPLE)
        root = c.ast["m_AST"]["m_pRoot"]
        self.assertEqual(root["eType"], "ROOT")
        self.assertEqual(root["sourceLineColumn"], [])
        styles, panel = root["vecChildren"]
        self.assertEqual(styles["sourceLineColumn"], [3, 3])  # one tab + "<" -> name at column 3
        inc = styles["child"]  # one sub-node -> "child"
        self.assertEqual(inc["eType"], "INCLUDE")
        self.assertEqual(inc["sourceLineColumn"], [4, 4])
        self.assertEqual(inc["child"], {"eType": "REFERENCE_COMPILED", "name": "panorama/styles/custom_game/x.vcss_c"})
        subs = panel["vecChildren"]
        self.assertEqual([s["eType"] for s in subs], ["PANEL_ATTRIBUTE"] * 2 + ["PANEL"] * 4)
        label, image, button, empty = subs[2:]
        self.assertEqual(label["sourceLineColumn"], [7, 4])
        # a sibling on the same line sits exactly one tag length further
        tag = '<Label id="l" text="&#x2715; &amp; &lt;b&gt; it\'s" />'
        self.assertEqual(image["sourceLineColumn"], [7, 4 + len(tag)])
        self.assertEqual(label["vecChildren"][1]["child"]["name"], "\u2715 & <b> it's")
        self.assertEqual(image["child"]["child"]["eType"], "REFERENCE_COMPILED")
        self.assertEqual(button["child"]["child"]["child"], {"eType": "PANEL_ATTRIBUTE_VALUE"})  # empty value
        self.assertEqual(list(empty), ["eType", "name", "sourceLineColumn"])
        for p in (root, styles, inc, panel, label):
            self.assertTrue(all(type(x) is kv3.Int32 for x in p["sourceLineColumn"]))
        self.assertEqual(sorted(c.references), ["panorama/images/icons/ui/timer.vsvg",
                                                "panorama/styles/custom_game/x.vcss_c"])

    def test_key_order(self):
        c = layout.compile_layout(SIMPLE)
        panel = c.ast["m_AST"]["m_pRoot"]["vecChildren"][1]
        self.assertEqual(list(panel), ["eType", "name", "vecChildren", "sourceLineColumn"])
        self.assertEqual(list(panel["vecChildren"][0]), ["eType", "name", "child"])

    def test_errors(self):
        bad = {
            '<root><Frame /></root>': "unknown panel type",
            '<root><Panel foo="1" /></root>': "unknown attribute foo",
            '<root><Label>hi</Label></root>': "text content",
            '<root><Image src="file://{images}/a.svg" /></root>': "file://",
            '<root><styles><include /></styles></root>': "needs src",
            '<root><styles><include src="panorama/x.vcss_c" /></styles></root>': "s2r://",
            '<root><Panel></Label></root>': "expected </Panel>",
            '<root><Panel id="a" id="b" /></root>': "duplicate attribute",
            '<root><Panel class="a & b" /></root>': "bare '&'",
            '<root><Panel class="a\nb" /></root>': "line break",
            '<root><scripts /></root>': "not supported",
            '<Panel />': "must be <root>",
        }
        for src, msg in bad.items():
            with self.assertRaises(layout.LayoutError, msg=src) as cm:
                layout.compile_layout(src, "t.xml")
            self.assertIn(msg, str(cm.exception), src)
            self.assertTrue(str(cm.exception).startswith("t.xml:"), str(cm.exception))

    def test_print_round_trip(self):
        c = layout.compile_layout(SIMPLE)
        again = layout.compile_layout(layout.print_xml(c.ast))
        self.assertTrue(kv3.strict_equal(strip_positions(again.ast), strip_positions(c.ast)))


class LayoutSampleTest(unittest.TestCase):
    def test_customhuds_identical(self):
        """Valve's stock customhuds layout, reprinted at its recorded positions, compiles to the same tree."""
        need_samples("panorama", "layout", "hud", "customhuds.vxml_c")
        path = sample_path("panorama", "layout", "hud", "customhuds.vxml_c")
        valve = laco(path)
        text, misplaced = layout.print_xml_positioned(valve)
        self.assertEqual(misplaced, 0)
        old = set(layout.PANEL_TYPES)
        layout.PANEL_TYPES.add("CSGOCustomHud")
        try:
            ours = layout.compile_layout(text).ast
        finally:
            layout.PANEL_TYPES.clear()
            layout.PANEL_TYPES.update(old)
        self.assertTrue(kv3.strict_equal(ours, valve))
        if lz4.have_hc():
            self.assertEqual(kv3.encode(ours), Resource.parse(read(path)).block("LaCo").data)

    def test_prophunt(self):
        """The Workshop Tools' prophunt_info.vxml_c: same tree; positions explained."""
        need_samples(*PROPHUNT_XML)
        path = sample_path(*PROPHUNT_XML)
        res = Resource.parse(read(path))
        valve = kv3.decode(res.block("LaCo").data).root
        text, _ = layout.print_xml_positioned(valve)
        ours = layout.compile_layout(text, "prophunt_info.xml")

        # 1. identical tree (types, keys, order, values) once positions are ignored
        self.assertTrue(kv3.strict_equal(strip_positions(ours.ast), strip_positions(valve)))

        # 2. positions: equal, except elements that follow, on the same line, an
        # <Image> of the addon's own images. Those were written in the source as
        # file://{images}/.../x.svg (compiled to panorama/images/.../x.vsvg); that
        # form is 8 characters shorter than our s2r:// reprint, so each such
        # image shifts the rest of its line by 8 columns.
        addon_images = {n for n, _, _, _ in PanoramaData.parse(res.block("DATA").data).images}
        a, b = positioned(valve), positioned(ours.ast)
        self.assertEqual(len(a), len(b))
        shifted = 0
        for (pa, na), (pb, _) in zip(a, b):
            before = [n for p, n in a if p[0] == pa[0] and p[1] < pa[1] and n.get("name") == "Image"
                      and any(c.get("name") == "src" and c["child"].get("name") in addon_images
                              for c in n.get("vecChildren", []))]
            self.assertEqual(pb[0], pa[0])
            self.assertEqual(pb[1] - pa[1], 8 * len(before), (pa, pb))
            shifted += bool(before)
        self.assertEqual(shifted, 48)
        self.assertEqual(len(a), 836)

        # 3. RED2 from our compiler, given Valve's source CRC, is Valve's RED2
        valve_red2 = kv3.decode(res.block("RED2").data).root
        crc = PanoramaData.parse(res.block("DATA").data).source_crc()
        red2 = compiler.red2("panorama/layout/custom_game/prophunt_info.xml", crc, ".vxml",
                             compiler.LAYOUT_SPECIALS, ours.references, "csgo_addons/prophunt")
        self.assertTrue(kv3.strict_equal(kv3.decode(kv3.encode(red2)).root, valve_red2))
        if lz4.have_hc():
            self.assertEqual(kv3.encode(red2), res.block("RED2").data)

        # 4. DATA: CRC of the source, no data. Valve's also lists the 4 addon
        # images (we do not compile images, so ours never has any).
        data = PanoramaData.parse(res.block("DATA").data)
        self.assertEqual(data.data, b"")
        self.assertEqual(data.crc, crc)
        self.assertEqual(len(data.images), 4)

    def test_compile_layout_resource(self):
        need_samples(*PROPHUNT_XML)
        valve = Resource.parse(read(sample_path(*PROPHUNT_XML)))
        src = SIMPLE.encode()
        blob, _ = compiler.compile_layout(src, "panorama/layout/custom_game/t.xml", "csrs_ui")
        ours = Resource.parse(blob)
        self.assertEqual(ours.header_version, valve.header_version)
        self.assertEqual(ours.version, valve.version)
        self.assertEqual([b.kind for b in ours.blocks], [b.kind for b in valve.blocks])
        self.assertEqual(PanoramaData.parse(ours.block("DATA").data).crc, zlib.crc32(src))


if __name__ == "__main__":
    unittest.main()
