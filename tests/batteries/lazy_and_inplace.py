"""Infinite and very large itertools read one item at a time; Counter and
dict operators with other mappings, in place and not; json.dumps
sort_keys with number keys; augmented-assignment error wording; Python 2
compatibility branches and imports inside functions."""

import itertools
import json
import sys
from collections import Counter, OrderedDict, defaultdict, deque
from itertools import count, cycle, islice, repeat

PY2 = sys.version_info[0] == 2

if PY2:

    def is_text(obj):
        return isinstance(obj, (str, unicode))  # noqa: F821

else:

    def is_text(obj):
        return isinstance(obj, str)


if sys.version_info >= (3, 0):

    def major():
        return 3

else:

    def major():
        return 2


def compat_text(x):
    return is_text(x)


def compat_major():
    return major()


def local_import(n):
    import math

    return math.floor(n)


def local_from(n):
    from math import ceil as up

    return up(n)


# count, cycle, repeat


def count_first(n):
    return list(islice(count(), n))


def count_from(start, step, n):
    return list(islice(count(start, step), n))


def count_float(n):
    return list(islice(count(0.5, 0.25), n))


def count_repr(start):
    return repr(count(start))


def count_repr_step(start, step):
    return repr(count(start, step))


def count_next(start):
    c = count(start)
    next(c)
    next(c)
    return next(c)


def count_bad(x):
    count(x)


def count_zip(xs):
    return list(zip(count(1), xs))


def count_enumerate_like(xs):
    out = []
    for i, x in zip(count(10, -2), xs):
        out.append((i, x))
    return out


def count_for_break(limit):
    total = 0
    for i in count():
        if i >= limit:
            break
        total += i
    return total


def cycle_first(xs, n):
    return list(islice(cycle(xs), n))


def cycle_empty(n):
    return list(islice(cycle([]), n))


def cycle_zip(xs, ys):
    return list(zip(cycle(xs), ys))


def cycle_next(xs):
    c = cycle(xs)
    return [next(c) for _ in range(5)]


def repeat_forever(x, n):
    return list(islice(repeat(x), n))


def repeat_repr(x):
    return repr(repeat(x))


def repeat_zip(x, ys):
    return list(zip(ys, repeat(x)))


def takewhile_count(limit):
    return list(itertools.takewhile(lambda x: x < limit, count()))


def compress_count(flags):
    return list(itertools.compress(count(), flags))


def islice_step(start, stop, step):
    return list(islice(count(), start, stop, step))


def islice_after(n):
    c = count()
    first = list(islice(c, n))
    return first, next(c)


# Combinatorics beyond the materialization limit


def product_big(n):
    return list(islice(itertools.product(range(30), repeat=3), n))


def product_big_next():
    p = itertools.product("abcdefghij", repeat=5)
    next(p)
    return next(p)


def permutations_big(n):
    return list(islice(itertools.permutations(range(12), 4), n))


def combinations_big(n):
    return list(islice(itertools.combinations(range(40), 4), n))


def combinations_of_most(n, r):
    # The last ones have few places to choose from.
    return len(list(itertools.combinations(range(n), r)))


def cwr_big(n):
    return list(islice(itertools.combinations_with_replacement(range(30), 4), n))


def product_zip(xs):
    return list(zip(xs, itertools.product(range(25), repeat=3)))


# Counter and dict operators


def counter_plus_dict(d):
    return Counter(a=1) + d


def dict_plus_counter(d):
    return d + Counter(a=1)


def counter_or_dict(d):
    return Counter(a=1, b=2) | d


def dict_or_counter(d):
    return d | Counter(a=1)


def ordered_or_dict(d):
    return OrderedDict(x=1) | d


def dict_or_ordered(d):
    return d | OrderedDict(x=1)


def default_or_dict(d):
    return defaultdict(int, x=1) | d


def ordered_minus(d):
    return OrderedDict(x=1) - d


def deque_plus_list(xs):
    return deque([1]) + xs


def list_plus_deque(xs):
    return xs + deque([1])


def deque_times(n):
    return deque([1, 2], maxlen=3) * n


def iadd_dict(d):
    c = Counter(a=2, b=1)
    alias = c
    c += d
    return c, alias is c


def isub_dict(d):
    c = Counter(a=2, b=1)
    c -= d
    return c


def ior_dict(d):
    c = Counter(a=2, b=1)
    c |= d
    return c


def iand_dict(d):
    c = Counter(a=2, b=1)
    c &= d
    return c


def iand_counter(a):
    c = Counter(a=2, b=1)
    c &= Counter(a)
    return c


def iadd_list(xs):
    c = Counter(a=2)
    c += xs
    return c


def imul_counter(n):
    c = Counter(a=2)
    c *= n
    return c


def keep_positive(d):
    c = Counter(d)
    c += {}
    return c


def dict_ior(d):
    x = {"a": 1}
    alias = x
    x |= d
    return x, alias is x


def dict_ior_pairs(a, b):
    x = OrderedDict(a=1)
    x |= [(a, b)]
    return x


def default_ior(d):
    x = defaultdict(list, a=[1])
    x |= d
    return x


def aug_error(x):
    n = 1
    n += x
    return n


def aug_pow_error(x):
    n = 2
    n **= x
    return n


def aug_sub_dict(d):
    x = {"a": 1}
    x -= d
    return x


# json sort_keys


def dumps_sorted(d):
    return json.dumps(d, sort_keys=True)


def dumps_int_keys(a, b, c):
    return json.dumps({a: "a", b: "b", c: "c"}, sort_keys=True)


def dumps_mixed_numbers():
    return json.dumps({2: 1, 1.5: 2, True: 3, -1: 4}, sort_keys=True)


def dumps_one_key(k):
    return json.dumps({k: 1}, sort_keys=True)


def dumps_nested(a, b):
    return json.dumps({"z": {b: 1, a: 2}, "a": [{3: 0, 1: 0}]}, sort_keys=True, indent=1)


def dumps_counter(xs):
    return json.dumps(Counter(xs), sort_keys=True)


CASES = [
    ("combinations_of_most", [40, 38]),
    ("combinations_of_most", [30, 30]),
    ("combinations_of_most", [6, 3]),
    ("combinations_of_most", [3, 5]),
    ("combinations_of_most", [4, 0]),
    ("compat_text", ["x"]),
    ("compat_text", [1]),
    ("compat_major", []),
    ("local_import", [2.5]),
    ("local_from", [2.5]),
    ("count_first", [5]),
    ("count_first", [0]),
    ("count_from", [10, 3, 4]),
    ("count_from", [5, -2, 4]),
    ("count_from", [0, 0, 3]),
    ("count_float", [3]),
    ("count_repr", [0]),
    ("count_repr", [7]),
    ("count_repr", [2.5]),
    ("count_repr_step", [1, 1]),
    ("count_repr_step", [1, 3]),
    ("count_repr_step", [0, 0.5]),
    ("count_next", [4]),
    ("count_bad", ["a"]),
    ("count_bad", [None]),
    ("count_bad", [[1]]),
    ("count_zip", [["a", "b", "c"]]),
    ("count_zip", [[]]),
    ("count_enumerate_like", [["x", "y"]]),
    ("count_for_break", [5]),
    ("count_for_break", [0]),
    ("cycle_first", [[1, 2], 5]),
    ("cycle_first", ["ab", 3]),
    ("cycle_first", [[1], 0]),
    ("cycle_empty", [3]),
    ("cycle_zip", [[0, 1], ["a", "b", "c"]]),
    ("cycle_next", [[1, 2, 3]]),
    ("repeat_forever", [7, 3]),
    ("repeat_forever", [[1], 2]),
    ("repeat_repr", [3]),
    ("repeat_repr", ["s"]),
    ("repeat_zip", ["x", [1, 2]]),
    ("takewhile_count", [4]),
    ("takewhile_count", [0]),
    ("compress_count", [[1, 0, 1, 1, 0]]),
    ("compress_count", [[]]),
    ("islice_step", [2, 11, 3]),
    ("islice_step", [0, 5, 1]),
    ("islice_after", [3]),
    ("product_big", [4]),
    ("product_big_next", []),
    ("permutations_big", [3]),
    ("combinations_big", [3]),
    ("cwr_big", [3]),
    ("product_zip", [["a", "b"]]),
    ("counter_plus_dict", [{"a": 1}]),
    ("dict_plus_counter", [{"a": 1}]),
    ("counter_or_dict", [{"a": 5, "c": 0}]),
    ("dict_or_counter", [{"b": 2}]),
    ("ordered_or_dict", [{"y": 2}]),
    ("dict_or_ordered", [{"y": 2}]),
    ("default_or_dict", [{"y": 2}]),
    ("ordered_minus", [{"y": 2}]),
    ("deque_plus_list", [[2]]),
    ("list_plus_deque", [[2]]),
    ("deque_times", [2]),
    ("deque_times", [0]),
    ("iadd_dict", [{"a": 1, "z": 3, "b": -5}]),
    ("isub_dict", [{"a": 1, "z": 3}]),
    ("ior_dict", [{"a": 5, "q": -1, "r": 2}]),
    ("iand_dict", [{"a": 1, "b": 4}]),
    ("iand_dict", [{"a": 1}]),
    ("iand_counter", [{"a": 1}]),
    ("iadd_list", [[1]]),
    ("iadd_list", ["ab"]),
    ("imul_counter", [2]),
    ("keep_positive", [{"a": 0, "b": -1, "c": 2}]),
    ("dict_ior", [{"b": 2, "a": 0}]),
    ("dict_ior_pairs", ["b", 2]),
    ("default_ior", [{"b": [2]}]),
    ("aug_error", ["s"]),
    ("aug_error", [None]),
    ("aug_pow_error", ["s"]),
    ("aug_sub_dict", [{"a": 1}]),
    ("dumps_sorted", [{"b": 1, "a": 2, "C": 3}]),
    ("dumps_int_keys", [3, 1, 2]),
    ("dumps_int_keys", [10, -5, 0]),
    ("dumps_mixed_numbers", []),
    ("dumps_one_key", [None]),
    ("dumps_one_key", [3]),
    ("dumps_nested", [5, 2]),
    ("dumps_counter", ["banana"]),
]
