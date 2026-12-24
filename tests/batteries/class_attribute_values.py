"""Class attributes made by calls, chains of names, comprehensions and blocks."""

import logging
import typing

brotli = None

FANCY = True


def get_logger(file_name, class_name=None):
    parts = file_name.split("_")
    if parts[1].startswith("telegram") and parts[1] != "telegram":
        name = parts[1][9:].title()
    else:
        name = class_name or "Application"
    return logging.getLogger(name)


def label(text, n=1):
    return text.replace("-", "_") * n


class Bot:
    _log = get_logger("x_telegramfoo", class_name="B")
    names = [label(x[0]) for x in [("a-b", 1), ("c-d", 2)]]
    options = [("help-me", None), ("name", "V")]
    option_names = [label(x[0]) for x in options]
    by_name = {label(k): v for k, v in options}
    constructor = klass = list
    a = b = {"k": 1}
    first, second = 1, [2]
    doubled = label("z", 2)
    size = len(options) + 1
    total = 0
    total += size

    def go(self, x):
        self._log.debug("x")
        return self.klass("ab"), self.constructor is self.klass, self.a is self.b, x


class Response:
    DECODERS = ["gzip", "deflate"]
    if brotli is not None:
        DECODERS += ["br"]
    if FANCY:
        DECODERS += ["zstd"]
        LEVEL = 3
    else:
        LEVEL = 1
    REDIRECTS = [301, 302]
    ERRORS = (ValueError, KeyError)
    if brotli is not None:
        ERRORS += (brotli.error,)


class Pool:
    if FANCY:

        def warn(self):
            return "fancy"

    else:

        def warn(self):
            return "plain"

    if not typing.TYPE_CHECKING:

        def more(self, x):
            return x + 1

        @property
        def size(self):
            return 7

    try:

        def tried(self):
            return "tried"

    except Exception:
        pass


class Child(Pool):
    def warn(self):
        return "child " + super().warn()


def a1(n):
    b = Bot()
    return b.names, b.option_names, b.by_name, b.go(n)


def a2(n):
    return Bot.first, Bot.second, Bot.doubled, Bot.size, Bot.total


def a3(n):
    Bot.a["n"] = n
    return Bot.b, Bot._log.name


def b1(n):
    r = Response()
    return r.DECODERS, r.LEVEL, Response.ERRORS, n in r.REDIRECTS


def c1(n):
    p = Pool()
    return p.warn(), p.more(n), p.size, p.tried(), Child().warn(), Child().more(n)


class Number:
    num = None

    def read(self, v):
        try:
            return self.num(v)
        except Exception as e:
            return type(e).__name__


class Integer(Number):
    num = int


class Money(Number):
    @staticmethod
    def num(v):
        return round(float(v), 2)


class Rate(Number):
    def __init__(self, places=None):
        if places is None:
            self.num = float
        else:
            self.num = lambda v: round(float(v), places)


def d1(v):
    return [c.read(v) for c in (Number(), Integer(), Money(), Rate(), Rate(1))]


CASES = [
    ("a1", [3]),
    ("a2", [3]),
    ("a3", [3]),
    ("b1", [301]),
    ("c1", [1]),
    ("d1", ["1.257"]),
    ("d1", ["7"]),
]
