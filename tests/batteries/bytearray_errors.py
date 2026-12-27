"""Texts of the errors of bytearray and bytes."""


def r(f):
    try:
        return f()
    except Exception as e:
        return type(e).__name__, str(e)


def a0(a):
    return r(lambda: bytearray(b"a")[9])


def a1(a):
    return r(lambda: bytearray().pop())


def a2(a):
    return r(lambda: bytearray(b"a").remove(3))


def a3(a):
    return r(lambda: bytearray([a, 256]))


def a4(a):
    return r(lambda: bytearray(b"a").append("x"))


def a5(a):
    return r(lambda: bytearray(b"a") + "x")


def a6(a):
    return r(lambda: bytearray(-1))


def a7(a):
    return r(lambda: {bytearray(b"a"): 1})


def a8(a):
    return r(lambda: bytearray("x"))


def a9(a):
    return r(lambda: float("nan").as_integer_ratio())


def b0(a):
    return r(lambda: float.fromhex("zz"))


def b1(a):
    out = []
    for f in (lambda: [1][3], lambda: {}["x"]):
        try:
            out.append(f())
        except Exception as e:
            out.append((type(e).__name__, str(e)))
    return out


CASES = [
    ("a0", [1]),
    ("a1", [1]),
    ("a2", [1]),
    ("a3", [1]),
    ("a4", [1]),
    ("a5", [1]),
    ("a6", [1]),
    ("a7", [1]),
    ("a8", [1]),
    ("a9", [1]),
    ("b0", [1]),
    ("b1", [1]),
]
