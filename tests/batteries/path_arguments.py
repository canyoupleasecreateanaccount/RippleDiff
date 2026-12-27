"""os.path with paths, numbers and objects with `__fspath__`, attributes builtin types lack, builtin functions as values."""

import os
import os.path
import pathlib


class P:
    def __init__(self, s):
        self.s = s

    def __fspath__(self):
        return self.s


def a1(p):
    out = []
    for f in (
        os.path.join,
        os.path.dirname,
        os.path.basename,
        os.path.split,
        os.path.splitext,
        os.path.isabs,
        os.path.normpath,
        os.fspath,
        os.path.normcase,
    ):
        try:
            r = f(p)
            out.append(r if not isinstance(p, str) or p.startswith("/") else r[-3:])
        except TypeError as e:
            out.append(str(e))
    return out


def a2():
    p = P("/a/../b.txt")
    return (
        os.path.abspath(p),
        os.path.normpath(p),
        os.path.basename(p),
        os.path.join(p, "c"),
        os.fspath(p),
        os.path.splitext(p),
    )


def a3():
    try:
        return os.path.join("a", 5)
    except TypeError as e:
        return str(e)


def a4():
    return (
        isinstance(P, pathlib.PurePath),
        isinstance(P, type),
        isinstance(int, (os.PathLike, dict)),
        isinstance(P, os.PathLike),
    )


def a5():
    try:
        return int.model_fields
    except AttributeError as e:
        return str(e), hasattr(str, "model_fields"), getattr(float, "model_fields", 1)


def a6():
    try:
        return type(None).model_fields
    except AttributeError as e:
        return str(e)


def a8():
    e = [1]
    f = id
    return f(e) == id(e), sorted([e, e], key=id) == [e, e], {id: 1}[id]


def a9():
    class O:
        pass

    o = O()
    f = setattr
    f(o, "x", 1)
    return o.x, ascii.__name__, open.__name__, input.__name__


def b1():
    o = P("a")
    d = delattr
    d(o, "s")
    return hasattr(o, "s"), [ascii(x) for x in ["é"]], list(map(ascii, ["é"]))


def b2():
    try:
        str("ab", "utf-8")
    except TypeError as e:
        return str(e)


def b3():
    try:
        str(5, "utf-8")
    except TypeError as e:
        return str(e)


def b4():
    return str(bytearray(b"ab"), "utf-8")


CASES = [
    ("a1", [5]),
    ("a1", [None]),
    ("a1", [["a"]]),
    ("a1", ["a/b.c"]),
    ("a1", [""]),
    ("a1", [1.5]),
    ("a1", [True]),
    ("a2", []),
    ("a3", []),
    ("a4", []),
    ("a5", []),
    ("a6", []),
    ("a8", []),
    ("a9", []),
    ("b1", []),
    ("b2", []),
    ("b3", []),
    ("b4", []),
]
