"""str.maketrans and dispatchers made in functions."""

from functools import singledispatch, singledispatchmethod


def a(n):
    return "abc".translate(str.maketrans("ab", "xy"))


def b(n):
    return "abc".translate(str.maketrans("", "", "a")), "ab".translate(
        str.maketrans({"a": "zz", 98: None})
    )


def c(n):
    t = str.maketrans
    return (
        "abc".translate(t("ab", "xy")),
        dict.fromkeys([1, 2], n),
        bytes.fromhex("ff"),
        int.from_bytes(b"ab", "big"),
    )


def d(n):
    @singledispatch
    def inner(v):
        return "other"

    @inner.register(int)
    def _(v):
        return "int", v, n

    @inner.register
    def _(v: str):
        return "str", v

    return inner(n), inner("a"), inner(None)


CASES = [
    ("a", [1]),
    ("b", [1]),
    ("c", [1]),
    ("d", [1]),
]
