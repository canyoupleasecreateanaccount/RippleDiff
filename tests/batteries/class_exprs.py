"""Class attributes assigned from expressions (computed at import time)."""

import re

LIMIT = 3


def double(x):
    return x * 2


class Base:
    _parse = re.compile(r"([A-Z][a-z]+|[A-Z]+(?![a-z]))")
    TABLE = {k: double(k) for k in range(LIMIT)}
    WORDS = "a b c".split()
    registry = []

    def snake(self, name):
        return "_".join(map(str.lower, self._parse.findall(name)))

    @classmethod
    def csnake(cls, name):
        return "-".join(cls._parse.findall(name))

    def add(self, x):
        self.registry.append(x)
        return len(self.registry)


class Child(Base):
    WORDS = tuple(Base.WORDS) + ("d",)
    FN = staticmethod(double)


def c1(i):
    names = ["HTMLRenderer", "ListItem", "Document", "XWiki20Renderer", ""]
    return (
        Base().snake(names[i]),
        Child.csnake(names[i]),
        Base._parse.pattern,
        Child._parse is Base._parse,
    )


def c2(i):
    Base.registry.clear()
    a, b = Base(), Child()
    return (
        a.add(i),
        b.add(i + 1),
        Base.registry,
        Child.TABLE,
        b.TABLE.get(i),
        Child.WORDS,
        a.WORDS,
        len(Base.WORDS),
    )


CASES = [
    ("c1", [0]),
    ("c1", [1]),
    ("c1", [2]),
    ("c1", [3]),
    ("c1", [4]),
    ("c2", [0]),
    ("c2", [1]),
    ("c2", [2]),
]
