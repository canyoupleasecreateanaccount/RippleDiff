"""An object attribute assigned an unknown value is unknown only where it is
read: the run goes on, other attributes stay known, a later assignment makes
it known again, hasattr finds it. An instance attribute hides a method of
the class."""

import os


def opaque():
    return os.urandom(2)


class Conn:
    def __init__(self, host, port):
        self.host = host
        self.port = port
        self.sock = opaque()
        self.retries = 3

    def describe(self):
        return f"{self.host}:{self.port} x{self.retries}"

    def bump(self):
        self.retries += 1
        return self.retries

    def uses_sock(self):
        return self.sock


class Handler:
    def __init__(self):
        self.cb = opaque()

    def cb(self):
        return "method"


def la_describe(h, p):
    c = Conn(h, p)
    return c.describe(), c.bump()


def la_sock(h):
    return Conn(h, 1).uses_sock()


def la_overwrite(h):
    c = Conn(h, 1)
    c.sock = "known"
    return c.uses_sock()


def la_hasattr(h):
    c = Conn(h, 1)
    return hasattr(c, "sock"), hasattr(c, "nope")


def la_return_obj(h):
    return Conn(h, 1)


def la_repr(h):
    return repr(Conn(h, 1))[:5]


def la_shadow():
    return Handler().cb()


class Box:
    def __init__(self):
        self.fn = len

    def size(self, x):
        return self.fn(x)


def la_inst_callable(x):
    return Box().size(x)


CASES = [
    ("la_describe", ["h", 80]),
    ("la_overwrite", ["h"]),
    ("la_hasattr", ["h"]),
    ("la_inst_callable", [[1, 2]]),
]
