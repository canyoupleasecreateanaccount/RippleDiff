"""Errors of loops that change what they iterate."""

from collections import OrderedDict, defaultdict, deque, Counter


def text(f):
    try:
        return f()
    except Exception as e:
        return type(e).__name__ + ": " + str(e)


def grow(kind):
    d = {
        "d": {1: 1},
        "o": OrderedDict({1: 1}),
        "f": defaultdict(int, {1: 1}),
        "c": Counter([1]),
    }[kind]

    def go():
        for k in d:
            d[k + 1] = 0
        return list(d)

    return text(go)


def grow_ordered(n):
    d = OrderedDict((i, i) for i in range(3))
    seen = []

    def go():
        for k, v in d.items():
            seen.append(k)
            if k == n:
                d[7] = v
        return seen

    return text(go), seen, list(d)


def move_ordered():
    d = OrderedDict((i, i) for i in range(3))

    def go():
        for k in d:
            d.move_to_end(0)
        return list(d)

    return text(go)


def grow_view(which):
    d = {1: 1, 2: 2}

    def go():
        for k in {"keys": d.keys(), "values": d.values(), "items": d.items()}[which]:
            d.pop(1, None)
        return list(d)

    return text(go)


def grow_set():
    s = {1, 2, 3}

    def go():
        for k in s:
            s.discard(k)
        return sorted(s)

    return text(go)


def grow_deque():
    q = deque([1, 2])

    def go():
        for k in q:
            q.append(k)
        return list(q)

    return text(go)


def grow_list():
    x = [1, 2]
    for k in x:
        if len(x) < 6:
            x.append(k * 2)
    return x


def held_iterator():
    d = {1: 1}
    it = iter(d)
    d[2] = 2
    return text(lambda: next(it))


def ended_iterator():
    d = {1: 1}
    it = iter(d)
    a = next(it)
    b = next(it, None)
    d[2] = 2
    return a, b, next(it, None)


def same_size():
    d = {1: 1, 2: 2}
    for k in d:
        d[k] = d[k] + 1
    return d


CASES = [
    ("grow", ["d"]),
    ("grow", ["o"]),
    ("grow", ["f"]),
    ("grow", ["c"]),
    ("grow_ordered", [0]),
    ("grow_ordered", [1]),
    ("grow_ordered", [2]),
    ("move_ordered", []),
    ("grow_view", ["keys"]),
    ("grow_view", ["values"]),
    ("grow_view", ["items"]),
    ("grow_set", []),
    ("grow_deque", []),
    ("grow_list", []),
    ("held_iterator", []),
    ("ended_iterator", []),
    ("same_size", []),
]
