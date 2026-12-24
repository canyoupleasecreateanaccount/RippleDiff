"""Registries filled at import time through local names, results of functions, defaults and arguments."""

import zlib
from collections import defaultdict


class R1:
    reg = defaultdict(dict)

    @classmethod
    def register(cls, name):
        r = R1.reg[cls]

        def add(sub):
            if zlib.crc32(name.encode()) % 2 == 7:
                raise ValueError
            r[name] = sub
            return sub

        return add


@R1.register("a")
class A1(R1):
    pass


def f1(n):
    return sorted(R1.reg[R1])


class R2:
    reg = {}

    @classmethod
    def register(cls, name):
        r = R2.reg

        def add(sub):
            if zlib.crc32(name.encode()) % 2 == 7:
                raise ValueError
            r[name] = sub
            return sub

        return add


@R2.register("a")
class A2(R2):
    pass


def f2(n):
    return sorted(R2.reg)


class R3:
    reg = {}

    @classmethod
    def register(cls, name):
        def add(sub):
            if zlib.crc32(name.encode()) % 2 == 7:
                raise ValueError
            r = cls.reg
            r[name] = sub
            return sub

        return add


@R3.register("a")
class A3(R3):
    pass


def f3(n):
    return sorted(R3.reg)


REG4 = {}


def register4(name):
    r = REG4.setdefault("x", [])

    def add(sub):
        if zlib.crc32(name.encode()) % 2 == 7:
            raise ValueError
        r.append(name)
        return sub

    return add


@register4("a")
def g4():
    pass


def f4(n):
    return REG4


REG5 = {}


def table():
    return REG5


def register5(name):
    if zlib.crc32(name.encode()) % 2 == 7:
        raise ValueError
    table()[name] = 1


register5("a")


def f5(n):
    return REG5


class R6:
    def __init__(self):
        self.items = {}

    def register(self, name):
        items = self.items

        def add(sub):
            if zlib.crc32(name.encode()) % 2 == 7:
                raise ValueError
            items[name] = 1
            return sub

        return add


REG6 = R6()


@REG6.register("a")
def g6():
    pass


def f6(n):
    return REG6.items


REG7 = {}


def register7(name, into=REG7):
    if zlib.crc32(name.encode()) % 2 == 7:
        raise ValueError
    into[name] = 1


register7("a")


def f7(n):
    return REG7


REG8 = {}


def register8(name, into):
    if zlib.crc32(name.encode()) % 2 == 7:
        raise ValueError
    into[name] = 1


register8("a", REG8)


def f8(n):
    return REG8


REG9 = {"k": {}}


def register9(name):
    for v in REG9.values():
        if zlib.crc32(name.encode()) % 2 == 7:
            raise ValueError
        v[name] = 1


register9("a")


def f9(n):
    return REG9


class R10:
    reg = {}

    def __init_subclass__(cls, **kw):
        if zlib.crc32(cls.__name__.encode()) % 2 == 7:
            raise ValueError
        t = R10.reg
        t[cls.__name__] = 1


class A10(R10):
    pass


def g1(n):
    return R10.reg


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
    ("f6", [1]),
    ("f7", [1]),
    ("f8", [1]),
    ("f9", [1]),
    ("g1", [1]),
]
