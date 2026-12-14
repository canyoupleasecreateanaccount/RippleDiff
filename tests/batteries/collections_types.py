"""collections: defaultdict, Counter, OrderedDict and deque."""

import collections
from collections import Counter, OrderedDict, defaultdict, deque


def group_words(words):
    out = defaultdict(list)
    for w in words:
        out[len(w)].append(w)
    return out, dict(out), len(out)


def count_default(s):
    d = defaultdict(int)
    for c in s:
        d[c] += 1
    return d, d["zz"], "q" in d, d.get("y")


def default_none():
    d = defaultdict(None, a=1)
    return d["a"], d["b"]


def default_nested():
    d = defaultdict(lambda: defaultdict(int))
    d["x"]["y"] += 2
    return d["x"]["y"], isinstance(d, dict), isinstance(d, defaultdict), type(d) is defaultdict


def default_bad():
    return defaultdict(3)


def counters(s):
    c = Counter(s)
    return c, c.most_common(2), c["missing"], sorted(c.elements()), c.total(), len(c)


def counter_update(xs, ys):
    c = Counter(xs)
    c.update(ys)
    c.update({"z": 3})
    d = Counter(ys)
    d.subtract(xs)
    return c, d


def counter_math(a, b):
    x, y = Counter(a), Counter(b)
    return x + y, x - y, x | y, x & y, x == y, Counter("ab") == Counter("ba")


def counter_inplace(a, b):
    x = Counter(a)
    alias = x
    x += Counter(b)
    return alias, Counter(a=0) == Counter()


def counter_mapping():
    c = Counter({"a": 3, "b": 1}, c=2)
    return c, c.most_common(), Counter(), repr(Counter(a=1))


def ordered():
    d = OrderedDict([("b", 1), ("a", 2)])
    d["c"] = 3
    d.move_to_end("b")
    first = d.popitem(last=False)
    d.move_to_end("c", last=False)
    return d, first, list(d), OrderedDict(), d == OrderedDict([("c", 3), ("b", 1)])


def ordered_eq():
    a = OrderedDict(x=1, y=2)
    b = OrderedDict(y=2, x=1)
    return a == b, a == dict(b), dict(a) == b


def ordered_missing():
    d = OrderedDict(a=1)
    d.move_to_end("zz")


def deques(xs):
    d = deque(xs)
    d.append(9)
    d.appendleft(0)
    d.extend([7, 8])
    d.extendleft([-1, -2])
    left = d.popleft()
    right = d.pop()
    d.rotate(2)
    return d, left, right, d[0], d[-1], len(d), list(d)


def bounded(xs):
    d = deque(xs, maxlen=3)
    d.append(10)
    e = deque(maxlen=2)
    e.extend([1, 2, 3])
    e.appendleft(0)
    return d, e, d.maxlen if False else 3


def deque_ops():
    d = deque([1, 2, 3])
    d.rotate(-1)
    d.reverse()
    d.remove(2)
    return d, d.count(1), d.index(3), d == deque([3, 1]), d == [3, 1], deque("ab") + deque("c")


def deque_inplace():
    d = deque([1], maxlen=2)
    alias = d
    d += [2, 3]
    return alias


def deque_empty():
    return deque().pop()


def deque_slice():
    return deque([1, 2, 3])[0:2]


def deque_index_error():
    return deque([1])[5]


def deque_add_list():
    return deque([1]) + [2]


def module_attr():
    c = collections.Counter("aab")
    d = collections.deque([1, 2], 5)
    return c, d, collections.OrderedDict(a=1)


def copies():
    import copy
    c = Counter("aab")
    d = c.copy()
    d["a"] = 9
    q = copy.copy(deque([1, 2]))
    return c, d, q, copy.deepcopy(defaultdict(list, {"k": [1]}))


def as_json():
    import json
    return json.dumps(Counter("aab")), json.dumps(OrderedDict(b=1, a=2))


def json_deque():
    import json
    return json.dumps(deque([1]))


def type_names():
    return type(Counter()).__name__ if False else (repr(type(Counter())), repr(type(deque())), isinstance(deque(), list))

def ties():
    return Counter("bbaacd"), Counter("bbaacd").most_common(3)

def negs():
    c = Counter(a=-1, b=2, c=0)
    return c, +c if False else c.most_common(), c - Counter(), sorted(c.elements())

def dd_repr():
    return defaultdict(list, {"a": [1]}), defaultdict(), defaultdict(set), defaultdict(dict, x={})

def deque_repr():
    return deque(), deque(maxlen=0), deque([1], maxlen=0), str(deque([1, 2]))

def od_ops():
    d = OrderedDict.fromkeys("abc") if False else OrderedDict(a=1, b=2)
    d.update(c=3)
    d.pop("a")
    k = list(d.keys())
    d.setdefault("z", 0)
    return d, k, OrderedDict(d)

def counter_str_counts():
    c = Counter({"a": "x"})
    return c

def counter_float():
    c = Counter({"a": 1.5, "b": 2})
    c["a"] += 1
    return c, c.most_common(1), c.total()

def dict_of_counter():
    return dict(Counter("aba")), list(Counter("aba")), {**Counter("ab")}

def counter_del():
    c = Counter("aab")
    del c["a"]
    c["z"] = 0
    return c, len(c), "z" in c

def deque_iter_mut():
    d = deque([1, 2, 3])
    out = []
    for x in d:
        out.append(x)
    return out, sum(d), max(d), 2 in d, list(reversed(d)), bool(deque())

def deque_maxlen_insert():
    d = deque([1, 2], maxlen=2)
    d.insert(0, 5)

def deque_extend_self():
    d = deque([1, 2])
    d.extend(d)
    return d

def defaultdict_get_setdefault():
    d = defaultdict(list)
    d.setdefault("a", []).append(1)
    return d.get("b"), d, d.pop("a"), d

def nested_counters(words):
    by_first = defaultdict(Counter)
    for w in words:
        by_first[w[0]][w] += 1
    return by_first

def counter_mul():
    return Counter("a") * 2

def od_cmp():
    return OrderedDict(a=1) < OrderedDict(b=1)

def deque_mul():
    return deque([1, 2]) * 2

def deque_sort():
    d = deque([2, 1])
    d.sort()


def plain_dict_union(a, b):
    c = a | b
    d = dict(a)
    d |= b
    e = a
    e |= {"z": 0}
    return c, d, a, list(c), b | {}


def plain_dict_and():
    return {"a": 1} & {"a": 1}


def dict_or_list():
    return {"a": 1} | [("b", 2)]


CASES = [
    ("group_words", [["a", "bb", "cc", "d"]]),
    ("count_default", ["abca"]),
    ("default_none", []),
    ("default_nested", []),
    ("default_bad", []),
    ("counters", ["abracadabra"]),
    ("counters", [""]),
    ("counter_update", [["a", "b"], ["b", "c", "c"]]),
    ("counter_math", ["aabbc", "abd"]),
    ("counter_inplace", ["ab", "bc"]),
    ("counter_mapping", []),
    ("ordered", []),
    ("ordered_eq", []),
    ("ordered_missing", []),
    ("deques", [[1, 2, 3]]),
    ("bounded", [[1, 2, 3, 4]]),
    ("deque_ops", []),
    ("deque_inplace", []),
    ("deque_empty", []),
    ("deque_slice", []),
    ("deque_index_error", []),
    ("deque_add_list", []),
    ("module_attr", []),
    ("copies", []),
    ("as_json", []),
    ("json_deque", []),
    ("type_names", []),
    ("ties", []),
    ("negs", []),
    ("dd_repr", []),
    ("deque_repr", []),
    ("od_ops", []),
    ("counter_str_counts", []),
    ("counter_float", []),
    ("dict_of_counter", []),
    ("counter_del", []),
    ("deque_iter_mut", []),
    ("deque_maxlen_insert", []),
    ("deque_extend_self", []),
    ("defaultdict_get_setdefault", []),
    ("nested_counters", [["ab", "ac", "ab", "b"]]),
    ("counter_mul", []),
    ("od_cmp", []),
    ("deque_mul", []),
    ("deque_sort", []),
    ("plain_dict_union", [{"x": 1, "y": 2}, {"y": 3, "w": 4}]),
    ("plain_dict_union", [{}, {}]),
    ("plain_dict_and", []),
    ("dict_or_list", []),
]
