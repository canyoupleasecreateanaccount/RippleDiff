"""What a generator returns, and `send()`, `throw()` and `close()`."""


class Item:
    def __init__(self, n):
        self.n = n


def count(n):
    total = 0
    for i in range(n):
        yield i
        total += i
    return total


def silent(n):
    yield n


def failing(n):
    yield n
    raise ValueError(f"bad {n}")


def outer(n):
    first = yield from count(n)
    second = yield from silent(first)
    third = yield from [7, 8]
    return first, second, third


def value_of(n):
    g = count(n)
    out = []
    while True:
        try:
            out.append(next(g))
        except StopIteration as e:
            return out, e.value, e.args, str(e), repr(e)


def twice(n):
    g = count(n)
    out = []
    for _ in range(n + 3):
        try:
            out.append(next(g))
        except StopIteration as e:
            out.append(e.value)
    return out


def nested(n):
    g = outer(n)
    out = list(g)
    h = outer(n)
    while True:
        try:
            out.append(next(h))
        except StopIteration as e:
            return out, e.value


def passed_on(n):
    def wrap():
        r = yield from count(n)
        yield ("done", r)
    return list(wrap())


def default(n):
    g = count(n)
    return [next(g, "end") for _ in range(n + 2)]


def sends(n):
    g = count(n)
    out = []
    try:
        out.append(g.send(None))
        out.append(g.send("ignored"))
        out.append(g.send(5))
        out.append(g.send(6))
    except StopIteration as e:
        out.append(("stop", e.value))
    return out


def sends_first(n):
    g = count(n)
    try:
        g.send(1)
    except TypeError as e:
        return str(e), next(g)


def sends_late(n):
    g = silent(n)
    out = list(g)
    try:
        g.send(1)
    except StopIteration as e:
        return out, e.value


def fails(n):
    g = failing(n)
    out = [next(g)]
    try:
        g.send(None)
    except ValueError as e:
        out.append(str(e))
    try:
        next(g)
    except StopIteration as e:
        out.append(e.value)
    return out


def closes(n):
    g = count(n)
    first = next(g, None)
    g.close()
    try:
        next(g)
    except StopIteration as e:
        return first, e.value


def returned_object(n):
    def make():
        yield 1
        return [n]
    g = make()
    next(g)
    try:
        next(g)
    except StopIteration as e:
        e.value.append(2)
        return e.value


def returned_none(n):
    def make():
        if n:
            return
        yield 1
    r = []

    def wrap():
        r.append((yield from make()))
    return list(wrap()), r


CASES = [
    ("value_of", [0]), ("value_of", [3]), ("twice", [0]), ("twice", [2]), ("nested", [0]), ("nested", [3]),
    ("passed_on", [0]), ("passed_on", [4]), ("default", [2]), ("sends", [0]), ("sends", [2]), ("sends", [6]),
    ("sends_first", [2]), ("sends_late", [2]), ("fails", [4]), ("closes", [0]), ("closes", [3]),
    ("returned_object", [1]), ("returned_none", [0]), ("returned_none", [1]),
]
