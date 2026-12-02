"""Statements, calls and their errors: one small function per case."""
from dataclasses import dataclass
from enum import Enum

LIMIT = 10
NAMES = ("a", "b")
TABLE = {"x": 1, "y": 2}


class Kind(Enum):
    A = "a"
    B = "b"


@dataclass
class Box:
    w: int
    h: int = 2

    def area(self):
        return self.w * self.h

    @property
    def big(self):
        return self.area() > LIMIT


class Node:
    count = 0

    def __init__(self, value, children=None):
        self.value = value
        self.children = children or []

    def total(self):
        return self.value + sum(c.total() for c in self.children)

    def __len__(self):
        return 1 + sum(len(c) for c in self.children)

    def __getitem__(self, i):
        return self.children[i]

    def __contains__(self, v):
        return v == self.value or any(v in c for c in self.children)

    def __eq__(self, other):
        return isinstance(other, Node) and self.value == other.value

    def __bool__(self):
        return self.value != 0


def helper(a, b=2, *rest, key=None, **extra):
    return [a, b, list(rest), key, sorted(extra)]


def fact(n):
    return 1 if n <= 1 else n * fact(n - 1)


def fib(n):
    a, b = 0, 1
    for _ in range(n):
        a, b = b, a + b
    return a


def s1(x):
    a, b = [x]
    return a


def s2(x):
    a, b = [1, 2, 3]
    return a


def s3(x):
    (a, b), c = (1, 2), 3
    a, *b, c = range(5)
    return [a, b, c]


def s4(x):
    first, *mid, last = "ab"
    return [first, mid, last]


def s5(x):
    i = 0
    while i < x:
        i += 2
    else:
        i = -i
    return i


def s6(x):
    try:
        return "try"
    finally:
        x = 5


def s7(x):
    for i in range(3):
        try:
            if i == x:
                break
        finally:
            pass
    return i


def s8(x):
    out = []
    for i in range(5):
        try:
            if i % 2:
                continue
            out.append(i)
        except ValueError:
            out.append("v")
        else:
            out.append("e")
    return out


def s9(x):
    try:
        raise ValueError("a")
    except TypeError:
        return "t"
    except (KeyError, ValueError) as e:
        return ["kv", str(e)]


def s10(x):
    try:
        try:
            1 / 0
        finally:
            x = "f"
    except ZeroDivisionError:
        return x


def s11(x):
    try:
        raise KeyError("k")
    except LookupError as e:
        return repr(e)


def s12(x):
    try:
        [].pop()
    except IndexError as e:
        return [str(e), type(e).__name__]


def s13(x):
    assert x > 5


def s14(x):
    raise ValueError


def s15(x):
    raise TypeError("bad %s" % x)


def s16(x):
    return helper(x, 3, 4, 5, key="k", z=1, a2=2)


def s17(x):
    return helper()


def s18(x):
    return helper(1, a=2)


def s19(x):
    return helper(1, nope=3)


def s20(x):
    return fact(x) + fib(x)


def s21(x):
    return Box(x).area() + Box(x, h=5).area()


def s22(x):
    return [Box(x).big, Box(x * 10).big]


def s23(x):
    return Box()


def s24(x):
    return Box(1, 2, 3)


def s25(x):
    b = Box(x)
    b.w += 1
    b.h *= 3
    return b


def s26(x):
    return Box(x).nope


def s27(x):
    tree = Node(1, [Node(2), Node(3, [Node(4)])])
    return [tree.total(), len(tree), tree[1].value, 4 in tree, 9 in tree, tree == Node(1), bool(Node(0)), Node.count]


def s28(x):
    d = dict(TABLE)
    d["x"] += x
    d.setdefault("z", 0)
    d["z"] -= 1
    lst = [1, 2, 3]
    lst[0] += 10
    lst[-1] **= 2
    return [d, lst]


def s29(x):
    return [Kind("a"), Kind.B.value, Kind["A"], [k.value for k in Kind]]


def s30(x):
    return Kind("zzz")


def s31(x):
    return NAMES[x] if x < len(NAMES) else LIMIT


def s32(x):
    total = 0
    for i, (k, v) in enumerate(sorted(TABLE.items())):
        total += i * v
    return total


def s33(x):
    vals = [y for y in range(10) if (z := y * x) > 5]
    return [vals, z]


def s34(x):
    return 1 if x > 3 else 2 if x > 1 else 3


def s35(x):
    return x > 0 and x < 5 or x == 100


def s36(x):
    return not x or [] or {} or "fallback"


def s37(x):
    def inner(y, *, scale=2):
        return y * scale
    return [inner(x), inner(x, scale=3)]


def s38(x):
    def inner(y):
        return y
    return inner(y=1, z=2)


def s39(x):
    f = lambda a, b=1: a - b
    return [f(x), f(x, 5), f(b=0, a=x)]


def s41(x):
    x = 5
    del x
    return 1


def s42(x):
    d = {"a": 1}
    del d["b"]


def s43(x):
    lst = [1]
    del lst[3]


def s44(x):
    lst = [1, 2, 3, 4]
    del lst[0]
    return lst


def s45(x):
    s = 0
    for i in range(x):
        for j in range(i):
            if j == 2:
                break
            s += j
        else:
            s += 100
    return s


def s46(x):
    it = iter([1, 2]) if False else [1, 2]
    return [*it, *"ab", *range(2)]


def s47(x):
    return {**TABLE, "x": 0, **{"q": x}}


def s48(x):
    return Box(x) == Box(x), Box(x) != Box(x + 1)


def s49(x):
    a = b = []
    a.append(x)
    return b


def s50(x):
    t = (1, [2])
    t[1].append(3)
    return t


def s51(x):
    t = (1, 2)
    t[0] = 5


def s52(x):
    s = "abc"
    s[0] = "x"


def s53(x):
    return x()


def s58(x):
    return f"{x!r:>5}|{x:{'0'}{4}}|{'a' 'b'}|{{}}"


def s59(x):
    return "{0:{1}}".format(x, 6)


CASES = [
    ('s1', [3]),
    ('s2', [3]),
    ('s3', [3]),
    ('s4', [3]),
    ('s5', [3]),
    ('s6', [3]),
    ('s7', [3]),
    ('s8', [3]),
    ('s9', [3]),
    ('s10', [3]),
    ('s11', [3]),
    ('s12', [3]),
    ('s13', [3]),
    ('s14', [3]),
    ('s15', [3]),
    ('s16', [3]),
    ('s17', [3]),
    ('s18', [3]),
    ('s19', [3]),
    ('s20', [3]),
    ('s21', [3]),
    ('s22', [3]),
    ('s23', [3]),
    ('s24', [3]),
    ('s25', [3]),
    ('s26', [3]),
    ('s27', [3]),
    ('s28', [3]),
    ('s29', [3]),
    ('s30', [3]),
    ('s31', [3]),
    ('s32', [3]),
    ('s33', [3]),
    ('s34', [3]),
    ('s35', [3]),
    ('s36', [3]),
    ('s37', [3]),
    ('s38', [3]),
    ('s39', [3]),
    ('s41', [3]),
    ('s42', [3]),
    ('s43', [3]),
    ('s44', [3]),
    ('s45', [3]),
    ('s46', [3]),
    ('s47', [3]),
    ('s48', [3]),
    ('s49', [3]),
    ('s50', [3]),
    ('s51', [3]),
    ('s52', [3]),
    ('s53', [3]),
    ('s58', [3]),
    ('s59', [3]),
]
