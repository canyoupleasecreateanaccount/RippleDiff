"""Objects with `__iter__`, `keys` or `__getitem__` where builtin functions and methods take iterables and mappings."""


class It:
    def __init__(self, *a):
        self.a = a

    def __iter__(self):
        return iter(self.a)


class Seq:
    def __getitem__(self, i):
        return "abc"[i]


def g1():
    return ",".join(It("a", "b"))


def g2():
    return set(It(1, 2))


def g3():
    return frozenset(It(1, 2))


def g4():
    return dict(It((1, 2)))


def g5():
    x = []
    x.extend(It(1, 2))
    return x


def g6():
    x = [0]
    x += It(1, 2)
    return x


def g7():
    x = [0, 1]
    x[1:] = It(4, 5)
    return x


def g8():
    return (
        {1}.union(It(2)),
        {1, 2}.intersection(It(2)),
        {1, 2}.difference(It(2)),
        {1}.issubset(It(1)),
        {1}.issuperset(It(1)),
        {1}.isdisjoint(It(1)),
    )


def g9():
    x = {1}
    x.update(It(3), It(4))
    return x


def h1():
    x = {1: 1}
    x.update(It((3, 4)))
    return x, dict.fromkeys(It(1, 2)), dict.fromkeys(It(1), 5)


def h2():
    return (
        list(zip(It(1, 2), It(3, 4))),
        list(enumerate(It(5))),
        list(map(str, It(1))),
        list(filter(None, It(0, 1))),
    )


def h3():
    return (
        max(It(1, 2)),
        min(It(1, 2)),
        sum(It(1, 2)),
        any(It(0)),
        all(It(0)),
        sorted(It(2, 1)),
        tuple(It(1)),
        list(It(1)),
    )


def h4():
    a, b = It(1, 2)
    c, *d = It(1, 2, 3)
    return a, b, c, d, [*It(1)], {*It(1)}, 1 in It(1), 2 not in It(1)


def h5():
    import collections

    return (
        collections.Counter(It("a", "a")),
        collections.deque(It(1)),
        list(collections.OrderedDict(It(("a", 1)))),
    )


def h6():
    import itertools

    return (
        list(itertools.chain(It(1), It(2))),
        list(itertools.chain.from_iterable(It([1], [2]))),
        list(itertools.islice(It(1, 2, 3), 2)),
        list(itertools.product(It(1), It(2))),
        list(itertools.zip_longest(It(1), It(2, 3))),
    )


def h7():
    return (
        bytes(It(65, 66)),
        bytearray(It(65)),
        max(It(1), default=0),
        min(It(), default=4),
        sum(It(1), 5),
        sorted(It(1, 2), reverse=True),
        max(It(1, -3), key=abs),
    )


def h8():
    return (
        "".join(Seq()),
        sorted(set(Seq())),
        list(Seq()),
        tuple(Seq()),
        sorted(Seq()),
        "b" in Seq(),
        list(zip(Seq(), Seq()))[0],
        list(enumerate(Seq())),
    )


def h9():
    try:
        set(5)
    except TypeError as e:
        a = str(e)
    try:
        "".join(object())
    except TypeError as e:
        b = str(e)
    try:
        [].extend(3)
    except TypeError as e:
        c = str(e)
    return a, b, c


def i1():
    import functools

    return (
        functools.reduce(lambda a, b: a + b, It(1, 2, 3)),
        divmod(7, 2),
        next(iter(It(4))),
        list(reversed([*It(1, 2)])),
    )


def i2():
    l = [1, 2]
    n = 0
    for i, x in enumerate(l):
        n += 1
        if n < 3:
            l.append(x)
    return l, n


def i3():
    l = [1]
    it = iter(l)
    next(it)
    l.append(2)
    return next(it, None), l


CASES = [
    ("g1", []),
    ("g2", []),
    ("g3", []),
    ("g4", []),
    ("g5", []),
    ("g6", []),
    ("g7", []),
    ("g8", []),
    ("g9", []),
    ("h1", []),
    ("h2", []),
    ("h3", []),
    ("h4", []),
    ("h5", []),
    ("h6", []),
    ("h7", []),
    ("h8", []),
    ("h9", []),
    ("i1", []),
    ("i2", []),
    ("i3", []),
]
