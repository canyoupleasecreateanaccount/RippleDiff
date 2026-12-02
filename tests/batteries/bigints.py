"""Comparisons of big ints, classes and functions; timedelta and datetime arithmetic: one expression per function."""
from datetime import date, datetime, timedelta
from decimal import Decimal


def f():
    return 1


def g():
    return 2


def z0(n):
    return 2 ** 70 == 2 ** 70


def z1(n):
    return 2 ** 70 != 2 ** 71


def z2(n):
    return 2 ** 70 < 2 ** 71


def z3(n):
    return 2 ** 70 == 2.0 ** 70


def z4(n):
    return 2 ** 70 > 1e30


def z5(n):
    return 2 ** 70 < 1.5


def z6(n):
    return -(2 ** 70) < 0


def z7(n):
    return 2 ** 70 == "x"


def z8(n):
    return int == int


def z9(n):
    return int == str


def z10(n):
    return int is int


def z11(n):
    return int < str


def z12(n):
    return f == f


def z13(n):
    return f == g


def z14(n):
    return f is f


def z15(n):
    return 1 in "abc"


def z16(n):
    return "" in "abc"


def z17(n):
    return "bc" not in "abc"


def z18(n):
    return datetime(2024, 1, 1) - timedelta(days=1, hours=1)


def z19(n):
    return datetime(1, 1, 1) - timedelta(days=1)


def z20(n):
    return datetime(9999, 12, 31) + timedelta(days=1)


def z21(n):
    return date(2024, 1, 1) - timedelta(days=10 ** 6)


def z22(n):
    return timedelta(days=999999999) + timedelta(days=1)


def z23(n):
    return timedelta(days=1) // 0


def z24(n):
    return timedelta(days=1) % timedelta(0)


def z25(n):
    return timedelta(days=1) // timedelta(0)


def z26(n):
    return timedelta(days=3) / timedelta(days=2)


def z27(n):
    return timedelta(days=3) // timedelta(days=2)


def z28(n):
    return timedelta(days=3) % timedelta(days=2)


def z29(n):
    return timedelta(hours=1) * 3


def z30(n):
    return timedelta(hours=1) * -2


def z31(n):
    return timedelta(hours=1) - timedelta(hours=3)


def z32(n):
    return timedelta(hours=1) < timedelta(hours=2)


def z33(n):
    return timedelta(hours=1) == 3600


def z34(n):
    return timedelta(hours=1) < 5


def z35(n):
    return date(2024, 1, 1) < datetime(2024, 1, 1)


def z36(n):
    return date(2024, 1, 1) == "2024-01-01"


def z37(n):
    return Decimal("2") ** Decimal("3")


def z38(n):
    return Decimal("2.0") ** Decimal("2.0")


def z39(n):
    return Decimal("1.5") == 1.5


def z40(n):
    return Decimal("1.1") == 1.1


def z41(n):
    return Decimal("2") < 3


def z42(n):
    return Decimal(2) <= Decimal("2.00")


def z43(n):
    return Decimal("1") + "1"


def z44(n):
    return Decimal("1") + 1.5


def z45(n):
    return True + 2 ** 70


def z46(n):
    return 2 ** 70 // 3


def z47(n):
    return 2 ** 70 % 3


def z48(n):
    return -(2 ** 70) // 3


def z49(n):
    return 2 ** 70 * 2 ** 70


def z50(n):
    return (2 ** 70) ** 2


def z51(n):
    return divmod(2 ** 70, 2 ** 35)


def z52(n):
    return abs(-(2 ** 70))


def z53(n):
    return 2 ** 70 & 0xFF


def z54(n):
    return 2 ** 70 | 1


def z55(n):
    return 2 ** 70 ^ 2 ** 70


def z56(n):
    return 2 ** 70 >> 60


def z57(n):
    return (1 << 64) - 1


def z58(n):
    return bool(2 ** 70)


def z59(n):
    return str(2 ** 70)


def z60(n):
    return hex(2 ** 70)


def z61(n):
    return int(2.0 ** 70)


def z62(n):
    return float(2 ** 70)


def z63(n):
    return sorted([2 ** 70, 1, -(2 ** 70)])


def z64(n):
    return max(2 ** 70, 2 ** 71)


CASES = [
    ('z0', [1]),
    ('z1', [1]),
    ('z2', [1]),
    ('z3', [1]),
    ('z4', [1]),
    ('z5', [1]),
    ('z6', [1]),
    ('z7', [1]),
    ('z8', [1]),
    ('z9', [1]),
    ('z10', [1]),
    ('z11', [1]),
    ('z12', [1]),
    ('z13', [1]),
    ('z14', [1]),
    ('z15', [1]),
    ('z16', [1]),
    ('z17', [1]),
    ('z18', [1]),
    ('z19', [1]),
    ('z20', [1]),
    ('z21', [1]),
    ('z22', [1]),
    ('z23', [1]),
    ('z24', [1]),
    ('z25', [1]),
    ('z26', [1]),
    ('z27', [1]),
    ('z28', [1]),
    ('z29', [1]),
    ('z30', [1]),
    ('z31', [1]),
    ('z32', [1]),
    ('z33', [1]),
    ('z34', [1]),
    ('z35', [1]),
    ('z36', [1]),
    ('z37', [1]),
    ('z38', [1]),
    ('z39', [1]),
    ('z40', [1]),
    ('z41', [1]),
    ('z42', [1]),
    ('z43', [1]),
    ('z44', [1]),
    ('z45', [1]),
    ('z46', [1]),
    ('z47', [1]),
    ('z48', [1]),
    ('z49', [1]),
    ('z50', [1]),
    ('z51', [1]),
    ('z52', [1]),
    ('z53', [1]),
    ('z54', [1]),
    ('z55', [1]),
    ('z56', [1]),
    ('z57', [1]),
    ('z58', [1]),
    ('z59', [1]),
    ('z60', [1]),
    ('z61', [1]),
    ('z62', [1]),
    ('z63', [1]),
    ('z64', [1]),
]
