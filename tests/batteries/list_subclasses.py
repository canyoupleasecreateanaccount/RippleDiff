"""Classes derived from list: slices, items, own methods."""


class Stack(list):
    pass


class Path(list):
    def __getitem__(self, i):
        return super().__getitem__(i)


class It:
    def __iter__(self):
        return iter(["a", "b"])


S = lambda: Stack([1, 2])


def a1():
    return max(S()), min(S()), sum(S()), any(S())


def a2():
    return set(S()), tuple(S()), frozenset(S())


def a3():
    return list(enumerate(S())), list(zip(S(), S()))


def a4():
    return S() < [9], [1] < S(), S().count(1), S().copy()


def a5():
    return "-".join(It())


def a6():
    return "-".join(Path(["x", "y"])), "-".join(Stack(["x", "y"]))


def a7():
    x = [0]
    x += S()
    x.extend(S())
    x[1:2] = S()
    return x, [1] + S(), S() + [1], list(map(str, S())), dict.fromkeys(S())


def a8():
    x = {1}
    x |= {2}
    x.update(S())
    return (
        x,
        x.union(S()),
        x.intersection(S()),
        sorted(S(), reverse=True),
        list(filter(None, S())),
        list(reversed(S())),
    )


def a9():
    import itertools

    return (
        list(itertools.chain(S(), [3])),
        list(itertools.product(S(), S())),
        next(iter(S())),
        all(S()),
        len(S()),
        str(S()),
        repr(S()),
        bool(Stack()),
    )


def b1():
    s = S()
    t = s
    s *= 2
    return (
        s,
        t is s,
        S() * 2,
        2 * S(),
        S() == S(),
        S() != S(),
        S() == (1, 2),
        S() is S(),
        id(s) == id(t),
    )


def b3():
    s = Stack([[1], [2]])
    s[0].append(5)
    a = s[:]
    a[1].append(6)
    s[0:1] = [7, 8]
    del s[0]
    return s, a


def b4():
    s = Stack("abc")
    a, b, c = s
    first, *rest = s
    return a, b, c, first, rest, "b" in s, "z" not in s, s[::-1], s[-1:]


def b5():
    s = Stack([1])
    s.x = 5
    return (
        s.x,
        s,
        getattr(s, "x"),
        hasattr(s, "append"),
        hasattr(s, "nope"),
        callable(s.append),
    )


def b6():
    f = S().append
    s = S()
    g = s.append
    g(4)
    return s, list.append(s, 5), s, list.pop(s), len(s), list.__len__(s), [].append(s)


def c1():
    x = [0, 1, 2, 3, 4]
    x[::2] = "abc"
    y = [0, 1, 2]
    y[5:] = [9]
    y[-10:1] = (7, 8)
    y[2:1] = [5]
    z = [1, 2, 3]
    z[::-1] = z
    return x, y, z


def c2():
    out = []
    for f in (
        lambda x: x.__setitem__(slice(0, 1), 5),
        lambda x: x.__setitem__(slice(None, None, 2), [1, 2, 3]),
    ):
        try:
            f([1, 2])
        except (TypeError, ValueError) as e:
            out.append(str(e))
    return out


def c3():
    x = [1, 2]
    try:
        x[::2] = [1, 2, 3]
    except ValueError as e:
        a = str(e)
    try:
        x[0:1] = 5
    except TypeError as e:
        b = str(e)
    try:
        x[::0] = [1]
    except ValueError as e:
        c = str(e)
    s = slice(0, 1)
    x[s] = [7, 8, 9]
    del x[slice(1, None, 2)]
    return a, b, c, x


CASES = [
    ("c1", []),
    ("c2", []),
    ("c3", []),
    ("a1", []),
    ("a2", []),
    ("a3", []),
    ("a4", []),
    ("a5", []),
    ("a6", []),
    ("a7", []),
    ("a8", []),
    ("a9", []),
    ("b1", []),
    ("b3", []),
    ("b4", []),
    ("b5", []),
    ("b6", []),
]
