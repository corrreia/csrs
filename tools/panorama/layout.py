"""Panorama layout compiler: XML source -> LaCo AST (the vxml_c content).

A vxml_c keeps the layout as a KV3 syntax tree in its "LaCo" block (its DATA
block only holds a CRC and an image list). Shape, as Valve's compiler writes it:

  { m_AST: { m_pRoot: <node> } }
  node = { eType, [name], [child | vecChildren], sourceLineColumn }

  eType ROOT       <root>; sourceLineColumn is an empty array
        STYLES     <styles>
        INCLUDE    <include src=...>; child = the reference
        PANEL      any panel element; name = the tag (Panel, Label, ...)
        PANEL_ATTRIBUTE        name = attribute name, child = its value
        PANEL_ATTRIBUTE_VALUE  name = the (entity-decoded) value; no `name`
                               key at all when the value is empty
        REFERENCE_COMPILED     name = path after "s2r://" (kept verbatim)
        REFERENCE_PASSTHROUGH  name = path after "file://" (read/printed only)

  Sub-nodes of an element are its attributes (source order) followed by its
  child elements. One sub-node is stored as `child`, several as `vecChildren`,
  none as neither key. Attributes carry no sourceLineColumn.

  sourceLineColumn = [line, column] as Int32, 1-based, of the first character
  of the element name (just after "<"); every character, tabs included, is one
  column. (Derived from Valve's files: siblings on one line are exactly the
  length of the preceding tag apart, and a tag indented by N tabs is at N + 2.)

Only the subset used by csrs is accepted (tags and attributes below); anything
else is rejected with file:line:column instead of being compiled blindly.
"""

from __future__ import annotations

import bisect
import re

from . import kv3

# Panel types and attributes this compiler accepts. Valve's compiler stores any
# panel tag / attribute the same way (PANEL / PANEL_ATTRIBUTE); the lists only
# guard against typos. Extend them when the layout needs more.
PANEL_TYPES = {"Panel", "Label", "Image", "Button"}
PANEL_ATTRIBUTES = {
    "id", "class", "hittest", "hittestchildren", "text", "src", "style", "visible", "enabled", "acceptsinput",
    "acceptsfocus", "tabindex", "selectionpos", "html", "scaling", "textmode", "defaultfocus", "onactivate",
    "onmouseover", "onmouseout", "oncontextmenu", "ondblclick", "onload", "draggable",
}


class LayoutError(ValueError):
    pass


# ---------------------------------------------------------------------------
# A small XML reader that keeps positions (the standard library parsers do not
# give the column of the element name, and we want exact control over what is
# accepted).
# ---------------------------------------------------------------------------


class Element:
    def __init__(self, tag, attrs, line, col):
        self.tag = tag
        self.attrs = attrs  # list of (name, value, line, col)
        self.children = []
        self.line = line
        self.col = col


_NAME = re.compile(r"[A-Za-z_:][A-Za-z0-9_.:-]*")
_ENTITY = re.compile(r"&(#x[0-9A-Fa-f]+|#[0-9]+|[A-Za-z]+);")
_BARE_AMP = re.compile(r"&(?!#x[0-9A-Fa-f]+;|#[0-9]+;|[A-Za-z]+;)")
_NAMED = {"lt": "<", "gt": ">", "amp": "&", "quot": '"', "apos": "'"}


class _XmlReader:
    def __init__(self, text: str, filename: str):
        self.s = text
        self.p = 0
        self.fn = filename
        # start offset of every line, for position lookups
        self.line_starts = [0] + [m.end() for m in re.finditer(r"\n", text)]

    def pos(self, p=None):
        p = self.p if p is None else p
        i = bisect.bisect_right(self.line_starts, p) - 1
        return i + 1, p - self.line_starts[i] + 1

    def error(self, msg, p=None):
        line, col = self.pos(p)
        return LayoutError("%s:%d:%d: %s" % (self.fn, line, col, msg))

    def decode_entities(self, raw, start):
        def repl(m):
            e = m.group(1)
            if e.startswith("#x"):
                return chr(int(e[2:], 16))
            if e.startswith("#"):
                return chr(int(e[1:]))
            if e in _NAMED:
                return _NAMED[e]
            raise self.error("unknown entity &%s;" % e, start + m.start())
        bare = _BARE_AMP.search(raw)
        if bare:
            raise self.error("bare '&' (write &amp;)", start + bare.start())
        return _ENTITY.sub(repl, raw)

    def skip_misc(self):
        """Whitespace, comments, <?xml ...?>."""
        while True:
            m = re.compile(r"\s*").match(self.s, self.p)
            self.p = m.end()
            if self.s.startswith("<!--", self.p):
                e = self.s.find("-->", self.p + 4)
                if e < 0:
                    raise self.error("unterminated comment")
                self.p = e + 3
            elif self.s.startswith("<?", self.p):
                e = self.s.find("?>", self.p)
                if e < 0:
                    raise self.error("unterminated <? ... ?>")
                self.p = e + 2
            else:
                return

    def parse(self) -> Element:
        if self.s.startswith("\ufeff"):
            self.p = 1
        self.skip_misc()
        if not self.s.startswith("<", self.p):
            raise self.error("expected <root>")
        root = self.element()
        self.skip_misc()
        if self.p != len(self.s):
            raise self.error("content after the root element")
        return root

    def element(self) -> Element:
        lt = self.p
        self.p += 1
        m = _NAME.match(self.s, self.p)
        if not m:
            raise self.error("expected an element name", self.p)
        line, col = self.pos(self.p)
        el = Element(m.group(0), [], line, col)
        self.p = m.end()
        seen = set()
        while True:
            ws = re.compile(r"\s*").match(self.s, self.p)
            had_ws = ws.end() > self.p
            self.p = ws.end()
            if self.s.startswith("/>", self.p):
                self.p += 2
                return el
            if self.s.startswith(">", self.p):
                self.p += 1
                break
            if not had_ws:
                raise self.error("expected whitespace, '>' or '/>' in <%s>" % el.tag, self.p)
            m = _NAME.match(self.s, self.p)
            if not m:
                raise self.error("malformed attribute in <%s>" % el.tag, self.p)
            aname = m.group(0)
            aline, acol = self.pos(self.p)
            self.p = m.end()
            m = re.compile(r"\s*=\s*").match(self.s, self.p)
            if not m or m.end() == self.p:
                raise self.error("attribute %s has no value" % aname, self.p)
            self.p = m.end()
            q = self.s[self.p:self.p + 1]
            if q not in ('"', "'"):
                raise self.error("attribute %s value must be quoted" % aname, self.p)
            e = self.s.find(q, self.p + 1)
            if e < 0:
                raise self.error("unterminated value of attribute %s" % aname, self.p)
            raw = self.s[self.p + 1:e]
            if "<" in raw:
                raise self.error("'<' in the value of attribute %s (write &lt;)" % aname, self.p)
            if re.search(r"[\t\r\n]", raw):
                raise self.error("line break or tab inside attribute %s (not supported)" % aname, self.p)
            if aname in seen:
                raise self.error("duplicate attribute %s" % aname, self.p)
            seen.add(aname)
            el.attrs.append((aname, self.decode_entities(raw, self.p + 1), aline, acol))
            self.p = e + 1
        # content
        while True:
            t = self.s.find("<", self.p)
            if t < 0:
                raise self.error("<%s> is never closed" % el.tag, lt)
            text = self.s[self.p:t]
            if text.strip():
                off = self.p + len(text) - len(text.lstrip())
                raise self.error("text content in <%s> is not supported (use the text attribute)" % el.tag, off)
            self.p = t
            if self.s.startswith("<!--", t):
                e = self.s.find("-->", t + 4)
                if e < 0:
                    raise self.error("unterminated comment")
                self.p = e + 3
            elif self.s.startswith("<![CDATA[", t):
                raise self.error("CDATA is not supported")
            elif self.s.startswith("</", t):
                m = re.compile(r"</(%s)\s*>" % _NAME.pattern).match(self.s, t)
                if not m or m.group(1) != el.tag:
                    raise self.error("expected </%s>" % el.tag, t)
                self.p = m.end()
                return el
            else:
                el.children.append(self.element())


def parse_xml(text: str, filename: str = "<layout>") -> Element:
    return _XmlReader(text, filename).parse()


# ---------------------------------------------------------------------------
# AST
# ---------------------------------------------------------------------------


def _node(etype, name=None, subs=(), pos=None, root=False):
    n = {"eType": etype}
    if name is not None:
        n["name"] = name
    subs = list(subs)
    if len(subs) == 1:
        n["child"] = subs[0]
    elif subs:
        n["vecChildren"] = subs
    if root:
        n["sourceLineColumn"] = []
    elif pos is not None:
        n["sourceLineColumn"] = [kv3.Int32(pos[0]), kv3.Int32(pos[1])]
    return n


def _reference(value: str):
    """s2r:// values become compiled-resource references (path kept verbatim).

    file:// values are refused: Valve's compiler rewrites some of them (the
    prophunt sample's positions show `file://{images}/x.svg` sources that were
    stored as REFERENCE_COMPILED "panorama/images/x.vsvg"), and without a sample
    of every form we cannot reproduce that reliably. Write s2r:// paths instead.
    """
    if value.startswith("s2r://"):
        return {"eType": "REFERENCE_COMPILED", "name": value[len("s2r://"):]}
    return None


def _check_value(value, err, line, col):
    if value.startswith("file://"):
        raise err("file:// references are not supported; use the compiled path, e.g. "
                  "s2r://panorama/images/icons/ui/timer.vsvg", line, col)


def _attr_value(value: str):
    ref = _reference(value)
    if ref is not None:
        return ref
    if value == "":
        return {"eType": "PANEL_ATTRIBUTE_VALUE"}
    return {"eType": "PANEL_ATTRIBUTE_VALUE", "name": value}


class CompiledLayout:
    def __init__(self, ast, references):
        self.ast = ast  # the LaCo KV3 root
        self.references = references  # every s2r:// path used (includes, images)


def compile_layout(text: str, filename: str = "<layout>") -> CompiledLayout:
    reader = _XmlReader(text, filename)
    root = reader.parse()
    refs = []

    def err(msg, line, col):
        return LayoutError("%s:%d:%d: %s" % (filename, line, col, msg))

    def panel(el):
        if el.tag not in PANEL_TYPES:
            raise err("unknown panel type <%s> (accepted: %s)" % (el.tag, ", ".join(sorted(PANEL_TYPES))),
                      el.line, el.col)
        subs = []
        for name, value, line, col in el.attrs:
            if name not in PANEL_ATTRIBUTES:
                raise err("unknown attribute %s on <%s>" % (name, el.tag), line, col)
            _check_value(value, err, line, col)
            v = _attr_value(value)
            if v["eType"] == "REFERENCE_COMPILED":
                refs.append(v["name"])
            subs.append(_node("PANEL_ATTRIBUTE", name, [v]))
        subs += [panel(c) for c in el.children]
        return _node("PANEL", el.tag, subs, (el.line, el.col))

    def styles(el):
        if el.attrs:
            raise err("<styles> takes no attributes", el.attrs[0][2], el.attrs[0][3])
        subs = []
        for inc in el.children:
            if inc.tag != "include":
                raise err("only <include> may appear inside <styles>", inc.line, inc.col)
            if inc.children:
                raise err("<include> must be empty", inc.children[0].line, inc.children[0].col)
            attrs = {a[0]: a for a in inc.attrs}
            extra = set(attrs) - {"src"}
            if extra:
                a = attrs[sorted(extra)[0]]
                raise err("unknown attribute %s on <include>" % a[0], a[2], a[3])
            if "src" not in attrs:
                raise err("<include> needs src", inc.line, inc.col)
            ref = _reference(attrs["src"][1])
            if ref is None:
                raise err('include src must be an s2r:// path (e.g. "s2r://panorama/styles/custom_game/x.vcss_c")',
                          attrs["src"][2], attrs["src"][3])
            refs.append(ref["name"])
            subs.append(_node("INCLUDE", None, [ref], (inc.line, inc.col)))
        return _node("STYLES", None, subs, (el.line, el.col))

    if root.tag != "root":
        raise err("the top element must be <root>", root.line, root.col)
    if root.attrs:
        raise err("<root> takes no attributes", root.attrs[0][2], root.attrs[0][3])
    top = []
    for el in root.children:
        if el.tag == "styles":
            top.append(styles(el))
        elif el.tag in ("scripts", "snippets", "script"):
            raise err("<%s> is not supported by this compiler" % el.tag, el.line, el.col)
        else:
            top.append(panel(el))
    ast = {"m_AST": {"m_pRoot": _node("ROOT", None, top, root=True)}}
    return CompiledLayout(ast, refs)


# ---------------------------------------------------------------------------
# Printing a LaCo AST back to XML (like VRF's PanoramaLayoutPrinter)
# ---------------------------------------------------------------------------


def _subs(node):
    if "vecChildren" in node:
        return list(node["vecChildren"])
    if "child" in node:
        return [node["child"]]
    return []


def _escape(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")


def _value_text(v):
    t = v["eType"]
    name = v.get("name", "")
    if t == "REFERENCE_COMPILED":
        return "s2r://" + name
    if t == "REFERENCE_PASSTHROUGH":
        return "file://" + name
    if t == "PANEL_ATTRIBUTE_VALUE":
        return _escape(name)
    raise LayoutError("unknown attribute value type %s" % t)


def _open_tag(node):
    t = node["eType"]
    if t == "INCLUDE":
        return "<include src=\"%s\"" % _value_text(node["child"]), []
    tag = {"ROOT": "root", "STYLES": "styles"}.get(t, node.get("name"))
    if t not in ("ROOT", "STYLES", "PANEL"):
        raise LayoutError("cannot print node type %s" % t)
    attrs = "".join(' %s="%s"' % (a["name"], _value_text(a["child"]))
                    for a in _subs(node) if a["eType"] == "PANEL_ATTRIBUTE")
    kids = [c for c in _subs(node) if c["eType"] != "PANEL_ATTRIBUTE"]
    return "<%s%s" % (tag, attrs), kids


def _close_name(node):
    return {"ROOT": "root", "STYLES": "styles"}.get(node["eType"], node.get("name"))


def print_xml(laco_root) -> str:
    """Readable XML from a LaCo tree (one element per line, tab indented)."""
    out = []

    def walk(node, depth):
        head, kids = _open_tag(node)
        ind = "\t" * depth
        if not kids:
            out.append("%s%s />" % (ind, head))
            return
        out.append("%s%s>" % (ind, head))
        for k in kids:
            walk(k, depth + 1)
        out.append("%s</%s>" % (ind, _close_name(node)))

    walk(laco_root["m_AST"]["m_pRoot"], 0)
    return "\n".join(out) + "\n"


def print_xml_positioned(laco_root) -> tuple[str, int]:
    """XML placing every element at its recorded sourceLineColumn.

    Used to check the position rule: compiling the result must give back the
    same positions. Returns (text, number of elements that could not be placed
    because an earlier tag already ran past their recorded position).
    """
    lines = [""]
    misplaced = 0

    def goto(line, col):
        nonlocal misplaced
        while len(lines) < line:
            lines.append("")
        if len(lines) > line:
            misplaced += 1
            return
        cur = lines[-1]
        want = col - 2  # the '<' sits one column before the name
        if len(cur) > want:
            misplaced += 1
            lines[-1] += " "
            return
        # indent with tabs like the sources seem to (each tab = 1 column)
        lines[-1] = cur + "\t" * (want - len(cur))

    def write(s):
        lines[-1] += s

    def walk(node):
        pos = node.get("sourceLineColumn") or []
        if len(pos) == 2:
            goto(int(pos[0]), int(pos[1]))
        head, kids = _open_tag(node)
        if not kids:
            write(head + " />")
            return
        write(head + ">")
        for k in kids:
            walk(k)
        write("</%s>" % _close_name(node))

    root = laco_root["m_AST"]["m_pRoot"]
    write("<root>")
    for k in _open_tag(root)[1]:
        walk(k)
    lines.append("</root>")
    return "\n".join(lines) + "\n", misplaced
