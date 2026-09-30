#!/usr/bin/env python3
"""Compile a Panorama addon on Linux (no Workshop Tools) and pack it as a VPK.

  python3 tools/panorama/build_addon.py addon -o build/csrs_ui/csrs_ui.vpk
      compile addon/panorama/layout/**/*.xml -> .vxml_c and
      addon/panorama/styles/**/*.css -> .vcss_c, write one single-file VPK
  ... --out-dir build/csrs_ui/game   also write the loose compiled files
  python3 tools/panorama/build_addon.py dump FILE [--json]
      print a .vxml_c / .vcss_c / .vpk: header, blocks, KV3 as JSON, CSS text,
      the layout as XML; for a VPK the entry list and checksum sections

Python 3.8+, standard library only. See tools/panorama/README.md.
"""

from __future__ import annotations

import argparse
import json
import os
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

from panorama import compiler, kv3, layout, lz4, vpk  # noqa: E402
from panorama.resource import PanoramaData, Resource  # noqa: E402

# What the Workshop Tools put next to the compiled files (addon/build.ps1 writes
# the same addoninfo.txt into game/csgo_addons/<addon>/, and the tools pack it).
ADDONINFO = b'"AddonInfo"\r\n{\r\n\t"IsPlayable"\t"0"\r\n}\r\n'


def to_json(v):
    """KV3 value -> JSON-able, with the KV3 type kept visible."""
    if isinstance(v, kv3.Flagged):
        return {"$flag": kv3.FLAG_NAMES.get(v.flag, v.flag), "value": to_json(v.value)}
    if isinstance(v, dict):
        return {k: to_json(x) for k, x in v.items()}
    if isinstance(v, list):
        return [to_json(x) for x in v]
    if isinstance(v, (bytes, bytearray)):
        return {"$binary": bytes(v).hex()}
    if isinstance(v, bool) or v is None or isinstance(v, str):
        return v
    if isinstance(v, (int, float)):
        name = type(v).__name__
        if name in ("int", "float"):
            return v
        return {"$" + name: int(v) if isinstance(v, int) else float(v)}
    return repr(v)


def dump_resource(data: bytes, name: str, as_json: bool, out):
    res = Resource.parse(data)
    out.write("%s: %d bytes, header version %d, resource version %d, %d blocks\n"
              % (name, len(data), res.header_version, res.version, len(res.blocks)))
    for b in res.blocks:
        out.write("  %s  %d bytes\n" % (b.kind, len(b.data)))
    for b in res.blocks:
        out.write("\n== %s ==\n" % b.kind)
        if b.data[:4] in (b"\x05\x33\x56\x4b", b"\x04\x33\x56\x4b", b"\x03\x33\x56\x4b", b"\x02\x33\x56\x4b",
                          b"\x01\x33\x56\x4b"):
            doc = kv3.decode(b.data)
            h = doc.header
            out.write("KV3 v%d, format %s (%s), compression %s\n" % (
                h["version"], h["format"], kv3.FORMAT_NAMES.get(doc.format, "?"),
                {0: "none", 1: "LZ4", 2: "zstd"}.get(h["compression"], h["compression"])))
            if as_json:
                out.write(json.dumps(h, indent=1) + "\n")
            if b.kind == "LaCo" and not as_json:
                out.write(layout.print_xml(doc.root))
            elif b.kind == "SrMa" and not as_json:
                m = doc.root.get("DBITSLC", [])
                out.write("source map: %d entries (offset, line, column)\n" % len(m))
                for e in m[:20]:
                    out.write("  %s\n" % [int(x) for x in e])
                if len(m) > 20:
                    out.write("  ... (--json for all)\n")
            else:
                out.write(json.dumps(to_json(doc.root), indent=1, ensure_ascii=False) + "\n")
        elif b.kind == "DATA":
            try:
                pd = PanoramaData.parse(b.data, res.version)
            except (struct.error, ValueError):
                out.write("(not a Panorama DATA block) %s\n" % b.data[:64].hex())
                continue
            out.write("CRC32 %08x (source CRC32 %08x if the data is what was compiled)\n" % (pd.crc, pd.source_crc()))
            for n, w, h, c in pd.images:
                out.write("image %s %dx%d crc %08x\n" % (n, w, h, c))
            if pd.data:
                out.write("data (%d bytes):\n%s\n" % (len(pd.data), pd.data.decode("utf-8", "replace")))
            else:
                out.write("data: empty\n")
        else:
            out.write("%s\n" % b.data[:256].hex())


def dump_vpk(data: bytes, name: str, out):
    v = vpk.Vpk(data)
    out.write("%s: VPK v%d, %d bytes, tree %d, data %d, archive MD5 %d, other MD5 %d, signature %d\n" % (
        name, v.version, len(data), v.tree_size, v.data_size, v.archive_md5_size, v.other_md5_size,
        v.signature_size))
    for path, (crc, pre, arc, off, length) in v.entries.items():
        out.write("  %-70s crc %08x archive %s offset %d length %d%s\n" % (
            path, crc, "embedded" if arc == vpk.EMBEDDED else arc, off, length, " preload %d" % len(pre) if pre else ""))
    for idx, htype, off, length, digest in v.archive_entries():
        out.write("  hash: archive %d type 0x%04x offset %d length %d %s\n" % (idx, htype, off, length, digest.hex()))
    if v.other_md5:
        o = v.other_md5
        out.write("  tree md5 %s, archive-section md5 %s, whole-file md5 %s\n" % (o[:16].hex(), o[16:32].hex(), o[32:48].hex()))
    for note in v.verify():
        out.write("  note: %s\n" % note)
    out.write("  checksums OK (everything this file lets us check)\n")


def cmd_dump(args):
    with open(args.file, "rb") as f:
        data = f.read()
    if data[:4] == struct.pack("<I", vpk.SIGNATURE):
        dump_vpk(data, args.file, sys.stdout)
        if args.entry:
            v = vpk.Vpk(data)
            dump_resource(v.read(args.entry), args.entry, args.json, sys.stdout)
    else:
        dump_resource(data, args.file, args.json, sys.stdout)


def cmd_build(args):
    if args.lz4:
        kv3.LZ4_MODE = args.lz4
    mode = kv3.LZ4_MODE
    if mode == "auto":
        mode = "hc (system liblz4, like Valve)" if lz4.have_hc() else "fast (pure Python; no liblz4 found)"
    print("LZ4 compression: %s" % mode)
    files = compiler.compile_addon(args.addon_dir, args.name)
    if args.out_dir:
        for rel, data in files.items():
            path = os.path.join(args.out_dir, rel)
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "wb") as f:
                f.write(data)
        print("loose files in %s" % args.out_dir)
    if args.output:
        packed = dict(files)
        if not args.no_addoninfo:
            packed["addoninfo.txt"] = ADDONINFO
        blob = vpk.build(packed)
        vpk.Vpk(blob).verify()
        for rel, data in files.items():  # read back what we wrote
            if vpk.Vpk(blob).read(rel) != data:
                raise SystemExit("VPK read-back mismatch for %s" % rel)
        os.makedirs(os.path.dirname(os.path.abspath(args.output)), exist_ok=True)
        with open(args.output, "wb") as f:
            f.write(blob)
        print("wrote %s (%d bytes, %d files)" % (args.output, len(blob), len(packed)))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd")
    d = sub.add_parser("dump", aliases=["decompile"], help="print a compiled resource or VPK")
    d.add_argument("file")
    d.add_argument("--entry", help="for a VPK: also dump this entry")
    d.add_argument("--json", action="store_true", help="KV3 blocks as full JSON")
    d.set_defaults(func=cmd_dump)

    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] not in ("dump", "decompile", "-h", "--help"):
        argv = ["build"] + argv
    b = sub.add_parser("build", help="compile an addon folder (the default command)")
    b.add_argument("addon_dir", help="folder containing panorama/ (e.g. addon)")
    b.add_argument("-o", "--output", help="VPK to write (e.g. build/csrs_ui/csrs_ui.vpk)")
    b.add_argument("--out-dir", help="also write the loose compiled files here")
    b.add_argument("--name", default="csrs_ui", help="addon name recorded in the resources (default csrs_ui)")
    b.add_argument("--lz4", choices=["auto", "hc", "fast"],
                   help="auto (default): LZ4 HC 12 via system liblz4 like Valve, else pure-Python LZ4")
    b.add_argument("--no-addoninfo", action="store_true", help="do not add addoninfo.txt to the VPK")
    b.set_defaults(func=cmd_build)
    args = ap.parse_args(argv)
    if not getattr(args, "func", None):
        ap.print_help()
        return 2
    if args.func is cmd_build and not (args.output or args.out_dir):
        ap.error("give -o FILE.vpk and/or --out-dir DIR")
    try:
        args.func(args)
    except (compiler.CompileError, layout.LayoutError, ValueError) as e:
        print("error: %s" % e, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
