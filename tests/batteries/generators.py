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


CASES = [
    ("g1", [5]),
    ("g2", [4]),
    ("g3", [3]),
    ("g4", [3]),
    ("g5", [4]),
    ("g6", [1]),
]
