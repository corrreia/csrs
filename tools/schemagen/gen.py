#!/usr/bin/env python3
"""csrs schema + game event code generator.

Regenerates, deterministically, from the inputs in `schema/`:

  crates/csrs/src/schema/mod.rs      module root (docs, re-exports)
  crates/csrs/src/schema/enums.rs    schema enums as integer newtypes
  crates/csrs/src/schema/classes.rs  schema classes as typed pointer wrappers
  crates/csrs/src/events.rs          typed game events

`crates/csrs/src/schema/runtime.rs` (the accessor runtime) and
`crates/csrs/src/schema/tests.rs` are hand-written and not touched here.

Inputs:
  schema/server.json          Source2SchemaDumper output for the server module
  the game's core, game and mod .gameevents files (KeyValues event definitions)

The .gameevents files are Valve's and are not in this repository. gen.py
downloads them from SteamTracking/GameTracking-CS2 at GAMEEVENTS_COMMIT into
schema/gameevents/ (ignored by git), checks each one against GAMEEVENTS_BLOBS,
and reuses that copy on later runs. After a CS2 update that changes events,
point GAMEEVENTS_COMMIT at a newer GameTracking-CS2 commit and update
GAMEEVENTS_BLOBS to match:
  gh api 'repos/SteamTracking/GameTracking-CS2/contents/<path>?ref=<commit>' --jq .sha

Only event names, key names and key types are read from those files. Their
comments are not copied into the generated code.

Usage: python3 tools/schemagen/gen.py   (Python 3.8+, stdlib only)
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import sys
import urllib.request
from collections import OrderedDict

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
SCHEMA_JSON = os.path.join(ROOT, "schema", "server.json")
EVENT_FILES = ["game.gameevents", "core.gameevents", "mod.gameevents"]  # first definition wins, later files add keys
EVENT_DIR = os.path.join(ROOT, "schema", "gameevents")
GAMEEVENTS_REPO = "SteamTracking/GameTracking-CS2"
GAMEEVENTS_COMMIT = "b73cfdeb35e48bb20a5e6b2edc8ee3aad14dcf39"  # 2026-10-28
GAMEEVENTS_PATHS = {
    "core.gameevents": "game/core/pak01_dir/resource/core.gameevents",
    "game.gameevents": "game/csgo/pak01_dir/resource/game.gameevents",
    "mod.gameevents": "game/csgo/pak01_dir/resource/mod.gameevents",
}
# Git blob ids of the files at GAMEEVENTS_COMMIT, so every download is checked byte for byte.
GAMEEVENTS_BLOBS = {
    "core.gameevents": "f3764e22bbeb55c468eac6bf4d1e15b58395ef68",
    "game.gameevents": "7a3ba802fe1cbbb28bdb07668754b9b526d91abb",
    "mod.gameevents": "79cd715f3e5d7750a9a9c19f3142bbe1c90f9662",
}
OUT_SCHEMA = os.path.join(ROOT, "crates", "csrs", "src", "schema")
OUT_EVENTS = os.path.join(ROOT, "crates", "csrs", "src", "events.rs")
OUT_LAYOUT = os.path.join(ROOT, "crates", "csrs", "src", "testing", "layout.txt")

RUST_KEYWORDS = {
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
    "trait", "true", "type", "unsafe", "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box",
    "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen", "union",
}

# ---------------------------------------------------------------------------
# Scope (which classes get wrappers)
# ---------------------------------------------------------------------------

# Extra roots besides every class deriving from CEntityInstance (same idea as
# CounterStrikeSharp): damage info and VData (weapon/pawn data) classes.
EXTRA_ROOTS = [
    "CTakeDamageInfo", "CTakeDamageResult", "CEntitySubclassVDataBase", "CFiringModeFloat", "CFiringModeInt",
    "CSkillFloat", "CSkillInt", "CRangeFloat",
]
EXTRA_ROOT_SUBSTRINGS = ["VData"]

# Classes never generated (and fields of these types skipped). Pulse (visual
# scripting) internals are huge and useless to plugins.
SKIP_CLASS_PREFIXES = ("CExampleSchema", "CTestPulse", "CPulse", "CBasePulseGraphInstance", "PulseRuntime", "CPulseCell", "SignatureOutflow_", "OutflowWithRequirements_t",
                       "PulseSelectorOutflowList_t", "PulseNodeDynamicOutflows_t")

# ---------------------------------------------------------------------------
# Type mapping
# ---------------------------------------------------------------------------

BUILTINS = {
    "bool": ("bool", 1),
    "char": ("i8", 1),
    "int8": ("i8", 1),
    "uint8": ("u8", 1),
    "int16": ("i16", 2),
    "uint16": ("u16", 2),
    "int32": ("i32", 4),
    "uint32": ("u32", 4),
    "int64": ("i64", 8),
    "uint64": ("u64", 8),
    "float32": ("f32", 4),
    "float64": ("f64", 8),
}

# Atomic types with a fixed, plain layout: schema name -> (rust type, size)
ATOMIC_POD = {
    "Vector": ("Vector", 12),
    "VectorWS": ("Vector", 12),
    "QAngle": ("QAngle", 12),
    "RotationVector": ("Vector", 12),
    "Vector2D": ("Vector2D", 8),
    "Vector4D": ("Vector4D", 16),
    "Quaternion": ("Quaternion", 16),
    "Color": ("Color", 4),
    "CUtlStringToken": ("u32", 4),
    "CEntityIndex": ("i32", 4),
    "CPlayerSlot": ("i32", 4),
    "CSplitScreenSlot": ("i32", 4),
    "WorldGroupId_t": ("u32", 4),
}
# Atomic types read as a leading float (CSS does the same).
ATOMIC_LEADING_F32 = {"CNetworkedQuantizedFloat": 8}
# Atomic types whose first member is a `const char *`.
ATOMIC_STRINGS = {"CUtlString", "CUtlSymbolLarge", "CGlobalSymbol", "CGameSoundEventName"}
# Containers that start with a CUtlVector (`{ int m_Size; T *m_pMemory; int m_nAllocationCount; ... }`).
# CUtlVectorEmbeddedNetworkVar / the 96-byte CNetworkUtlVectorBase add change-tracking state after it.
VECTOR_TEMPLATES = {"CUtlVector", "CNetworkUtlVectorBase", "CUtlVectorEmbeddedNetworkVar", "CUtlVectorFixedGrowable"}


class TypeInfo:
    """How a schema type maps to Rust.

    kind: 'value'   -> `get::<value_ty>` / `set::<value_ty>` (getter returns `out`, setter takes `inp`)
          'embedded'-> getter returns Option<Class> pointing at obj+offset
          'vector'  -> getter returns UtlVector<elem>
          'array'   -> getter returns Array<elem> (count)
          'fstring' -> char[N]: String getter, &str setter
    """

    def __init__(self, kind, cname, value_ty=None, out=None, inp=None, size=None, deps=(), count=None, elem=None,
                 set_expr=None):
        self.kind = kind
        self.cname = cname  # C-ish type name for docs
        self.value_ty = value_ty
        self.out = out
        self.inp = inp  # setter parameter type, None = read-only
        self.set_expr = set_expr  # expression converting `v` into value_ty's In (default: `v`)
        self.size = size  # element size when usable inside arrays/vectors
        self.deps = set(deps)
        self.count = count
        self.elem = elem


class Schema:
    def __init__(self, path):
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
        self.info = data.get("game_info", {})
        self.defs = data["defs"]
        # Canonical definition per name: the server module's copy wins.
        canon = {}
        for i, d in enumerate(self.defs):
            if d["type"] not in ("class", "enum"):
                continue
            prev = canon.get(d["name"])
            if prev is None or (d.get("scope") == "libserver.so" and self.defs[prev].get("scope") != "libserver.so"):
                canon[d["name"]] = i
        self.classes = {n: self.defs[i] for n, i in canon.items() if self.defs[i]["type"] == "class"}
        self.enums = {n: self.defs[i] for n, i in canon.items() if self.defs[i]["type"] == "enum"}
        self.has_network_meta = any(
            t.get("name") == "MNetworkEnable"
            for c in self.classes.values()
            for m in c.get("traits", {}).get("members", [])
            for t in m["traits"].get("metatags", [])
        )
        self.children = {}
        for n in sorted(self.classes):
            b = self.base(n)
            if b:
                self.children.setdefault(b, []).append(n)

    def ref(self, idx):
        return self.defs[idx]

    def base(self, name):
        c = self.classes.get(name)
        if not c:
            return None
        b = c.get("traits", {}).get("baseclasses", [])
        if not b:
            return None
        return self.defs[b[0]["ref_idx"]]["name"]

    def members(self, name):
        return self.classes[name].get("traits", {}).get("members", [])

    def is_entity(self, name):
        seen = 0
        while name and seen < 64:
            if name == "CEntityInstance":
                return True
            name = self.base(name)
            seen += 1
        return False

    def descendants(self, name):
        out = []
        stack = list(self.children.get(name, []))
        while stack:
            n = stack.pop()
            out.append(n)
            stack.extend(self.children.get(n, []))
        return out

    def boxed(self, name):
        """GameTime_t & co: single builtin m_Value, flagged as boxed."""
        c = self.classes.get(name)
        if not c:
            return None
        tags = {t["name"] for t in c.get("traits", {}).get("metatags", [])}
        if not tags & {"MIsBoxedIntegerType", "MIsBoxedFloatType"}:
            return None
        ms = c.get("traits", {}).get("members", [])
        if len(ms) != 1 or ms[0]["offset"] != 0:
            return None
        st = ms[0]["traits"]["subtype"]
        if st["type"] == "ref" and self.defs[st["ref_idx"]]["type"] == "builtin":
            return self.defs[st["ref_idx"]]["name"]
        return None


def rust_class_name(name):
    return name.replace("::", "")


def skip_class(name):
    return name.startswith(SKIP_CLASS_PREFIXES)


def enum_repr(e):
    size = e["size"]
    signed = any(f["value"] < 0 for f in e.get("traits", {}).get("fields", []))
    return {1: "i8" if signed else "u8", 2: "i16" if signed else "u16", 4: "i32" if signed else "u32",
            8: "i64" if signed else "u64"}[size]


def resolve(s: Schema, st, as_elem=False):
    """Map a schema subtype to TypeInfo, or None if unsupported."""
    t = st["type"]
    if t == "ref":
        d = s.ref(st["ref_idx"])
        name = d["name"]
        if d["type"] == "builtin":
            if name not in BUILTINS:
                return None
            ty, size = BUILTINS[name]
            return TypeInfo("value", name, ty, ty, ty, size)
        if d["type"] == "enum":
            e = s.enums.get(name)
            if not e:
                return None
            rn = rust_class_name(name)
            return TypeInfo("value", name, rn, rn, rn, e["size"], deps=[("enum", name)])
        if d["type"] == "class":
            b = s.boxed(name)
            if b and b in BUILTINS:
                ty, size = BUILTINS[b]
                return TypeInfo("value", name, ty, ty, ty, size)
            if skip_class(name) or name not in s.classes:
                return None
            rn = rust_class_name(name)
            return TypeInfo("embedded", name, out=f"Option<{rn}>", deps=[("class", name)])
        return None
    if t == "ptr":
        inner = st["subtype"]
        if inner["type"] == "ref":
            d = s.ref(inner["ref_idx"])
            if d["type"] == "class" and d["name"] in s.classes and not skip_class(d["name"]) and not s.boxed(d["name"]):
                rn = rust_class_name(d["name"])
                return TypeInfo("value", d["name"] + "*", f"Ptr<{rn}>", f"Option<{rn}>", None, 8,
                                deps=[("class", d["name"]), ("pointee", d["name"])])
            if d["type"] == "builtin" and d["name"] == "char":
                return TypeInfo("value", "char*", "CStr", "String", None, 8)
        return None
    if t == "atomic":
        name = st["name"]
        base = name.split("<")[0].strip()
        tmpl = st.get("template") or []
        if name in ATOMIC_POD:
            ty, size = ATOMIC_POD[name]
            if st.get("size") not in (None, size):
                return None
            return TypeInfo("value", name, ty, ty, ty, size)
        if name in ATOMIC_LEADING_F32:
            if as_elem:
                return None
            return TypeInfo("value", name, "f32", "f32", "f32", None)
        if name in ATOMIC_STRINGS:
            return TypeInfo("value", name, "CStr", "String", None, 8)
        if name == "CEntityHandle":
            return TypeInfo("value", name, "EntityHandle", "Option<Entity>", "Option<Entity>", 4)
        if base == "CHandle" and len(tmpl) == 1 and tmpl[0]["type"] == "ref":
            d = s.ref(tmpl[0]["ref_idx"])
            if d["type"] == "class" and d["name"] in s.classes and s.is_entity(d["name"]) and not skip_class(d["name"]):
                rn = rust_class_name(d["name"])
                return TypeInfo("value", name, f"Handle<{rn}>", f"Option<{rn}>", f"Option<&{rn}>", 4,
                                deps=[("class", d["name"])], set_expr="v.copied()")
            return None
        if base in VECTOR_TEMPLATES and len(tmpl) >= 1 and (st.get("size") or 0) >= 24 and not as_elem:
            e = resolve(s, tmpl[0], as_elem=True)
            if e is not None and e.kind == "embedded":
                rn = rust_class_name(e.cname)
                return TypeInfo("svector", name, out=f"StructVector<{rn}>", deps=e.deps)
            if e is None or e.kind != "value" or e.size is None:
                return None
            return TypeInfo("vector", name, out=f"UtlVector<{e.value_ty}>", deps=e.deps, elem=e)
        return None
    if t == "fixed_array":
        if as_elem:
            return None
        inner = st["subtype"]
        count = st["count"]
        if inner["type"] == "ref" and s.ref(inner["ref_idx"]).get("name") == "char" and s.ref(inner["ref_idx"])["type"] == "builtin":
            return TypeInfo("fstring", f"char[{count}]", out="String", inp="&str", count=count)
        e = resolve(s, inner, as_elem=True)
        if e is not None and e.kind == "embedded":
            rn = rust_class_name(e.cname)
            return TypeInfo("sarray", f"{e.cname}[{count}]", out=f"StructArray<{rn}>", deps=e.deps, count=count)
        if e is None or e.kind != "value" or e.size is None or e.size != st.get("element_size", e.size):
            return None
        return TypeInfo("array", f"{e.cname}[{count}]", out=f"Array<{e.value_ty}>", deps=e.deps, count=count, elem=e)
    return None


# ---------------------------------------------------------------------------
# Naming
# ---------------------------------------------------------------------------

HUNGARIAN = re.compile(r"^m_(fl|a|n|i|isz|vec|us|u|ub|un|sz|b|f|clr|h|ang|af|ch|q|p|v|arr|bv|e|s)([A-Z])")


def snake(s):
    s = re.sub(r"([A-Z]+)([A-Z][a-z])", r"\1_\2", s)
    s = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", s)
    s = re.sub(r"[^A-Za-z0-9_]", "_", s).lower()
    s = re.sub(r"_+", "_", s).strip("_")
    return s


def fix_ident(s):
    if not s:
        s = "field"
    if s[0].isdigit():
        s = "n" + s
    if s in RUST_KEYWORDS:
        s += "_"
    return s


def clean_name(field):
    """CounterStrikeSharp-style: drop `m_` and the lowercase hungarian prefix, then snake_case."""
    stripped = HUNGARIAN.sub(r"\2", field)
    if stripped == field and field.startswith("m_"):
        stripped = field[2:]
    # embedded components named after their class: m_CBodyComponent -> body_component
    stripped = re.sub(r"^C([A-Z][a-z])", r"\1", stripped)
    return fix_ident(snake(stripped))


def plain_name(field):
    return fix_ident(snake(field[2:] if field.startswith("m_") else field))


RESERVED_METHODS = {"from_ptr", "as_ptr", "cast", "from_entity", "as_entity", "field_ptr", "class_name"}


def assign_names(fields):
    """fields: list of raw schema names -> dict raw -> getter ident (deterministic)."""
    first = {}
    for f in fields:
        first.setdefault(clean_name(f), []).append(f)
    names = {}
    for f in fields:
        n = clean_name(f)
        if len(first[n]) > 1:
            n = plain_name(f)
        names[f] = n
    # Resolve remaining clashes (incl. getter vs another field's setter, reserved).
    used = set()
    out = {}
    for f in fields:
        n = names[f]
        base = n
        i = 2
        while n in used or n in RESERVED_METHODS or ("set_" + n) in used or (n.startswith("set_") and n[4:] in used):
            n = f"{base}_{i}"
            i += 1
        used.add(n)
        used.add("set_" + n)
        out[f] = n
    return out


def doc_escape(s):
    return s.replace("\r", "").replace("*/", "* /").strip()


# ---------------------------------------------------------------------------
# Class selection
# ---------------------------------------------------------------------------


def select_classes(s: Schema):
    roots = set()
    for n in s.classes:
        if skip_class(n):
            continue
        if s.is_entity(n) or n in EXTRA_ROOTS or any(x in n for x in EXTRA_ROOT_SUBSTRINGS):
            roots.add(n)
    selected = set()
    enums = set()
    work = sorted(roots)
    while work:
        n = work.pop()
        if n in selected or n not in s.classes or skip_class(n):
            continue
        selected.add(n)
        b = s.base(n)
        if b:
            work.append(b)
        for m in s.members(n):
            ti = resolve(s, m["traits"]["subtype"])
            if ti is None:
                continue
            for kind, dep in ti.deps:
                if kind == "class":
                    work.append(dep)
                elif kind == "enum":
                    enums.add(dep)
                elif kind == "pointee":
                    # the object behind a `Base *` is usually a derived class
                    work.extend(d for d in s.descendants(dep) if not skip_class(d))
    return selected, enums


# Enums nobody references from a generated class are still emitted (they are
# useful on their own: buttons, flags, hit groups, disconnect reasons...),
# except engine/tool internals matching these name prefixes.
SKIP_ENUM_PREFIXES = (
    "Particle", "PF", "Pulse", "Nm", "CNm", "Anim", "VMix", "Sos", "Snd", "SpriteCard", "Render", "Rs", "VPhysX",
    "IK", "Ik", "Morph", "Noise", "Foot", "Choice", "Blend", "Bone", "Binary", "EGC", "ECsgoGC", "GC", "Choreo",
    "Target", "Orientation", "Stance", "VectorExpression", "VectorFloatExpression", "ScalarExpression", "Texture",
    "Upscaler", "Vertex", "Mesh", "Material", "Matterial", "Decal", "Bloom", "Blur", "Seq", "Fuse", "Detail",
    "Debug", "CDebugOverlay", "Scene", "ESceneObject", "ESceneView", "Preview", "Timeline", "Jiggle", "Hierarchy",
    "Hitbox", "InputLayout", "Aggregate", "CAnimationGraph", "Handshake", "Damping", "Dampening", "Solve",
    "Linear", "Pose", "ModelBone", "ModelMesh", "ModelSkeleton", "ModelHitbox", "ModelConfig", "Snapshot",
    "EDemo", "ETEProtobuf", "EBase", "ECSPrediction", "ECstrike15", "ESource2PlayStats", "EProtoDebug", "ESOMsg",
    "CVSoundFormat", "EVsnd", "EWaveform", "EMidi", "OnFrame", "ResetCycle", "FacingMode", "Velocity", "PlayBack",
    "Step", "StateAction", "SelectorTag", "ExternalAnimGraph", "LatchDirty", "MissingParent", "Prefetch",
    "RTProxy", "PermModelInfo", "Phys", "ClosestPoint", "BBoxVolume", "Aim", "JumpCorrection", "Relative",
    "Voice", "SaveRestore", "Set", "Test", "PetGround", "fieldtype", "MeshDraw", "Shatter", "ESilhouette",
    "EIKEnd", "EProcedural", "EPulse", "EHaptic", "EClientReporting", "EInitSystem", "EMode_t", "EQueryCvar",
    "EUnlockStyle", "ECommunity", "EGCItem", "Bidirectional", "CLC_", "NET_", "SVC_", "ESplitScreen",
    "DIALOG_TYPE", "SignonState", "HorizJustification", "VertJustification", "LayoutPosition", "LessonPanel",
    "AnimGraph", "AnimParam", "Blend2D", "CAnimation", "SolveIK", "TagActionStatus", "SceneStats",
    "GameAnimEvent", "GPUParticle", "InheritableBool", "HitboxLerp", "JointAxis", "WorldTextPanel",
    "ViewFade", "Standard", "TextureRepetition", "TimelineCompression", "eSpline", "eRoll", "Flex",
)


def select_enums(s: Schema, used):
    return {n for n in s.enums if n in used or not n.startswith(SKIP_ENUM_PREFIXES)}


# ---------------------------------------------------------------------------
# Emit: enums
# ---------------------------------------------------------------------------

HEADER = "// @generated by tools/schemagen/gen.py -- do not edit by hand.\n"


def emit_enums(s: Schema, wanted):
    out = [HEADER, "//! Schema enums as integer newtypes (any value is valid; consts name the known ones).\n\n",
           "use super::runtime::*;\n\n"]
    count = 0
    for name in sorted(wanted, key=rust_class_name):
        e = s.enums[name]
        rn = rust_class_name(name)
        repr_ = enum_repr(e)
        fields = e.get("traits", {}).get("fields", [])
        bits = e["size"] * 8
        out.append(f"/// `{name}` ({repr_})\n")
        out.append("#[repr(transparent)]\n#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]\n")
        out.append(f"pub struct {rn}(pub {repr_});\n")
        seen = set()
        items = []
        for f in fields:
            iname = f["name"]
            if not re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", iname) or iname in seen:
                continue
            if iname in RUST_KEYWORDS:
                iname += "_"
            seen.add(iname)
            v = f["value"]
            # wrap into the repr's range
            if repr_.startswith("u"):
                v &= (1 << bits) - 1
            items.append((iname, v, f["value"]))
        out.append(f"impl {rn} {{\n")
        for iname, v, _ in items:
            out.append(f"    pub const {iname}: Self = Self({v});\n")
        out.append("}\n")
        table = ", ".join(f"({raw}, \"{iname}\")" for iname, _, raw in items)
        out.append(f"enum_impls!({rn}, {repr_}, [{table}]);\n\n")
        count += 1
    return "".join(out), count


# ---------------------------------------------------------------------------
# Emit: classes
# ---------------------------------------------------------------------------


# Value types with a non-generic accessor pair in runtime.rs (get_x / set_x).
PRIM_HELPERS = {"bool": "bool", "i8": "i8", "u8": "u8", "i16": "i16", "u16": "u16", "i32": "i32", "u32": "u32",
                "i64": "i64", "u64": "u64", "f32": "f32", "f64": "f64", "Vector": "vector", "Color": "color"}


def emit_classes(s: Schema, selected):
    out = [HEADER,
           "//! Schema classes as typed pointer wrappers. Offsets are resolved at runtime by name.\n\n",
           "use super::runtime::*;\nuse super::enums::*;\nuse crate::entity::{Entity, Vector};\n\n"]
    stats = {"classes": 0, "fields": 0, "skipped": {}, "getters": 0, "setters": 0}
    for name in sorted(selected, key=rust_class_name):
        rn = rust_class_name(name)
        c = s.classes[name]
        base = s.base(name)
        is_ent = s.is_entity(name)
        bases = c.get("traits", {}).get("baseclasses", [])
        doc = [f"`{name}`"]
        chain = []
        b = base
        while b:
            chain.append(b)
            b = s.base(b)
        if chain:
            doc.append(" : " + " : ".join(f"`{x}`" for x in chain))
        extra = [s.ref(x["ref_idx"])["name"] for x in bases[1:]]
        if extra:
            doc.append(" (also derives from " + ", ".join(f"`{x}`" for x in extra) + ")")
        if base and base in selected:
            out.append(f"class!(#[doc = \"{''.join(doc)}\"] {rn}, \"{name}\", {rust_class_name(base)});\n")
        else:
            out.append(f"class!(#[doc = \"{''.join(doc)}\"] {rn}, \"{name}\");\n")
        if is_ent:
            out.append(f"entity_class!({rn});\n")
        stats["classes"] += 1

        members = [m for m in s.members(name) if not m["name"].startswith("__")]
        emitted = []
        for m in members:
            ti = resolve(s, m["traits"]["subtype"])
            if ti is None or any(k in ("class",) and (d not in selected) for k, d in ti.deps):
                st = m["traits"]["subtype"]
                key = st["type"] if st["type"] != "atomic" else "atomic:" + st["name"].split("<")[0].strip()
                if st["type"] == "ref":
                    key = "ref:" + s.ref(st["ref_idx"])["type"]
                stats["skipped"][key] = stats["skipped"].get(key, 0) + 1
                continue
            emitted.append((m, ti))
        if not emitted:
            continue
        names = assign_names([m["name"] for m, _ in emitted])
        if s.has_network_meta:
            def notify_of(m):
                return is_ent and any(t["name"] == "MNetworkEnable" for t in m["traits"].get("metatags", []))
        else:
            def notify_of(m):
                return is_ent
        # One offset table per class (a few hundred statics instead of one per accessor).
        table = f"F_{rn}"
        out.append(f"static {table}: [Field; {len(emitted)}] = [\n")
        for m, _ in emitted:
            out.append(f"    Field::new(\"{name}\", \"{m['name']}\"),\n")
        out.append("];\n")
        out.append(f"impl {rn} {{\n")
        for idx, (m, ti) in enumerate(emitted):
            f = m["name"]
            g = names[f]
            at = f"self.0, &{table}, {idx}"
            notify = "true" if notify_of(m) else "false"
            stats["fields"] += 1
            out.append(f"    /// `{f}`: `{ti.cname}`\n")
            if ti.kind == "value":
                prim = PRIM_HELPERS.get(ti.value_ty)
                if prim:
                    out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ get_{prim}({at}) }}\n")
                elif ti.value_ty == "CStr":
                    out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ get_str({at}) }}\n")
                else:
                    out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ get::<{ti.value_ty}>({at}) }}\n")
                stats["getters"] += 1
                if ti.inp:
                    ve = ti.set_expr or "v"
                    if prim:
                        out.append(f"    #[inline] pub fn set_{g}(&self, v: {ti.inp}) -> bool {{ set_{prim}({at}, {ve}, {notify}) }}\n")
                    else:
                        out.append(f"    #[inline] pub fn set_{g}(&self, v: {ti.inp}) -> bool {{ set::<{ti.value_ty}>({at}, {ve}, {notify}) }}\n")
                    stats["setters"] += 1
            elif ti.kind == "embedded":
                out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ embedded({at}) }}\n")
                stats["getters"] += 1
            elif ti.kind == "vector":
                out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ utl_vector({at}) }}\n")
                stats["getters"] += 1
            elif ti.kind == "array":
                out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ array({at}, {ti.count}, {notify}) }}\n")
                stats["getters"] += 1
            elif ti.kind == "svector":
                out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ struct_vector({at}) }}\n")
                stats["getters"] += 1
            elif ti.kind == "sarray":
                out.append(f"    #[inline] pub fn {g}(&self) -> {ti.out} {{ struct_array({at}, {ti.count}) }}\n")
                stats["getters"] += 1
            elif ti.kind == "fstring":
                out.append(f"    #[inline] pub fn {g}(&self) -> String {{ get_fixed_str({at}, {ti.count}) }}\n")
                out.append(f"    #[inline] pub fn set_{g}(&self, v: &str) -> bool {{ set_fixed_str({at}, {ti.count}, v, {notify}) }}\n")
                stats["getters"] += 1
                stats["setters"] += 1
        out.append("}\n")
    out.append("\n")
    return "".join(out), stats


def emit_mod(s: Schema, stats, n_enums):
    v = s.info.get("PatchVersion", "?").strip()
    rev = s.info.get("SourceRevision", "?").strip()
    net = ("setters of networked fields on entity classes notify the network state"
           if s.has_network_meta else
           "the dump carries no `MNetworkEnable` metadata, so every setter on an entity class notifies the "
           "network state (like `Entity::set`)")
    return f"""{HEADER}//! Typed wrappers for the game's schema classes and enums, generated from the
//! CS2 {v} (rev {rev}) schema dump in `schema/server.json` by `tools/schemagen`
//! ({stats['classes']} classes, {n_enums} enums, {stats['fields']} fields).
//!
//! - Each class is a `Copy` pointer wrapper (`CCSPlayerPawn`, `CCSPlayer_WeaponServices`, ...)
//!   that derefs to its first base class, so base-class accessors are available directly.
//!   `use csrs::schema::*` also brings the [`SchemaClass`] / [`EntityClass`] traits into scope
//!   (`from_ptr`, `as_ptr`, `cast`, `from_entity`, `as_entity`).
//! - Accessors are named like CounterStrikeSharp's, in snake_case: `m_iHealth` -> `health()` /
//!   `set_health(v)`, `m_hPlayerPawn` -> `player_pawn()`. The raw schema name is in each doc comment.
//! - Types: numbers/bool as Rust primitives, enums as integer newtypes with consts, `CHandle<T>` and
//!   `T*` as `Option<T>`, embedded structs as `Option<T>` pointing inside the object, strings
//!   (`char[N]`, `CUtlString`, `CUtlSymbolLarge`) as `String`, `CUtlVector<T>` as [`UtlVector`],
//!   `T[N]` as [`Array`], `Vector`/`QAngle`/`Color` as plain structs. Other types are not exposed.
//! - Offsets are resolved by (class, field) name on first use and cached for the plugin's
//!   lifetime; an unresolvable field reads as the default value (`0`, `None`, empty) and its
//!   setter returns `false`.
//! - Setters: {net}. Fields of non-entity classes (components such as `CCSPlayer_WeaponServices`,
//!   or embedded structs such as `CCollisionProperty`) are written without notification.
//! - Wrappers are raw pointers, valid only during the current handler call (like [`Entity`](crate::Entity)).
//!
//! ```ignore
//! use csrs::schema::*;
//!
//! let pawn = CCSPlayerPawn::try_from(player.pawn()?)?;
//! pawn.set_health(pawn.health() + 10);
//! if let Some(ws) = pawn.weapon_services() {{
//!     for weapon in ws.my_weapons().iter().flatten() {{
//!         info!("{{:?}} clip {{}}", weapon, weapon.clip1());
//!     }}
//! }}
//! if pawn.move_type() == MoveType_t::MOVETYPE_NOCLIP {{ /* ... */ }}
//! ```
#![allow(non_camel_case_types, non_upper_case_globals, non_snake_case, dead_code, unused_imports)]
#![allow(clippy::all, clippy::pedantic)]

#[macro_use]
mod runtime;
mod enums;
mod classes;
#[cfg(test)]
mod tests;

pub use runtime::*;
pub use enums::*;
pub use classes::*;
"""


# ---------------------------------------------------------------------------
# Game events
# ---------------------------------------------------------------------------


def git_blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


def fetch_gameevents():
    """Makes sure EVENT_DIR holds the pinned .gameevents files, downloading any missing or different one."""
    os.makedirs(EVENT_DIR, exist_ok=True)
    for fn, path in GAMEEVENTS_PATHS.items():
        local = os.path.join(EVENT_DIR, fn)
        if os.path.exists(local):
            with open(local, "rb") as f:
                if git_blob_id(f.read()) == GAMEEVENTS_BLOBS[fn]:
                    continue
        url = f"https://raw.githubusercontent.com/{GAMEEVENTS_REPO}/{GAMEEVENTS_COMMIT}/{path}"
        try:
            with urllib.request.urlopen(url, timeout=60) as r:
                data = r.read()
        except OSError as e:
            sys.exit(f"error: could not download {fn} from {url}: {e}\n"
                     f"Download that file by hand, save it as {local} and run gen.py again.")
        got = git_blob_id(data)
        if got != GAMEEVENTS_BLOBS[fn]:
            sys.exit(f"error: {url} has blob id {got}, expected {GAMEEVENTS_BLOBS[fn]}. "
                     "GAMEEVENTS_COMMIT and GAMEEVENTS_BLOBS must name the same version.")
        with open(local, "wb") as f:
            f.write(data)
        print(f"downloaded {fn} ({GAMEEVENTS_REPO} at {GAMEEVENTS_COMMIT[:10]})")


def tokenize_kv(text):
    """Yields (kind, value, line) with kind in {'str', '{', '}', 'comment'}."""
    i, n, line = 0, len(text), 1
    while i < n:
        c = text[i]
        if c == "\n":
            line += 1
            i += 1
        elif c.isspace():
            i += 1
        elif text.startswith("//", i):
            j = text.find("\n", i)
            j = n if j < 0 else j
            yield ("comment", text[i + 2:j].strip(), line)
            i = j
        elif c in "{}":
            yield (c, c, line)
            i += 1
        elif c == '"':
            j = i + 1
            buf = []
            while j < n and text[j] != '"':
                if text[j] == "\\" and j + 1 < n:
                    buf.append(text[j + 1])
                    j += 2
                    continue
                if text[j] == "\n":
                    line += 1
                buf.append(text[j])
                j += 1
            yield ("str", "".join(buf), line)
            i = j + 1
        else:
            j = i
            while j < n and not text[j].isspace() and text[j] not in '{}"':
                j += 1
            yield ("str", text[i:j], line)
            i = j


def parse_events(path):
    """Returns OrderedDict name -> {'keys': [(key, type)]}. Comments are skipped, as they are Valve's text."""
    with open(path, encoding="utf-8", errors="replace") as f:
        toks = [t for t in tokenize_kv(f.read()) if t[0] != "comment"]
    events = OrderedDict()
    # top level: "name" { events... }
    i = 0
    while i < len(toks) and toks[i][0] != "{":
        i += 1
    i += 1
    while i < len(toks):
        kind, val, line = toks[i]
        if kind == "}":
            break
        if kind == "str" and i + 1 < len(toks) and toks[i + 1][0] == "{":
            name = val
            keys = []
            i += 2
            while i < len(toks) and toks[i][0] != "}":
                if toks[i][0] == "str" and i + 1 < len(toks) and toks[i + 1][0] == "str":
                    keys.append((toks[i][1], toks[i + 1][1].strip()))
                    i += 2
                elif toks[i][0] == "{":  # nested block: skip
                    depth = 1
                    i += 1
                    while i < len(toks) and depth:
                        depth += {"{": 1, "}": -1}.get(toks[i][0], 0)
                        i += 1
                else:
                    i += 1
            i += 1
            events[name] = {"keys": keys}
        else:
            i += 1
    return events


def pascal(s):
    return re.sub(r"(?:^|_| +)(.)", lambda m: m.group(1).upper(), s.lower())


EVENT_TYPES = {
    "string": ("String", "string", "&str", "set_string"),
    "bool": ("bool", "bool", "bool", "set_bool"),
    "byte": ("i32", "int", "i32", "set_int"),
    "short": ("i32", "int", "i32", "set_int"),
    "long": ("i32", "int", "i32", "set_int"),
    "int": ("i32", "int", "i32", "set_int"),
    "1": ("i32", "int", "i32", "set_int"),
    "float": ("f32", "float", "f32", "set_float"),
    "uint64": ("u64", "uint64", "u64", "set_uint64"),
}
EVENT_RESERVED_KEYS = {"local", "reliable"}  # event flags, not data


def emit_events():
    merged = OrderedDict()
    for fn in EVENT_FILES:
        for name, ev in parse_events(os.path.join(EVENT_DIR, fn)).items():
            if name not in merged:
                merged[name] = {"keys": list(ev["keys"]), "file": fn}
            else:
                have = {k for k, _ in merged[name]["keys"]}
                merged[name]["keys"].extend(k for k in ev["keys"] if k[0] not in have)
    out = [HEADER, """//! Typed game events, generated by `tools/schemagen` from the event names, key names and key
//! types in the game's `.gameevents` files.
//!
//! Use one as an event handler parameter; the handler subscribes to `GameEvent::NAME`:
//!
//! ```ignore
//! #[event]
//! fn on_death(ctx: &mut Ctx, ev: EventPlayerDeath) {
//!     if let (Some(victim), Some(attacker)) = (ev.userid(), ev.attacker()) {
//!         ctx.print_all(format!("{} -> {} ({})", attacker.name(), victim.name(), ev.weapon()));
//!     }
//! }
//! ```
//!
//! Key types: `string` -> `String`, `bool`, `byte`/`short`/`long`/`int` -> `i32`, `float` -> `f32`,
//! `uint64` -> `u64`, `player_controller` -> `Option<Player>`, `player_pawn` -> `Option<Pawn>`,
//! `player_controller_and_pawn` -> `Option<Player>` plus a `<key>_pawn()` accessor, `ehandle` ->
//! `Option<Entity>`. Player keys are set by slot (`set_userid(player)`). `local` keys (not
//! networked, engine-internal data) are not exposed; use the raw `Event` via `Deref`.
#![allow(clippy::all, clippy::pedantic)]

use crate::entity::{Entity, Pawn};
use crate::{Event, GameEvent, Player};

macro_rules! game_event {
    ($(#[$m:meta])* $ty:ident, $name:literal) => {
        $(#[$m])*
        pub struct $ty(Event);
        impl GameEvent for $ty {
            const NAME: &'static str = $name;
            #[inline]
            fn from_event(ev: Event) -> Self {
                $ty(ev)
            }
            #[inline]
            fn event(&self) -> &Event {
                &self.0
            }
        }
        impl crate::__private::FromCall for $ty {
            #[inline]
            fn from_call(call: &crate::__private::abi::RawCall) -> crate::Result<Self> {
                crate::__private::typed_event(call)
            }
        }
        impl std::ops::Deref for $ty {
            type Target = Event;
            #[inline]
            fn deref(&self) -> &Event {
                &self.0
            }
        }
    };
}

"""]
    n_events = 0
    n_keys = 0
    skipped = {}
    type_names = set()
    for name in sorted(merged, key=lambda n: pascal(n)):
        ev = merged[name]
        ty = "Event" + pascal(name)
        if ty in type_names:
            print(f"warning: duplicate event type {ty}", file=sys.stderr)
            continue
        type_names.add(ty)
        attrs = f"#[doc = {json.dumps(' `' + name + '`')}] "
        out.append(f"game_event!({attrs}{ty}, \"{name}\");\n")
        n_events += 1
        methods = []
        used = {"event", "from_event", "deref"}  # `name` is allowed: it shadows Event::name (use NAME)
        for key, kty in ev["keys"]:
            if key in EVENT_RESERVED_KEYS and kty == "1":
                continue
            ident = fix_ident(snake(re.sub(r"[^A-Za-z0-9_]", "_", key)).lower() or "key")
            base = ident
            i = 2
            while ident in used or ("set_" + ident) in used:
                ident = f"{base}_{i}"
                i += 1
            d = f"    /// `{key}` ({kty})\n"
            if kty in EVENT_TYPES:
                rty, getter, sty, setter = EVENT_TYPES[kty]
                used.update({ident, "set_" + ident})
                methods.append(d + f"    #[inline] pub fn {ident}(&self) -> {rty} {{ self.0.{getter}(\"{key}\") }}\n")
                methods.append(f"    /// Sets `{key}`.\n    #[inline] pub fn set_{ident}(&self, v: {sty}) {{ self.0.{setter}(\"{key}\", v) }}\n")
            elif kty in ("player_controller", "player_controller_and_pawn", "player_pawn"):
                if ("set_" + ident) in used:
                    skipped[kty] = skipped.get(kty, 0) + 1
                    continue
                used.update({ident, "set_" + ident})
                if kty == "player_pawn":
                    methods.append(d + f"    #[inline] pub fn {ident}(&self) -> Option<Pawn> {{ self.0.pawn(\"{key}\") }}\n")
                else:
                    methods.append(d + f"    #[inline] pub fn {ident}(&self) -> Option<Player> {{ self.0.player(\"{key}\") }}\n")
                methods.append(f"    /// Sets `{key}` to a player (by slot).\n    #[inline] pub fn set_{ident}(&self, v: Player) {{ self.0.set_player(\"{key}\", v) }}\n")
                if kty == "player_controller_and_pawn":
                    pn = ident + "_pawn"
                    if pn not in used and not any(k == key + "_pawn" for k, _ in ev["keys"]):
                        used.add(pn)
                        methods.append(f"    /// Pawn of `{key}`.\n    #[inline] pub fn {pn}(&self) -> Option<Pawn> {{ self.0.pawn(\"{key}\") }}\n")
            elif kty == "ehandle":
                used.update({ident, "set_" + ident})
                methods.append(d + f"    #[inline] pub fn {ident}(&self) -> Option<Entity> {{ self.0.entity(\"{key}\") }}\n")
                methods.append(f"    /// Sets `{key}`.\n    #[inline] pub fn set_{ident}(&self, v: Option<&Entity>) {{ self.0.set_entity(\"{key}\", v) }}\n")
            else:
                skipped[kty] = skipped.get(kty, 0) + 1
                continue
            n_keys += 1
        if methods:
            out.append(f"impl {ty} {{\n")
            out.extend(methods)
            out.append("}\n")
        out.append("\n")
    return "".join(out).rstrip("\n") + "\n", n_events, n_keys, skipped


# ---------------------------------------------------------------------------


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def emit_layout(s: Schema, selected):
    """Where every field is, for the fake entities of `csrs::testing`: a line
    `<class> <size> [<first base>]`, then `\\t<field> <offset>` for each of its own."""
    # The bases too: a field is looked up through them, whether they have wrappers or not.
    names = set()
    for name in selected:
        while name and name not in names:
            names.add(name)
            name = s.base(name)
    out = []
    for name in sorted(names):
        out.append(f"{name} {s.classes[name]['size']} {s.base(name) or ''}".rstrip() + "\n")
        out += [f"\t{m['name']} {m['offset']}\n" for m in s.members(name)]
    return "".join(out)


def main():
    s = Schema(SCHEMA_JSON)
    selected, used_enums = select_classes(s)
    enums_rs, n_enums = emit_enums(s, select_enums(s, used_enums))
    classes_rs, stats = emit_classes(s, selected)
    write(os.path.join(OUT_SCHEMA, "enums.rs"), enums_rs)
    write(os.path.join(OUT_SCHEMA, "classes.rs"), classes_rs)
    write(os.path.join(OUT_SCHEMA, "mod.rs"), emit_mod(s, stats, n_enums))
    write(OUT_LAYOUT, emit_layout(s, selected))
    fetch_gameevents()
    events_rs, n_events, n_keys, ev_skipped = emit_events()
    write(OUT_EVENTS, events_rs)
    print(f"schema: {stats['classes']} classes, {n_enums} enums, {stats['fields']} fields "
          f"({stats['getters']} getters, {stats['setters']} setters)")
    skipped = sorted(stats["skipped"].items(), key=lambda kv: -kv[1])
    print("skipped fields by type: " + ", ".join(f"{k}={v}" for k, v in skipped))
    print(f"events: {n_events} events, {n_keys} keys; skipped key types: {ev_skipped}")


if __name__ == "__main__":
    main()
