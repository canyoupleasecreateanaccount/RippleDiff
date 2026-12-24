"""Module names and registries changed by calls made at import time."""

import functools

HANDLERS = {}
ORDER = []
CACHE = {}
READY = False
COUNT = 0


def handler(name, *names):
    def deco(f):
        for n in (name, *names):
            HANDLERS[n] = f
        ORDER.append(name)
        return f

    return deco


def plain(f):
    HANDLERS[f.__name__] = f
    return f


def cached(f):
    @functools.wraps(f)
    def wrapper(x):
        if x not in CACHE:
            CACHE[x] = f(x)
        return CACHE[x]

    return wrapper


@handler("a", "aa")
def do_a(x):
    return "A" + x


@handler("b")
def do_b(x):
    return "B" + x


@plain
def do_c(x):
    return "C" + x


@cached
def slow(x):
    return x + "!"


def f1(n):
    return HANDLERS[n](n)


def f2(n):
    return sorted(HANDLERS), ORDER


def f3(n):
    return len(CACHE), slow(n), len(CACHE), slow(n), CACHE


def _init(k):
    global READY, COUNT
    READY = True
    COUNT += k
    CACHE_2["k"] = k


CACHE_2 = {}
_init(3)
_init(4)


def f4(n):
    return READY, COUNT, CACHE_2


class Registry:
    def __init__(self, name):
        self.name = name
        self.items = {}

    def register(self, key=None):
        def deco(obj):
            self.items[key or obj.__name__] = obj
            return obj

        return deco

    def __getitem__(self, k):
        return self.items[k]

    def __contains__(self, k):
        return k in self.items

    def names(self):
        return list(self.items)


MODELS = Registry("models")
OTHER = Registry("other")


@MODELS.register()
class Net:
    size = 3

    def __init__(self, n):
        self.n = n


@MODELS.register("big")
class Net2(Net):
    size = 30


@OTHER.register()
def fn(x):
    return x * 2


def f5(n):
    return (
        MODELS["Net"](n).size,
        MODELS["big"](n).n,
        "Net2" in MODELS,
        MODELS.names(),
        OTHER.names(),
        OTHER["fn"](n),
    )


class expose:
    seen = []

    def __init__(self, f):
        self.f = f
        self.seen.append(f.__name__)

    def __call__(self, *a):
        return self.f(*a)


@expose
def e1(x):
    return x


@expose
def e2(x):
    return x


def f6(n):
    return expose.seen


def fill(target, items):
    for k, v in items:
        target[k] = v


TABLE = {}
fill(TABLE, [("x", 1), ("y", 2)])


def f7(n):
    return TABLE, TABLE.get("x"), TABLE["y"]


def swap():
    return HANDLERS.get("zz"), "a" in HANDLERS, list(HANDLERS)[0]


LEVELS = {"low": 1}
LEVELS["mid"] = 2
LEVELS.update(high=3)
for _k in list(LEVELS):
    LEVELS[_k.upper()] = LEVELS[_k]


def f8(n):
    return LEVELS


NAMES = []


def add_name(x):
    NAMES.append(x)
    return x


FIRST = add_name("first")
SECOND = add_name("second")


def f9(n):
    return NAMES, FIRST


CASES = [
    ("f1", ["a"]),
    ("f1", ["aa"]),
    ("f1", ["b"]),
    ("f1", ["do_c"]),
    ("f1", ["q"]),
    ("f2", ["b"]),
    ("f3", ["b"]),
    ("f4", ["b"]),
    ("f5", ["b"]),
    ("f6", ["b"]),
    ("f7", ["b"]),
    ("swap", []),
    ("f8", ["b"]),
    ("f9", ["b"]),
]
