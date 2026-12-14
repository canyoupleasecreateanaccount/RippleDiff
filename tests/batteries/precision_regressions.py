"""Gaps behind wrong findings in the labelled sample of the full rerun: a
subclass attribute bound to an object over a base's literal, and a class
decorator that is the identity under Python 3."""

import sys

PY3 = sys.version_info[0] == 3


class ClickOption:
    def __init__(self, default=None):
        self.default = default


class BaseFeature:
    CLICK_OPTION = None
    LIMIT = 3

    def value(self):
        return self.CLICK_OPTION

    def limit(self):
        return self.LIMIT


class UseCache(BaseFeature):
    CLICK_OPTION = ClickOption(default=False)
    LIMIT = len("abcd")


class Other(BaseFeature):
    CLICK_OPTION = 5


class Plain(BaseFeature):
    pass


def nearest_binder(n):
    u = UseCache()
    return (
        u.value().default,
        Other().value(),
        Plain().value(),
        UseCache.CLICK_OPTION.default,
        u.limit() + n,
        Plain().limit() + n,
    )


if PY3:

    def unicode_compatible(cls):
        return cls

else:

    def unicode_compatible(cls):
        cls.__unicode__ = cls.__str__
        cls.__str__ = lambda x: x.__unicode__().encode("utf-8")
        return cls


@unicode_compatible
class Token:
    def __init__(self, value):
        self.value = value
        self.normalized = str(value).upper()

    def __str__(self):
        return str(self.value)

    def flatten(self):
        return [self.normalized]


def identity_decorator(v):
    t = Token(v)
    return (str(t), t.flatten(), t.value)


CASES = [
    ("nearest_binder", [1]),
    ("identity_decorator", ["select"]),
    ("identity_decorator", [3]),
]
