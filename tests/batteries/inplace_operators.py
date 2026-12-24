"""`x += y` and the like on names, attributes and items, also of shared containers."""

import collections
import operator
from collections import deque, defaultdict, Counter


class Box:
    total = [0]

    def __init__(self):
        self.items = [1]
        self.names = {"a"}
        self.opts = {"x": 1}
        self.q = deque([1])


class Acc:
    def __init__(self, xs=()):
        self.xs = list(xs)

    def __iadd__(self, other):
        self.xs.append(other)
        return self

    def __add__(self, other):
        return Acc(self.xs + ["+", other])

    def __ior__(self, other):
        self.xs = self.xs + [other, "|"]
        return self


class Only:
    def __init__(self, n):
        self.n = n

    def __iadd__(self, other):
        return "text%d" % (self.n + other)

    def __isub__(self, other):
        return NotImplemented

    def __sub__(self, other):
        return self.n - other


class Refuse:
    def __iadd__(self, other):
        return NotImplemented


def attr_list(x):
    b = Box()
    before = b.items
    b.items += [x]
    b.items += (5, 6)
    return before, b.items, before is b.items


def attr_set(x):
    b = Box()
    before = b.names
    b.names |= {x}
    b.names -= {"a"}
    return sorted(before), before is b.names


def attr_dict(x):
    b = Box()
    before = b.opts
    b.opts |= {x: 2}
    return before, before is b.opts


def attr_deque(x):
    b = Box()
    before = b.q
    b.q += [x]
    return list(before), before is b.q


def attr_text(x):
    b = Box()
    b.items += x
    return b.items


def item_list(x):
    d = {"k": [1]}
    before = d["k"]
    d["k"] += [x]
    return before, d, before is d["k"]


def item_set(x):
    d = defaultdict(set)
    d["k"] |= {x}
    s = d["k"]
    d["k"] |= {9}
    d["k"] &= {9, x}
    return sorted(s), s is d["k"]


def item_of_list(x):
    rows = [[1], [2]]
    a = rows[0]
    rows[0] += [x]
    rows[1] *= 2
    return a, rows


def name_set(x):
    s = {1}
    t = s
    s |= {x}
    s ^= {1, 7}
    return sorted(t), s is t


def name_list_times(x):
    s = [1]
    t = s
    s *= x
    return t, s is t


def name_tuple(x):
    s = (1,)
    t = s
    s += (x,)
    return t, s


def name_counter(x):
    c = Counter("ab")
    d = c
    c += Counter(x)
    c -= Counter("b")
    return dict(d), d is c


def own_iadd(x):
    a = Acc([1])
    b = a
    a += x
    a |= 3
    return a.xs, b.xs, a is b


def own_iadd_attr(x):
    b = Box()
    b.items = Acc()
    kept = b.items
    b.items += x
    return kept.xs, kept is b.items


def own_iadd_item(x):
    d = {"a": Acc()}
    kept = d["a"]
    d["a"] += x
    return kept.xs, kept is d["a"]


def own_other(x):
    o = Only(1)
    o += x
    p = Only(10)
    p -= x
    return o, p


def refuses(x):
    r = Refuse()
    r += x
    return r


def class_list(x):
    b = Box()
    n = len(Box.total)
    b.total += [x]
    r = list(Box.total), "total" in vars(b), b.total is Box.total
    del Box.total[n:]
    return r


def call_iadd(x):
    a = [1]
    b = operator.iadd(a, [x])
    c = {1}
    d = operator.ior(c, {x})
    return a, b is a, sorted(c), d is c


def tuple_item(x):
    t = ([1], 2)
    try:
        t[0] += [x]
    except TypeError as e:
        return str(e), t
    return t


def list_error(x):
    a = [1]
    a += x
    return a


CASES = [
    ("attr_list", [2]),
    ("attr_list", [1]),
    ("attr_set", [2]),
    ("attr_set", [1]),
    ("attr_dict", [2]),
    ("attr_dict", [1]),
    ("attr_deque", [2]),
    ("attr_deque", [1]),
    ("item_list", [2]),
    ("item_list", [1]),
    ("item_set", [2]),
    ("item_set", [1]),
    ("item_of_list", [2]),
    ("item_of_list", [1]),
    ("name_set", [2]),
    ("name_set", [1]),
    ("name_tuple", [2]),
    ("name_tuple", [1]),
    ("own_iadd", [2]),
    ("own_iadd", [1]),
    ("own_iadd_attr", [2]),
    ("own_iadd_attr", [1]),
    ("own_iadd_item", [2]),
    ("own_iadd_item", [1]),
    ("class_list", [2]),
    ("class_list", [1]),
    ("call_iadd", [2]),
    ("call_iadd", [1]),
    ("tuple_item", [2]),
    ("tuple_item", [1]),
    ("attr_text", ["ab"]),
    ("attr_text", [5]),
    ("name_list_times", [3]),
    ("name_list_times", [0]),
    ("name_counter", ["aab"]),
    ("own_other", [4]),
    ("refuses", [1]),
    ("list_error", [1]),
    ("list_error", ["xy"]),
]
