"""The re module: patterns, matches, findall, sub, split."""
import re

WORD = re.compile(r"(?P<key>\w+)=(?P<value>[^;]*)")
DATE = re.compile(r"(\d{4})-(\d\d)-(\d\d)")
SPACES = re.compile(r"\s+")


def r1(s):
    m = WORD.match(s)
    if not m:
        return None
    return m.group(), m.group(1), m.group("value"), m.groups(), m.groupdict(), m.span(2), m.start(), m.end("key")


def r2(s):
    return re.findall(r"\d+", s), re.findall(r"(\w)(\d)", s), re.findall(r"(a)|b", s)


def r3(s):
    return re.sub(r"(\d+)", r"<\1>", s), re.subn(r"a|b", "-", s), re.sub(r"x*", "-", s)


def r4(s):
    return re.split(r",\s*", s), re.split(r"(,)", s), SPACES.split(s.strip(), 1), re.split(r"x*", s)


def r5(s):
    m = DATE.search(s)
    return (m.groups() if m else None), DATE.fullmatch(s) is not None, bool(re.match(r"^\d", s))


def r6(s):
    return re.sub(r"(?i)hello", "bye", s), re.findall(r"^\w+$", s, re.M), re.search(r"a.c", s, re.S) is not None


def r7(s):
    return re.sub(r"\w+", lambda m: m.group(0).upper(), s), [m.span() for m in re.finditer(r"o", s)]


def r8(s):
    p = re.compile(r"(a)?b")
    m = p.search(s)
    return repr(p), p.pattern, p.groups, (m.group(1), m.start(1), m.groups("-")) if m else None


def r9(s):
    return re.match(r"(?:ab)+?c", s), re.escape(s), re.fullmatch(r"[a-c]*", s)


def r10(s):
    return (
        re.search(r"(?<=\$)\d+", s).group() if re.search(r"(?<=\$)\d+", s) else None,
        re.findall(r"\b\w", s),
        re.sub(r"(\w)\1", r"[\g<1>]", s),
        re.findall(r"\d+(?!px)", s),
    )


CASES = [
    ("r1", ["name=value;rest"]),
    ("r1", ["=x"]),
    ("r1", ["key=;"]),
    ("r2", ["a1b2c33 x9"]),
    ("r2", ["ab ba"]),
    ("r3", ["a12b3"]),
    ("r3", ["abc"]),
    ("r4", ["a, b,c,,d"]),
    ("r4", ["  one two  three "]),
    ("r5", ["on 2024-01-31 we"]),
    ("r5", ["2024-01-31"]),
    ("r6", ["Hello HELLO\nworld\nfoo bar"]),
    ("r6", ["a\nc"]),
    ("r7", ["foo boo zoo"]),
    ("r8", ["xxab"]),
    ("r8", ["xb"]),
    ("r9", ["ababc"]),
    ("r9", ["a.b*c"]),
    ("r10", ["cost $120 and 30px 40 aabbc"]),
]
