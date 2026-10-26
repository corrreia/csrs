"""The real csrs addon (addon/panorama) compiles, decodes cleanly and matches the
structure of the Workshop Tools' prophunt template."""

import os
import re
import unittest
import zlib

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import PROPHUNT_CSS, PROPHUNT_XML, REPO, read, sample_path
from panorama import build_addon, compiler, kv3, layout, vpk
from panorama.resource import PanoramaData, Resource

ADDON = os.path.join(REPO, "addon")
EXPECTED = [
    "panorama/layout/custom_game/csrs_ui.vxml_c",
    "panorama/styles/custom_game/csrs_ui.vcss_c",
    "panorama/styles/custom_game/csrs_ui_gen.vcss_c",
]


def shape(res):
    """Structure that must match the template: versions, blocks, RED2 layout."""
    red2 = kv3.decode(res.block("RED2").data).root
    return {
        "header_version": res.header_version,
        "version": res.version,
        "blocks": [b.kind for b in res.blocks],
        "kv3": [kv3.decode(b.data).header["version"] for b in res.blocks if b.kind != "DATA"],
        "red2_keys": list(red2),
        "input_keys": [list(d) for d in red2["m_InputDependencies"]],
        "search_paths": {d["m_SearchPath"].split("/")[0] for d in red2["m_InputDependencies"]},
        "specials": [(s["m_String"], s["m_CompilerIdentifier"], int(s["m_nFingerprint"]))
                     for s in red2["m_SpecialDependencies"]],
        "arguments": red2["m_ArgumentDependencies"],
        "weak_all_resource_name": all(w.flag == 2 for w in red2["m_WeakReferenceList"]),
        "child_resources": red2["m_ChildResourceList"],
        "user_data": red2["m_SearchableUserData"],
    }


class AddonTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not os.path.isdir(os.path.join(ADDON, "panorama")):
            raise unittest.SkipTest("addon/panorama not found")
        cls.files = compiler.compile_addon(ADDON, "csrs_ui", log=lambda *a: None)

    def test_outputs(self):
        self.assertTrue(set(EXPECTED) <= set(self.files), sorted(self.files))
        # Layouts, stylesheets and the addon's own pictures (compiled).
        for path in self.files:
            self.assertTrue(path.endswith((".vxml_c", ".vcss_c", "_png.vtex_c")), path)

    def test_pictures_keep_their_pixels(self):
        from panorama import texture
        pictures = [p for p in self.files if p.endswith("_png.vtex_c")]
        for path in pictures:
            src = read(os.path.join(ADDON, path[:-len("_png.vtex_c")] + ".png"))
            self.assertEqual(texture.decode_texture(self.files[path]), texture.read_png(src), path)
            # The generated stylesheet has a class for it.
            name = os.path.basename(path)[:-len("_png.vtex_c")]
            gen = read(os.path.join(ADDON, "panorama/styles/custom_game/csrs_ui_gen.css")).decode()
            self.assertIn(".ic-c-%s { background-image: url(\"s2r://%s\"); }" % (name, path[:-2]), gen)

    def test_decodes_cleanly(self):
        for path, blob in self.files.items():
            if not path.endswith((".vxml_c", ".vcss_c")):
                continue
            res = Resource.parse(blob)
            self.assertEqual(res.serialize(), blob)
            for b in res.blocks:
                if b.kind != "DATA":
                    doc = kv3.decode(b.data)
                    self.assertTrue(kv3.strict_equal(kv3.decode(kv3.encode(doc)).root, doc.root))
            data = PanoramaData.parse(res.block("DATA").data)
            src = read(os.path.join(ADDON, path.replace(".vxml_c", ".xml").replace(".vcss_c", ".css")))
            self.assertEqual(data.source_crc(), zlib.crc32(src))
            self.assertEqual(data.images, [])

    def test_layout_content(self):
        res = Resource.parse(self.files[EXPECTED[0]])
        ast = kv3.decode(res.block("LaCo").data).root
        xml = layout.print_xml(ast)
        self.assertIn('<include src="s2r://panorama/styles/custom_game/csrs_ui.vcss_c" />', xml)
        self.assertIn("\u2715", xml)  # &#x2715; decoded
        src = read(os.path.join(ADDON, "panorama/layout/custom_game/csrs_ui.xml")).decode()
        # every element of the source is in the tree, in order
        tags = re.findall(r"<([A-Za-z]+)[\s/>]", re.sub(r"<!--.*?-->", "", src, flags=re.S))
        printed = re.findall(r"<([A-Za-z]+)[\s/>]", xml)
        self.assertEqual(tags, printed)
        red2 = kv3.decode(res.block("RED2").data).root
        self.assertEqual([w.value for w in red2["m_WeakReferenceList"]], [
            "panorama/styles/custom_game/csrs_brand.vcss_c", "panorama/styles/custom_game/csrs_ui.vcss_c",
            "panorama/styles/custom_game/csrs_ui_gen.vcss_c"])

    def test_style_content(self):
        res = Resource.parse(self.files[EXPECTED[2]])
        text = PanoramaData.parse(res.block("DATA").data).data.decode()
        self.assertIn('.ic-w-ak47{background-image: url("s2r://panorama/images/econ/weapons/base_weapons/'
                      'weapon_ak47_png.vtex");}', text)
        red2 = kv3.decode(res.block("RED2").data).root
        weak = [w.value for w in red2["m_WeakReferenceList"]]
        self.assertEqual(weak, sorted(weak))
        self.assertIn("panorama/images/econ/weapons/base_weapons/weapon_ak47_png.vtex", weak)

    def test_matches_template(self):
        for ours, template in ((EXPECTED[0], PROPHUNT_XML), (EXPECTED[1], PROPHUNT_CSS), (EXPECTED[2], PROPHUNT_CSS)):
            testutil.need_samples(*template)
            a = shape(Resource.parse(self.files[ours]))
            b = shape(Resource.parse(read(sample_path(*template))))
            self.assertEqual(a, b, ours)

    def test_vpk(self):
        packed = dict(self.files)
        packed["addoninfo.txt"] = build_addon.ADDONINFO
        v = vpk.Vpk(vpk.build(packed))
        self.assertEqual(v.verify(), [])
        for path, blob in self.files.items():
            self.assertEqual(v.read(path), blob)


if __name__ == "__main__":
    unittest.main()
