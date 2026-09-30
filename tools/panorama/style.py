"""Panorama style compiler: CSS source -> minified CSS + source map (vcss_c).

A vcss_c stores the stylesheet as minified text in its DATA block and a source
map in its "SrMa" block (KV3: { DBITSLC: [[offset, line, column], ...] }, each
triple an Int32 array). The rules below were read off Valve's files (see the
tests), e.g. prophunt_info.vcss_c:

  .PhRoot{width: 100%;height: 100%;}
     ^ 0 -> (10, 1)   selector list + "{"   -> first selector
       8 -> (11, 5)   "width:"              -> property name
      14 -> (11, 11)  " "                   -> the whitespace after ":"
      15 -> (11, 12)  "100%"                -> value token
      19 -> (11, 5)   ";"                   -> property name again
      33 -> (10, 1)   "}"                   -> selector again

  * comments and whitespace between rules and declarations are dropped;
  * selectors keep their text, whitespace runs become one space and the
    spaces around "," go ("a,\\n b" -> "a,b");
  * a declaration is written "name:" + value + ";". Inside the value every
    token keeps its text and position; each whitespace run becomes one " "
    (mapped to where it starts), whitespace before ";" is dropped. Tokens are:
    words (a run up to whitespace or a parenthesis, commas stay attached:
    "0,"), "(", ")", quoted strings, and url(...) which is "url(" + string +
    ")" with the ")" mapped to "url(" and spaces inside the parentheses
    dropped (prophunt writes `url( "s2r://..." )`);
  * @keyframes 'name' { from { ... } to { ... } } and @import url(...); follow
    the same pattern ("@keyframes 'name'{", "@import ").
  * line and column are 1-based, every character (tabs too) is one column.

Only this subset is accepted; other at-rules or malformed input are errors.
"""

from __future__ import annotations

import bisect
import re

from . import kv3


class StyleError(ValueError):
    pass


class CompiledStyle:
    def __init__(self, text: bytes, source_map, references):
        self.text = text  # minified UTF-8 CSS (DATA block content)
        self.source_map = source_map  # list of (offset, line, column)
        self.references = references  # s2r:// paths from url(...)

    def srma(self):
        """The SrMa block's KV3 root."""
        return {"DBITSLC": [[kv3.Int32(o), kv3.Int32(l), kv3.Int32(c)] for o, l, c in self.source_map]}


class _Compiler:
    def __init__(self, src: str, filename: str):
        self.s = src
        self.fn = filename
        self.p = 1 if src.startswith("\ufeff") else 0
        self.line_starts = [0] + [m.end() for m in re.finditer(r"\n", src)]
        self.out = []  # chunks: (text, line, col)
        self.refs = []

    def pos(self, p):
        i = bisect.bisect_right(self.line_starts, p) - 1
        return i + 1, p - self.line_starts[i] + 1

    def error(self, msg, p=None):
        line, col = self.pos(self.p if p is None else p)
        return StyleError("%s:%d:%d: %s" % (self.fn, line, col, msg))

    def emit(self, text, p):
        line, col = self.pos(p)
        self.out.append((text, line, col))

    # -- lexing helpers -----------------------------------------------------

    def skip_ws_comments(self):
        while self.p < len(self.s):
            c = self.s[self.p]
            if c in " \t\r\n\f":
                self.p += 1
            elif self.s.startswith("/*", self.p):
                e = self.s.find("*/", self.p + 2)
                if e < 0:
                    raise self.error("unterminated comment")
                self.p = e + 2
            else:
                return

    def read_string(self):
        q = self.s[self.p]
        start = self.p
        i = self.p + 1
        while i < len(self.s):
            if self.s[i] == "\\":
                i += 2
                continue
            if self.s[i] == q:
                self.p = i + 1
                return self.s[start:self.p]
            if self.s[i] == "\n":
                break
            i += 1
        raise self.error("unterminated string", start)

    # -- grammar ------------------------------------------------------------

    def compile(self):
        while True:
            self.skip_ws_comments()
            if self.p >= len(self.s):
                break
            if self.s[self.p] == "@":
                self.at_rule()
            elif self.s[self.p] == "}":
                raise self.error("unexpected '}'")
            else:
                self.rule()
        text = "".join(t for t, _, _ in self.out).encode("utf-8")
        smap = []
        off = 0
        for t, line, col in self.out:
            smap.append((off, line, col))
            off += len(t.encode("utf-8"))
        return CompiledStyle(text, smap, self.refs)

    def selector_list(self, what):
        """Read up to '{'; return normalized text and start offset."""
        start = self.p
        parts = []
        buf = []
        while True:
            if self.p >= len(self.s):
                raise self.error("expected '{' after %s" % what, start)
            c = self.s[self.p]
            if c == "{":
                break
            if c in "};":
                raise self.error("unexpected %r in %s" % (c, what))
            if self.s.startswith("/*", self.p):
                e = self.s.find("*/", self.p + 2)
                if e < 0:
                    raise self.error("unterminated comment")
                self.p = e + 2
                buf.append(" ")
                continue
            if c in "\"'":
                buf.append(self.read_string())
                continue
            buf.append(c)
            self.p += 1
        raw = "".join(buf)
        for sel in raw.split(","):
            sel = " ".join(sel.split())
            if not sel:
                raise self.error("empty selector in %s" % what, start)
            parts.append(sel)
        self.p += 1  # '{'
        return ",".join(parts), start

    def rule(self):
        sel, start = self.selector_list("selector")
        self.emit(sel + "{", start)
        self.declarations()
        self.emit("}", start)

    def declarations(self):
        """Declarations up to and including the closing '}'."""
        while True:
            self.skip_ws_comments()
            if self.p >= len(self.s):
                raise self.error("missing '}'")
            c = self.s[self.p]
            if c == "}":
                self.p += 1
                return
            if c == ";":
                self.p += 1
                continue
            m = re.compile(r"-?[A-Za-z_][A-Za-z0-9_-]*").match(self.s, self.p)
            if not m:
                raise self.error("expected a property name")
            name_p = self.p
            name = m.group(0)
            self.p = m.end()
            self.skip_ws_comments()
            if not self.s.startswith(":", self.p):
                raise self.error("expected ':' after %s" % name)
            self.p += 1
            self.emit(name + ":", name_p)
            self.value(end_chars=";}")
            if self.s.startswith(";", self.p):
                self.p += 1
            self.emit(";", name_p)

    def value(self, end_chars):
        """Emit the tokens of a value; stop before ';' / '}' at depth 0."""
        depth = 0
        pending_ws = None  # offset where a whitespace run started
        emitted_any = False
        while True:
            if self.p >= len(self.s):
                raise self.error("unterminated value")
            c = self.s[self.p]
            if c in " \t\r\n\f" or self.s.startswith("/*", self.p):
                if self.s.startswith("/*", self.p):
                    raise self.error("comments inside values are not supported")
                if pending_ws is None:
                    pending_ws = self.p
                self.p += 1
                continue
            if depth == 0 and c in end_chars:
                if not emitted_any:
                    raise self.error("empty value")
                return
            if pending_ws is not None:
                self.emit(" ", pending_ws)
                pending_ws = None
            emitted_any = True
            if c in "\"'":
                sp = self.p
                self.emit(self.read_string(), sp)
            elif c == "(":
                self.emit("(", self.p)
                self.p += 1
                depth += 1
            elif c == ")":
                if depth == 0:
                    raise self.error("unbalanced ')'")
                self.emit(")", self.p)
                self.p += 1
                depth -= 1
            else:
                m = re.compile(r"[^\s()\"';{}]+").match(self.s, self.p)
                if not m:  # ';' or '}' inside parentheses, '{'
                    raise self.error("unexpected %r in value%s" % (c, " (unclosed '(')" if depth else ""))
                word = m.group(0)
                if word.lower() == "url" and self.s.startswith("(", m.end()):
                    self.url()
                else:
                    self.emit(word, self.p)
                    self.p = m.end()
                    if self.s.startswith("{", self.p):
                        raise self.error("unexpected '{' in value")

    def url(self):
        start = self.p
        self.p += 4  # url(
        self.skip_ws_comments()  # spaces inside url( ... ) are dropped
        if self.p >= len(self.s) or self.s[self.p] not in "\"'":
            raise self.error("url() needs a quoted path, e.g. url(\"s2r://panorama/images/x.vsvg\")")
        sp = self.p
        string = self.read_string()
        self.skip_ws_comments()
        if not self.s.startswith(")", self.p):
            raise self.error("expected ')' after the url string")
        self.p += 1
        path = string[1:-1]
        if path.startswith("s2r://"):
            self.refs.append(path[len("s2r://"):])
        elif path.startswith("file://") and not path.startswith("file://{images}"):
            pass  # passthrough (e.g. hudalerts' file://{resources}/videos/x.webm): kept as is, not a reference
        elif path.startswith(("http://", "https://")):
            # Tried in game (2026-09-30): a custom_hud_layout does not fetch pictures from the web.
            raise self.error("web addresses are not loaded by this HUD; ship the picture in the addon "
                             "(panorama/images/custom_game/<name>.png -> s2r://panorama/images/custom_game/<name>_png.vtex)", sp)
        else:
            # Valve rewrites file://{images}/x.png to a compiled texture it builds as a child
            # resource; here an image is named by its compiled path (the addon build compiles
            # panorama/images/**/*.png to <name>_png.vtex_c).
            raise self.error("use an s2r:// url to a compiled resource (e.g. url(\"s2r://panorama/images/x_png.vtex\"))",
                             sp)
        self.emit(self.s[start:start + 4], start)
        self.emit(string, sp)
        self.emit(")", start)

    def at_rule(self):
        start = self.p
        m = re.compile(r"@[A-Za-z-]+").match(self.s, self.p)
        kw = m.group(0) if m else "@"
        if kw == "@keyframes":
            self.p = m.end()
            self.skip_ws_comments()
            if self.p < len(self.s) and self.s[self.p] in "\"'":
                name = self.read_string()
            else:
                n = re.compile(r"[A-Za-z_-][A-Za-z0-9_-]*").match(self.s, self.p)
                if not n:
                    raise self.error("expected a keyframes name")
                name = n.group(0)
                self.p = n.end()
            self.skip_ws_comments()
            if not self.s.startswith("{", self.p):
                raise self.error("expected '{' after @keyframes %s" % name)
            self.p += 1
            self.emit("@keyframes %s{" % name, start)
            while True:
                self.skip_ws_comments()
                if self.s.startswith("}", self.p):
                    self.p += 1
                    break
                if self.p >= len(self.s):
                    raise self.error("unterminated @keyframes", start)
                sel, sstart = self.selector_list("keyframe selector")
                self.emit(sel + "{", sstart)
                self.declarations()
                self.emit("}", sstart)
            self.emit("}", start)
        elif kw == "@import":
            self.p = m.end()
            self.emit("@import ", start)
            self.skip_ws_comments()
            if not self.s.startswith("url(", self.p):
                raise self.error("expected url(...) after @import")
            self.url()
            self.skip_ws_comments()
            if not self.s.startswith(";", self.p):
                raise self.error("expected ';' after @import")
            self.p += 1
            self.emit(";", start)
        else:
            raise self.error("unsupported at-rule %s (only @keyframes and @import)" % kw)


def compile_style(text: str, filename: str = "<style>") -> CompiledStyle:
    return _Compiler(text, filename).compile()


def reconstruct_source(data: bytes, source_map) -> str:
    """Build a CSS source that places every positioned token where the map says.

    Used by the tests: compiling the result must give back the same text and
    map. Structural characters mapped elsewhere (";" and "}" point back to the
    property / selector, "{" is part of the selector chunk) are written right
    after the preceding token.
    """
    entries = list(source_map) + [(len(data), 0, 0)]
    chunks = [(data[entries[i][0]:entries[i + 1][0]].decode("utf-8"), entries[i][1], entries[i][2])
              for i in range(len(entries) - 1)]
    lines = [""]
    stack = []  # open blocks: position of their selector

    def place(text, line, col):
        while len(lines) < line:
            lines.append("")
        if len(lines) > line or len(lines[-1]) > col - 1:
            raise StyleError("cannot place %r at %d:%d" % (text, line, col))
        lines[-1] += " " * (col - 1 - len(lines[-1])) + text

    for text, line, col in chunks:
        if text.endswith("{"):
            place(text, line, col)
            stack.append((line, col))
        elif text == "}":
            if stack.pop() != (line, col):
                raise StyleError("'}' does not map to its block")
            lines[-1] += "}"
        elif text == ";":
            lines[-1] += ";"
        elif text == ")" and lines[-1].endswith(("\"", "'")) and "url(" in lines[-1]:
            lines[-1] += ")"  # url(...)'s ")" maps to "url("
        else:
            place(text, line, col)
    return "\n".join(lines) + "\n"
