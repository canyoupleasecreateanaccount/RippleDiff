"""Callees that stop early on something the simulation does not model
leave the caller's objects known when what runs after the stop only reads
them (logging, warnings, pure standard-library calls); hasattr and getattr
on builtin values; inspect predicates."""

import collections.abc
import inspect
import json
import logging
import math
import os
import warnings

log = logging.getLogger(__name__)
logger = logging.getLogger("x")


def opaque():
    return os.urandom(4)


def notify(items):
    token = opaque()
    if token:
        token = len(token)
    log.debug("items %s %s", items, token)
    logger.info("count=%d", len(items))
    return token


def warn_about(cfg):
    token = opaque()
    if token:
        token = 1
    warnings.warn("deprecated %r" % (cfg,), DeprecationWarning)
    return token


def describe(path_parts, data):
    token = opaque()
    if token:
        token = 1
    p = os.path.join(*path_parts)
    s = json.dumps(data)
    return token, p, s, math.floor(1.5)


class Service:
    def __init__(self):
        self.logger = logging.getLogger("svc")
        self.seen = []

    def handle(self, items):
        token = opaque()
        if token:
            token = 1
        self.logger.warning("handling %s", items)
        return token


def caller_log(n):
    items = [n, n + 1]
    notify(items)
    return items


def caller_warn(n):
    cfg = {"n": n}
    warn_about(cfg)
    return cfg


def caller_pure(a, b):
    parts = [a, b]
    data = {"k": [a]}
    describe(parts, data)
    return parts, data


def caller_method(n):
    s = Service()
    items = [n]
    s.handle(items)
    return items, s.seen


def Extra(_):
    pass


class Marker:
    pass


Self = Marker()


def p_has(x):
    return (hasattr(x, "__voluptuous_compile__"), hasattr(x, "keys"), hasattr(x, "append"),
            hasattr(x, "__len__"), hasattr(x, "real"), hasattr(x, "__iter__"))


def p_is(x):
    return x is Extra, x is Self


def p_isclass(x):
    return inspect.isclass(x), callable(x)


def p_mapping(x):
    return isinstance(x, collections.abc.Mapping)


def p_type_in(x):
    return type(x) in (int, str, object, type(None))


def p_getattr(x, name):
    return getattr(x, name, "dflt")


def p_getattr_err(x):
    return getattr(x, "nope")


def plain():
    pass


class K:
    def m(self):
        pass


def p_inspect():
    k = K()
    return (inspect.isfunction(plain), inspect.isfunction(len), inspect.isfunction(k.m),
            inspect.ismethod(k.m), inspect.ismethod(plain), inspect.isclass(K),
            inspect.isclass(k), inspect.isclass(int), inspect.isfunction(lambda: 1))


CASES = [
    ("caller_log", [1]),
    ("caller_log", [-3]),
    ("caller_warn", [2]),
    ("caller_pure", ["a", "b"]),
    ("caller_method", [5]),
("p_has", [{"a": 1}]),
    ("p_has", [[1]]),
    ("p_has", [3]),
    ("p_is", [{"a": 1}]),
    ("p_isclass", [{"a": 1}]),
    ("p_isclass", [3]),
    ("p_mapping", [{"a": 1}]),
    ("p_type_in", [3]),
    ("p_type_in", [None]),
    ("p_getattr", [{"a": 1}, "nope"]),
    ("p_getattr", [None, "x"]),
    ("p_getattr", ["s", "zz"]),
    ("p_getattr_err", [{"a": 1}]),
    ("p_getattr_err", [None]),
    ("p_getattr_err", [1.5]),
    ("p_has", ["s"]),
    ("p_has", [None]),
    ("p_inspect", []),
]
