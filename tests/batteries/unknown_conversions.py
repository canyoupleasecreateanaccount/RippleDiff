"""Conversions `%` does not know, and reading empty `__slots__`."""

class A:
    __slots__ = ("a", "b")


class C(A):
    pass


def pb(fmt, a):
    return p(fmt.encode("latin1"), a)


def p(fmt, a):
    try:
        return fmt % a
    except Exception as e:
        return type(e).__name__, str(e)


def q(fmt, a):
    try:
        return fmt % tuple(a)
    except Exception as e:
        return type(e).__name__, str(e)


def r(n):
    out = []
    for o in (A(), C()):
        for k in ("a", "zz"):
            try:
                out.append(getattr(o, k))
            except AttributeError as e:
                out.append(str(e))
        try:
            out.append(o.a)
        except AttributeError as e:
            out.append(str(e))
        try:
            del o.a
        except AttributeError:
            out.append("none")
        o.a = n
        out.append(o.a)
        del o.a
        out.append(hasattr(o, "a"))
    return out


CASES = [
    ("p", ['%z', 3]),
    ("p", ['a%\n', 3]),
    ("p", ['%', 3]),
    ("p", ['%5y', 3]),
    ("p", ['%?', 3]),
    ("pb", ['%z', 3]),
    ("pb", ['a%?', 3]),
    ("pb", ['a%5y', 3]),
    ("q", ['%d %z', [1]]),
    ("q", ['%d %z', [1, 2]]),
    ("q", ['%d %z', ['q', 2]]),
    ("p", ['%z', {}]),
    ("r", [5]),
]
