# `compress` below is a port of LZ4_compress_default from the LZ4 library
# (https://github.com/lz4/lz4, lib/), which is under this licence:
#
# LZ4 Library
# Copyright (c) 2011-2020, Yann Collet
# All rights reserved.
#
# Redistribution and use in source and binary forms, with or without modification,
# are permitted provided that the following conditions are met:
#
# * Redistributions of source code must retain the above copyright notice, this
#   list of conditions and the following disclaimer.
#
# * Redistributions in binary form must reproduce the above copyright notice, this
#   list of conditions and the following disclaimer in the documentation and/or
#   other materials provided with the distribution.
#
# THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
# ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
# WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
# DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR
# ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES
# (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES;
# LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON
# ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
# (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
# SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

"""LZ4 block format (no frame header), pure Python.

KV3 blocks in Source 2 resources compress their buffers as raw LZ4 blocks.

`decompress` is a plain block decoder. `compress` is a port of the reference
`LZ4_compress_default` (lz4 1.9/1.10, acceleration 1, fresh state), including
its hash functions and skip heuristics, so it produces the same bytes as the C
library (checked by the tests against liblz4 when it is installed).

Valve's resource compiler uses LZ4 HC at level 12 instead (every LZ4 buffer in
the samples is exactly `LZ4_compress_HC(buffer, level 12)`), which compresses
better. That algorithm (the optimal parser) is not ported; `compress_hc` calls
the system liblz4 through ctypes when it is present. Both produce standard LZ4
blocks: any LZ4 decoder, including the game's, reads either.
"""

from __future__ import annotations

import os
import struct

MINMATCH = 4
LASTLITERALS = 5
MFLIMIT = 12
LZ4_MIN_LENGTH = MFLIMIT + 1
HASHLOG = 12  # LZ4_MEMORY_USAGE 14 -> 4096 entries of U32 (byU16 tables get 8192 entries of U16)
LIMIT_64K = 65536 + (MFLIMIT - 1)
SKIP_TRIGGER = 6
DISTANCE_MAX = 65535
ML_BITS = 4
ML_MASK = (1 << ML_BITS) - 1
RUN_MASK = (1 << (8 - ML_BITS)) - 1

_U32 = struct.Struct("<I")
_U64 = struct.Struct("<Q")


class LZ4Error(ValueError):
    pass


_liblz4 = None


def _load_liblz4():
    """The system liblz4 (ctypes), or None."""
    global _liblz4
    if _liblz4 is None and os.environ.get("CSRS_PANORAMA_NO_LIBLZ4"):
        _liblz4 = False  # force the pure-Python path (for testing)
    if _liblz4 is None:
        import ctypes
        import ctypes.util
        names = [ctypes.util.find_library("lz4"), "liblz4.so.1", "liblz4.so", "liblz4.dylib", "liblz4.dll"]
        _liblz4 = False
        for name in names:
            if not name:
                continue
            try:
                lib = ctypes.CDLL(name)
                lib.LZ4_compress_HC
            except (OSError, AttributeError):
                continue
            _liblz4 = lib
            break
    return _liblz4 or None


def have_hc() -> bool:
    return _load_liblz4() is not None


def compress_hc(src: bytes, level: int = 12) -> bytes:
    """LZ4_compress_HC(src, level) from the system liblz4 (what Valve uses, level 12)."""
    import ctypes
    lib = _load_liblz4()
    if lib is None:
        raise LZ4Error("liblz4 not found (needed for LZ4 HC; use the pure-Python compressor instead)")
    src = bytes(src)
    cap = len(src) + len(src) // 255 + 16
    out = ctypes.create_string_buffer(cap)
    n = lib.LZ4_compress_HC(src, out, len(src), cap, level)
    if n <= 0:
        raise LZ4Error("LZ4_compress_HC failed")
    return out.raw[:n]


# How the compiler compresses what it writes (KV3 blocks, textures): "auto" =
# LZ4 HC level 12 like Valve when the system liblz4 is available, else the
# pure-Python LZ4_compress_default port; "hc" or "fast" pick one.
MODE = "auto"


def compress_for_mode(src: bytes) -> bytes:
    """`src` compressed as MODE says."""
    if MODE == "hc" or (MODE == "auto" and have_hc()):
        return compress_hc(src, 12)
    if MODE in ("auto", "fast"):
        return compress(src)
    raise LZ4Error("unknown LZ4 mode %r" % MODE)


def mode_description() -> str:
    """What MODE does on this machine, for people."""
    if MODE == "auto":
        return "hc (system liblz4, like Valve)" if have_hc() else "fast (pure Python; no liblz4 found)"
    return MODE


def decompress(src: bytes, uncompressed_size: int) -> bytes:
    """Decode one LZ4 block that expands to exactly `uncompressed_size` bytes."""
    out = bytearray()
    i, n = 0, len(src)
    while i < n:
        token = src[i]
        i += 1
        lit = token >> 4
        if lit == 15:
            while True:
                if i >= n:
                    raise LZ4Error("truncated literal length")
                b = src[i]
                i += 1
                lit += b
                if b != 255:
                    break
        if i + lit > n:
            raise LZ4Error("literals run past the end of the input")
        out += src[i:i + lit]
        i += lit
        if i >= n:
            break  # last sequence has literals only
        offset = src[i] | (src[i + 1] << 8)
        i += 2
        if offset == 0 or offset > len(out):
            raise LZ4Error("bad match offset %d at output %d" % (offset, len(out)))
        mlen = token & 15
        if mlen == 15:
            while True:
                b = src[i]
                i += 1
                mlen += b
                if b != 255:
                    break
        mlen += MINMATCH
        start = len(out) - offset
        if offset >= mlen:
            out += out[start:start + mlen]
        else:  # overlapping copy (run)
            for k in range(mlen):
                out.append(out[start + k])
    if len(out) != uncompressed_size:
        raise LZ4Error("expected %d bytes, got %d" % (uncompressed_size, len(out)))
    return bytes(out)


def compress(src: bytes) -> bytes:
    """LZ4_compress_default(src) with a fresh state, byte-for-byte."""
    src = bytes(src)
    n = len(src)
    out = bytearray()
    anchor = 0

    def last_literals(anchor: int) -> bytes:
        run = n - anchor
        tail = bytearray()
        if run >= RUN_MASK:
            tail.append(RUN_MASK << ML_BITS)
            acc = run - RUN_MASK
            while acc >= 255:
                tail.append(255)
                acc -= 255
            tail.append(acc)
        else:
            tail.append(run << ML_BITS)
        tail += src[anchor:]
        return bytes(tail)

    if n < LZ4_MIN_LENGTH:
        return last_literals(0)

    by_u16 = n < LIMIT_64K
    # Inputs under 64 KiB use a 16-bit position table with a 13-bit hash of 4
    # bytes; larger ones a 32-bit table with a 12-bit hash of 5 bytes (64-bit).
    if by_u16:
        shift = MINMATCH * 8 - (HASHLOG + 1)

        def hpos(p: int) -> int:
            return ((_U32.unpack_from(src, p)[0] * 2654435761) & 0xFFFFFFFF) >> shift
        table = [0] * (1 << (HASHLOG + 1))
    else:
        padded = src + b"\0" * 8  # hash5 reads 8 bytes; bytes past the end are masked away

        def hpos(p: int) -> int:
            v = _U64.unpack_from(padded, p)[0]
            return ((((v << 24) & 0xFFFFFFFFFFFFFFFF) * 889523592379) & 0xFFFFFFFFFFFFFFFF) >> (64 - HASHLOG)
        table = [0] * (1 << HASHLOG)

    mflimit_plus_one = n - MFLIMIT + 1
    matchlimit = n - LASTLITERALS

    def read32(p: int) -> int:
        return _U32.unpack_from(src, p)[0]

    def count(p: int, m: int) -> int:
        start = p
        while p < matchlimit and src[p] == src[m]:
            p += 1
            m += 1
        return p - start

    table[hpos(0)] = 0
    ip = 1
    forward_h = hpos(ip)

    while True:
        # Find a match
        forward_ip = ip
        step = 1
        search_match_nb = 1 << SKIP_TRIGGER
        while True:
            h = forward_h
            current = forward_ip
            match_index = table[h]
            ip = forward_ip
            forward_ip += step
            step = search_match_nb >> SKIP_TRIGGER
            search_match_nb += 1
            if forward_ip > mflimit_plus_one:
                out += last_literals(anchor)
                return bytes(out)
            forward_h = hpos(forward_ip)
            table[h] = current
            if not by_u16 and match_index + DISTANCE_MAX < current:
                continue
            if read32(match_index) == read32(ip):
                match = match_index
                break

        # Catch up
        while ip > anchor and match > 0 and src[ip - 1] == src[match - 1]:
            ip -= 1
            match -= 1

        # Literals
        lit = ip - anchor
        token_pos = len(out)
        out.append(0)
        if lit >= RUN_MASK:
            out[token_pos] = RUN_MASK << ML_BITS
            rest = lit - RUN_MASK
            while rest >= 255:
                out.append(255)
                rest -= 255
            out.append(rest)
        else:
            out[token_pos] = lit << ML_BITS
        out += src[anchor:ip]

        while True:  # _next_match
            out += struct.pack("<H", ip - match)
            mcode = count(ip + MINMATCH, match + MINMATCH)
            ip += mcode + MINMATCH
            if mcode >= ML_MASK:
                out[token_pos] += ML_MASK
                mcode -= ML_MASK
                while mcode >= 255:
                    out.append(255)
                    mcode -= 255
                out.append(mcode)
            else:
                out[token_pos] += mcode
            anchor = ip

            if ip >= mflimit_plus_one:
                out += last_literals(anchor)
                return bytes(out)

            # Fill table
            table[hpos(ip - 2)] = ip - 2

            # Test next position
            h = hpos(ip)
            match_index = table[h]
            table[h] = ip
            if (by_u16 or match_index + DISTANCE_MAX >= ip) and read32(match_index) == read32(ip):
                match = match_index
                token_pos = len(out)
                out.append(0)
                continue
            break

        ip += 1
        forward_h = hpos(ip)
