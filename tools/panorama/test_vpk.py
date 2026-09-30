"""VPK writer/reader, checked against the Workshop Tools' directory file and vpkread.py."""

import hashlib
import importlib.util
import os
import struct
import tempfile
import unittest
import warnings
import zlib

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import need_samples, read, sample_path
from panorama import vpk

FILES = {
    "panorama/styles/custom_game/b.vcss_c": b"style b" * 100,
    "panorama/layout/custom_game/a.vxml_c": b"layout a",
    "panorama/styles/custom_game/a.vcss_c": b"style a",
    "addoninfo.txt": b'"AddonInfo"\r\n{\r\n}\r\n',
    "noext": b"",
}


class VpkTest(unittest.TestCase):
    def test_round_trip(self):
        blob = vpk.build(FILES)
        v = vpk.Vpk(blob)
        self.assertEqual(v.version, 2)
        self.assertEqual(v.verify(), [])
        self.assertEqual(sorted(v.entries), sorted(FILES))
        for path, data in FILES.items():
            self.assertEqual(v.read(path), data)
            crc, pre, arc, off, length = v.entries[path]
            self.assertEqual((crc, pre, arc), (zlib.crc32(data), b"", vpk.EMBEDDED))
        sig, ver, tree, data, arc_size, other, sign = struct.unpack_from("<7I", blob)
        self.assertEqual((sig, ver, other, sign), (0x55AA1234, 2, 48, 20))
        self.assertEqual(data, sum(len(d) for d in FILES.values()))
        self.assertEqual(arc_size, 28)
        self.assertEqual(len(blob), 28 + tree + data + arc_size + 48 + 20)
        # The Workshop Tools' empty signature block (single-file items 3070308285.vpk, 3161325563.vpk).
        self.assertEqual(blob[-20:].hex(), "3412aa5501000000000000000000000000000000")

    def test_order(self):
        """Tree grouped by extension in walk order; data in tree order."""
        v = vpk.Vpk(vpk.build(FILES))
        self.assertEqual(list(v.entries), [
            "addoninfo.txt",
            "noext",
            "panorama/layout/custom_game/a.vxml_c",
            "panorama/styles/custom_game/a.vcss_c",
            "panorama/styles/custom_game/b.vcss_c",
        ])
        offsets = [e[3] for e in v.entries.values()]
        self.assertEqual(offsets, sorted(offsets))

    def test_checksums_detect_corruption(self):
        blob = bytearray(vpk.build(FILES))
        blob[-60] ^= 1  # inside the data
        with self.assertRaises(vpk.VpkError):
            vpk.Vpk(bytes(blob)).verify()

    def test_large_data_is_hashed_per_mib(self):
        big = {"a/big.bin": bytes(range(256)) * 5000}  # 1.22 MiB
        v = vpk.Vpk(vpk.build(big))
        entries = v.archive_entries()
        self.assertEqual([(e[0], e[1], e[2], e[3]) for e in entries],
                         [(0, 0x8000, 0, 1 << 20), (0, 0x8000, 1 << 20, 1280000 - (1 << 20))])
        self.assertEqual(entries[0][4], hashlib.md5(big["a/big.bin"][:1 << 20]).digest())
        v.verify()

    def test_rejects(self):
        for bad in ({"A/x.txt": b""}, {"../x": b""}):
            with self.assertRaises(vpk.VpkError):
                vpk.build(bad)

    def test_vpkread_reads_ours(self):
        """The independent reader in the samples folder (vpkread.py) reads our VPK."""
        need_samples("vpkread.py")
        spec = importlib.util.spec_from_file_location("vpkread", sample_path("vpkread.py"))
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        with tempfile.TemporaryDirectory() as tmp:
            p = os.path.join(tmp, "123.vpk")
            with open(p, "wb") as f:
                f.write(vpk.build(FILES))
            with warnings.catch_warnings():
                warnings.simplefilter("ignore", ResourceWarning)  # vpkread leaves files open
                ents, data_off = mod.read_dir(p)
                # vpkread spells "no directory" / "no extension" as " /x" and "x. "
                norm = {k.lstrip(" /").rstrip(" ").rstrip("."): k for k in ents}
                self.assertEqual(set(norm), set(FILES))
                for k, raw_key in norm.items():
                    self.assertEqual(mod.get(p, ents, data_off, raw_key), FILES[k])

    def test_workshop_reference(self):
        """Our reader verifies the Workshop Tools' own directory file (tree + MD5 sections)."""
        need_samples("workshop_ref", "3644811896_dir.vpk")
        raw = read(sample_path("workshop_ref", "3644811896_dir.vpk"))
        v = vpk.Vpk(raw)
        notes = v.verify()  # data is in 3644811896_000.vpk (not included): only the dir's MD5s are checked
        self.assertTrue(notes)
        self.assertEqual((v.version, v.other_md5_size, v.signature_size), (2, 48, 0))
        self.assertIn("panorama/layout/custom_game/prophunt_info.vxml_c", v.entries)
        self.assertEqual({e[1] for e in v.archive_entries()}, {0})  # MD5, chunk file 0
        # same extension-grouped, walk-ordered layout as ours
        order = list(v.entries)
        self.assertEqual(order, sorted(order, key=lambda p: (
            [vpk._split(q)[2] for q in order].index(vpk._split(p)[2]),)))
        offsets = [e[3] for e in v.entries.values()]
        self.assertEqual(offsets, sorted(offsets))


if __name__ == "__main__":
    unittest.main()
