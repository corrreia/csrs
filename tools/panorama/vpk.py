"""VPK version 2 reading and single-file writing.

Layout of a single-file VPK (`<publishedfileid>.vpk`, every entry stored in the
same file, archive index 0x7FFF):

  header (28 bytes): u32 0x55AA1234, u32 version 2, u32 tree size,
                     u32 file data size, u32 archive MD5 section size,
                     u32 other MD5 section size (48), u32 signature size (20)
  tree: for each extension { ext\\0, for each directory { dir\\0, for each file
        { name\\0, u32 crc32, u16 preload bytes (0), u16 archive index,
          u32 offset (from the start of the data), u32 length, u16 0xFFFF } \\0 } \\0 } \\0
        (" " stands for "no directory" / "no extension")
  file data
  archive MD5 section: 28-byte entries per 1 MiB of data:
        u16 archive index, u16 hash type, u32 offset, u32 length, md5[16]
  other MD5 section: md5(tree), md5(archive MD5 section),
        md5(everything from the header up to here, plus the two digests above)
  signature section: 20 bytes, "unsigned" (u32 0x55AA1234, u32 1, then zeros)

Conventions mirrored from files written by Valve's tools (see README):

  * data is written in tree order, and the tree lists extensions, directories
    and files in the order a name-sorted walk of the addon folder meets them
    (Workshop Tools VPK of the prophunt addon, 3644811896_dir.vpk);
  * the archive MD5 section hashes the embedded data in 1 MiB pieces; for data
    inside the directory file Valve's own single-file packs (maps/*.vpk of the
    game) mark the entries with archive index 0 and hash type 0x8000, which
    ValvePak reads as "archive 0x7FFF, MD5";
  * the other MD5 section is the same three MD5s the Workshop Tools write;
  * single-file Workshop items (3070308285.vpk, 3161325563.vpk, made by the
    Workshop Tools) end with a 20-byte empty signature section
    (34 12 AA 55 01 00 00 00 + 12 zero bytes) that the whole-file MD5 does
    not cover; we write the same.

Written with ValvePak (ValveResourceFormat/ValvePak) as the format reference;
the section layout also matches hexa-nocturne/cs2-workshop-publisher's vpk.py (MIT).
"""

from __future__ import annotations

import hashlib
import struct
import zlib
from collections import OrderedDict

SIGNATURE = 0x55AA1234
EMBEDDED = 0x7FFF
TERMINATOR = 0xFFFF
FRACTION = 1024 * 1024
HASH_MD5 = 0
HASH_EMBEDDED_FLAG = 0x8000  # hash type word of Valve's single-file entries
# The Workshop Tools' "no signature" block at the end of single-file items.
EMPTY_SIGNATURE = struct.pack("<II", SIGNATURE, 1) + bytes(12)


class VpkError(ValueError):
    pass


def _split(path):
    directory, _, filename = path.rpartition("/")
    name, dot, ext = filename.rpartition(".")
    if not dot:
        name, ext = filename, ""
    return directory or " ", name, ext or " "


def walk_order(paths):
    """Sort like a recursive, name-sorted walk of the folder (case-insensitive)."""
    return sorted(paths, key=lambda p: [c.lower() for c in p.split("/")])


def build(files: dict) -> bytes:
    """A single-file VPK v2 holding `files` ({archive path: bytes})."""
    clean = OrderedDict()
    for path in walk_order(files):
        p = path.replace("\\", "/").strip("/")
        if not p or ".." in p.split("/"):
            raise VpkError("invalid path in VPK: %r" % path)
        if p != p.lower():
            raise VpkError("VPK paths must be lower case: %r" % path)
        if p in clean:
            raise VpkError("duplicate path %r" % p)
        clean[p] = bytes(files[path])

    grouped = OrderedDict()
    for p, data in clean.items():
        d, n, e = _split(p)
        grouped.setdefault(e, OrderedDict()).setdefault(d, []).append((n, data))

    tree = bytearray()
    blob = bytearray()
    for ext, dirs in grouped.items():
        tree += ext.encode("utf-8") + b"\0"
        for d, names in dirs.items():
            tree += d.encode("utf-8") + b"\0"
            for n, data in names:
                tree += n.encode("utf-8") + b"\0"
                tree += struct.pack("<IHHIIH", zlib.crc32(data), 0, EMBEDDED, len(blob), len(data), TERMINATOR)
                blob += data
            tree += b"\0"
        tree += b"\0"
    tree += b"\0"

    archive = bytearray()
    for off in range(0, len(blob), FRACTION):
        piece = blob[off:off + FRACTION]
        archive += struct.pack("<HHII", 0, HASH_EMBEDDED_FLAG | HASH_MD5, off, len(piece))
        archive += hashlib.md5(piece).digest()

    header = struct.pack("<7I", SIGNATURE, 2, len(tree), len(blob), len(archive), 48, len(EMPTY_SIGNATURE))
    body = header + bytes(tree) + bytes(blob) + bytes(archive)
    tree_md5 = hashlib.md5(tree).digest()
    archive_md5 = hashlib.md5(archive).digest()
    whole = hashlib.md5(body + tree_md5 + archive_md5).digest()
    return body + tree_md5 + archive_md5 + whole + EMPTY_SIGNATURE


class Vpk:
    """A parsed VPK directory (entries + checksum sections)."""

    def __init__(self, data: bytes):
        self.raw = bytes(data)
        d = self.raw
        sig, ver = struct.unpack_from("<II", d, 0)
        if sig != SIGNATURE:
            raise VpkError("not a VPK (bad signature)")
        if ver == 1:
            self.tree_size = struct.unpack_from("<I", d, 8)[0]
            self.header_size = 12
            self.data_size = self.archive_md5_size = self.other_md5_size = self.signature_size = 0
        elif ver == 2:
            (_, _, self.tree_size, self.data_size, self.archive_md5_size, self.other_md5_size,
             self.signature_size) = struct.unpack_from("<7I", d, 0)
            self.header_size = 28
        else:
            raise VpkError("unsupported VPK version %d" % ver)
        self.version = ver
        self.entries = OrderedDict()  # path -> (crc, preload, archive, offset, length)
        p = self.header_size
        end = p + self.tree_size

        def cstr():
            nonlocal p
            e = d.index(b"\0", p)
            s = d[p:e].decode("utf-8")
            p = e + 1
            return s

        while True:
            ext = cstr()
            if not ext:
                break
            while True:
                directory = cstr()
                if not directory:
                    break
                while True:
                    name = cstr()
                    if not name:
                        break
                    crc, pre, arc, off, length, term = struct.unpack_from("<IHHIIH", d, p)
                    p += 18
                    if term != TERMINATOR:
                        raise VpkError("corrupt directory tree")
                    preload = d[p:p + pre]
                    p += pre
                    full = name if ext == " " else name + "." + ext
                    if directory != " ":
                        full = directory + "/" + full
                    self.entries[full] = (crc, preload, arc, off, length)
        if p != end:
            raise VpkError("tree size mismatch (%d != %d)" % (p - self.header_size, self.tree_size))
        self.data_start = end
        base = end + self.data_size
        self.archive_md5 = d[base:base + self.archive_md5_size]
        self.other_md5 = d[base + self.archive_md5_size:base + self.archive_md5_size + self.other_md5_size]
        self.signature = d[base + self.archive_md5_size + self.other_md5_size:]

    def read(self, path) -> bytes:
        crc, preload, arc, off, length = self.entries[path]
        if arc != EMBEDDED:
            raise VpkError("%s lives in archive %d (multi-part VPKs: read the chunk files)" % (path, arc))
        data = preload + self.raw[self.data_start + off:self.data_start + off + length]
        if zlib.crc32(data) != crc:
            raise VpkError("CRC mismatch for %s" % path)
        return data

    def archive_entries(self):
        out = []
        for i in range(0, len(self.archive_md5), 28):
            idx, htype, off, length = struct.unpack_from("<HHII", self.archive_md5, i)
            out.append((idx, htype, off, length, self.archive_md5[i + 12:i + 28]))
        return out

    def verify(self):
        """Check CRCs of embedded files and every MD5 this file carries. Returns notes."""
        notes = []
        external = 0
        for path, (crc, preload, arc, off, length) in self.entries.items():
            if arc == EMBEDDED:
                self.read(path)
            else:
                external += 1
        if external:
            notes.append("%d entries live in chunk files (_NNN.vpk); their CRCs were not checked" % external)
        unchecked = 0
        if self.version != 2:
            return notes
        for idx, htype, off, length, digest in self.archive_entries():
            embedded = idx == EMBEDDED or (idx == 0 and htype & HASH_EMBEDDED_FLAG)
            if htype & ~HASH_EMBEDDED_FLAG != HASH_MD5:
                notes.append("archive hash type %d not verifiable" % htype)
                continue
            if not embedded:
                unchecked += 1
                continue
            piece = self.raw[self.data_start + off:self.data_start + off + length]
            if hashlib.md5(piece).digest() != digest:
                raise VpkError("archive MD5 mismatch at data offset %d" % off)
        if unchecked:
            notes.append("%d chunk-file MD5 entries not checked (chunk files not loaded)" % unchecked)
        if self.other_md5_size == 48:
            o = self.other_md5
            tree = self.raw[self.header_size:self.header_size + self.tree_size]
            if hashlib.md5(tree).digest() != o[:16]:
                raise VpkError("tree MD5 mismatch")
            if hashlib.md5(self.archive_md5).digest() != o[16:32]:
                raise VpkError("archive MD5 section MD5 mismatch")
            upto = self.data_start + self.data_size + self.archive_md5_size + 32
            if hashlib.md5(self.raw[:upto]).digest() != o[32:48]:
                raise VpkError("whole-file MD5 mismatch")
        elif self.other_md5_size:
            notes.append("unexpected other-MD5 section size %d" % self.other_md5_size)
        return notes
