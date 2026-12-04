"""Pure standard-library functions: functools.reduce, itertools, copy,
json and the dataclasses helpers; groups of a groupby that its iterator
moved past, generators that raise inside itertools, str() of KeyError;
re.escape, typing.NewType and sys.exit; os.path.expanduser of a path
without ~ and time.sleep."""

import copy
import functools
import itertools
import json
import os.path
import re
import sys
import time
from typing import NewType
from dataclasses import asdict, astuple, dataclass, field, is_dataclass, replace
from functools import reduce
from itertools import chain, groupby, islice


@dataclass
class Point:
    x: int
    y: int = 0


@dataclass
class Line:
    start: Point
    end: Point
    tags: list = field(default_factory=list)


def add(a, b):
    return a + b


def reduce_sum(xs):
    return reduce(add, xs)


def reduce_init(xs):
    return functools.reduce(lambda acc, x: acc * 10 + x, xs, 0)


def reduce_max(xs):
    return reduce(lambda a, b: a if a > b else b, xs)


def chains(a, b):
    return list(chain(a, b)), list(chain.from_iterable([a, b, "xy"]))


def slices(xs, n):
    return list(islice(xs, n)), list(islice(xs, 1, None, 2)), list(itertools.islice(xs, 1, n))


def islice_bad(xs):
    return list(islice(xs, -1))


def islice_of_generator(n):
    def gen():
        i = 0
        while True:
            yield i
            i += 1
            if i > 100:
                return
    return list(islice(gen(), n))


def products(a, b):
    return list(itertools.product(a, b)), list(itertools.product(a, repeat=2))


def combos(xs, r):
    return (
        list(itertools.combinations(xs, r)),
        list(itertools.permutations(xs, r)),
        list(itertools.combinations_with_replacement(xs, r)),
        len(list(itertools.permutations(xs))),
    )


def combos_neg(xs):
    return list(itertools.combinations(xs, -1))


def accumulates(xs):
    return (
        list(itertools.accumulate(xs)),
        list(itertools.accumulate(xs, max)),
        list(itertools.accumulate(xs, lambda a, b: a * b, initial=1)),
    )


def groups(words):
    return [(k, list(g)) for k, g in groupby(sorted(words), key=len)]


def groups_plain(s):
    return ["".join(g) for _, g in groupby(s)], [k for k, _ in groupby(s)]


def zips(a, b):
    return list(itertools.zip_longest(a, b)), list(itertools.zip_longest(a, b, fillvalue="-"))


def misc(xs):
    return (
        list(itertools.repeat("a", 3)),
        list(itertools.pairwise(xs)),
        list(itertools.starmap(pow, [(2, 3), (3, 2)])),
        list(itertools.takewhile(lambda x: x < 3, xs)),
        list(itertools.dropwhile(lambda x: x < 3, xs)),
        list(itertools.filterfalse(lambda x: x % 2, xs)),
        list(itertools.filterfalse(None, [0, 1, "", "a"])),
        list(itertools.compress(xs, [1, 0, 1])),
    )


def reduce_empty():
    return reduce(add, [])


def copies(xs):
    shallow = copy.copy(xs)
    deep = copy.deepcopy(xs)
    xs[0].append(9)
    xs.append([0])
    return shallow, deep


def copy_dict(d):
    c = copy.copy(d)
    c["new"] = 1
    return d, c


def copy_object():
    p = Point(1, 2)
    q = copy.copy(p)
    q.x = 5
    line = Line(p, Point(3))
    deep = copy.deepcopy(line)
    deep.start.y = 7
    return p, q, line.start, deep.start


def dumps(v):
    return json.dumps(v)


def dumps_options(v):
    return (
        json.dumps(v, indent=2),
        json.dumps(v, sort_keys=True),
        json.dumps(v, separators=(",", ":")),
        json.dumps(v, indent="\t", sort_keys=True),
    )


def dumps_text():
    return json.dumps("é\n\"x\"\t 😀"), json.dumps("é😀", ensure_ascii=False)


def dumps_keys():
    return json.dumps({1: "a", 2.5: "b", True: "c", None: "d"})


def dumps_floats():
    return json.dumps([1.0, 1e20, 0.1, float("inf"), float("nan"), -0.0])


def dumps_nan_strict():
    return json.dumps(float("nan"), allow_nan=False)


def dumps_bad():
    return json.dumps({"a": {1, 2}})


def dumps_bad_key():
    return json.dumps({(1, 2): 3})


def dumps_tuple():
    return json.dumps((1, [2, (3,)]))


def loads(s):
    return json.loads(s)


def roundtrip(v):
    return json.loads(json.dumps(v)) == v


def dataclass_helpers():
    line = Line(Point(1, 2), Point(3), ["a"])
    return asdict(line), astuple(line), is_dataclass(line), is_dataclass(Point), is_dataclass(3)


def replaced():
    p = Point(1, 2)
    return replace(p, y=5), replace(p), p


def replace_bad():
    return replace(Point(1), z=3)


def asdict_bad():
    return asdict({"x": 1})


def as_values(xs):
    from json import dumps
    return list(map(json.dumps, xs)), [dumps(x, sort_keys=True) for x in xs], sorted(xs, key=json.dumps)


def reduce_value(xss):
    return [functools.reduce(f, xs) for f, xs in zip([add, add], xss)], list(map(copy.deepcopy, xss))

def stale_groups(s):
    gs = list(groupby(s))
    return [(k, list(g)) for k, g in gs]

def raising_gen(n):
    def g():
        yield 1
        yield 2
        raise ValueError("boom")
    return list(itertools.islice(g(), n))

def chain_raise():
    def g():
        yield 1
        raise KeyError("k")
    out = []
    try:
        for x in itertools.chain([0], g(), [5]):
            out.append(x)
    except KeyError as e:
        out.append(str(e))
    return out

def take_raise():
    def g():
        yield 1
        yield 5
        raise ValueError("x")
    return list(itertools.takewhile(lambda x: x < 3, g()))

def acc_str(xs):
    return list(itertools.accumulate(xs, initial="s"))

def prod_gen():
    return list(itertools.product((x for x in range(3)), "ab"))

def loads_nums():
    return [json.loads(s) for s in ["1.0", "-0", "1E5", "-0.0", "0", "1e-3", " 7 ", "\"\\/\"", "[]", "{}", "true"]]

def loads_bad(s):
    return json.loads(s)

def dumps_misc():
    return json.dumps({"a": None}, indent=0), json.dumps([[]], indent=2), json.dumps({"x": [1]}, indent=-1), json.dumps("\x7f\x00")

def zip_gen():
    return list(itertools.zip_longest((i for i in range(2)), "abc"))

def deep_shared():
    a = [1]
    b = [a, a]
    c = copy.deepcopy(b)
    c[0].append(2)
    return c, b

def groupby_partial(s):
    it = groupby(s)
    k, g = next(it)
    first = next(g)
    k2, g2 = next(it)
    return k, first, list(g), k2, list(g2)

def pairwise_str(s):
    return ["".join(p) for p in itertools.pairwise(s)]

def repeat_zero():
    return list(itertools.repeat(1, -3)), list(itertools.repeat(1, times=2))

def islice_none(xs):
    return list(itertools.islice(xs, None)), list(itertools.islice(xs, 2, None)), list(itertools.islice(xs, None, None, 3))


def key_error_plain():
    def g():
        yield 1
        raise KeyError("k")
    out = []
    try:
        for x in g():
            out.append(x)
    except KeyError as e:
        out.append(str(e))
    return out

def key_error_direct():
    try:
        raise KeyError("k")
    except KeyError as e:
        return str(e), repr(e), e.args

def key_error_via_list():
    def g():
        yield 1
        raise KeyError("k")
    try:
        list(g())
    except KeyError as e:
        return str(e), e.args

def key_error_via_next():
    def g():
        raise KeyError(3)
        yield 1
    try:
        next(g())
    except KeyError as e:
        return str(e), e.args


def resume(xs):
    g = (x * 2 for x in xs)
    first = []
    for v in g:
        first.append(v)
        if v > 2:
            break
    return first, list(g)

def resume_next(xs):
    g = iter(xs)
    a = [x for x in g if x < 0]
    return a, list(g)


UserId = NewType("UserId", int)


def escaped(s):
    return re.escape(s)


def new_type(n):
    return UserId(n) + 1


def exits(code):
    try:
        sys.exit(code)
    except Exception:
        return "exception"
    except SystemExit:
        return "exit"



def expand(p):
    return os.path.expanduser(p)


# A module constant computed from it (evaluated through the stdlib table).
EXPANDED = [os.path.expanduser(d) for d in ("/opt/a", "b/c") if d]


def expanded():
    return EXPANDED


# The function as a value goes through the same table.
def expand_all(ps):
    return list(map(os.path.expanduser, ps))


def sleeps(x):
    time.sleep(0)
    return x * 2

CASES = [
    ("expand", ["/etc/x"]),
    ("expand", ["rel/~x"]),
    ("expanded", []),
    ("expand_all", [["/a", "b"]]),
    ("sleeps", [4]),
    ("escaped", ["a.b*c d-e\t#&~_x"]),
    ("new_type", [3]),
    ("exits", [2]),
    ("as_values", [[[2], {"b": 1, "a": 2}, "s"]]),
    ("reduce_value", [[[1, 2], ["a", "b", "c"]]]),
    ("reduce_sum", [[1, 2, 3, 4]]),
    ("reduce_sum", [["a", "b"]]),
    ("reduce_sum", [[5]]),
    ("reduce_init", [[1, 2, 3]]),
    ("reduce_init", [[]]),
    ("reduce_max", [[3, 9, 2]]),
    ("reduce_empty", []),
    ("chains", [[1, 2], [3]]),
    ("chains", [[], []]),
    ("slices", [[1, 2, 3, 4, 5], 3]),
    ("slices", [[1, 2], 5]),
    ("slices", [[], 0]),
    ("islice_bad", [[1, 2]]),
    ("islice_of_generator", [4]),
    ("products", [[1, 2], "ab"]),
    ("products", [[], "ab"]),
    ("combos", [[1, 2, 3], 2]),
    ("combos", [[1, 2], 3]),
    ("combos", [[1, 2, 3], 0]),
    ("combos", [[], 1]),
    ("combos_neg", [[1, 2]]),
    ("accumulates", [[1, 5, 2, 7]]),
    ("accumulates", [[]]),
    ("groups", [["bb", "a", "ccc", "dd", "e"]]),
    ("groups_plain", ["aaabccdaa"]),
    ("groups_plain", [""]),
    ("zips", [[1, 2, 3], "ab"]),
    ("zips", [[], []]),
    ("misc", [[1, 2, 3, 4, 1]]),
    ("copies", [[[1], [2]]]),
    ("copy_dict", [{"a": [1]}]),
    ("copy_object", []),
    ("dumps", [{"a": [1, 2.5, None, True], "b": "x"}]),
    ("dumps", [[]]),
    ("dumps", [{}]),
    ("dumps", [1000000000000000000000000000000]),
    ("dumps", ["plain"]),
    ("dumps_options", [{"b": [1, {"c": []}], "a": {}}]),
    ("dumps_options", [[1, [2, 3]]]),
    ("dumps_text", []),
    ("dumps_keys", []),
    ("dumps_floats", []),
    ("dumps_nan_strict", []),
    ("dumps_bad", []),
    ("dumps_bad_key", []),
    ("dumps_tuple", []),
    ("loads", ['{"a": [1, 2.5, -3e2, null, true, false], "b": "\\u00e9\\ud83d\\ude00"}']),
    ("loads", ["  [1, 2]  "]),
    ("loads", ['{"a": 1, "a": 2}']),
    ("loads", ["12345678901234567890123"]),
    ("loads", ["NaN"]),
    ("loads", ["[1, 2"]),
    ("loads", ["{'a': 1}"]),
    ("loads", ["[1] x"]),
    ("loads", [""]),
    ("loads", ['"abc']),
    ("loads", ['"a\\qb"']),
    ("roundtrip", [{"k": [1, "two", 3.5, None]}]),
    ("dataclass_helpers", []),
    ("replaced", []),
    ("replace_bad", []),
    ("asdict_bad", []),
    ("stale_groups", ["aabbbc"]),
    ("raising_gen", [2]),
    ("raising_gen", [3]),
    ("raising_gen", [5]),
    ("chain_raise", []),
    ("take_raise", []),
    ("acc_str", [["a", "b"]]),
    ("prod_gen", []),
    ("loads_nums", []),
    ("loads_bad", ["01"]),
    ("loads_bad", ["1."]),
    ("loads_bad", ["-"]),
    ("loads_bad", ["[1,]"]),
    ("loads_bad", ['{"a" 1}']),
    ("loads_bad", ['{"a":1,}']),
    ("loads_bad", ["tru"]),
    ("loads_bad", ['"\\u12"']),
    ("loads_bad", ['"a\nb"']),
    ("loads_bad", ["infinity"]),
    ("loads_bad", ["-Infinity"]),
    ("loads_bad", ["1e"]),
    ("loads_bad", ["\u00a0 1"]),
    ("dumps_misc", []),
    ("zip_gen", []),
    ("deep_shared", []),
    ("groupby_partial", ["aaabbc"]),
    ("pairwise_str", ["abcd"]),
    ("repeat_zero", []),
    ("islice_none", [[1, 2, 3, 4, 5]]),
    ("key_error_plain", []),
    ("key_error_direct", []),
    ("key_error_via_list", []),
    ("key_error_via_next", []),
    ("resume", [[1, 2, 3, 4]]),
    ("resume_next", [[1, -2, 3]]),
]
