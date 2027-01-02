"""Attributes of code objects, locks, loggers and other objects of the library."""

import contextlib
import io
import logging
import threading


def taken(a, b=2, *, c):
    d = a + b
    return [d for _ in range(c)]


def other(a, b=2, *, c):
    return a


def made(kind):
    if kind == "code":
        return taken.__code__
    if kind == "lock":
        return threading.Lock()
    if kind == "logger":
        return logging.getLogger("app")
    if kind == "suppress":
        return contextlib.suppress(ValueError)
    if kind == "text":
        return io.StringIO("a")
    return io.BytesIO(b"a")


def attribute(kind, name):
    return hasattr(made(kind), name)


def attribute_or(kind, name):
    return getattr(made(kind), name, None) is None


def missing(kind, name):
    try:
        getattr(made(kind), name)
    except AttributeError:
        return "missing"
    return "there"


def read():
    code = taken.__code__
    return code.co_name, code.co_argcount, code.co_kwonlyargcount, code.co_varnames[:3]


def compared():
    return taken.__code__ == taken.__code__, taken.__code__ is taken.__code__, taken.__code__ == other.__code__


def replaced(name):
    code = taken.__code__.replace(co_name=name)
    return code.co_name, code.co_argcount, taken.__code__.co_name, code == taken.__code__


CASES = [
    ("attribute", ["code", "co_consts"]),
    ("attribute", ["code", "co_filename"]),
    ("attribute", ["code", "co_lines"]),
    ("attribute", ["code", "replace"]),
    ("attribute", ["code", "nothing"]),
    ("attribute", ["lock", "acquire"]),
    ("attribute", ["lock", "locked"]),
    ("attribute", ["lock", "nothing"]),
    ("attribute", ["logger", "handlers"]),
    ("attribute", ["logger", "setLevel"]),
    ("attribute", ["suppress", "_exceptions"]),
    ("attribute", ["suppress", "nothing"]),
    ("attribute", ["text", "getvalue"]),
    ("attribute", ["text", "getbuffer"]),
    ("attribute", ["bytes", "getbuffer"]),
    ("attribute_or", ["code", "nothing"]),
    ("attribute_or", ["lock", "nothing"]),
    ("missing", ["code", "nothing"]),
    ("missing", ["lock", "nothing"]),
    ("missing", ["text", "nothing"]),
    ("read", []),
    ("compared", []),
    ("replaced", ["kept"]),
]
