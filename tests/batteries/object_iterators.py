"""next() and iter() on objects of the analyzed code call their __next__
and __iter__; StopIteration from __next__ gives next()'s default."""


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
]
