"""heapq and bisect: order of ties, keys, errors."""

import heapq
import bisect
from heapq import heappush, heappop, merge
from bisect import bisect, insort


class T:
    def __init__(self, n):
        self.n = n

    def __lt__(self, other):
        return self.n < other.n

    def __repr__(self):
        return f"T{self.n}"


class Seq:
    def __init__(self, items):
        self.items = items

    def __len__(self):
        return len(self.items)

    def __getitem__(self, i):
        return self.items[i]


def a1(k):
    h = []
    out = []
    for x in k:
        heappush(h, x)
        out.append(list(h))
    while h:
        out.append((heappop(h), list(h)))
    return out


def a2(k):
    h = list(k)
    heapq.heapify(h)
    return h, heapq.heapreplace(h, 4), h[:], heapq.heappushpop(h, 100), h


def a3(k):
    h = [T(3), T(1), T(2)]
    heapq.heapify(h)
    heappush(h, T(0))
    return (
        repr(h),
        repr(heapq.nsmallest(2, h)),
        repr(heapq.nlargest(2, h, key=lambda t: -t.n)),
    )


def a4(k):
    try:
        heappop([])
    except IndexError as e:
        return str(e)


def a5(k):
    try:
        heappush([1], "a")
    except TypeError as e:
        return str(e)


def a6(k):
    return (
        list(merge([1, 4, 7], (2, 5), iter([0, 9]))),
        list(merge([3, 1], [2], reverse=True)),
        list(merge(["b", "cc"], ["aaa"], key=len)),
    )


def a7(k):
    a = [1, 3, 3, 5]
    b = [bisect(a, x) for x in (0, 1, 3, 4, 9)]
    c = [bisect_left_of(a, x) for x in (0, 1, 3, 4, 9)]
    insort(a, 3.5)
    return a, b, c


def bisect_left_of(a, x):
    import bisect as bm

    return bm.bisect_left(a, x)


def a8(k):
    from bisect import bisect_left, insort_left, bisect_right

    rows = [("a", 1), ("b", 3), ("c", 5)]
    insort_left(rows, ("d", 4), key=lambda r: r[1])
    return (
        rows,
        bisect_left(rows, 3, key=lambda r: r[1]),
        bisect_right(rows, 3, lo=1, hi=2, key=lambda r: r[1]),
    )


def a9(k):
    from bisect import bisect_left

    try:
        bisect_left([1], 0, lo=-1)
    except ValueError as e:
        return str(e)


def b1(k):
    from bisect import bisect_left

    return (
        bisect_left(Seq([1, 5, 9]), 6),
        bisect_left((1, 5, 9), 5),
        bisect_left(range(0, 100, 7), 50),
        bisect_left("abd", "c"),
    )


def b2(k):
    f = heapq.heappush
    h = []
    for x in k:
        f(h, (x % 3, -x))
    return h


def b3(k):
    todo = [(0, "a")]
    seen = []
    graph = {"a": [(1, "b"), (4, "c")], "b": [(2, "c"), (6, "d")], "c": [(3, "d")]}
    while todo:
        cost, node = heapq.heappop(todo)
        if node in [s for _, s in seen]:
            continue
        seen.append((cost, node))
        for c, n in graph.get(node, []):
            heapq.heappush(todo, (cost + c, n))
    return seen


def b4(k):
    return (
        heapq.nsmallest(0, k),
        heapq.nlargest(-1, k),
        heapq.nsmallest(1, []),
        heapq.nlargest(10, k),
        heapq.nsmallest(2, {"b": 1, "a": 2}),
    )


def b5(k):
    h = [5, 4]
    try:
        heapq.heapify((3, 2))
    except TypeError as e:
        return "TypeError"


def b6(k):
    return (
        "é".encode("utf-8-sig"),
        b"\xef\xbb\xbfab".decode("utf-8-sig"),
        b"ab".decode("UTF_8_SIG"),
    )


def b7(k):
    return (
        str(b"ab", "utf-8"),
        str(b"ab", encoding="ascii"),
        str(b"\xff", "ascii", "replace"),
        str(b"\xff", errors="ignore"),
    )


def b8(k):
    try:
        str("ab", "utf-8")
    except TypeError as e:
        return str(e)


CASES = [
    ("a1", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a2", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a3", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a4", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a5", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a6", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a7", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a8", [[5, 1, 4, 1, 3, 9, 2]]),
    ("a9", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b1", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b2", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b3", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b4", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b5", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b6", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b7", [[5, 1, 4, 1, 3, 9, 2]]),
    ("b8", [[5, 1, 4, 1, 3, 9, 2]]),
]
