"""Containers changed while an iterator, a view or a loop reads them."""


def j1():
    d = {1: 1, 2: 2}
    for k in d.keys():
        del d[k]
    return d


def j2():
    d = {1: 1, 2: 2}
    for k, v in d.items():
        d[k + 10] = v
    return d


def j3():
    d = {1: 1, 2: 2}
    for k, v in d.items():
        d[k] = v + 1
    return d


def j4():
    d = {1: 1, 2: 2}
    k = d.keys()
    i = d.items()
    v = d.values()
    d[3] = 3
    return list(k), list(i), list(v), len(k), 3 in k, (3, 3) in i, 3 in v


def j5():
    d = {1: 1, 2: 2}
    for i, k in enumerate(d):
        d[k + 5] = i
    return d


def j6():
    d = {1: 1, 2: 2}
    it = iter(d)
    next(it)
    d[4] = 1
    return next(it)


def j7():
    d = {1: 1, 2: 2}
    for v in d.values():
        d.pop(v)
    return d


def j8():
    d = {1: [1], 2: [2]}
    ks = d.keys()
    del d[1]
    r = d.keys() - {5}
    return sorted(ks), r, ks == d.keys(), bool(ks), repr(ks)


def j9():
    l = [3, 1, 2]
    out = []
    for i, x in enumerate(l):
        if x == 1:
            l.pop(i)
        out.append((i, x))
    return out, l


def k1():
    l = [1, 2, 3]
    for a, b in zip(l, l[1:]):
        l.remove(a)
    return l


def k2():
    l = [1, 2, 3, 4]
    return [l.pop() for x in l], l


def k3():
    l = [1, 2, 3, 4]
    r = []
    for x in reversed(l):
        l.remove(x)
        r.append(x)
    return r, l


def k4():
    s = {1, 2}
    for x in s:
        s.discard(x)
    return s


def k5():
    l = [1, 2, 3]
    for i, x in enumerate(l, 1):
        l[i - 1] = x * 2
        if i < 3:
            l[i] += 10
    return l


def k6():
    l = [1, 2, 3]
    it = iter(l)
    l.clear()
    return list(it), next(iter([]), 0)


def k7():
    l = [1, 2, 3]
    it = iter(l)
    list(it)
    l.append(4)
    return list(it)


def k8():
    from collections import deque

    q = deque([1, 2])
    for x in q:
        q.append(x)
    return q


def k9():
    d = {1: 1, 2: 2}
    return [d.pop(k) for k in d]


def m1():
    d = {1: 1, 2: 2}
    v = d.values()
    d[1] = 7
    return list(v), sum(v), max(v)


def m2():
    d = {}
    ks = d.keys()

    def add(x):
        d[x] = 1
        return ks

    add(1)
    return len(add(2)), list(ks)


CASES = [
    ("j1", []),
    ("j2", []),
    ("j3", []),
    ("j4", []),
    ("j5", []),
    ("j6", []),
    ("j7", []),
    ("j8", []),
    ("j9", []),
    ("k1", []),
    ("k2", []),
    ("k3", []),
    ("k4", []),
    ("k5", []),
    ("k6", []),
    ("k7", []),
    ("k8", []),
    ("k9", []),
    ("m1", []),
    ("m2", []),
]
