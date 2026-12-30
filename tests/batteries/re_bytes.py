"""Patterns of bytes, what a substitution calls, letters outside ASCII."""

import re
from enum import Enum
from functools import partial

HEADER = re.compile(rb"^([\w-]+):\s*(.*?)\s*$", re.M)
NAMED = re.compile(rb"(?P<key>\w+)=(?P<value>[^;]*)")


class Kind(str, Enum):
    A = "a+"
    TEXT = "a caaab"


def given(v):
    """`<text` is for its bytes."""
    return v[1:].encode("latin-1") if isinstance(v, str) and v[:1] == "<" else v


def headers(data):
    data = given(data)
    return HEADER.findall(data), [m.span(1) for m in HEADER.finditer(data)]


def named(data):
    data = given(data)
    m = NAMED.search(data)
    if m is None:
        return None
    return m.groupdict(), m["key"], m.group("value"), m.string, m.re.pattern, repr(m), m.groups()


def optional(data):
    data = given(data)
    m = re.match(rb"(a)?(b)?", data)
    return m.groups(), m.groups("-"), re.findall(rb"(a)|(b)", data)


def changed(data):
    data = given(data)
    return (
        re.sub(rb"[0-9]", b"#", data),
        re.subn(rb"(\w)(\w)", rb"\2\1", data),
        re.sub(rb"\w+", lambda m: m.group(0).upper(), data, count=1),
        re.split(rb"[\s,]+", data),
        re.split(rb"(,)", data, maxsplit=1),
    )


def high(data):
    data = given(data)
    return (
        re.findall(rb"[\x80-\xff]+", data),
        re.findall(rb"\w+", data),
        re.findall(rb"(?i)\xe9|x", data),
        re.findall(rb"\s", data),
        re.findall(rb"\b.", data),
    )


def shown(flags):
    p = re.compile(rb"a.b", flags)
    return repr(p), p.flags, p.pattern, p == re.compile(rb"a.b", flags), p == re.compile("a.b", flags)


def escaped(data):
    data = given(data)
    return re.escape(data), re.compile(re.escape(data)).fullmatch(data) is not None


def views(data):
    data = given(data)
    m = re.search(rb"\d+", bytearray(data))
    return re.sub(rb"\d", b"", bytearray(data)), m and m.group(), m and m.string


def expanded(data):
    data = given(data)
    m = re.match(rb"(\w)(\w)", data)
    return m and m.expand(rb"<\2-\1>")


def text_with_bytes(data):
    data = given(data)
    return re.search(rb"a", data)


def bytes_with_text(data):
    data = given(data)
    return re.search("a", data)


def mixed(repl, data):
    data, repl = given(data), given(repl)
    return re.sub(b"a", repl, data)


def mixed_text(repl, data):
    data, repl = given(data), given(repl)
    return re.sub("a", repl, data)


def compiled(pattern):
    return re.compile(given(pattern))


def unicode_flag(data):
    data = given(data)
    return re.match(b"a", data, re.U)


def dropped(text):
    return re.sub(r"\d", lambda m: None, text), re.subn("x*", lambda m: None, text)


def numbered(text):
    return re.sub(r"\d", lambda m: int(m.group(0)), text)


def with_name(name, m):
    return name + m.group(0)


class Upper:
    def __call__(self, m):
        return m.group(0).upper()

    def low(self, m):
        return m.group(0).lower() + "."


def called(text):
    return (
        re.sub(r"[ab]", Upper(), text),
        re.sub(r"[AB]", Upper().low, text),
        re.sub(r"\d", partial(with_name, "n"), text),
        re.sub(r"[ab]", str, text)[:1],
    )


def enum_texts(text):
    return re.findall(Kind.A, Kind.TEXT), re.sub("b", Kind.A, text), re.match(Kind.A, text) is None


def ascii_only(text):
    return (
        re.findall(r"(?a)\w+", text),
        re.findall(r"\s", text, re.A),
        re.findall(r"É|[à-ü]|x", text, re.I | re.A),
        re.findall(r"(é)\1", text, re.I | re.A),
    )


def told(what, pattern, text):
    try:
        if what == "sub":
            return re.sub(given(pattern), given("<x"), given(text))
        if what == "unicode":
            return re.match(given(pattern), given(text), re.U)
        return re.search(given(pattern), given(text))
    except (TypeError, ValueError) as e:
        return type(e).__name__, str(e)


CASES = [
    ("headers", ["<Host: a.b\r\nX-Id:  5 \nbad line\nLast:"]),
    ("headers", ["<"]),
    ("named", ["<x; key=val;z=1"]),
    ("named", ["<key="]),
    ("named", ["<nothing"]),
    ("optional", ["<abab"]),
    ("optional", ["<ba"]),
    ("optional", ["<"]),
    ("changed", ["<ab1, cd2  e,f"]),
    ("changed", ["<"]),
    ("high", ["<a\xe9\xc9b X\x1c\x0b\xff"]),
    ("high", ["<\x85\xa0"]),
    ("shown", [0]),
    ("shown", [2]),
    ("shown", [256]),
    ("shown", [16]),
    ("escaped", ["<a.b\n\xff-*"]),
    ("escaped", ["a.b\n-*"]),
    ("views", ["<a12b3"]),
    ("views", ["<ab"]),
    ("expanded", ["<xyz"]),
    ("expanded", ["<-"]),
    ("text_with_bytes", ["abc"]),
    ("text_with_bytes", [5]),
    ("bytes_with_text", ["<abc"]),
    ("bytes_with_text", [None]),
    ("mixed", ["x", "<bab"]),
    ("mixed", ["x", "<bb"]),
    ("mixed", [5, "<bab"]),
    ("mixed", ["<\\\\", "<bab"]),
    ("mixed_text", ["<x", "bab"]),
    ("mixed_text", ["<x", "bb"]),
    ("compiled", [5]),
    ("compiled", [None]),
    ("compiled", [[1]]),
    ("compiled", [{"a": 1}]),
    ("compiled", ["<a|b"]),
    ("unicode_flag", ["<a"]),
    ("dropped", ["a1b22xx"]),
    ("dropped", [""]),
    ("numbered", ["ab"]),
    ("numbered", ["a1"]),
    ("called", ["a1b2AB"]),
    ("enum_texts", ["abb"]),
    ("ascii_only", ["aé éé É à x X\x1c\x85 \x0b"]),
    ("told", ["", "a", "<a"]),
    ("told", ["", "<a", "a"]),
    ("told", ["", "<a", 5]),
    ("told", ["", {"a": 1}, "a"]),
    ("told", ["sub", "a", "ba"]),
    ("told", ["sub", "<a", "<ba"]),
    ("told", ["unicode", "<a", "<a"]),
    ("told", ["unicode", "a", "a"]),
]
