"""`with` on a generator function decorated with `contextlib.contextmanager`:
the generator runs up to its `yield`, the body runs there and an exception
from the body is raised at the `yield`; a generator that handles it and
finishes suppresses it, `return` in the body runs the code after the
`yield` first, and a generator that does not yield raises RuntimeError."""

from contextlib import contextmanager
import contextlib

LOG = []


@contextmanager
def tag(name):
    LOG.append("<" + name)
    try:
        yield name.upper()
    finally:
        LOG.append(name + ">")


@contextmanager
def swallow(kind):
    try:
        yield
    except ValueError:
        if kind == "keep":
            raise
        LOG.append("swallowed")


@contextlib.contextmanager
def plain(x):
    yield x * 2


@contextmanager
def no_yield(flag):
    if flag:
        yield 1


class Indent:
    def __init__(self):
        self.level = 0

    @contextmanager
    def deeper(self):
        self.level += 1
        yield self.level
        self.level -= 1

    def render(self, words):
        out = []
        for w in words:
            with self.deeper() as lvl:
                out.append(" " * lvl + w)
        return out, self.level


def use_tag(n):
    LOG.clear()
    with tag(n) as t:
        LOG.append(t)
    return list(LOG)


def early(n):
    LOG.clear()
    with tag(n):
        if n == "r":
            return "ret", list(LOG)
        LOG.append("body")
    return "end", list(LOG)


def errors(kind, v):
    LOG.clear()
    try:
        with swallow(kind):
            if v < 0:
                raise ValueError("neg")
            LOG.append(v)
    except ValueError:
        return "raised", list(LOG)
    return "ok", list(LOG)


def double(x):
    with plain(x) as y:
        return y + 1


def none_yield(flag):
    try:
        with no_yield(flag) as v:
            return v
    except RuntimeError:
        return "runtime"


def indent(words):
    return Indent().render(words)


def nested(a, b):
    LOG.clear()
    with tag(a):
        with tag(b) as inner:
            LOG.append(inner)
    return list(LOG)


CASES = [
    ("use_tag", ["p"]),
    ("early", ["r"]),
    ("early", ["x"]),
    ("errors", ["drop", -1]),
    ("errors", ["keep", -1]),
    ("errors", ["drop", 3]),
    ("double", [4]),
    ("none_yield", [True]),
    ("none_yield", [False]),
    ("indent", [["a", "b"]]),
    ("nested", ["x", "y"]),
]
