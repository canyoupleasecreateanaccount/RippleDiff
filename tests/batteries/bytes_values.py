"""bytes values: literals, repr, encode/decode, methods and operators."""

TEXTS = ["", "abc", "café", "naïve ☃", "a'b", "a\"b", "a'\"b", "tab\tnl\n", "x😀y", "ÿ"]
RAW = [b"", b"abc", b"\xff", b"caf\xc3\xa9", b"\xe2\x82", b"\xe2\x82x", b"\xed\xa0\x80", b"\x80abc", b"a\x00\x7f\\", b"\xf0\x9f\x98"]


def catch(fn):
    try:
        return fn()
    except Exception as e:  # noqa: BLE001
        return (type(e).__name__, str(e))


def kind(fn):
    try:
        fn()
        return None
    except Exception as e:  # noqa: BLE001
        return type(e).__name__


def b1(i):
    s = TEXTS[i]
    return [catch(lambda: s.encode(enc, err)) for enc in ("utf-8", "ascii", "latin-1", "UTF8", "Latin1") for err in ("strict", "ignore", "replace", "backslashreplace", "xmlcharrefreplace")]


def b2(i):
    b = RAW[i]
    return [catch(lambda: b.decode(enc, errors=err)) for enc in ("utf-8", "ascii", "latin-1") for err in ("strict", "ignore", "replace", "backslashreplace")]


def b3(i):
    b = RAW[i]
    return (repr(b), str(b), f"{b}", len(b), list(b), bool(b), b[1:], b[::-1], catch(lambda: b[0]), catch(lambda: b[-1]), b.hex())


def b4(i):
    b = TEXTS[i].encode()
    return (
        b.upper(), b.lower(), b.swapcase(), b.isdigit(), b.isalpha(), b.isspace(), b.isascii(), b.islower(), b.isupper(),
        b.startswith(b"a"), b.endswith((b"c", b"y")), b.find(b"a"), b.rfind(b"a"), b.count(b"a"), catch(lambda: b.index(b"z")),
        b"a" in b, 97 in b, catch(lambda: "a" in b), catch(lambda: 300 in b),
        b.replace(b"a", b"AA"), b.replace(b"", b"-", 2), b.partition(b"b"), b.rpartition(b"b"),
        b.removeprefix(b"a"), b.removesuffix(b"c"),
    )


def b5(i):
    b = [b"  a b  c  ", b"a,b,,c", b"\t\nx\x0b\x0cy ", b"", b"one"][i % 5]
    return (
        b.split(), b.split(None, 1), b.rsplit(None, 1), b.split(b","), b.split(b",", 1), b.rsplit(b",", 1),
        b.strip(), b.lstrip(), b.rstrip(), b.strip(b" a"), b",".join([b"x", b"y"]), catch(lambda: b",".join([b"x", "y"])),
        catch(lambda: b.split(b"")),
    )


def b6(i):
    x = RAW[i]
    return (
        x + b"!", x * 2, 2 * x, catch(lambda: x + "s"), x == b"abc", x == "abc", kind(lambda: x < "a"), x < b"b", x >= b"",
        sorted([x, b"b", b"a"]), {x: 1}[x], len({x, x}), isinstance(x, bytes), isinstance(x, (str, bytes)), isinstance("s", bytes),
        type(x).__name__,
    )


def b7(i):
    return [
        catch(lambda: bytes()), catch(lambda: bytes(3)), catch(lambda: bytes([1, 2, 255])), catch(lambda: bytes([256])),
        catch(lambda: bytes("é", "utf-8")), catch(lambda: bytes("é")), catch(lambda: bytes(-1)), catch(lambda: bytes(b"ab")),
        catch(lambda: bytes(range(i))), catch(lambda: bytes.fromhex("de ad BE ef")), catch(lambda: bytes.fromhex("abc")),
        catch(lambda: bytes.fromhex("zz")), catch(lambda: str(b"\xc3\xa9", "utf-8")), catch(lambda: bytes("é", encoding="ascii", errors="replace")),
    ]


def attrs(e):
    return (type(e).__name__, e.encoding, e.object, e.start, e.end, e.reason, e.args, str(e), repr(e))


def b8(i):
    out = []
    try:
        RAW[i].decode("utf-8")
    except UnicodeDecodeError as e:
        out.append(attrs(e))
    try:
        TEXTS[i].encode("ascii")
    except UnicodeError as e:
        out.append(attrs(e))
    try:
        raise UnicodeDecodeError("ascii", RAW[i] + b"\xff", 0, 1, "custom reason")
    except ValueError as e:
        out.append(attrs(e))
    return out


CASES = [
    ('b1', [0]),
    ('b1', [1]),
    ('b1', [2]),
    ('b1', [3]),
    ('b1', [4]),
    ('b1', [5]),
    ('b1', [6]),
    ('b1', [7]),
    ('b1', [8]),
    ('b1', [9]),
    ('b2', [0]),
    ('b2', [1]),
    ('b2', [2]),
    ('b2', [3]),
    ('b2', [4]),
    ('b2', [5]),
    ('b2', [6]),
    ('b2', [7]),
    ('b2', [8]),
    ('b2', [9]),
    ('b3', [0]),
    ('b3', [1]),
    ('b3', [2]),
    ('b3', [3]),
    ('b3', [4]),
    ('b3', [5]),
    ('b3', [6]),
    ('b3', [7]),
    ('b3', [8]),
    ('b3', [9]),
    ('b4', [0]),
    ('b4', [1]),
    ('b4', [2]),
    ('b4', [3]),
    ('b4', [4]),
    ('b4', [5]),
    ('b4', [6]),
    ('b4', [7]),
    ('b4', [8]),
    ('b4', [9]),
    ('b5', [0]),
    ('b5', [1]),
    ('b5', [2]),
    ('b5', [3]),
    ('b5', [4]),
    ('b6', [0]),
    ('b6', [1]),
    ('b6', [2]),
    ('b6', [3]),
    ('b6', [4]),
    ('b6', [5]),
    ('b6', [6]),
    ('b6', [7]),
    ('b6', [8]),
    ('b6', [9]),
    ('b7', [0]),
    ('b7', [1]),
    ('b7', [2]),
    ('b8', [0]),
    ('b8', [1]),
    ('b8', [2]),
    ('b8', [3]),
    ('b8', [4]),
    ('b8', [5]),
    ('b8', [6]),
    ('b8', [7]),
    ('b8', [8]),
    ('b8', [9]),
]
