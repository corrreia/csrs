"""Binary KeyValues3 (KV3) decode and encode.

A KV3 block (the RED2, LaCo and SrMa blocks of a Panorama resource) is a
header followed by LZ4 compressed buffers. Values are stored column-wise: a
string table, "lanes" of 1/2/4/8-byte values and a stream of type bytes, all
read back in depth-first order. Reference: ValveResourceFormat
`BinaryKV3.cs` (reader) and `BinaryKV3.Serialization.cs` (writer).

Version 5 layout (what current compilers write, and all we emit):

  magic "\\x05" "3VK"  (u32 0x4B563305)
  format GUID (16 bytes, "generic" for Panorama files)
  u32 compression (0 none, 1 LZ4, 2 zstd), u16 dictionary id, u16 LZ4 frame size
  u32 bytes1 count, u32 bytes4 count, u32 bytes8 count   (buffer 1)
  u32 type byte count, u16 object count, u16 array count
  u32 total uncompressed, u32 total compressed, u32 blob count, u32 blob bytes
  u32 bytes2 count (buffer 1), u32 blob compressed-size table bytes
  u32 buffer1 size, u32 buffer1 compressed size, u32 buffer2 size, u32 buffer2 compressed size
  u32 bytes1/bytes2/bytes4/bytes8 counts (buffer 2)
  u32 "value count" (see `_member_count`), u32 object count, u32 array count
  u32 "raw value count" (see `_member_count`)
  buffer 1: key/string table (NUL-terminated UTF-8) + u32 string count
  buffer 2: object member counts, then the 1/2/4/8 lanes (each aligned to
            its width), the type bytes and the 0xFFEEDD00 trailer
  (binary blob data follows when present)

Python representation of decoded values (types are preserved exactly):

  None, bool, str, bytes, list (KV3 array), dict (KV3 object, ordered)
  Int16 UInt16 Int32 UInt32 Int64 UInt64    subclasses of int
  Float (32-bit) Double (64-bit)            subclasses of float
  Flagged(value, flag)                       a value carrying a KV3 flag

Plain `int` and `float` encode as Int64 and Double.
"""

from __future__ import annotations

import struct
import uuid

from . import lz4

MAGIC_V5 = 0x4B563305
KV3_MAGIC_BASE = 0x4B563300
TRAILER = 0xFFEEDD00
LZ4_FRAME_SIZE = 16384

GUID_GENERIC = uuid.UUID("7412167c-06e9-4698-aff2-e63eb59037e7")
FORMAT_NAMES = {GUID_GENERIC: "generic"}

COMPRESSION_NONE, COMPRESSION_LZ4, COMPRESSION_ZSTD = 0, 1, 2

# Binary node types (BinaryKV3.NodeType.cs)
T_NULL = 1
T_BOOLEAN = 2
T_INT64 = 3
T_UINT64 = 4
T_DOUBLE = 5
T_STRING = 6
T_BINARY_BLOB = 7
T_ARRAY = 8
T_OBJECT = 9
T_ARRAY_TYPED = 10
T_INT32 = 11
T_UINT32 = 12
T_BOOLEAN_TRUE = 13
T_BOOLEAN_FALSE = 14
T_INT64_ZERO = 15
T_INT64_ONE = 16
T_DOUBLE_ZERO = 17
T_DOUBLE_ONE = 18
T_FLOAT = 19
T_INT16 = 20
T_UINT16 = 21
T_UNKNOWN_22 = 22
T_INT32_AS_BYTE = 23
T_ARRAY_TYPE_BYTE_LENGTH = 24
T_ARRAY_TYPE_AUXILIARY_BUFFER = 25

FLAG_NAMES = {0: "none", 1: "resource", 2: "resource_name", 3: "panorama", 4: "soundevent", 5: "subclass",
              6: "entity_name"}


class KV3Error(ValueError):
    pass


class Int16(int):
    pass


class UInt16(int):
    pass


class Int32(int):
    pass


class UInt32(int):
    pass


class Int64(int):
    pass


class UInt64(int):
    pass


class Float(float):
    """32-bit float (stored rounded to float32)."""

    def __new__(cls, value):
        return float.__new__(cls, struct.unpack("<f", struct.pack("<f", value))[0])


class Double(float):
    pass


class Flagged:
    """A value with a KV3 flag (resource, resource_name, panorama, ...)."""

    __slots__ = ("value", "flag")

    def __init__(self, value, flag: int):
        self.value = value
        self.flag = flag

    def __eq__(self, other):
        return isinstance(other, Flagged) and self.flag == other.flag and self.value == other.value

    def __repr__(self):
        return "Flagged(%r, %s)" % (self.value, FLAG_NAMES.get(self.flag, self.flag))


class KV3:
    """A decoded KV3 document: root value + format GUID + how it was stored."""

    def __init__(self, root, fmt: uuid.UUID = GUID_GENERIC, compression: int = COMPRESSION_LZ4, version: int = 5):
        self.root = root
        self.format = fmt
        self.compression = compression
        self.version = version
        self.header = {}  # raw header fields of a decoded block (for dumps and tests)
        self.size = 0  # bytes the decoded block occupied


# ---------------------------------------------------------------------------
# Decoding
# ---------------------------------------------------------------------------


class _Lanes:
    """Read cursors over the 1/2/4/8-byte value lanes of one buffer."""

    def __init__(self):
        self.b1 = memoryview(b"")
        self.b2 = memoryview(b"")
        self.b4 = memoryview(b"")
        self.b8 = memoryview(b"")
        self.p1 = self.p2 = self.p4 = self.p8 = 0

    def u8(self):
        v = self.b1[self.p1]
        self.p1 += 1
        return v

    def take1(self, n):
        v = bytes(self.b1[self.p1:self.p1 + n])
        self.p1 += n
        return v

    def s16(self, fmt="<h"):
        v = struct.unpack_from(fmt, self.b2, self.p2)[0]
        self.p2 += 2
        return v

    def s32(self, fmt="<i"):
        v = struct.unpack_from(fmt, self.b4, self.p4)[0]
        self.p4 += 4
        return v

    def s64(self, fmt="<q"):
        v = struct.unpack_from(fmt, self.b8, self.p8)[0]
        self.p8 += 8
        return v


def _align(off: int, n: int) -> int:
    return (off + n - 1) // n * n


class _Reader:
    def __init__(self, version):
        self.version = version
        self.strings = []
        self.types = b""
        self.tp = 0
        self.buf = _Lanes()
        self.aux = _Lanes()
        self.obj_lengths = b""
        self.op = 0
        self.blob_lengths = []
        self.blobs = b""
        self.bp = 0
        self.trace = None  # optional list of node type bytes, for analysis

    def read_type(self):
        t = self.types[self.tp]
        self.tp += 1
        flag = 0
        if t & 0x80:
            if self.version >= 3:
                t &= 0x3F
                flag = self.types[self.tp]
                self.tp += 1
            else:
                t &= 0x7F
                raw = self.types[self.tp]
                self.tp += 1
                raw &= ~4  # "multiline string", dropped like VRF
                flag = {0: 0, 1: 1, 2: 2, 8: 3, 16: 4, 32: 5}.get(raw)
                if flag is None:
                    raise KV3Error("unexpected legacy KV3 flag %d" % raw)
        if self.trace is not None:
            self.trace.append(t)
        return t, flag

    def value(self, t, flag):
        v = self._value(t)
        return Flagged(v, flag) if flag else v

    def _value(self, t):
        b = self.buf
        if t == T_NULL:
            return None
        if t == T_BOOLEAN_TRUE:
            return True
        if t == T_BOOLEAN_FALSE:
            return False
        if t == T_INT64_ZERO:
            return Int64(0)
        if t == T_INT64_ONE:
            return Int64(1)
        if t == T_DOUBLE_ZERO:
            return Double(0.0)
        if t == T_DOUBLE_ONE:
            return Double(1.0)
        if t == T_BOOLEAN:
            return b.u8() == 1
        if t == T_INT32_AS_BYTE:
            return Int32(b.u8())
        if t == T_INT16:
            return Int16(b.s16("<h"))
        if t == T_UINT16:
            return UInt16(b.s16("<H"))
        if t == T_INT32:
            return Int32(b.s32("<i"))
        if t == T_UINT32:
            return UInt32(b.s32("<I"))
        if t == T_FLOAT:
            return Float(struct.unpack("<f", struct.pack("<I", b.s32("<I")))[0])
        if t == T_INT64:
            return Int64(b.s64("<q"))
        if t == T_UINT64:
            return UInt64(b.s64("<Q"))
        if t == T_DOUBLE:
            return Double(b.s64("<d"))
        if t == T_STRING:
            i = b.s32()
            return "" if i == -1 else self.strings[i]
        if t == T_BINARY_BLOB:
            if self.version < 2:
                n = b.s32()
                return b.take1(n)
            n = self.blob_lengths.pop(0)
            v = self.blobs[self.bp:self.bp + n]
            self.bp += n
            return bytes(v)
        if t == T_ARRAY:
            n = b.s32()
            out = []
            for _ in range(n):
                out.append(self.value(*self.read_type()))
            return out
        if t in (T_ARRAY_TYPED, T_ARRAY_TYPE_BYTE_LENGTH):
            n = b.u8() if t == T_ARRAY_TYPE_BYTE_LENGTH else b.s32()
            st, sf = self.read_type()
            return [self.value(st, sf) for _ in range(n)]
        if t == T_ARRAY_TYPE_AUXILIARY_BUFFER:
            n = b.u8()
            st, sf = self.read_type()
            self.buf, self.aux = self.aux, self.buf
            try:
                return [self.value(st, sf) for _ in range(n)]
            finally:
                self.buf, self.aux = self.aux, self.buf
        if t == T_OBJECT:
            if self.version >= 5:
                n = struct.unpack_from("<i", self.obj_lengths, self.op)[0]
                self.op += 4
            else:
                n = b.s32()
            out = {}
            for _ in range(n):
                vt, vf = self.read_type()
                k = self.buf.s32()
                key = "" if k == -1 else self.strings[k]
                out[key] = self.value(vt, vf)
            return out
        raise KV3Error("unknown KV3 node type %d" % t)


def _read_cstrings(data: bytes, count: int, start: int = 0):
    out, p = [], start
    for _ in range(count):
        e = data.index(b"\0", p)
        out.append(data[p:e].decode("utf-8"))
        p = e + 1
    return out, p


def decode(data: bytes, trace: list | None = None) -> KV3:
    """Decode a binary KV3 block (versions 1-5, uncompressed or LZ4)."""
    data = memoryview(bytes(data))
    magic = struct.unpack_from("<I", data, 0)[0]
    if magic & 0xFFFFFF00 != KV3_MAGIC_BASE:
        raise KV3Error("not a binary KV3 block (magic 0x%08x)" % magic)
    version = magic & 0xFF
    if not 1 <= version <= 5:
        raise KV3Error("unsupported KV3 version %d" % version)
    fmt = uuid.UUID(bytes_le=bytes(data[4:20]))
    method = struct.unpack_from("<I", data, 20)[0]
    p = 24
    h = {"version": version, "format": str(fmt), "compression": method}
    if version == 1:
        cb1, cb4, cb8, total = struct.unpack_from("<4i", data, p)
        p += 16
        h.update(dict_id=0, frame_size=0, bytes1=cb1, bytes4=cb4, bytes8=cb8, uncompressed_total=total)
        count_types = count_blocks = blob_bytes = 0
        comp_total = len(data) - p
    else:
        (dict_id, frame, cb1, cb4, cb8, count_types, count_objects, count_arrays, total, comp_total, count_blocks,
         blob_bytes) = struct.unpack_from("<HH4iHH4i", data, p)
        p += 40
        h.update(dict_id=dict_id, frame_size=frame, bytes1=cb1, bytes4=cb4, bytes8=cb8, types=count_types,
                 objects=count_objects, arrays=count_arrays, uncompressed_total=total, compressed_total=comp_total,
                 blobs=count_blocks, blob_bytes=blob_bytes)
    cb2 = 0
    if version >= 4:
        cb2, blob_sizes_bytes = struct.unpack_from("<2i", data, p)
        p += 8
        h.update(bytes2=cb2, blob_sizes_bytes=blob_sizes_bytes)
    if version >= 5:
        f = struct.unpack_from("<12i", data, p)
        p += 48
        (size1, csize1, size2, csize2, b1_2, b2_2, b4_2, b8_2, unk13, objects_2, arrays_2, unk16) = f
        h.update(buffer1_size=size1, buffer1_compressed=csize1, buffer2_size=size2, buffer2_compressed=csize2,
                 bytes1_b2=b1_2, bytes2_b2=b2_2, bytes4_b2=b4_2, bytes8_b2=b8_2, value_count=unk13,
                 objects_b2=objects_2, arrays_b2=arrays_2, raw_value_count=unk16)
    else:
        size1, csize1 = total, comp_total

    r = _Reader(version)
    r.trace = trace
    if method == COMPRESSION_ZSTD:
        raise KV3Error("zstd compressed KV3 is not supported (no zstd in the Python standard library)")

    # Buffer 1
    if method == COMPRESSION_NONE:
        buf1 = bytes(data[p:p + size1])
        p += size1
    else:
        n = csize1
        buf1 = lz4.decompress(data[p:p + n], size1)
        p += n
    lanes = _Lanes()
    off = 0
    mv1 = memoryview(buf1)
    if cb1:
        lanes.b1 = mv1[off:off + cb1]
        off += cb1
    if cb2:
        off = _align(off, 2)
        lanes.b2 = mv1[off:off + cb2 * 2]
        off += cb2 * 2
    if cb4:
        off = _align(off, 4)
        lanes.b4 = mv1[off:off + cb4 * 4]
        off += cb4 * 4
    if cb8:
        off = _align(off, 8)
        lanes.b8 = mv1[off:off + cb8 * 8]
        off += cb8 * 8
    elif version < 5:
        off = _align(off, 8)
    count_strings = lanes.s32()
    blob_size_source = None
    if version >= 5:
        r.strings, used = _read_cstrings(bytes(lanes.b1), count_strings)
        lanes.p1 = used
        r.aux = lanes
        if off != len(buf1):
            raise KV3Error("buffer 1 has %d trailing bytes" % (len(buf1) - off))
    else:
        r.buf = lanes
        strings_start = off
        r.strings, off = _read_cstrings(buf1, count_strings, off)
        if version == 1:
            types_len = total - off - 4
        else:
            types_len = count_types - off + strings_start
        r.types = buf1[off:off + types_len]
        off += types_len
        if count_blocks == 0:
            if struct.unpack_from("<I", buf1, off)[0] != TRAILER:
                raise KV3Error("missing KV3 trailer")
        else:
            blob_size_source = buf1[off:]

    # Buffer 2 (v5)
    if version >= 5:
        if method == COMPRESSION_NONE:
            buf2 = bytes(data[p:p + size2])
            p += size2
        else:
            buf2 = lz4.decompress(data[p:p + csize2], size2)
            p += csize2
        mv2 = memoryview(buf2)
        lanes2 = _Lanes()
        end = objects_2 * 4
        r.obj_lengths = buf2[:end]
        off = end
        if b1_2:
            lanes2.b1 = mv2[off:off + b1_2]
            off += b1_2
        if b2_2:
            off = _align(off, 2)
            lanes2.b2 = mv2[off:off + b2_2 * 2]
            off += b2_2 * 2
        if b4_2:
            off = _align(off, 4)
            lanes2.b4 = mv2[off:off + b4_2 * 4]
            off += b4_2 * 4
        if b8_2:
            off = _align(off, 8)
            lanes2.b8 = mv2[off:off + b8_2 * 8]
            off += b8_2 * 8
        r.buf = lanes2
        r.types = buf2[off:off + count_types]
        off += count_types
        if count_blocks == 0:
            if struct.unpack_from("<I", buf2, off)[0] != TRAILER:
                raise KV3Error("missing KV3 trailer")
            off += 4
            if off != len(buf2):
                raise KV3Error("buffer 2 has %d trailing bytes" % (len(buf2) - off))
        else:
            blob_size_source = buf2[off:]

    # Binary blobs
    if count_blocks:
        src = blob_size_source
        r.blob_lengths = list(struct.unpack_from("<%di" % count_blocks, src, 0))
        q = count_blocks * 4
        if struct.unpack_from("<I", src, q)[0] != TRAILER:
            raise KV3Error("missing KV3 blob trailer")
        q += 4
        if method == COMPRESSION_NONE:
            r.blobs = bytes(data[p:p + blob_bytes])
            p += blob_bytes
        else:
            # LZ4: chained frames of `frame` bytes, compressed sizes as u16 after the trailer
            out = bytearray()
            while q < len(src):
                clen = struct.unpack_from("<H", src, q)[0]
                q += 2
                want = min(frame, blob_bytes - len(out))
                out += _lz4_chain_decode(bytes(data[p:p + clen]), want, out)
                p += clen
            r.blobs = bytes(out)
        if struct.unpack_from("<I", data, p)[0] != TRAILER:
            raise KV3Error("missing KV3 end trailer")
        p += 4

    t, f = r.read_type()
    root = r.value(t, f)
    if r.tp != len(r.types):
        raise KV3Error("%d unread type bytes" % (len(r.types) - r.tp))
    doc = KV3(root, fmt, method, version)
    doc.header = h
    doc.size = p
    return doc


def _lz4_chain_decode(src: bytes, size: int, history: bytearray) -> bytes:
    """Decode an LZ4 block whose matches may reach into previously decoded blob data."""
    return _decompress_with_prefix(src, size, bytes(history[-65536:]))


def _decompress_with_prefix(src: bytes, size: int, prefix: bytes) -> bytes:
    out = bytearray(prefix)
    base = len(prefix)
    i, n = 0, len(src)
    while i < n:
        token = src[i]
        i += 1
        lit = token >> 4
        if lit == 15:
            while True:
                b = src[i]
                i += 1
                lit += b
                if b != 255:
                    break
        out += src[i:i + lit]
        i += lit
        if i >= n:
            break
        offset = src[i] | (src[i + 1] << 8)
        i += 2
        mlen = token & 15
        if mlen == 15:
            while True:
                b = src[i]
                i += 1
                mlen += b
                if b != 255:
                    break
        mlen += 4
        start = len(out) - offset
        for k in range(mlen):
            out.append(out[start + k])
    res = bytes(out[base:])
    if len(res) != size:
        raise KV3Error("blob frame decoded to %d bytes, expected %d" % (len(res), size))
    return res


# ---------------------------------------------------------------------------
# Encoding (version 5)
# ---------------------------------------------------------------------------
#
# The writer mirrors the choices Valve's compiler makes, so that re-encoding a
# decoded Valve block gives the same uncompressed buffers byte for byte
# (checked by the tests for every sample):
#
#  * integers 0 and 1 outside typed arrays are written as INT64_ZERO/INT64_ONE
#    whatever their declared width (Valve stores e.g. a UInt32 CRC of 0 that way);
#    other integers keep their type (UInt32 CRCs, Int64 ...). Doubles 0.0/1.0
#    likewise use DOUBLE_ZERO/DOUBLE_ONE.
#  * an empty array is a plain ARRAY; a non-empty array of one numeric class
#    (e.g. sourceLineColumn's two Int32) with fewer than 256 items goes to the
#    auxiliary buffer (ARRAY_TYPE_AUXILIARY_BUFFER), raw values, no 0/1 trick
#    (256+ items: ARRAY_TYPED with raw values; not seen in Valve's files);
#    otherwise an array whose items all encode to the same type byte and flag
#    is a typed array (ARRAY_TYPE_BYTE_LENGTH below 256 items, ARRAY_TYPED
#    above); anything else is a plain ARRAY.
#  * strings are numbered in order of first use (key before its value).

_NUMERIC_CLASSES = {Int16: T_INT16, UInt16: T_UINT16, Int32: T_INT32, UInt32: T_UINT32, Int64: T_INT64,
                    UInt64: T_UINT64, Float: T_FLOAT, Double: T_DOUBLE}


class _Lane:
    def __init__(self):
        self.b1 = bytearray()
        self.b2 = bytearray()
        self.b4 = bytearray()
        self.b8 = bytearray()


def _numeric_class(v):
    if isinstance(v, bool):
        return None
    for cls in _NUMERIC_CLASSES:
        if type(v) is cls:
            return cls
    if type(v) is int:
        return Int64
    if type(v) is float:
        return Double
    return None


class _Writer:
    def __init__(self):
        self.strings = {}
        self.types = bytearray()
        self.main = _Lane()
        self.aux = _Lane()
        self.obj_lengths = bytearray()
        self.blob_lengths = []
        self.blobs = bytearray()
        self.objects = 0
        self.arrays = 0
        self.aux_arrays = 0
        self.value_count = 1  # root; see _member_count in the module doc
        self.raw_value_count = 0

    def string_id(self, s):
        if s == "":
            return -1
        i = self.strings.get(s)
        if i is None:
            i = self.strings[s] = len(self.strings)
        return i

    # -- type bytes ---------------------------------------------------------

    def type_code(self, v):
        """(type byte, flag) that `v` is written with outside a typed array."""
        flag = 0
        if isinstance(v, Flagged):
            flag, v = v.flag, v.value
        if v is None:
            return T_NULL, flag
        if v is True:
            return T_BOOLEAN_TRUE, flag
        if v is False:
            return T_BOOLEAN_FALSE, flag
        cls = _numeric_class(v)
        if cls is not None:
            if cls in (Float, Double):
                if cls is Double and struct.pack("<d", v) == struct.pack("<d", 0.0):
                    return T_DOUBLE_ZERO, flag
                if cls is Double and v == 1.0:
                    return T_DOUBLE_ONE, flag
                return _NUMERIC_CLASSES[cls], flag
            if v == 0:
                return T_INT64_ZERO, flag
            if v == 1:
                return T_INT64_ONE, flag
            return _NUMERIC_CLASSES[cls], flag
        if isinstance(v, str):
            return T_STRING, flag
        if isinstance(v, (bytes, bytearray)):
            return T_BINARY_BLOB, flag
        if isinstance(v, dict):
            return T_OBJECT, flag
        if isinstance(v, list):
            return self._array_kind(v)[0], flag
        raise KV3Error("cannot encode %r" % (v,))

    def _array_kind(self, a):
        if not a:
            return T_ARRAY, None
        classes = {_numeric_class(x) for x in a}
        if len(classes) == 1 and None not in classes:
            # typed numeric array: raw values, no 0/1 shortcut. (Valve's files only
            # show the short, auxiliary-buffer form; the long form is our choice.)
            code = _NUMERIC_CLASSES[classes.pop()]
            return (T_ARRAY_TYPE_AUXILIARY_BUFFER if len(a) < 256 else T_ARRAY_TYPED), (code, 0)
        codes = {self.type_code(x) for x in a}
        if len(codes) == 1:
            return (T_ARRAY_TYPE_BYTE_LENGTH if len(a) < 256 else T_ARRAY_TYPED), codes.pop()
        return T_ARRAY, None

    def put_type(self, t, flag):
        if flag:
            self.types += bytes((t | 0x80, flag))
        else:
            self.types.append(t)

    # -- values -------------------------------------------------------------

    def write(self, v):
        """Write a value with its own type byte."""
        t, flag = self.type_code(v)
        self.put_type(t, flag)
        self.payload(v, t, self.main)

    def payload(self, v, t, lane):
        if isinstance(v, Flagged):
            v = v.value
        if t in (T_NULL, T_BOOLEAN_TRUE, T_BOOLEAN_FALSE, T_INT64_ZERO, T_INT64_ONE, T_DOUBLE_ZERO, T_DOUBLE_ONE):
            return
        if t == T_BOOLEAN:
            lane.b1.append(1 if v else 0)
        elif t == T_INT32_AS_BYTE:
            lane.b1.append(v & 0xFF)
        elif t == T_INT16:
            lane.b2 += struct.pack("<h", v)
        elif t == T_UINT16:
            lane.b2 += struct.pack("<H", v)
        elif t == T_INT32:
            lane.b4 += struct.pack("<i", v)
        elif t == T_UINT32:
            lane.b4 += struct.pack("<I", v)
        elif t == T_FLOAT:
            lane.b4 += struct.pack("<f", v)
        elif t == T_INT64:
            lane.b8 += struct.pack("<q", v)
        elif t == T_UINT64:
            lane.b8 += struct.pack("<Q", v)
        elif t == T_DOUBLE:
            lane.b8 += struct.pack("<d", v)
        elif t == T_STRING:
            lane.b4 += struct.pack("<i", self.string_id(v))
        elif t == T_BINARY_BLOB:
            self.blob_lengths.append(len(v))
            self.blobs += v
        elif t == T_OBJECT:
            self.objects += 1
            self.obj_lengths += struct.pack("<i", len(v))
            for key, item in v.items():
                it, iflag = self.type_code(item)
                self.put_type(it, iflag)
                lane.b4 += struct.pack("<i", self.string_id(key))
                self.value_count += 1
                self.payload(item, it, lane)
        elif t == T_ARRAY:
            self.arrays += 1
            lane.b4 += struct.pack("<i", len(v))
            if not v:
                self.raw_value_count += 1
            for item in v:
                self.value_count += 1
                self.write(item)
        elif t in (T_ARRAY_TYPE_BYTE_LENGTH, T_ARRAY_TYPED):
            self.arrays += 1
            if t == T_ARRAY_TYPE_BYTE_LENGTH:
                lane.b1.append(len(v))
            else:
                lane.b4 += struct.pack("<i", len(v))
            st, sflag = self._array_kind(v)[1]
            self.put_type(st, sflag)
            for item in v:
                self.raw_value_count += 1
                self.payload(item, st, lane)
        elif t == T_ARRAY_TYPE_AUXILIARY_BUFFER:
            self.arrays += 1
            self.aux_arrays += 1
            lane.b1.append(len(v))
            st, sflag = self._array_kind(v)[1]
            self.put_type(st, sflag)
            for item in v:
                self.payload(item, st, self.aux)
        else:
            raise KV3Error("cannot write node type %d" % t)


def _pad(buf: bytearray, n: int):
    while len(buf) % n:
        buf.append(0)


def _layout_lanes(out: bytearray, lane: _Lane, b4_prefix: bytes = b""):
    out += lane.b1
    if lane.b2:
        _pad(out, 2)
        out += lane.b2
    b4 = b4_prefix + lane.b4
    if b4:
        _pad(out, 4)
        out += b4
    if lane.b8:
        _pad(out, 8)
        out += lane.b8


def encode_buffers(root):
    """Serialize `root` into the two uncompressed v5 buffers plus header counts."""
    w = _Writer()
    w.write(root)
    strings = b"".join(s.encode("utf-8") + b"\0" for s in w.strings)
    buf1 = bytearray()
    aux1 = _Lane()
    aux1.b1 = bytearray(strings) + w.aux.b1
    aux1.b2, aux1.b4, aux1.b8 = w.aux.b2, w.aux.b4, w.aux.b8
    _layout_lanes(buf1, aux1, struct.pack("<i", len(w.strings)))
    buf2 = bytearray(w.obj_lengths)
    _layout_lanes(buf2, w.main)
    buf2 += w.types
    if w.blob_lengths:
        buf2 += struct.pack("<%di" % len(w.blob_lengths), *w.blob_lengths)
    buf2 += struct.pack("<I", TRAILER)
    counts = dict(
        bytes1=len(aux1.b1), bytes2=len(aux1.b2) // 2, bytes4=1 + len(aux1.b4) // 4, bytes8=len(aux1.b8) // 8,
        types=len(w.types), objects=w.objects, arrays=w.arrays,
        bytes1_b2=len(w.main.b1), bytes2_b2=len(w.main.b2) // 2, bytes4_b2=len(w.main.b4) // 4,
        bytes8_b2=len(w.main.b8) // 8, arrays_b2=w.arrays - w.aux_arrays,
        value_count=w.value_count, raw_value_count=w.raw_value_count,
        blobs=len(w.blob_lengths), blob_bytes=len(w.blobs))
    return bytes(buf1), bytes(buf2), bytes(w.blobs), counts


# Valve leaves small KV3 blocks uncompressed: in the samples blocks of 100 and
# 169 bytes are stored raw and the smallest LZ4 one is 549 bytes. The exact cut
# is not known; anything from 170 to 548 fits. We use 256.
UNCOMPRESSED_BELOW = 256

# How LZ4 buffers are compressed: "auto" = LZ4 HC level 12 like Valve when the
# system liblz4 is available, else the pure-Python LZ4_compress_default port.
LZ4_MODE = "auto"


def _lz4(buf: bytes) -> bytes:
    mode = LZ4_MODE
    if mode == "hc" or (mode == "auto" and lz4.have_hc()):
        return lz4.compress_hc(buf, 12)
    if mode in ("auto", "fast"):
        return lz4.compress(buf)
    raise KV3Error("unknown LZ4 mode %r" % mode)


def encode(doc_or_root, compression: int | None = None, fmt: uuid.UUID = GUID_GENERIC) -> bytes:
    """Encode a KV3 document (or bare root value) as a version 5 binary block.

    `compression` None means "like Valve": LZ4, except for blocks under
    UNCOMPRESSED_BELOW bytes, which are stored uncompressed.
    """
    root = doc_or_root.root if isinstance(doc_or_root, KV3) else doc_or_root
    if isinstance(doc_or_root, KV3):
        fmt = doc_or_root.format
    buf1, buf2, blobs, c = encode_buffers(root)
    if blobs:
        raise KV3Error("binary blobs are not supported by this writer")
    if compression is None:
        compression = COMPRESSION_NONE if len(buf1) + len(buf2) < UNCOMPRESSED_BELOW else COMPRESSION_LZ4
    if compression == COMPRESSION_LZ4:
        z1, z2 = _lz4(buf1), _lz4(buf2)
        frame = LZ4_FRAME_SIZE
        body = z1 + z2
        cs1, cs2 = len(z1), len(z2)
    elif compression == COMPRESSION_NONE:
        frame = 0
        body = buf1 + buf2
        cs1 = cs2 = 0
    else:
        raise KV3Error("unsupported compression %r" % compression)
    total = len(buf1) + len(buf2)
    header = struct.pack("<I16sIHH", MAGIC_V5, fmt.bytes_le, compression, 0, frame)
    header += struct.pack("<3iiHH4i", c["bytes1"], c["bytes4"], c["bytes8"], c["types"], c["objects"] & 0xFFFF,
                          c["arrays"] & 0xFFFF, total, len(body), c["blobs"], c["blob_bytes"])
    header += struct.pack("<2i", c["bytes2"], 0)
    header += struct.pack("<12i", len(buf1), cs1, len(buf2), cs2, c["bytes1_b2"], c["bytes2_b2"], c["bytes4_b2"],
                          c["bytes8_b2"], c["value_count"], c["objects"], c["arrays_b2"], c["raw_value_count"])
    return header + body


def raw_buffers(data: bytes):
    """The two decompressed buffers of a v5 block (for byte comparisons)."""
    data = bytes(data)
    method = struct.unpack_from("<I", data, 20)[0]
    size1, csize1, size2, csize2 = struct.unpack_from("<4i", data, 72)
    p = 120
    if method == COMPRESSION_NONE:
        return data[p:p + size1], data[p + size1:p + size1 + size2]
    b1 = lz4.decompress(data[p:p + csize1], size1)
    b2 = lz4.decompress(data[p + csize1:p + csize1 + csize2], size2)
    return b1, b2


def strict_equal(a, b) -> bool:
    """Tree equality that also compares KV3 types (Int32 != UInt32, ...)."""
    if type(a) is not type(b):
        return False
    if isinstance(a, Flagged):
        return a.flag == b.flag and strict_equal(a.value, b.value)
    if isinstance(a, dict):
        return list(a) == list(b) and all(strict_equal(a[k], b[k]) for k in a)
    if isinstance(a, list):
        return len(a) == len(b) and all(strict_equal(x, y) for x, y in zip(a, b))
    if isinstance(a, float):
        return struct.pack("<d", a) == struct.pack("<d", b)
    return a == b
