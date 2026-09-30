"""Turn Panorama sources into compiled resources (vxml_c / vcss_c).

Block set, versions and the RED2 (resource edit info) contents mirror the
prophunt_info.vxml_c / .vcss_c files built by the CS2 Workshop Tools on
2026-09-28 (a custom_hud_layout addon), with our own paths, CRCs and
references filled in:

  vxml_c: resource version 3, blocks RED2, DATA, LaCo
  vcss_c: resource version 3, blocks RED2, DATA, SrMa

RED2 (KV3, same key order as Valve's):
  m_InputDependencies            the source (with its CRC32) and the optional
                                 ".vxml" / ".vcss" override that does not exist,
                                 sorted by name, search path "csgo_addons/<addon>"
  m_AdditionalInputDependencies  []
  m_ArgumentDependencies         [___OverrideInputData___ BinaryBlobArg 0 0]
  m_SpecialDependencies          compiler version identifiers (CompilePanorama):
                                 layout compiler 16 / style compiler 11, and
                                 "Panorama Preprocessor Presence/Version" 0 (an
                                 addon has no panorama/preprocessor_config.txt)
  m_SpecialInputDependencies, m_AdditionalRelatedFiles, m_ChildResourceList  []
  m_WeakReferenceList            every s2r:// path used, sorted, flag resource_name
  m_SearchableUserData           { IsChildResource: 0 }
  m_SubassetReferences, m_SubassetDefinitions  null
"""

from __future__ import annotations

import os
import zlib

from . import kv3, layout, style
from .resource import Block, PanoramaData, Resource

RESOURCE_VERSION = 3
LAYOUT_COMPILER_VERSION = 16
STYLE_COMPILER_VERSION = 11
PREPROCESSOR_VERSION = 0


class CompileError(ValueError):
    pass


def _input_dep(rel, crc, exists):
    return {
        "m_RelativeFilename": rel,
        "m_SearchPath": None,  # filled in by red2()
        "m_nFileCRC": kv3.UInt32(crc),
        "m_bOptional": not exists,
        "m_bFileExists": exists,
        "m_bIsGameFile": False,
    }


def _special(name, fingerprint):
    return {
        "m_String": name,
        "m_CompilerIdentifier": "CompilePanorama",
        "m_nFingerprint": kv3.UInt32(fingerprint),
        "m_nUserData": kv3.Int64(0),
    }


def red2(source_rel, source_crc, override_ext, specials, references, search_path):
    """The RED2 KV3 tree for one compiled Panorama file."""
    base = source_rel.rsplit(".", 1)[0]
    deps = [_input_dep(source_rel, source_crc, True), _input_dep(base + override_ext, 0, False)]
    deps.sort(key=lambda d: d["m_RelativeFilename"])
    for d in deps:
        d["m_SearchPath"] = search_path
    return {
        "m_InputDependencies": deps,
        "m_AdditionalInputDependencies": [],
        "m_ArgumentDependencies": [{
            "m_ParameterName": "___OverrideInputData___",
            "m_ParameterType": "BinaryBlobArg",
            "m_nFingerprint": kv3.Int64(0),
            "m_nFingerprintDefault": kv3.Int64(0),
        }],
        "m_SpecialDependencies": sorted(specials, key=lambda s: s["m_String"]),
        "m_SpecialInputDependencies": [],
        "m_AdditionalRelatedFiles": [],
        "m_ChildResourceList": [],
        "m_WeakReferenceList": [kv3.Flagged(r, 2) for r in sorted(set(references))],
        "m_SearchableUserData": {"IsChildResource": kv3.Int64(0)},
        "m_SubassetReferences": None,
        "m_SubassetDefinitions": None,
    }


LAYOUT_SPECIALS = [
    _special("Panorama Layout Compiler Version", LAYOUT_COMPILER_VERSION),
    _special("Panorama Preprocessor Presence/Version", PREPROCESSOR_VERSION),
]
STYLE_SPECIALS = [
    _special("Panorama Preprocessor Presence/Version", PREPROCESSOR_VERSION),
    _special("Panorama Style Compiler Version", STYLE_COMPILER_VERSION),
]


def compiled_name(rel):
    """panorama/layout/x.xml -> panorama/layout/x.vxml_c (and .css -> .vcss_c)."""
    base, ext = os.path.splitext(rel)
    return base + {".xml": ".vxml_c", ".css": ".vcss_c"}[ext.lower()]


def compile_layout(source: bytes, rel: str, addon: str) -> tuple[bytes, list[str]]:
    """Compile one layout. Returns (vxml_c bytes, references)."""
    try:
        text = source.decode("utf-8")
    except UnicodeDecodeError as e:
        raise CompileError("%s: not UTF-8 (%s)" % (rel, e))
    compiled = layout.compile_layout(text, rel)
    edit_info = red2(rel, zlib.crc32(source), ".vxml", LAYOUT_SPECIALS, compiled.references, "csgo_addons/" + addon)
    res = Resource(RESOURCE_VERSION, [
        Block("RED2", kv3.encode(edit_info)),
        Block("DATA", PanoramaData.build(source, b"").serialize(RESOURCE_VERSION)),
        Block("LaCo", kv3.encode(compiled.ast)),
    ])
    return res.serialize(), compiled.references


def compile_style(source: bytes, rel: str, addon: str) -> tuple[bytes, list[str]]:
    """Compile one stylesheet. Returns (vcss_c bytes, references)."""
    try:
        text = source.decode("utf-8")
    except UnicodeDecodeError as e:
        raise CompileError("%s: not UTF-8 (%s)" % (rel, e))
    compiled = style.compile_style(text, rel)
    edit_info = red2(rel, zlib.crc32(source), ".vcss", STYLE_SPECIALS, compiled.references, "csgo_addons/" + addon)
    res = Resource(RESOURCE_VERSION, [
        Block("RED2", kv3.encode(edit_info)),
        Block("DATA", PanoramaData.build(source, compiled.text).serialize(RESOURCE_VERSION)),
        Block("SrMa", kv3.encode(compiled.srma())),
    ])
    return res.serialize(), compiled.references


def compile_addon(addon_dir: str, addon: str, log=print) -> dict:
    """Compile every panorama/layout/**/*.xml and panorama/styles/**/*.css under
    `addon_dir`. Returns {archive path: compiled bytes}."""
    pano = os.path.join(addon_dir, "panorama")
    if not os.path.isdir(pano):
        raise CompileError("%s has no panorama/ folder" % addon_dir)
    sources = []
    for sub, ext in (("layout", ".xml"), ("styles", ".css")):
        for dirpath, _, names in os.walk(os.path.join(pano, sub)):
            for n in names:
                if n.lower().endswith(ext):
                    full = os.path.join(dirpath, n)
                    sources.append(os.path.relpath(full, addon_dir).replace(os.sep, "/"))
    if not sources:
        raise CompileError("no .xml or .css under %s" % pano)
    sources.sort()
    source_set = {s.lower() for s in sources}

    out = {}
    all_refs = {}
    for rel in sources:
        with open(os.path.join(addon_dir, rel), "rb") as f:
            src = f.read()
        if rel.endswith(".xml"):
            data, refs = compile_layout(src, rel, addon)
        else:
            data, refs = compile_style(src, rel, addon)
        out[compiled_name(rel)] = data
        all_refs[rel] = refs
        log("compiled %-50s -> %s (%d bytes)" % (rel, compiled_name(rel), len(data)))

    # Reference checks: our own stylesheets must exist, images cannot be ours.
    for rel, refs in all_refs.items():
        for r in refs:
            stem = r[:-2] if r.endswith("_c") else r
            base, ext = os.path.splitext(stem)
            if ext == ".vcss" and base.startswith("panorama/styles/custom_game/"):
                if (base + ".css").lower() not in source_set:
                    raise CompileError("%s includes %s but %s.css is not in the addon" % (rel, r, base))
            if base.startswith("panorama/images/"):
                for src_ext in (".svg", ".png", ".psd", ".tga", ".jpg"):
                    guess = base[:-4] if base.endswith("_png") else base
                    if os.path.exists(os.path.join(addon_dir, guess + src_ext)):
                        raise CompileError("%s uses %s, an image inside the addon; compiling images is not "
                                           "supported (use a game image)" % (rel, r))
    return out
