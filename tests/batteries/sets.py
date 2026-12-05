"""Sets and frozensets: order-independent operations (CPython iterates them in hash order)."""

KEYWORDS = frozenset({"if", "else", "for"})
VOWELS = set("aeiou")
SMALL = {1, 2, 3}


def s1(n):
    a = {1, 2, 3, n}
    b = {3, 4, n}
    return [len(a), 2 in a, 9 in a, sorted(a | b), sorted(a & b), sorted(a - b), sorted(a ^ b), a == {3, 2, 1, n},
            a != b, {1, 2} <= a, {1, 2} < {1, 2}, a >= {1}, a > a, sorted(set("banana")), len(set()), bool(set()),
            sorted(frozenset([3, 1, 3])), frozenset({1}) == {1}, sorted({x % 3 for x in range(10)}), min(a), max(b),
            sum({1, 2, 3}), any({0, ""}), all({1, "a"}), isinstance(a, set), isinstance(frozenset(), frozenset),
            sorted(x * 2 for x in a), {1, 1.0, True} == {1}, len({1, 1.0, True}), sorted(set([(1, 2), (1, 2), (2, 1)]))]


def s2(n):
    s = set()
    s.add(n)
    s.add(n)
    s.update([1, 2], (3,))
    s.discard(99)
    s.discard(1)
    s.remove(2)
    t = s.copy()
    t.add(100)
    u = s.union({7}, [8])
    s.intersection_update({3, n, 50})
    w = {1, 2, 3}
    w.difference_update({2})
    w.symmetric_difference_update({3, 4})
    return [sorted(s), sorted(t), sorted(u), sorted(w), {1, 2}.issubset([1, 2, 3]), {1, 2}.issuperset({2}),
            {1}.isdisjoint({2}), sorted({1, 2, 3}.intersection([2, 3], {3})), sorted({1, 2}.difference({2})),
            sorted({1, 2}.symmetric_difference({2, 3})), {n}.pop(), len(w)]


def s3(n):
    s = {1, 2}
    s.remove(n)


def s4(n):
    return {[1]}


def s5(n):
    f = frozenset({1})
    f.add(2)


def s6(n):
    return set().pop()


def s7(n):
    return {n} | [1]


def s8(n):
    return [{n}, {1, 2, 3}, frozenset(), set(), frozenset([1, 2]), {(1, 2)}]


def s9(word):
    return [word in KEYWORDS, sorted(set(word) & VOWELS), len(KEYWORDS), 2 in SMALL, sorted(SMALL | {9}),
            sum(1 for ch in word if ch in VOWELS)]


CASES = [
    ("s1", [5]),
    ("s2", [9]),
    ("s3", [7]),
    ("s4", [1]),
    ("s5", [1]),
    ("s6", [1]),
    ("s7", [1]),
    ("s8", [4]),
    ("s9", ["for"]),
    ("s9", ["banana"]),
]
