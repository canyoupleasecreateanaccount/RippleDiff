"""More edge cases: str method arguments, %-formatting conversions, format specs and dates in formats."""
import datetime
from decimal import Decimal
from enum import IntEnum


class N(IntEnum):
    A = 7


def y0(n):
    return "  ab  ".rstrip()


def y1(n):
    return "a b".split(None)


def y2(n):
    return "a b".strip(None)


def y3(n):
    return "a b".strip(1)


def y4(n):
    return "xax".lstrip(None)


def y5(n):
    return "abc".find("b", "x")


def y6(n):
    return "abc".find(1)


def y7(n):
    return "abc".find("b", 2, 1)


def y8(n):
    return "abc".index("b", 2, 1)


def y9(n):
    return "abc".count(1)


def y10(n):
    return "abc".isascii()


def y11(n):
    return "é".isascii()


def y12(n):
    return "abc".removeprefix(1)


def y13(n):
    return "abc".removesuffix(1)


def y14(n):
    return "a b".split("", 1)


def y15(n):
    return "a,b".split(",", 0)


def y16(n):
    return "a,b,c".rsplit(",", 1)


def y17(n):
    return "a b c".rsplit()


def y18(n):
    return "a,b".rsplit(",")


def y19(n):
    return "a\r\nb\rc\n".splitlines(True)


def y20(n):
    return "a\r\nb\rc\n".splitlines(False)


def y21(n):
    return "x\r".splitlines(True)


def y22(n):
    return "abc".startswith("a", "x")


def y23(n):
    return "abc".endswith(1)


def y24(n):
    return "a".join(1)


def y25(n):
    return "abc".partition(1)


def y26(n):
    return "%(a)s" % ["x"]


def y27(n):
    return "%(a)s" % {"a": 1, "b": 2}


def y28(n):
    return "%(a)d|%(b).1f" % {"a": 3.9, "b": 2.25}


def y29(n):
    return "%s %s" % ("a", "b", "c")


def y30(n):
    return "%d" % True


def y31(n):
    return "%d" % 3.99


def y32(n):
    return "%d" % float("nan")


def y33(n):
    return "%d" % float("inf")


def y34(n):
    return "%d" % N.A


def y35(n):
    return "%x" % N.A


def y36(n):
    return "%5.3d" % 7


def y37(n):
    return "%-#8x|" % 255


def y38(n):
    return "%+.2e" % -1234.5


def y39(n):
    return "%f" % "x"


def y40(n):
    return "%s" % (1,)


def y41(n):
    return "%r" % (b"x",) if False else "%r" % ((1, 2),)


def y42(n):
    return "%" % ()


def y43(n):
    return "%.2f%%" % 12.345


def y44(n):
    return "%i" % -0.0


def y45(n):
    return "%c" % 65.0


def y46(n):
    return "%(x)s" % {"x": [1]}


def y47(n):
    return format(datetime.date(2024, 5, 1), "%d.%m.%Y")


def y48(n):
    return format(datetime.datetime(2024, 5, 1, 9), "%H:%M %p")


def y49(n):
    return format(datetime.date(2024, 5, 1), "")


def y50(n):
    return f"{datetime.date(2024, 5, 1):%b %d}"


def y51(n):
    return format(10 ** 30, "")


def y52(n):
    return format(10 ** 30, "d")


def y53(n):
    return format(1.5, "d")


def y54(n):
    return format("ab", ".1")


def y55(n):
    return format("ab", "^6.1")


def y56(n):
    return format(255, "X")


def y57(n):
    return format(255, "#X")


def y58(n):
    return format(65, "c")


def y59(n):
    return format(-1, "c")


def y60(n):
    return format(5, "+")


def y61(n):
    return format(5, " ")


def y62(n):
    return format(-5.5, " ")


def y63(n):
    return format(5.5, "+.1f")


def y64(n):
    return format(255, "=+8x")


def y65(n):
    return format(0.000012345, "g")


def y66(n):
    return format(123456789.0, ".3e")


def y67(n):
    return format(1e300, "f")[:5]


def y68(n):
    return format(float("inf"), "f")


def y69(n):
    return format(float("-inf"), "+.2f")


def y70(n):
    return format(float("nan"), "%")


def y71(n):
    return format(1.5, "s")


def y72(n):
    return format(True, "")


def y73(n):
    return format(None, "")


def y74(n):
    return format([1], "")


def y75(n):
    return format(N.A, "d")


def y76(n):
    return format(Decimal("1.50"), "")


def y77(n):
    return format(Decimal("1.5"), ".3f")


def y78(n):
    return int(" 42 ")


def y79(n):
    return int("4_2")


def y80(n):
    return int("0x", 16)


def y81(n):
    return int("12", 2)


def y82(n):
    return int(True)


def y83(n):
    return int(Decimal("-7.9"))


def y84(n):
    return int(N.A)


def y85(n):
    return round(N.A)


def y86(n):
    return round(True)


def y87(n):
    return round(2.5, None)


def y88(n):
    return round(Decimal("2.5"))


def y89(n):
    return round(Decimal("2.567"), 1)


def y90(n):
    return round(1.5, 1.0)


def y91(n):
    return -N.A


def y92(n):
    return -True


def y93(n):
    return -Decimal("1.0")


def y94(n):
    return -datetime.timedelta(days=1)


def y95(n):
    return -"x"


def y96(n):
    return 1 == 1.0 == Decimal(1)


CASES = [
    ('y0', [1]),
    ('y1', [1]),
    ('y2', [1]),
    ('y3', [1]),
    ('y4', [1]),
    ('y5', [1]),
    ('y6', [1]),
    ('y7', [1]),
    ('y8', [1]),
    ('y9', [1]),
    ('y10', [1]),
    ('y11', [1]),
    ('y12', [1]),
    ('y13', [1]),
    ('y14', [1]),
    ('y15', [1]),
    ('y16', [1]),
    ('y17', [1]),
    ('y18', [1]),
    ('y19', [1]),
    ('y20', [1]),
    ('y21', [1]),
    ('y22', [1]),
    ('y23', [1]),
    ('y24', [1]),
    ('y25', [1]),
    ('y26', [1]),
    ('y27', [1]),
    ('y28', [1]),
    ('y29', [1]),
    ('y30', [1]),
    ('y31', [1]),
    ('y32', [1]),
    ('y33', [1]),
    ('y34', [1]),
    ('y35', [1]),
    ('y36', [1]),
    ('y37', [1]),
    ('y38', [1]),
    ('y39', [1]),
    ('y40', [1]),
    ('y41', [1]),
    ('y42', [1]),
    ('y43', [1]),
    ('y44', [1]),
    ('y45', [1]),
    ('y46', [1]),
    ('y47', [1]),
    ('y48', [1]),
    ('y49', [1]),
    ('y50', [1]),
    ('y51', [1]),
    ('y52', [1]),
    ('y53', [1]),
    ('y54', [1]),
    ('y55', [1]),
    ('y56', [1]),
    ('y57', [1]),
    ('y58', [1]),
    ('y59', [1]),
    ('y60', [1]),
    ('y61', [1]),
    ('y62', [1]),
    ('y63', [1]),
    ('y64', [1]),
    ('y65', [1]),
    ('y66', [1]),
    ('y67', [1]),
    ('y68', [1]),
    ('y69', [1]),
    ('y70', [1]),
    ('y71', [1]),
    ('y72', [1]),
    ('y73', [1]),
    ('y74', [1]),
    ('y75', [1]),
    ('y76', [1]),
    ('y77', [1]),
    ('y78', [1]),
    ('y79', [1]),
    ('y80', [1]),
    ('y81', [1]),
    ('y82', [1]),
    ('y83', [1]),
    ('y84', [1]),
    ('y85', [1]),
    ('y86', [1]),
    ('y87', [1]),
    ('y88', [1]),
    ('y89', [1]),
    ('y90', [1]),
    ('y91', [1]),
    ('y92', [1]),
    ('y93', [1]),
    ('y94', [1]),
    ('y95', [1]),
    ('y96', [1]),
]
