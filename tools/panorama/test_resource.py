"""Resource container and Panorama DATA block against Valve's files."""

import os
import unittest
import zlib

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import PROPHUNT_CSS, PROPHUNT_XML, need_samples, read, sample_files, sample_path
from panorama import kv3
from panorama.resource import Block, PanoramaData, Resource, ResourceError


class ResourceTest(unittest.TestCase):
    def test_synthetic(self):
        res = Resource(3, [Block("RED2", b"abc"), Block("DATA", b"x" * 17), Block("LaCo", b"")])
        raw = res.serialize()
        again = Resource.parse(raw)
        self.assertEqual([(b.kind, b.data) for b in again.blocks], [(b.kind, b.data) for b in res.blocks])
        self.assertEqual(again.serialize(), raw)
        # blocks start on 16-byte boundaries, padding is zeros
        self.assertEqual(raw[16 + 36:64], b"\0" * 12)
        with self.assertRaises(ResourceError):
            Resource.parse(raw[:-1])

    def test_samples_byte_identical(self):
        """parse -> serialize gives Valve's file back byte for byte (header, table, padding)."""
        for f in sample_files("*_c"):
            raw = read(f)
            res = Resource.parse(raw)
            self.assertEqual(res.header_version, 12)
            self.assertEqual(res.serialize(), raw, f)
            if f.endswith((".vxml_c", ".vcss_c")):
                self.assertEqual(res.version, 3)
                d = res.block("DATA").data
                self.assertEqual(PanoramaData.parse(d).serialize(), d, f)

    def test_data_crc_rule(self):
        """DATA CRC == crc32(source) ^ crc32(data); RED2 records crc32(source)."""
        for parts in (PROPHUNT_XML, PROPHUNT_CSS):
            need_samples(*parts)
            res = Resource.parse(read(sample_path(*parts)))
            data = PanoramaData.parse(res.block("DATA").data)
            red2 = kv3.decode(res.block("RED2").data).root
            src = [d for d in red2["m_InputDependencies"] if d["m_bFileExists"]]
            self.assertEqual(len(src), 1)
            self.assertEqual(data.source_crc(), src[0]["m_nFileCRC"], parts[-1])
        # stock layouts without preprocessing: the CRC is the plain source CRC (empty data)
        vxml = sample_path("panorama", "layout", "hud", "customhuds.vxml_c")
        if os.path.exists(vxml):
            res = Resource.parse(read(vxml))
            data = PanoramaData.parse(res.block("DATA").data)
            red2 = kv3.decode(res.block("RED2").data).root
            crcs = {d["m_RelativeFilename"]: d["m_nFileCRC"] for d in red2["m_InputDependencies"]}
            self.assertEqual(data.crc, crcs["panorama/layout/hud/customhuds.xml"])
            self.assertEqual(zlib.crc32(b""), 0)


if __name__ == "__main__":
    unittest.main()
