"""collections.ChainMap."""

import collections
from collections import ChainMap, OrderedDict, UserDict


class Env(ChainMap):
    def __missing__(self, key):
        return "?" + key


class Deep(ChainMap):
    def __setitem__(self, key, value):
        for m in self.maps:
            if key in m:
                m[key] = value
                return
        self.maps[0][key] = value

    def __delitem__(self, key):
        for m in self.maps:
            if key in m:
                del m[key]
                return
        raise KeyError(key)


def a1(x):
    c = ChainMap({"a": 1}, {"b": x, "a": 5})
    return c["a"], c["b"], len(c), list(c), dict(c), repr(c), "b" in c, "z" in c


def a2(x):
    c = ChainMap()
    c["k"] = x
    return c, bool(c), bool(ChainMap()), c.maps, ChainMap({}, {}) == {}, c == {"k": x}


def a3(x):
    c = ChainMap({"a": 1}, {"b": 2})
    d = c.new_child({"a": x})
    e = d.new_child()
    e["b"] = 7
    return d["a"], d.parents == c, e, c, e.parents["b"], d.maps[1] is c.maps[0]


def a4(x):
    c = ChainMap({"a": 1}, {"b": 2})
    try:
        return c["zz"]
    except KeyError as e:
        return str(e), e.args, x


def a5(x):
    c = ChainMap({"a": 1}, {"b": 2})
    try:
        del c["b"]
    except KeyError as e:
        return str(e), c, x


def a6(x):
    c = ChainMap({"a": 1}, {"b": 2})
    out = [c.pop("a"), c.pop("q", x)]
    try:
        c.pop("b")
    except KeyError as e:
        out.append(str(e))
    try:
        c.popitem()
    except KeyError as e:
        out.append(str(e))
    return out, c


def a7(x):
    c = ChainMap({"a": 1}, {"b": 2, "a": 3})
    return sorted(c.items()), sorted(c.keys()), sorted(c.values()), c.get("b"), c.get("n"), c.get("n", x)


def a8(x):
    e = Env({"a": x})
    return e["a"], e["b"], e.get("b"), e.get("b", 1), e, type(e.new_child()).__name__


def a9(x):
    d = Deep({"a": 1}, {"b": 2})
    d["b"] = x
    d["c"] = 3
    del d["a"]
    return d, d.maps


def b1(x):
    c = ChainMap({"a": 1}, {"b": 2})
    return c | {"b": x}, {"b": x, "z": 0} | c, c


def b2(x):
    c = ChainMap({"a": 1}, {"b": 2})
    c |= {"q": x}
    d = c.copy()
    d["a"] = 9
    return c, d, d.maps[1] is c.maps[1]


def b3(x):
    c = ChainMap(OrderedDict(a=1), UserDict({"b": x}))
    return c["b"], list(c), len(c), {**c}


def b4(x):
    return ChainMap.fromkeys(["a", "b"], x), Env.fromkeys("ab"), isinstance(ChainMap(), collections.abc.Mapping), isinstance(ChainMap(), dict)


def b5(x):
    c = ChainMap({"a": 1}, {"b": 2})
    c.update(a=5, c=x)
    c.setdefault("b", 8)
    c.setdefault("n", 9)
    return c, c.maps[0]


def b6(x):
    def f(**kw):
        return sorted(kw.items())
    c = ChainMap({"a": 1}, {"b": x})
    return f(**c), "{a}-{b}".format(**c), "%(a)s" % c


def b7(x):
    c = ChainMap({"a": {"n": 1}}, {"b": 2})
    c["a"]["n"] = x
    c.clear()
    return c, c == ChainMap({"b": 2}), c != {"b": 2}


def b8(x):
    c = ChainMap({"a": 1}, {"b": 2}, m := {"c": x})
    m["d"] = 4
    return c["d"], [k for k in c], [(k, v) for k, v in c.items()]


CASES = [
    ("a1", [1]),
    ("a2", [2]),
    ("a3", [3]),
    ("a4", [4]),
    ("a5", [5]),
    ("a6", [6]),
    ("a7", [7]),
    ("a8", [8]),
    ("a9", [9]),
    ("b1", [1]),
    ("b2", [2]),
    ("b3", [3]),
    ("b4", [4]),
    ("b5", [5]),
    ("b6", [6]),
    ("b7", [7]),
    ("b8", [8]),
]
