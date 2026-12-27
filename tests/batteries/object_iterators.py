"""next() and iter() on objects of the analyzed code call their __next__
and __iter__; StopIteration from __next__ gives next()'s default. A for
loop, list(), unpacking and comprehensions iterate an object through its
__iter__: an iterator object, a generator or an iterator of a list."""


class Countdown:
    def __init__(self, n):
        self.n = n

    def __iter__(self):
        return self

    def __next__(self):
        if self.n <= 0:
            raise StopIteration
        self.n -= 1
        return self.n


class Stream:
    def __init__(self, items):
        self.items = list(items)
        self.pos = 0

    def __next__(self):
        if self.pos >= len(self.items):
            raise StopIteration()
        self.pos += 1
        return self.items[self.pos - 1]

    def look(self):
        return self.items[self.pos] if self.pos < len(self.items) else None


def oi_next(n):
    c = Countdown(n)
    return next(c), next(c)


def oi_default(n):
    c = Countdown(n)
    return next(c, "done")


def oi_stop(n):
    return next(Countdown(n))


def oi_iter_self(n):
    c = Countdown(n)
    return iter(c) is c


def oi_stream(xs):
    s = Stream(xs)
    first = next(s)
    return first, s.look(), next(s, None)


class Plain:
    pass


def oi_no_next(x):
    return next(Plain())



class Pairs:
    """Iterates like werkzeug's Headers: __iter__ returns iter(a list)."""

    def __init__(self, items):
        self._list = list(items)

    def __iter__(self):
        return iter(self._list)


class Letters:
    def __init__(self, text):
        self.text = text

    def __iter__(self):
        for c in self.text:
            if c != " ":
                yield c.upper()


class Wrong:
    def __iter__(self):
        return Plain()


def oi_for_iterator(n):
    out = []
    for x in Countdown(n):
        out.append(x)
    return out


def oi_for_pairs(items):
    found = None
    for key, value in Pairs(items):
        if key.lower() == "location":
            found = value
    return found


def oi_list_generator(text):
    return list(Letters(text)), [c * 2 for c in Letters(text)]


def oi_unpack(items):
    a, b = Pairs(items)
    return a, b


def oi_sorted(n):
    return sorted(Countdown(n)), sum(Countdown(n))


def oi_wrong_iter(x):
    for item in Wrong():
        return item
    return x


def oi_not_iterable(x):
    for item in Plain():
        return item
    return x

CASES = [
    ("oi_next", [3]),
    ("oi_next", [1]),
    ("oi_default", [0]),
    ("oi_default", [2]),
    ("oi_stop", [0]),
    ("oi_iter_self", [2]),
    ("oi_stream", [["a", "b"]]),
    ("oi_stream", [["a"]]),
    ("oi_no_next", [0]),
    ("oi_for_iterator", [3]),
    ("oi_for_iterator", [0]),
    ("oi_for_pairs", [[["Location", "/a"], ["X", "1"]]]),
    ("oi_for_pairs", [[]]),
    ("oi_list_generator", ["a b"]),
    ("oi_unpack", [[1, 2]]),
    ("oi_unpack", [[1]]),
    ("oi_sorted", [4]),
    ("oi_wrong_iter", [0]),
    ("oi_not_iterable", [0]),
]
