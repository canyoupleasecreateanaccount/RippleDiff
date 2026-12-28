"""Objects with `__index__` where Python takes an integer, and widths of a format from its arguments."""


class I:
    def __init__(self, k):
        self.k = k

    def __index__(self):
        return self.k


class T:
    def __init__(self, k):
        self.k = k

    def __int__(self):
        return self.k + 1


def one(k, n):
    m = I(k)
    calls = [
        lambda: hex(m),
        lambda: range(m),
        lambda: [5, 6, 7, 8][m],
        lambda: "ab" * m,
        lambda: chr(m),
        lambda: "a b c".split(" ", m),
        lambda: "a".center(m),
        lambda: [1, 2, 3][m:],
        lambda: "abcdef"[1:m],
        lambda: int(m),
        lambda: float(m),
        lambda: bytes(m),
        lambda: bytes([m]),
        lambda: bytearray([m, 1]),
        lambda: round(3.14159, m),
        lambda: "%d" % m,
        lambda: "%x|%o" % (m, m),
        lambda: "%d" % T(k),
        lambda: "%x" % T(k),
        lambda: 1 << m,
        lambda: abs(m),
        lambda: "a-a-a".replace("a", "b", m),
        lambda: "a-a-a".find("a", m),
        lambda: list(enumerate("ab", m)),
        lambda: "%*d" % (m, 1),
    ]
    try:
        return calls[n]()
    except (TypeError, ValueError) as e:
        return f"{type(e).__name__}: {e}"


def widths(w, p):
    out = []
    for fmt, args in [
        ("%*d|", (w, 7)),
        ("%-*s|", (w, "a")),
        ("%.*f", (p, 2.71828)),
        ("%*.*f|%s", (w, p, 2.71828, "x")),
        ("%0*d", (w, 42)),
        ("%.*s|", (p, "abcdef")),
        ("%*d", (w,)),
        ("%*d", w),
        ("%*d %d", (w, 1)),
        ("%*d", (w, 1, 2)),
        ("%*d", ("a", 1)),
        ("%.*f", (None, 1.0)),
        ("%d%% %*d", (1, w, 2)),
        ("%*s", (True, "a")),
    ]:
        try:
            out.append(fmt % args)
        except (TypeError, ValueError) as e:
            out.append(f"{type(e).__name__}: {e}")
    return out


CASES = [
    ("one", [2, 0]), ("one", [2, 1]), ("one", [2, 2]), ("one", [2, 3]), ("one", [2, 4]),
    ("one", [2, 5]), ("one", [2, 6]), ("one", [2, 7]), ("one", [3, 8]), ("one", [2, 9]),
    ("one", [2, 10]), ("one", [2, 11]), ("one", [2, 12]), ("one", [2, 13]), ("one", [2, 14]),
    ("one", [2, 15]), ("one", [2, 16]), ("one", [2, 17]), ("one", [2, 18]), ("one", [2, 19]),
    ("one", [2, 21]), ("one", [2, 22]), ("one", [2, 23]), ("one", [2, 24]),
    ("widths", [5, 2]), ("widths", [0, 0]), ("widths", [-4, -1]), ("widths", [10, 7]),
]
