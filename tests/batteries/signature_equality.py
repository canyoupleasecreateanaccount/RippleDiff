"""`==` of parameters and signatures."""

import inspect


def noted(a: int, b: str = "x") -> bool:
    return True


def t1(x):
    p, q = inspect.signature(noted).parameters["a"], inspect.signature(noted).parameters["a"]
    return p.name == q.name, p.kind == q.kind, p.default == q.default, p.annotation == q.annotation


def t2(x):
    p, q = inspect.signature(noted).parameters["a"], inspect.signature(noted).parameters["a"]
    return p == q


def t3(x):
    p, q = inspect.signature(noted).parameters["a"], inspect.signature(noted).parameters["a"]
    return [p] == [q], {"a": p} == {"a": q}, p != q


def t4(x):
    p, q = inspect.signature(noted), inspect.signature(noted)
    return p == q, p != q


CASES = [
    ("t1", [1]),
    ("t2", [1]),
    ("t3", [1]),
    ("t4", [1]),
]
