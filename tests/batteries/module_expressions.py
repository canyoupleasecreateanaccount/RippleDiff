"""Module names assigned once from an expression the evaluator computes
when a run first reads them, as the import would have: calls of the
analyzed code, instances of its classes, builtins, the environment. A
name that a decorator or a function changes is not computed."""

import os

DEBUG = os.getenv("APP_DEBUG", "0") == "1"
BOOL_MAP = {True: "yes", False: "no"}


class Filter:
    def __init__(self, v):
        self.v = v

    def __call__(self):
        return self.v


ALWAYS = Filter(True)
NEVER = Filter(False)
_bool_to_filter = {True: ALWAYS, False: NEVER}


def build_table():
    return {i: i * i for i in range(5)}


TABLE = build_table()
NAMES = sorted(["b", "a", "c"])
COMMANDS = {"run": len, "show": str.upper}
REGISTRY = {}


def register(f):
    REGISTRY[f.__name__] = f
    return f


@register
def hello():
    return 1


SEP = "-".join(["a", "b"])
LIMIT = max(3, 7)


def to_filter(b):
    return _bool_to_filter[b]()


def square(n):
    return TABLE.get(n), NAMES, SEP, LIMIT, DEBUG, BOOL_MAP[n > 2]


def command(name, arg):
    return COMMANDS[name](arg)


class Reg:
    def __init__(self):
        self.items = []

    def add(self, x):
        self.items.append(x)
        return x


# Changed only while functions run: built once per run, changes kept.
_reg = Reg()
_cache = {}


def cached(k):
    if k not in _cache:
        _cache[k] = k * 2
    return _cache[k], len(_cache)


def reg(x):
    _reg.add(x)
    _reg.add(x + 1)
    return _reg.items


class _Repr:
    def __init__(self, prefix):
        self.prefix = prefix

    def repr(self, x):
        return self.prefix + repr(x)


class _Quoter:
    def __init__(self, safe):
        self.safe = safe

    def __call__(self, text):
        return "".join(c if c in self.safe else "%" for c in text)


class _Other:
    def repr(self, x):
        return "other"

    def __call__(self, text):
        return "other"


brepr = _Repr("<").repr
QUOTE = _Quoter("abc")


def value_calls(x):
    return (brepr(x), QUOTE(str(x) + "abz"))


CASES = [
    ("to_filter", [True]),
    ("to_filter", [False]),
    ("square", [3]),
    ("square", [9]),
    ("command", ["run", "abc"]),
    ("command", ["show", "abc"]),
    ("command", ["nope", "abc"]),
    ("cached", [2]),
    ("reg", [1]),
    ("value_calls", [7]),
    ("value_calls", ["a"]),
]
