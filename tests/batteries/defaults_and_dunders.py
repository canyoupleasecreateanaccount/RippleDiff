"""Computed defaults of dataclass fields, `...` as a value, methods called
through the class (`set.union(a, b)`), special methods an object lacks."""

import io
from dataclasses import dataclass, field


@dataclass(frozen=True)
class Pad:
    x: int = 2**3
    y: int = 1


@dataclass
class Box:
    pad: Pad = Pad()
    size: int = 1024**2
    name: str = "a" * 3
    n: int = field(default=2 + 3, repr=True)


class Plain:
    def __init__(self, a):
        self.a = a


def t_defaults(k: int):
    b = Box(size=k)
    r = b.pad.x + b.n, b.name, b.size, Box().size, Box().pad is b.pad
    return r, k


def t_ellipsis_eq(k: int):
    xs = [k, ..., "a"]
    r = [x == ... for x in xs], xs[1] is Ellipsis, repr(...), type(...).__name__
    return r, k


def t_unions(k: int):
    a = {1, 2, k}
    b = {3, k}
    xs = [3, 1]
    list.append(xs, k)
    r = (
        sorted(set.union(a, b)),
        sorted(set.intersection(a, b)),
        str.upper("ab"),
        xs,
        dict.get({"a": k}, "a"),
    )
    return r, k


def t_unbound(k: int):
    r = str.upper(k)
    return r, k


def t_ident(k: int):
    a = k
    r = a is k, () is (), "" is "", None is None
    return r, k


def t_dunder(k: int):
    p = Plain(k)
    r = (
        hasattr(p, "__iter__"),
        hasattr(p, "__len__"),
        getattr(p, "__call__", None),
        hasattr(p, "__eq__"),
    )
    return r, k


def t_dunder_err(k: int):
    p = Plain(k)
    r = p.__iter__
    return r, k


def t_buffers(k: int):
    s = io.StringIO()
    s.write("a" * (k % 5))
    s.write("b")
    s.seek(0)
    r = s.read(), s.getvalue()
    return r, k


def t_fmt(k: int):
    r = "{} {a}".format(k, a=k + 1)
    return r, k


CASES = [
    ("t_defaults", [3]),
    ("t_ellipsis_eq", [3]),
    ("t_unions", [3]),
    ("t_unbound", [3]),
    ("t_ident", [3]),
    ("t_dunder", [3]),
    ("t_dunder_err", [3]),
    ("t_buffers", [3]),
    ("t_fmt", [3]),
]
