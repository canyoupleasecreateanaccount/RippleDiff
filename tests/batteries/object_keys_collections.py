"""Objects with their own `__hash__` in Counter, defaultdict and the like."""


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


def p1(a):
    from collections import Counter

    return len(Counter([Money(a), Money(2)]))


def p2(a):
    from collections import Counter

    return Counter({"a": 1})[Money(a)], Counter([Money(a)])[Money(a)]


def p3(a):
    from collections import defaultdict

    d = defaultdict(list)
    d[Money(a)].append(1)
    return len(d)


def p4(a):
    from collections import defaultdict

    d = defaultdict(list)
    return d[Money(a)]


def p5(a):
    d = {}
    d.setdefault(Money(a), []).append(1)
    d[Money(a)] += [2]
    return len(d), d[Money(a)]


CASES = [
    ("p1", [1]),
    ("p2", [1]),
    ("p3", [1]),
    ("p4", [1]),
    ("p5", [1]),
]
