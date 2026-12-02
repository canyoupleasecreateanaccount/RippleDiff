"""Decimal: construction, rounding modes, arithmetic, comparisons and formatting (value or exception)."""
from decimal import ROUND_05UP, ROUND_CEILING, ROUND_DOWN, ROUND_FLOOR, ROUND_HALF_DOWN, ROUND_HALF_EVEN, ROUND_HALF_UP, ROUND_UP, Decimal

def c0(x):
    return Decimal("0")


def c1(x):
    return Decimal("-0")


def c2(x):
    return Decimal("1.000")


def c3(x):
    return Decimal("-2.50")


def c4(x):
    return Decimal("1E+2")


def c5(x):
    return Decimal("1e-7")


def c6(x):
    return Decimal("123456789.123456789")


def c7(x):
    return Decimal(" 3.5 ")


def c8(x):
    return Decimal("+.5")


def c9(x):
    return Decimal("5.")


def c10(x):
    return Decimal("abc")


def c11(x):
    return Decimal("1e")


def c12(x):
    return Decimal("1E+999999")


def c13(x):
    return Decimal("0.000")


def c14(x):
    return Decimal(0.1)


def c15(x):
    return Decimal(-2.5)


def c16(x):
    return Decimal(1e20)


def c17(x):
    return Decimal(1e-20)


def c18(x):
    return Decimal(0.0)


def c19(x):
    return Decimal(-0.0)


def c20(x):
    return Decimal(3.0)


def c21(x):
    return Decimal(2.675)


def c22(x):
    return Decimal(0)


def c23(x):
    return Decimal(-17)


def c24(x):
    return Decimal(True)


def c25(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_UP)


def c26(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_UP)


def c27(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_UP)


def c28(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_UP)


def c29(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_UP)


def c30(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_DOWN)


def c31(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_DOWN)


def c32(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_DOWN)


def c33(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_DOWN)


def c34(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_DOWN)


def c35(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_CEILING)


def c36(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_CEILING)


def c37(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_CEILING)


def c38(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_CEILING)


def c39(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_CEILING)


def c40(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_FLOOR)


def c41(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_FLOOR)


def c42(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_FLOOR)


def c43(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_FLOOR)


def c44(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_FLOOR)


def c45(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_HALF_UP)


def c46(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_HALF_UP)


def c47(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_HALF_UP)


def c48(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_HALF_UP)


def c49(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_HALF_UP)


def c50(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_HALF_DOWN)


def c51(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_HALF_DOWN)


def c52(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_HALF_DOWN)


def c53(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_HALF_DOWN)


def c54(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_HALF_DOWN)


def c55(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN)


def c56(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN)


def c57(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN)


def c58(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN)


def c59(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_HALF_EVEN)


def c60(x):
    return Decimal("2.5").quantize(Decimal("0.1"), rounding=ROUND_05UP)


def c61(x):
    return Decimal("-2.5").quantize(Decimal("0.1"), rounding=ROUND_05UP)


def c62(x):
    return Decimal("2.45").quantize(Decimal("0.1"), rounding=ROUND_05UP)


def c63(x):
    return Decimal("-0.051").quantize(Decimal("0.1"), rounding=ROUND_05UP)


def c64(x):
    return Decimal("1.05").quantize(Decimal("0.1"), rounding=ROUND_05UP)


def c65(x):
    return Decimal("7") // Decimal("2")


def c66(x):
    return Decimal("7") % Decimal("2")


def c67(x):
    return divmod(Decimal("7"), Decimal("2"))


def c68(x):
    return Decimal("7") / Decimal("2")


def c69(x):
    return Decimal("-7") // Decimal("2")


def c70(x):
    return Decimal("-7") % Decimal("2")


def c71(x):
    return divmod(Decimal("-7"), Decimal("2"))


def c72(x):
    return Decimal("-7") / Decimal("2")


def c73(x):
    return Decimal("7") // Decimal("-2")


def c74(x):
    return Decimal("7") % Decimal("-2")


def c75(x):
    return divmod(Decimal("7"), Decimal("-2"))


def c76(x):
    return Decimal("7") / Decimal("-2")


def c77(x):
    return Decimal("-7") // Decimal("-2")


def c78(x):
    return Decimal("-7") % Decimal("-2")


def c79(x):
    return divmod(Decimal("-7"), Decimal("-2"))


def c80(x):
    return Decimal("-7") / Decimal("-2")


def c81(x):
    return Decimal("7.5") // Decimal("0.2")


def c82(x):
    return Decimal("7.5") % Decimal("0.2")


def c83(x):
    return divmod(Decimal("7.5"), Decimal("0.2"))


def c84(x):
    return Decimal("7.5") / Decimal("0.2")


def c85(x):
    return Decimal("1E+30") // Decimal("7")


def c86(x):
    return Decimal("1E+30") % Decimal("7")


def c87(x):
    return divmod(Decimal("1E+30"), Decimal("7"))


def c88(x):
    return Decimal("1E+30") / Decimal("7")


def c89(x):
    return Decimal("0") // Decimal("3")


def c90(x):
    return Decimal("0") % Decimal("3")


def c91(x):
    return divmod(Decimal("0"), Decimal("3"))


def c92(x):
    return Decimal("0") / Decimal("3")


def c93(x):
    return Decimal("10") // Decimal("0.3")


def c94(x):
    return Decimal("10") % Decimal("0.3")


def c95(x):
    return divmod(Decimal("10"), Decimal("0.3"))


def c96(x):
    return Decimal("10") / Decimal("0.3")


def c97(x):
    return Decimal("1") // Decimal("1E-30")


def c98(x):
    return Decimal("1") % Decimal("1E-30")


def c99(x):
    return divmod(Decimal("1"), Decimal("1E-30"))


def c100(x):
    return Decimal("1") / Decimal("1E-30")


def c101(x):
    return Decimal("1") / 0


def c102(x):
    return Decimal("0") / 0


def c103(x):
    return Decimal("1") % 0


def c104(x):
    return divmod(Decimal("1"), 0)


def c105(x):
    return Decimal("1E+30") // Decimal("1E-30")


def c106(x):
    return Decimal("12345678901234567890123456789") + 1


def c107(x):
    return Decimal("9999999999999999999999999999") + 1


def c108(x):
    return Decimal("1.1") * Decimal("1.1")


def c109(x):
    return Decimal("0.1") + Decimal("0.2")


def c110(x):
    return Decimal("1.30") - Decimal("1.3")


def c111(x):
    return Decimal("-1.30") + Decimal("1.3")


def c112(x):
    return Decimal("5") - Decimal("5.000")


def c113(x):
    return Decimal("2.50").normalize()


def c114(x):
    return Decimal("-0.00").normalize()


def c115(x):
    return Decimal("1E+2").normalize()


def c116(x):
    return Decimal("120").normalize()


def c117(x):
    return Decimal("1.23").quantize(Decimal("1E+1"))


def c118(x):
    return Decimal("1.23").quantize(Decimal("1E-30"))


def c119(x):
    return Decimal("123.456").quantize(Decimal("1."))


def c120(x):
    return Decimal("1.5") < Decimal("1.50")


def c121(x):
    return Decimal("1.5") == Decimal("1.50")


def c122(x):
    return Decimal("1") == 1.0


def c123(x):
    return Decimal("0.1") == 0.1


def c124(x):
    return Decimal("2") > 1.5


def c125(x):
    return Decimal("2") < "3"


def c126(x):
    return sorted([Decimal("2"), Decimal("1.5"), 1])


def c127(x):
    return min(Decimal("-0"), Decimal("0"))


def c128(x):
    return Decimal("3.7") + 1.5


def c129(x):
    return int(Decimal("-0.9"))


def c130(x):
    return float(Decimal("1E-30"))


def c131(x):
    return float(Decimal("123.456"))


def c132(x):
    return round(Decimal("2.5"))


def c133(x):
    return round(Decimal("3.5"))


def c134(x):
    return round(Decimal("-2.567"), 2)


def c135(x):
    return round(Decimal("1234"), -2)


def c136(x):
    return str(Decimal("1E-7"))


def c137(x):
    return str(Decimal("0.000001"))


def c138(x):
    return str(Decimal("123E+3"))


def c139(x):
    return repr(Decimal("-0"))


def c140(x):
    return f"{Decimal('3.14159'):.2f}"


def c141(x):
    return format(Decimal("2.5"), ".0f")


def c142(x):
    return Decimal("1.5").is_zero()


def c143(x):
    return abs(Decimal("-1.5E+3"))


def c144(x):
    return -Decimal("0")


def c145(x):
    return Decimal("3") ** 3


def c146(x):
    return Decimal("2") ** -3


def c147(x):
    return Decimal("0.5") ** 2


def c148(x):
    return Decimal("-1.5") ** 3


def c149(x):
    return Decimal("10") ** 50


def c150(x):
    return bool(Decimal("0.0"))


def c151(x):
    return bool(Decimal("0.1"))


def c152(x):
    return Decimal(5) * True


def c153(x):
    return sum([Decimal("0.1")] * 10)


def c154(x):
    return Decimal("1.0") in [1]


def c155(x):
    return Decimal("2") * "a"


CASES = [
    ('c0', [1]),
    ('c1', [1]),
    ('c2', [1]),
    ('c3', [1]),
    ('c4', [1]),
    ('c5', [1]),
    ('c6', [1]),
    ('c7', [1]),
    ('c8', [1]),
    ('c9', [1]),
    ('c10', [1]),
    ('c11', [1]),
    ('c12', [1]),
    ('c13', [1]),
    ('c14', [1]),
    ('c15', [1]),
    ('c16', [1]),
    ('c17', [1]),
    ('c18', [1]),
    ('c19', [1]),
    ('c20', [1]),
    ('c21', [1]),
    ('c22', [1]),
    ('c23', [1]),
    ('c24', [1]),
    ('c25', [1]),
    ('c26', [1]),
    ('c27', [1]),
    ('c28', [1]),
    ('c29', [1]),
    ('c30', [1]),
    ('c31', [1]),
    ('c32', [1]),
    ('c33', [1]),
    ('c34', [1]),
    ('c35', [1]),
    ('c36', [1]),
    ('c37', [1]),
    ('c38', [1]),
    ('c39', [1]),
    ('c40', [1]),
    ('c41', [1]),
    ('c42', [1]),
    ('c43', [1]),
    ('c44', [1]),
    ('c45', [1]),
    ('c46', [1]),
    ('c47', [1]),
    ('c48', [1]),
    ('c49', [1]),
    ('c50', [1]),
    ('c51', [1]),
    ('c52', [1]),
    ('c53', [1]),
    ('c54', [1]),
    ('c55', [1]),
    ('c56', [1]),
    ('c57', [1]),
    ('c58', [1]),
    ('c59', [1]),
    ('c60', [1]),
    ('c61', [1]),
    ('c62', [1]),
    ('c63', [1]),
    ('c64', [1]),
    ('c65', [1]),
    ('c66', [1]),
    ('c67', [1]),
    ('c68', [1]),
    ('c69', [1]),
    ('c70', [1]),
    ('c71', [1]),
    ('c72', [1]),
    ('c73', [1]),
    ('c74', [1]),
    ('c75', [1]),
    ('c76', [1]),
    ('c77', [1]),
    ('c78', [1]),
    ('c79', [1]),
    ('c80', [1]),
    ('c81', [1]),
    ('c82', [1]),
    ('c83', [1]),
    ('c84', [1]),
    ('c85', [1]),
    ('c86', [1]),
    ('c87', [1]),
    ('c88', [1]),
    ('c89', [1]),
    ('c90', [1]),
    ('c91', [1]),
    ('c92', [1]),
    ('c93', [1]),
    ('c94', [1]),
    ('c95', [1]),
    ('c96', [1]),
    ('c97', [1]),
    ('c98', [1]),
    ('c99', [1]),
    ('c100', [1]),
    ('c101', [1]),
    ('c102', [1]),
    ('c103', [1]),
    ('c104', [1]),
    ('c105', [1]),
    ('c106', [1]),
    ('c107', [1]),
    ('c108', [1]),
    ('c109', [1]),
    ('c110', [1]),
    ('c111', [1]),
    ('c112', [1]),
    ('c113', [1]),
    ('c114', [1]),
    ('c115', [1]),
    ('c116', [1]),
    ('c117', [1]),
    ('c118', [1]),
    ('c119', [1]),
    ('c120', [1]),
    ('c121', [1]),
    ('c122', [1]),
    ('c123', [1]),
    ('c124', [1]),
    ('c125', [1]),
    ('c126', [1]),
    ('c127', [1]),
    ('c128', [1]),
    ('c129', [1]),
    ('c130', [1]),
    ('c131', [1]),
    ('c132', [1]),
    ('c133', [1]),
    ('c134', [1]),
    ('c135', [1]),
    ('c136', [1]),
    ('c137', [1]),
    ('c138', [1]),
    ('c139', [1]),
    ('c140', [1]),
    ('c141', [1]),
    ('c142', [1]),
    ('c143', [1]),
    ('c144', [1]),
    ('c145', [1]),
    ('c146', [1]),
    ('c147', [1]),
    ('c148', [1]),
    ('c149', [1]),
    ('c150', [1]),
    ('c151', [1]),
    ('c152', [1]),
    ('c153', [1]),
    ('c154', [1]),
    ('c155', [1]),
]
