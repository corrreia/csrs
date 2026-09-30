"""Source 2 compiled resource container (`*_c` files) and the Panorama DATA block.

File layout (little endian), reference: ValveResourceFormat `Resource.cs`:

  u32 file size
  u16 header version (12)
  u16 resource type version (3 for vxml_c / vcss_c, 2 for vsvg_c)
  u32 offset to the block table, relative to this field (always 8)
  u32 block count
  block table, 12 bytes per block:
      char[4] type ("RED2", "DATA", "LaCo", "SrMa", ...)
      u32 offset of the block data, relative to this field
      u32 size of the block data
  block data, in table order, each starting on a 16-byte boundary (zero padded),
  the file ends right after the last block.

Panorama DATA block (`Panorama.cs`), for resource version >= 3:

  u32 CRC32   crc32(source bytes) XOR crc32(stored data); for layouts, whose
              data part is empty, that is just the CRC32 of the source file.
              (Worked out from Valve's files: prophunt_info.vcss_c's stored CRC
              equals crc32(prophunt_info.css) ^ crc32(minified text), and its
              RED2 records crc32(prophunt_info.css).)
  u16 image count, then per image: NUL-terminated name, u16 width, u16 height, u32 CRC32
  data (minified CSS for vcss_c; nothing for vxml_c, whose content is the LaCo block)
"""

from __future__ import annotations

import struct
import zlib

HEADER_VERSION = 12
BLOCK_ALIGN = 16


class ResourceError(ValueError):
    pass


class Block:
    """One block: its 4-char type and raw bytes."""

    def __init__(self, kind: str, data: bytes):
        if len(kind) != 4:
            raise ResourceError("block type must be 4 characters: %r" % kind)
        self.kind = kind
        self.data = bytes(data)

    def __repr__(self):
        return "Block(%s, %d bytes)" % (self.kind, len(self.data))


class Resource:
    def __init__(self, version: int, blocks: list[Block], header_version: int = HEADER_VERSION):
        self.version = version
        self.header_version = header_version
        self.blocks = list(blocks)

    def block(self, kind: str) -> Block | None:
        for b in self.blocks:
            if b.kind == kind:
                return b
        return None

    @classmethod
    def parse(cls, data: bytes) -> "Resource":
        data = bytes(data)
        if len(data) < 16:
            raise ResourceError("file too small for a resource header")
        size, hver, ver, table_off, count = struct.unpack_from("<IHHII", data, 0)
        if size == 0x55AA1234:
            raise ResourceError("this is a VPK, not a compiled resource")
        if hver != HEADER_VERSION:
            raise ResourceError("unexpected resource header version %d (expected %d)" % (hver, HEADER_VERSION))
        if size != len(data):
            raise ResourceError("header says %d bytes, file has %d" % (size, len(data)))
        blocks = []
        pos = 8 + table_off
        for _ in range(count):
            kind, off, bsize = struct.unpack_from("<4sII", data, pos)
            start = pos + 4 + off
            if start + bsize > len(data):
                raise ResourceError("block %s runs past the end of the file" % kind)
            blocks.append(Block(kind.decode("ascii"), data[start:start + bsize]))
            pos += 12
        return cls(ver, blocks, hver)

    def serialize(self) -> bytes:
        table_start = 16
        out = bytearray(struct.pack("<IHHII", 0, self.header_version, self.version, 8, len(self.blocks)))
        out += b"\0" * (12 * len(self.blocks))
        for i, b in enumerate(self.blocks):
            while len(out) % BLOCK_ALIGN:
                out.append(0)
            entry = table_start + 12 * i
            struct.pack_into("<4sII", out, entry, b.kind.encode("ascii"), len(out) - (entry + 4), len(b.data))
            out += b.data
        struct.pack_into("<I", out, 0, len(out))
        return bytes(out)


class PanoramaData:
    """The DATA block of vxml_c / vcss_c / vjs_c files (resource version >= 3)."""

    def __init__(self, crc: int, images: list[tuple[str, int, int, int]], data: bytes):
        self.crc = crc
        self.images = images  # (name, width, height, crc32)
        self.data = bytes(data)

    @classmethod
    def build(cls, source: bytes, data: bytes, images=()) -> "PanoramaData":
        return cls(zlib.crc32(source) ^ zlib.crc32(data), list(images), data)

    @classmethod
    def parse(cls, raw: bytes, version: int = 3) -> "PanoramaData":
        crc, n = struct.unpack_from("<IH", raw, 0)
        p = 6
        images = []
        for _ in range(n):
            e = raw.index(b"\0", p)
            name = raw[p:e].decode("utf-8")
            p = e + 1
            w, h = struct.unpack_from("<HH", raw, p)
            p += 4
            icrc = 0
            if version >= 3:
                icrc = struct.unpack_from("<I", raw, p)[0]
                p += 4
            images.append((name, w, h, icrc))
        return cls(crc, images, raw[p:])

    def serialize(self, version: int = 3) -> bytes:
        out = bytearray(struct.pack("<IH", self.crc, len(self.images)))
        for name, w, h, icrc in self.images:
            out += name.encode("utf-8") + b"\0" + struct.pack("<HH", w, h)
            if version >= 3:
                out += struct.pack("<I", icrc)
        out += self.data
        return bytes(out)

    def source_crc(self) -> int:
        """The CRC32 of the source file this block was compiled from."""
        return self.crc ^ zlib.crc32(self.data)
