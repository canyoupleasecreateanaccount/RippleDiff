"""Annotations in `inspect.signature`: objects, `Any`, generic aliases and constructors."""

import inspect
from typing import Any, Optional


class Conf:
    pass


def f(
    a,
    b: int,
    c: str = "x",
    *args: float,
    d: Conf = None,
    e: "int" = 3,
    g: None = None,
    **kw: dict,
) -> bool:
    return a


def g(a, b: Optional[int] = None):
    return a


class K:
    def __init__(self, a: int, b: Conf):
        self.a = a


def a1(x):
    return {
        n: p.annotation
        for n, p in inspect.signature(f).parameters.items()
        if n not in ("a", "d")
    }


def a2(x):
    return [
        p.annotation is inspect.Parameter.empty
        for p in inspect.signature(f).parameters.values()
    ]


def a3(x):
    return [
        p.annotation != inspect.Parameter.empty
        for p in inspect.signature(g).parameters.values()
    ]


def a4(x):
    return (
        inspect.signature(f).return_annotation,
        inspect.signature(g).return_annotation is inspect.Signature.empty,
    )


def a5(x):
    ps = inspect.signature(f).parameters
    return ps["b"].annotation(x), ps["c"].annotation(x), ps["d"].annotation is Conf


def a6(x):
    out = {}
    for name, p in inspect.signature(K).parameters.items():
        if p.annotation is inspect.Parameter.empty:
            continue
        out[name] = p.annotation.__name__
    return out


def a7(x):
    return {
        p.name: (p.annotation if p.annotation != inspect.Parameter.empty else Any)
        is int
        for p in inspect.signature(K.__init__).parameters.values()
        if p.name != "self"
    }


def a8(x):
    return inspect.signature(g).parameters["b"].annotation == int


def a9(x):
    return isinstance(inspect.signature(f).parameters["b"].annotation, type)


CASES = [
    ("a1", [1]),
    ("a2", [1]),
    ("a3", [1]),
    ("a4", [1]),
    ("a5", ["7"]),
    ("a6", [1]),
    ("a7", [1]),
    ("a8", [1]),
    ("a9", [1]),
]
