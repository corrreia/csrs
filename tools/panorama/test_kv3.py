"""KV3 and LZ4: synthetic round trips, and byte comparisons with Valve's blocks."""

import os
import random
import unittest

import testutil  # noqa: F401  (puts tools/ on sys.path)
from testutil import read, sample_files
from panorama import kv3, lz4
from panorama.resource import Resource

KV3_MAGICS = (b"\x05\x33\x56\x4b", b"\x04\x33\x56\x4b", b"\x03\x33\x56\x4b")


def sample_blocks():
    for f in sample_files("*_c"):
        res = Resource.parse(read(f))
        for b in res.blocks:
            if b.data[:4] in KV3_MAGICS:
                yield os.path.basename(f), b


class LZ4Test(unittest.TestCase):
    def test_round_trip(self):
        rnd = random.Random(1)
        cases = [b"", b"a", b"abc" * 3, bytes(1000), b"hello world " * 300,
                 bytes(rnd.getrandbits(8) for _ in range(5000)),
                 bytes(rnd.choice(b"abcd") for _ in range(70000))]  # > 64 KiB: 32-bit table path
        for data in cases:
            self.assertEqual(lz4.decompress(lz4.compress(data), len(data)), data)

    def test_matches_liblz4(self):
        """The pure-Python compressor is LZ4_compress_default, byte for byte."""
        lib = lz4._load_liblz4()
        if lib is None:
            self.skipTest("liblz4 not installed")
        import ctypes
        rnd = random.Random(2)
        cases = [b"x" * 20, b"hello world " * 300, bytes(rnd.choice(b"ab ") for _ in range(9000)),
                 bytes(rnd.choice(b"abcdefgh") for _ in range(80000))]
        for data in cases:
            out = ctypes.create_string_buffer(len(data) * 2 + 64)
            n = lib.LZ4_compress_default(data, out, len(data), len(out))
            self.assertEqual(lz4.compress(data), out.raw[:n])

    def test_bad_input(self):
        with self.assertRaises(lz4.LZ4Error):
            lz4.decompress(b"\x10a\x05\x00", 10)  # offset 5 before any output


class KV3SyntheticTest(unittest.TestCase):
    def tree(self):
        return {
            "null": None, "t": True, "f": False,
            "i64": kv3.Int64(-5), "zero": kv3.Int64(0), "one": kv3.Int64(1), "u64": kv3.UInt64(2 ** 63),
            "i32": kv3.Int32(-7), "u32": kv3.UInt32(0xDEADBEEF), "i16": kv3.Int16(-3), "u16": kv3.UInt16(9),
            "f32": kv3.Float(1.5), "f64": kv3.Double(2.25), "d0": kv3.Double(0.0), "d1": kv3.Double(1.0),
            "s": "text", "empty": "", "uni": "✕ ok",
            "flagged": kv3.Flagged("panorama/x.vsvg", 2),
            "list_empty": [], "list_mixed": ["a", kv3.Int64(3), None],
            "ints": [kv3.Int32(1), kv3.Int32(0), kv3.Int32(-4)],
            "objs": [{"a": "b"}, {"a": "c"}],
            "strs": [kv3.Flagged("x", 2), kv3.Flagged("y", 2)],
            "big": [kv3.Int32(i) for i in range(300)],
            "bigstr": ["s%d" % i for i in range(300)],
            "nested": {"deeper": {"k": [[kv3.Int32(1), kv3.Int32(2)], [kv3.Int32(3), kv3.Int32(4)]]}},
        }

    def test_round_trip_types(self):
        root = self.tree()
        for comp in (kv3.COMPRESSION_NONE, kv3.COMPRESSION_LZ4):
            doc = kv3.decode(kv3.encode(root, compression=comp))
            self.assertEqual(doc.version, 5)
            self.assertEqual(doc.compression, comp)
            # 0 and 1 are stored as INT64_ZERO / INT64_ONE outside typed arrays,
            # exactly like Valve's writer, so those come back as Int64.
            self.assertTrue(kv3.strict_equal(doc.root, root), doc.root)

    def test_zero_one_become_int64(self):
        doc = kv3.decode(kv3.encode({"a": kv3.UInt32(0), "b": kv3.Int32(1), "c": kv3.UInt32(7)}))
        self.assertIs(type(doc.root["a"]), kv3.Int64)
        self.assertIs(type(doc.root["b"]), kv3.Int64)
        self.assertIs(type(doc.root["c"]), kv3.UInt32)

    def test_strict_equal_sees_types(self):
        self.assertFalse(kv3.strict_equal(kv3.Int32(5), kv3.UInt32(5)))
        self.assertFalse(kv3.strict_equal(kv3.Flagged("a", 1), kv3.Flagged("a", 2)))
        self.assertFalse(kv3.strict_equal({"a": 1, "b": 2}, {"b": 2, "a": 1}))


class KV3SampleTest(unittest.TestCase):
    """Every KV3 block in Valve's files (RED2, LaCo, SrMa)."""

    def test_decode_encode_decode(self):
        n = 0
        for name, b in sample_blocks():
            doc = kv3.decode(b.data)
            again = kv3.decode(kv3.encode(doc))
            self.assertTrue(kv3.strict_equal(doc.root, again.root), "%s %s" % (name, b.kind))
            n += 1
        self.assertGreater(n, 0)

    def test_uncompressed_buffers_identical(self):
        """Our writer lays out strings, lanes, types and header counts exactly like Valve's."""
        for name, b in sample_blocks():
            doc = kv3.decode(b.data)
            buf1, buf2, _, counts = kv3.encode_buffers(doc.root)
            self.assertEqual((buf1, buf2), kv3.raw_buffers(b.data), "%s %s" % (name, b.kind))
            ours = kv3.encode(doc, compression=kv3.COMPRESSION_NONE)
            # header fields except compression method, frame size and compressed sizes
            skip = {"compression", "frame_size", "compressed_total", "buffer1_compressed", "buffer2_compressed"}
            h1 = {k: v for k, v in doc.header.items() if k not in skip}
            h2 = {k: v for k, v in kv3.decode(ours).header.items() if k not in skip}
            self.assertEqual(h1, h2, "%s %s" % (name, b.kind))

    def test_blocks_byte_identical_with_lz4hc(self):
        """With LZ4 HC 12 (system liblz4) re-encoded blocks equal Valve's bytes."""
        if not lz4.have_hc():
            self.skipTest("liblz4 not installed")
        old = kv3.LZ4_MODE
        kv3.LZ4_MODE = "hc"
        try:
            for name, b in sample_blocks():
                self.assertEqual(kv3.encode(kv3.decode(b.data)), b.data, "%s %s" % (name, b.kind))
        finally:
            kv3.LZ4_MODE = old

    def test_valve_lz4_is_hc12(self):
        if not lz4.have_hc():
            self.skipTest("liblz4 not installed")
        for name, b in sample_blocks():
            doc = kv3.decode(b.data)
            if doc.compression != kv3.COMPRESSION_LZ4:
                continue
            h = doc.header
            b1, b2 = kv3.raw_buffers(b.data)
            z = b.data[120:120 + h["buffer1_compressed"] + h["buffer2_compressed"]]
            self.assertEqual(lz4.compress_hc(b1) + lz4.compress_hc(b2), z, name)


if __name__ == "__main__":
    unittest.main()
