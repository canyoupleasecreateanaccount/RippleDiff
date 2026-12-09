"""Gaps found by the full rerun of the pilots: a dataclass that defines `__init__`."""

from dataclasses import dataclass, field


@dataclass
class Result:
    stdout: str
    stderr: str
    calls: list

    def __init__(self, stdout, stderr="", extra_calls=None):
        self.stdout = stdout
        self.stderr = stderr
        self.calls = list(extra_calls or [])
        self.seen = len(self.calls)


@dataclass
class Counted:
    n: int
    total: int = field(default=0)

    def __init__(self, n):
        self.n = n
        self.total = n * 2

    def __post_init__(self):
        self.total = -1


def d1(n):
    r = Result("out", extra_calls=list(range(n)))
    return (r.stdout, r.stderr, r.calls, r.seen, repr(r))


def d2(n):
    a = Result("x", extra_calls=[n])
    b = Result("x", "", [n])
    return (a == b, a != Result("y", extra_calls=[n]))


def d3(n):
    c = Counted(n)
    return (c.n, c.total, repr(c), c == Counted(n))


def d4(n):
    try:
        Result("x", calls=[n])
    except TypeError:
        # The generated `__init__` would take `calls`; the one written does not.
        return "TypeError"
    return "built"


CASES = [
    ("d1", [2]),
    ("d2", [3]),
    ("d3", [4]),
    ("d4", [1]),
]
