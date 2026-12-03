"""Generators: functions with yield, yield from, generator expressions, next and iter."""


def count_up(n):
    i = 0
    while i < n:
        yield i
        i += 1


def evens(xs):
    for x in xs:
        if x % 2 == 0:
            yield x * 10


def chain(*parts):
    for p in parts:
        yield from p
    yield "end"


def failing(n):
    yield 1
    yield 2
    raise ValueError(f"bad {n}")


def pairs(d):
    for k in sorted(d):
        yield k, d[k]


def g1(n):
    return [list(count_up(n)), sum(count_up(n)), list(evens(range(n))), list(chain([1, 2], "ab", count_up(2))),
            dict(pairs({"b": 2, "a": 1})), max(count_up(n)), sorted(evens([5, 4, 2]), reverse=True),
            [x + 1 for x in count_up(3)], tuple(count_up(0)), any(x > 2 for x in count_up(n)), "-".join(str(x) for x in count_up(3))]


def g2(n):
    gen = count_up(n)
    first = next(gen)
    second = next(gen)
    rest = list(gen)
    again = list(gen)
    return [first, second, rest, again, next(gen, "done"), next(iter([7, 8])), next(iter({}), None), next(iter("xy"))]


def g3(n):
    out = []
    try:
        for x in failing(n):
            out.append(x)
    except ValueError as e:
        out.append(str(e))
    return out


def g4(n):
    return list(failing(n))


def g5(n):
    gen = (x * x for x in range(n))
    total = sum(gen)
    return [total, list(gen), next((x for x in range(10) if x > n), -1)]


def g6(n):
    return next(count_up(0))



# Generators that change state, read whole by their caller at once.


class Walker:
    def __init__(self, items):
        self.items = items
        self.seen = 0

    def walk(self):
        for x in self.items:
            self.seen += 1
            yield x * 2


def drain(log, xs):
    for x in xs:
        log.append(x)
        yield x + 1


def gw_list(xs):
    w = Walker(xs)
    out = list(w.walk())
    return out, w.seen


def gw_sorted(xs):
    log = []
    return sorted(drain(log, xs)), log


def gw_join(words):
    log = []
    return "-".join(drain_str(log, words)), log


def drain_str(log, words):
    for w in words:
        log.append(len(w))
        yield w.upper()


def gw_sum_tuple(xs):
    w = Walker(xs)
    return sum(w.walk()), tuple(w.walk()), w.seen


def gw_raise(xs):
    log = []
    try:
        return list(drain(log, xs))
    except TypeError:
        return "err", log


CASES = [
    ("gw_list", [[1, 2, 3]]),
    ("gw_sorted", [[3, 1, 2]]),
    ("gw_join", [["ab", "c"]]),
    ("gw_sum_tuple", [[1, 2]]),
    ("gw_raise", [[1, "x", 3]]),
    ("g1", [5]),
    ("g2", [4]),
    ("g3", [3]),
    ("g4", [3]),
    ("g5", [4]),
    ("g6", [1]),
]
