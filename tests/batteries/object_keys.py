"""Objects with their own `__hash__` and `__eq__` as dict keys and set items."""


class Money:
    def __init__(self, n):
        self.n = n

    def __hash__(self):
        return hash(self.n)

    def __eq__(self, o):
        return isinstance(o, Money) and self.n == o.n


class Name:
    def __init__(self, first, last):
        self.first, self.last = first, last

    def __hash__(self):
        return hash((self.first, self.last))

    def __eq__(self, o):
        if not isinstance(o, Name):
            return NotImplemented
        return (self.first, self.last) == (o.first, o.last)


class Bad:
    def __eq__(self, o):
        return True


def a1(a, b):
    return {Money(1): "a"}[Money(a)]


def a2(a, b):
    return Money(a) in {Money(1), Money(2)}


def a3(a, b):
    return (
        len({Money(a), Money(b)}),
        len({Money(x) for x in (a, b, a)}),
        len(set([Money(a), Money(b), 1])),
    )


def a4(a, b):
    d = {Name("x", a): 1}
    d[Name("x", b)] = 2
    d.setdefault(Name("y", 1), []).append(a)
    v = d.pop(Name("x", b))
    return (
        len(d),
        v,
        d.get(Name("x", a)),
        Name("y", 1) in d,
        d.get("x"),
        list(d.values()),
    )


def a5(a, b):
    s = set()
    s.add(Money(a))
    s.add(Money(b))
    s.discard(Money(a))
    return (
        len(s),
        Money(b) in s,
        Money(b) in [Money(a), Money(b)],
        [Money(a)].index(Money(a)),
        [Money(a), Money(b)].count(Money(a)),
    )


def a6(a, b):
    return {(Money(a), 1): 2}.get((Money(b), 1)), len({(Money(a), 1), (Money(b), 1)})


def a7(a, b):
    return {Bad(): 1}


def a8(a, b):
    d = {Money(a): 1, Money(b): 2, 3: 4}
    del d[Money(a)]
    return [k.n if isinstance(k, Money) else k for k in d], {**d, Money(a): 7}[Money(a)]


def a9(a, b):
    x, y = {Money(a), Money(b)}, {Money(b)}
    return (
        len(x | y),
        len(x & y),
        len(x - y),
        y <= x,
        x == {Money(b), Money(a)},
        len(x.union([Money(9)])),
    )


def b1(a, b):
    from collections import Counter, defaultdict

    c = Counter([Money(a), Money(b), Money(a)])
    d = defaultdict(list)
    d[Money(a)].append(1)
    d[Money(b)].append(2)
    return c[Money(a)], len(d), d[Money(b)]


def b2(a, b):
    return (
        dict.fromkeys([Money(a), Money(b)]) == {Money(a): None, Money(b): None},
        [Money(a)] == [Money(b)],
        sorted({Money(a), Money(b)}, key=lambda m: m.n)[0].n,
    )


CASES = [
    ("a1", [1, 1]),
    ("a1", [1, 2]),
    ("a1", [3, 1]),
    ("a2", [1, 1]),
    ("a2", [1, 2]),
    ("a2", [3, 1]),
    ("a3", [1, 1]),
    ("a3", [1, 2]),
    ("a3", [3, 1]),
    ("a4", [1, 1]),
    ("a4", [1, 2]),
    ("a4", [3, 1]),
    ("a5", [1, 1]),
    ("a5", [1, 2]),
    ("a5", [3, 1]),
    ("a6", [1, 1]),
    ("a6", [1, 2]),
    ("a6", [3, 1]),
    ("a7", [1, 1]),
    ("a7", [1, 2]),
    ("a7", [3, 1]),
    ("a8", [1, 1]),
    ("a8", [1, 2]),
    ("a8", [3, 1]),
    ("a9", [1, 1]),
    ("a9", [1, 2]),
    ("a9", [3, 1]),
    ("b1", [1, 1]),
    ("b1", [1, 2]),
    ("b1", [3, 1]),
    ("b2", [1, 1]),
    ("b2", [1, 2]),
    ("b2", [3, 1]),
]
