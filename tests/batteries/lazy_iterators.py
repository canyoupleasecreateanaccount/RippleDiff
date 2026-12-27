"""`map`, `zip`, `enumerate`, `filter` and `reversed` read one item at a time
and only once: how far they read their source, what a second pass gives,
exceptions raised by an item."""

import itertools


def take(it, n):
    for i, x in enumerate(it):
        if i == n:
            return
        yield x


def t_enum_list(k: int):
    r = [i * x for i, x in enumerate([3, 4, 5], 1)]
    return r, k


def t_enum_gen(k: int):
    r = list(enumerate(x * 2 for x in range(3)))
    return r, k


def t_enum_inf(k: int):
    r = []
    for i, x in enumerate(itertools.count(5)):
        if i > 3:
            break
        r.append(x)
    return r, k


def t_map_func(k: int):
    seen = []

    def f(x):
        seen.append(x)
        return x + 1

    m = map(f, [1, 2, 3])
    r = sum(m), seen
    return r, k


def t_map_raise(k: int):
    m = map(int, ["1", "x", "3"])
    r = []
    try:
        for v in m:
            r.append(v)
    except ValueError:
        r.append("bad")
    return r, k


def t_map_raise_outside(k: int):
    r = 0
    try:
        m = map(int, ["1", "x", "3"])
        r = 1
    except ValueError:
        r = 2
    return r, k


def t_map_two(k: int):
    r = list(map(lambda a, b: a * b, [1, 2, 3], [4, 5]))
    return r, k


def t_filter(k: int):
    r = list(filter(None, [0, 1, "", "a"])), list(filter(lambda x: x > 1, [1, 2, 3]))
    return r, k


def t_zip_pairs(k: int):
    it = iter([1, 2, 3, 4, 5])
    r = list(zip(it, it)), list(it)
    return r, k


def t_zip_count(k: int):
    c = itertools.count()
    r = list(zip("abc", c)), next(c)
    return r, k


def t_zip_count_first(k: int):
    c = itertools.count()
    r = list(zip(c, "abc")), next(c)
    return r, k


def t_zip_strict(k: int):
    try:
        r = list(zip([1, 2], [3], strict=True))
    except ValueError as e:
        r = "strict"
    return r, k


def t_next_enum(k: int):
    e = enumerate("ab")
    r = next(e), next(e), next(e, None)
    return r, k


def t_next_map(k: int):
    m = map(str, [1, 2])
    r = next(m), list(m), list(m)
    return r, k


def t_zip_twice(k: int):
    z = zip([1, 2], [3, 4])
    r = list(z), list(z)
    return r, k


def t_unzip(k: int):
    a, b = zip(*[(1, 2), (3, 4)])
    r = a, b
    return r, k


def t_enum_bad(k: int):
    try:
        enumerate(5)
        r = 0
    except TypeError as e:
        r = "type"
    return r, k


def t_map_join(k: int):
    r = (
        ",".join(map(str, range(4))),
        max(map(len, ["a", "bbb"])),
        dict(zip("ab", [1, 2])),
    )
    return r, k


def t_sorted_map(k: int):
    items = {"b": 1, "a": 2}
    r = (
        sorted(map(lambda p: p[0] * p[1], items.items())),
        any(map(str.isdigit, ["a", "1"])),
    )
    return r, k


class Acc:
    def __init__(self):
        self.total = 0

    def add(self, x):
        self.total += x
        return self.total


def t_map_method(k: int):
    a = Acc()
    r = list(map(a.add, [1, 2, 3])), a.total
    return r, k


def t_reversed(k: int):
    v = reversed([1, 2, 3])
    r = next(v), list(v), list(v), bool(map(str, []))
    return r, k


def t_isinstance(k: int):
    from collections.abc import Iterable, Iterator

    m = map(str, [1])
    r = (
        isinstance(m, Iterator),
        isinstance(m, Iterable),
        isinstance(enumerate([]), list),
    )
    return r, k


def t_len_map(k: int):
    try:
        r = len(map(str, [1]))
    except TypeError as e:
        r = "no len"
    return r, k


def t_index_zip(k: int):
    try:
        r = zip([1], [2])[0]
    except TypeError as e:
        r = "no index"
    return r, k


def t_star(k: int):
    r = [*map(str, [1, 2]), *zip("a", "b")], {**dict(enumerate("ab"))}
    return r, k


def t_in(k: int):
    m = map(str, [1, 2, 3])
    r = "2" in m, list(m)
    return r, k


def t_unpack(k: int):
    a, *b = map(int, "123")
    r = a, b
    return r, k


def t_chain(k: int):
    r = (
        list(itertools.chain(map(str, [1]), reversed("ab"))),
        list(itertools.islice(enumerate("abcd"), 2)),
    )
    return r, k


def t_nested(k: int):
    r = (
        list(map(tuple, zip([1, 2], [3, 4]))),
        [list(x) for x in map(reversed, [[1, 2], [3]])],
    )
    return r, k


def t_sum_gen_twice(k: int):
    g = (x for x in [1, 2, 3])
    r = sum(g), sum(g)
    return r, k


CASES = [
    ("t_enum_list", [3]),
    ("t_enum_gen", [3]),
    ("t_enum_inf", [3]),
    ("t_map_func", [3]),
    ("t_map_raise", [3]),
    ("t_map_raise_outside", [3]),
    ("t_map_two", [3]),
    ("t_filter", [3]),
    ("t_zip_pairs", [3]),
    ("t_zip_count", [3]),
    ("t_zip_count_first", [3]),
    ("t_zip_strict", [3]),
    ("t_next_enum", [3]),
    ("t_next_map", [3]),
    ("t_zip_twice", [3]),
    ("t_unzip", [3]),
    ("t_enum_bad", [3]),
    ("t_map_join", [3]),
    ("t_sorted_map", [3]),
    ("t_map_method", [3]),
    ("t_reversed", [3]),
    ("t_isinstance", [3]),
    ("t_len_map", [3]),
    ("t_index_zip", [3]),
    ("t_star", [3]),
    ("t_in", [3]),
    ("t_unpack", [3]),
    ("t_chain", [3]),
    ("t_nested", [3]),
    ("t_sum_gen_twice", [3]),
]
