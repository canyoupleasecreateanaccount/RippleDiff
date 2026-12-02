"""Objects with arithmetic dunders, Enum lookups, math on bools and other branches: one expression per function."""
import math
from dataclasses import dataclass
from enum import Enum, IntEnum


class V:
    def __init__(self, x):
        self.x = x

    def __add__(self, o):
        return V(self.x + (o.x if isinstance(o, V) else o))

    def __sub__(self, o):
        return V(self.x - (o.x if isinstance(o, V) else o))

    def __rsub__(self, o):
        return V(o - self.x)

    def __mul__(self, o):
        if isinstance(o, V):
            return NotImplemented
        return V(self.x * o)

    def __rmul__(self, o):
        return V(o * self.x * 10)

    def __truediv__(self, o):
        return V(self.x / o)

    def __floordiv__(self, o):
        return V(self.x // o)

    def __mod__(self, o):
        return V(self.x % o)

    def __pow__(self, o):
        return V(self.x ** o)

    def __neg__(self):
        return V(-self.x)

    def __eq__(self, o):
        return isinstance(o, V) and o.x == self.x

    def __lt__(self, o):
        return self.x < o.x

    def __le__(self, o):
        return self.x <= o.x

    def __gt__(self, o):
        return self.x > o.x

    def __ge__(self, o):
        return self.x >= o.x

    def __repr__(self):
        return f"V({self.x})"

    def __str__(self):
        return f"<{self.x}>"

    def __len__(self):
        return abs(self.x)

    def __getitem__(self, i):
        return self.x * i

    def __contains__(self, item):
        return item == self.x

    def __bool__(self):
        return self.x != 0

    def plain(self):
        return self.x


class Plain:
    def __init__(self, a=1):
        self.a = a


class Color(Enum):
    RED = 1
    BLUE = 2


class Num(IntEnum):
    ONE = 1
    TWO = 2


@dataclass(frozen=True)
class P:
    x: int


def fn(a, b=2):
    return a + b


def x0(n):
    return V(5) + V(2)


def x1(n):
    return V(5) + 3


def x2(n):
    return V(5) - V(2)


def x3(n):
    return 10 - V(3)


def x4(n):
    return V(2) * 3


def x5(n):
    return 4 * V(2)


def x6(n):
    return V(2) * V(3)


def x7(n):
    return V(7) / 2


def x8(n):
    return V(7) // 2


def x9(n):
    return V(7) % 4


def x10(n):
    return V(2) ** 5


def x11(n):
    return -V(3)


def x12(n):
    return +V(3)


def x13(n):
    return V(1) == V(1)


def x14(n):
    return V(1) != V(2)


def x15(n):
    return V(1) < V(2)


def x16(n):
    return V(3) <= V(2)


def x17(n):
    return V(3) > V(2)


def x18(n):
    return V(3) >= V(3)


def x19(n):
    return sorted([V(3), V(1), V(2)])


def x20(n):
    return max([V(3), V(9), V(2)])


def x21(n):
    return min(V(3), V(1))


def x22(n):
    return len(V(-4))


def x23(n):
    return V(3)[2]


def x24(n):
    return 3 in V(3)


def x25(n):
    return 4 not in V(3)


def x26(n):
    return bool(V(0))


def x27(n):
    return not V(0)


def x28(n):
    return V(0) or "empty"


def x29(n):
    return V(2) and "yes"


def x30(n):
    return str(V(4))


def x31(n):
    return repr(V(4))


def x32(n):
    return f"{V(4)}|{V(4)!r}"


def x33(n):
    return "{}".format(V(4))


def x34(n):
    return [V(1), V(2)]


def x35(n):
    return {"k": V(1)}


def x36(n):
    return (V(1),)


def x37(n):
    return [V(1)].index(V(1))


def x38(n):
    return [V(1), V(1)].count(V(1))


def x39(n):
    return V(1).plain()


def x40(n):
    return V.plain(V(8))


def x41(n):
    return getattr(V(2), "x")


def x42(n):
    return getattr(V(2), "plain")()


def x43(n):
    return Plain() == Plain()


def x44(n):
    return Plain(2).a


def x45(n):
    return Plain(a=3).a


def x46(n):
    return Plain(1, 2)


def x47(n):
    return Plain(b=1)


def x48(n):
    return Plain().missing


def x49(n):
    return Color(1)


def x50(n):
    return Color(3)


def x51(n):
    return Color["RED"]


def x52(n):
    return Color["GREEN"]


def x53(n):
    return Color.RED.value + 1


def x54(n):
    return Num.ONE + Num.TWO


def x55(n):
    return Num(2) * 3


def x56(n):
    return Num.TWO > 1


def x57(n):
    return Num.ONE == 1


def x58(n):
    return Color.RED == 1


def x59(n):
    return Color.RED < Color.BLUE


def x60(n):
    return Num.TWO.name


def x61(n):
    return str(Color.RED)


def x62(n):
    return f"{Num.TWO}"


def x63(n):
    return format(Num.TWO, "03d")


def x64(n):
    return P(1) == P(1)


def x65(n):
    return P(1).x


def x66(n):
    return math.floor(True)


def x67(n):
    return math.ceil(-0.5)


def x68(n):
    return math.trunc(2.7)


def x69(n):
    return math.sqrt(-1)


def x70(n):
    return math.sqrt(16)


def x71(n):
    return math.isfinite(1e308 * 10)


def x72(n):
    return math.fabs(-3)


def x73(n):
    return math.floor(2 ** 60)


def x74(n):
    return math.floor("x")


def x75(n):
    return math.log(0)


def x76(n):
    return math.log(-1)


def x77(n):
    return math.log(100, 10)


def x78(n):
    return math.log(8, 1)


def x79(n):
    return math.log10(-1)


def x80(n):
    return math.log2(1024)


def x81(n):
    return math.exp(1000)


def x82(n):
    return math.exp(1)


def x83(n):
    return math.pow(-8, 1/3)


def x84(n):
    return math.pow(0, -1)


def x85(n):
    return math.pow(2, 0.5)


def x86(n):
    return math.hypot(3)


def x87(n):
    return math.hypot()


def x88(n):
    return math.copysign(3, -0.0)


def x89(n):
    return math.factorial(0)


def x90(n):
    return math.factorial(20)


def x91(n):
    return math.factorial(-1)


def x92(n):
    return math.factorial(5.0)


def x93(n):
    return math.comb(10, 3)


def x94(n):
    return math.comb(3, 10)


def x95(n):
    return math.comb(-1, 2)


def x96(n):
    return math.perm(5, 2)


def x97(n):
    return math.perm(5)


def x98(n):
    return math.prod([])


def x99(n):
    return math.prod([1.5, 2])


def x100(n):
    return math.prod([2, 3], start=10)


def x101(n):
    return math.gcd()


def x102(n):
    return math.gcd(0, 0)


def x103(n):
    return math.gcd(-12, 18, 30)


def x104(n):
    return math.gcd(1.5, 2)


def x105(n):
    return math.isclose(1, 1.0000000001)


def x106(n):
    return math.isclose(1, 1.1, rel_tol=0.2)


def x107(n):
    return math.isclose(0, 1e-12, abs_tol=1e-9)


def x108(n):
    return math.isclose(1, 2, rel_tol=-1)


def x109(n):
    return math.isclose(math.inf, math.inf)


def x110(n):
    return math.fsum([1e100, 1.0, -1e100])


def x111(n):
    return math.fsum([0.1, 0.2, 0.3])


def x112(n):
    return math.fsum([])


def x113(n):
    return math.degrees(math.pi)


def x114(n):
    return math.radians(180)


def x115(n):
    return fn(1)


def x116(n):
    return fn(1, 2, 3)


def x117(n):
    return fn()


def x118(n):
    return fn(b=1)


def x119(n):
    return fn(1, a=1)


def x120(n):
    return fn(*[1, 2])


def x121(n):
    return fn(**{"a": 1, "b": 5})


def x122(n):
    return fn(**{"a": 1, "c": 5})


def x123(n):
    return fn(*[1], **{"b": 3})


def x124(n):
    return sorted({"b": 1, "a": 2})


def x125(n):
    return sorted([[2, "b"], [1, "z"]], key=lambda r: r[0])


def x126(n):
    return list(filter(lambda v: v > 1, [0, 1, 2, 3]))


def x127(n):
    return list(map(str.upper, ["a", "b"]))


def x128(n):
    return list(map(len, ["ab", "c"]))


def x129(n):
    return sorted(["bb", "a"], key=len)


def x130(n):
    return max(["bb", "a"], key=len)


def x131(n):
    return min([3, -5, 2], key=abs)


def x132(n):
    return sorted([1, -3, 2], key=abs, reverse=True)


def x133(n):
    return max([], default=None)


def x134(n):
    return max([1, 2], default=0)


def x135(n):
    return min((), key=abs, default="none")


def x136(n):
    return any(v > 2 for v in [1, 2, 3])


def x137(n):
    return all(v > 0 for v in [1, 0])


def x138(n):
    return sum(v * v for v in range(4))


def x139(n):
    return tuple(v for v in "ab")


def x140(n):
    return list(v for v in range(3) if v)


def x141(n):
    return "-".join(str(v) for v in range(3))


def x142(n):
    return dict((k, v) for k, v in [("a", 1)])


def x143(n):
    return sorted((v for v in [3, 1]), reverse=True)


def x144(n):
    return min(v for v in [5, 2, 8])


CASES = [
    ('x0', [1]),
    ('x1', [1]),
    ('x2', [1]),
    ('x3', [1]),
    ('x4', [1]),
    ('x5', [1]),
    ('x6', [1]),
    ('x7', [1]),
    ('x8', [1]),
    ('x9', [1]),
    ('x10', [1]),
    ('x11', [1]),
    ('x12', [1]),
    ('x13', [1]),
    ('x14', [1]),
    ('x15', [1]),
    ('x16', [1]),
    ('x17', [1]),
    ('x18', [1]),
    ('x19', [1]),
    ('x20', [1]),
    ('x21', [1]),
    ('x22', [1]),
    ('x23', [1]),
    ('x24', [1]),
    ('x25', [1]),
    ('x26', [1]),
    ('x27', [1]),
    ('x28', [1]),
    ('x29', [1]),
    ('x30', [1]),
    ('x31', [1]),
    ('x32', [1]),
    ('x33', [1]),
    ('x34', [1]),
    ('x35', [1]),
    ('x36', [1]),
    ('x37', [1]),
    ('x38', [1]),
    ('x39', [1]),
    ('x40', [1]),
    ('x41', [1]),
    ('x42', [1]),
    ('x43', [1]),
    ('x44', [1]),
    ('x45', [1]),
    ('x46', [1]),
    ('x47', [1]),
    ('x48', [1]),
    ('x49', [1]),
    ('x50', [1]),
    ('x51', [1]),
    ('x52', [1]),
    ('x53', [1]),
    ('x54', [1]),
    ('x55', [1]),
    ('x56', [1]),
    ('x57', [1]),
    ('x58', [1]),
    ('x59', [1]),
    ('x60', [1]),
    ('x61', [1]),
    ('x62', [1]),
    ('x63', [1]),
    ('x64', [1]),
    ('x65', [1]),
    ('x66', [1]),
    ('x67', [1]),
    ('x68', [1]),
    ('x69', [1]),
    ('x70', [1]),
    ('x71', [1]),
    ('x72', [1]),
    ('x73', [1]),
    ('x74', [1]),
    ('x75', [1]),
    ('x76', [1]),
    ('x77', [1]),
    ('x78', [1]),
    ('x79', [1]),
    ('x80', [1]),
    ('x81', [1]),
    ('x82', [1]),
    ('x83', [1]),
    ('x84', [1]),
    ('x85', [1]),
    ('x86', [1]),
    ('x87', [1]),
    ('x88', [1]),
    ('x89', [1]),
    ('x90', [1]),
    ('x91', [1]),
    ('x92', [1]),
    ('x93', [1]),
    ('x94', [1]),
    ('x95', [1]),
    ('x96', [1]),
    ('x97', [1]),
    ('x98', [1]),
    ('x99', [1]),
    ('x100', [1]),
    ('x101', [1]),
    ('x102', [1]),
    ('x103', [1]),
    ('x104', [1]),
    ('x105', [1]),
    ('x106', [1]),
    ('x107', [1]),
    ('x108', [1]),
    ('x109', [1]),
    ('x110', [1]),
    ('x111', [1]),
    ('x112', [1]),
    ('x113', [1]),
    ('x114', [1]),
    ('x115', [1]),
    ('x116', [1]),
    ('x117', [1]),
    ('x118', [1]),
    ('x119', [1]),
    ('x120', [1]),
    ('x121', [1]),
    ('x122', [1]),
    ('x123', [1]),
    ('x124', [1]),
    ('x125', [1]),
    ('x126', [1]),
    ('x127', [1]),
    ('x128', [1]),
    ('x129', [1]),
    ('x130', [1]),
    ('x131', [1]),
    ('x132', [1]),
    ('x133', [1]),
    ('x134', [1]),
    ('x135', [1]),
    ('x136', [1]),
    ('x137', [1]),
    ('x138', [1]),
    ('x139', [1]),
    ('x140', [1]),
    ('x141', [1]),
    ('x142', [1]),
    ('x143', [1]),
    ('x144', [1]),
]
