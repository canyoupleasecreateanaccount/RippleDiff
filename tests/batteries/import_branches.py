"""Unknown conditions at import time: branches that raise or only write a message."""

import functools
import logging
import warnings
import zlib

logger = logging.getLogger(__name__)
REG = {}
SEEN = []


def odd(name):
    return zlib.crc32(name.encode()) == 12345


def register(name):
    def wrap(cls):
        if odd(name):
            raise ValueError(name)
        REG[name] = cls.__name__
        return cls

    return wrap


def loud(name, strict=False):
    def wrap(cls):
        if odd(name):
            text = f"{name} of {cls.__name__} again"
            logger.warning(text)
        elif odd(name + "x"):
            if strict:
                raise ValueError(name)
            warnings.warn("other")
        REG[name] = cls
        return cls

    return wrap


def either(name):
    def wrap(cls):
        if odd(name):
            raise KeyError(name)
        elif odd(name + "y"):
            raise ValueError(name)
        else:
            cls.label = name
        return cls

    return wrap


def checked(cls):
    assert not odd(cls.__name__), "taken"
    SEEN.append(cls.__name__)
    return cls


def later(cls):
    note = "none"
    if odd(cls.__name__):
        note = "odd"
        logger.info("odd")
    SEEN.append(cls.__name__)
    cls.note = "x"
    return cls


@register("a")
class A:
    pass


@register("b")
class B:
    pass


@loud("c")
class C:
    def go(self):
        return 3


@loud("d", strict=True)
class D:
    def go(self):
        return 4


@either("e")
class E:
    pass


@checked
class F:
    pass


@later
class G:
    pass


class Base:
    subs = {}

    def __init_subclass__(cls, key="", **kw):
        super().__init_subclass__(**kw)
        if odd(key):
            raise TypeError(f"duplicate {key}")
        Base.subs[key] = cls.__name__


class P(Base, key="p"):
    pass


class Q(Base, key="q"):
    pass


def f1(x):
    return sorted(k for k in REG if len(k) == 1), REG["a"], REG["b"]


def f2(x):
    return REG["c"]().go(), REG["d"]().go()


def f3(x):
    return E.label, E().label


def f4(x):
    return list(SEEN), G.note


def f5(x):
    return dict(Base.subs)


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
]
