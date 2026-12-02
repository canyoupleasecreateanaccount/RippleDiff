"""Edge cases and errors: one expression per function (value or exception).

Generated from a list of expressions; only cases the evaluator settles are
listed (the others stay UNKNOWN: non-ASCII digits, locale formats, ...).
"""

def e0(x):
    return "abc".center(2)


def e1(x):
    return "abc".center(7, "ab")


def e2(x):
    return "abc".zfill(-1)


def e3(x):
    return "-42".zfill(6)


def e4(x):
    return "+7".zfill(4)


def e5(x):
    return "a,b,,c".split(",", -1)


def e6(x):
    return "a b  c".split(None, 1)


def e7(x):
    return "  a b  ".rsplit(None, 1)


def e8(x):
    return "a\nb\r\nc\rd".splitlines()


def e9(x):
    return "".splitlines()


def e10(x):
    return "abc".replace("", "-")


def e11(x):
    return "aaa".replace("a", "b", 2)


def e12(x):
    return "abc".replace("a", "b", -1)


def e13(x):
    return "abcabc".rindex("c", 0, 4)


def e14(x):
    return "abc".index("d")


def e15(x):
    return "abc".rindex("z")


def e16(x):
    return "abc".find("")


def e17(x):
    return "abc".rfind("", 1)


def e18(x):
    return "abc".count("")


def e19(x):
    return "Hello".swapcase()


def e20(x):
    return "hello world".title()


def e21(x):
    return "they're bill's".title()


def e22(x):
    return "ABC".lower().islower()


def e23(x):
    return "123".isnumeric()


def e24(x):
    return "abc".isidentifier()


def e25(x):
    return "1abc".isidentifier()


def e26(x):
    return "a\tb".isprintable()


def e27(x):
    return "abc".partition("")


def e28(x):
    return "abc".strip("cba")


def e29(x):
    return "xxaxx".lstrip("x")


def e30(x):
    return "xxaxx".rstrip("x")


def e31(x):
    return "abc".removeprefix("")


def e32(x):
    return "a-b".join(["x"])


def e33(x):
    return "".join([])


def e34(x):
    return ",".join(["a", 1])


def e35(x):
    return "abc" * -1


def e36(x):
    return "ab" * True


def e37(x):
    return "abc"[5:1]


def e38(x):
    return "abc"[::0]


def e39(x):
    return "abc"[10]


def e40(x):
    return "abc"[-4]


def e41(x):
    return "abc"[1.0]


def e42(x):
    return "%s" % ()


def e43(x):
    return "%s %s" % ("a",)


def e44(x):
    return "%d" % "x"


def e45(x):
    return "%x" % 3.5


def e46(x):
    return "%c" % "ab"


def e47(x):
    return "%c" % 1114112


def e48(x):
    return "%(a)s" % {}


def e49(x):
    return "%5.2s|" % "abcdef"


def e50(x):
    return "%-+6d|" % 42


def e51(x):
    return "% d" % 5


def e52(x):
    return "%#X" % 255


def e53(x):
    return "%o" % -8


def e54(x):
    return "%e" % 0.0


def e55(x):
    return "%g" % 1e-5


def e56(x):
    return "%g" % 123456789


def e57(x):
    return "%G" % 1e20


def e58(x):
    return "%.0f" % 2.5


def e59(x):
    return "%.0e" % 15


def e60(x):
    return "%r" % "q"


def e61(x):
    return "%.3f" % float("inf")


def e62(x):
    return "%f" % float("nan")


def e63(x):
    return "%s" % [1, (2,)]


def e64(x):
    return "{}{}".format(1)


def e65(x):
    return "{0}{}".format(1, 2)


def e66(x):
    return "{x}".format()


def e67(x):
    return "{:d}".format("a")


def e68(x):
    return "{:s}".format(1)


def e69(x):
    return "{:=+8.2f}".format(-3.14159)


def e70(x):
    return "{:,}".format(1234567.891)


def e71(x):
    return "{:_x}".format(255255)


def e72(x):
    return "{:,.2f}".format(-1234.5)


def e73(x):
    return "{:#o}".format(8)


def e74(x):
    return "{:c}".format(97)


def e75(x):
    return "{:%}".format(0.25)


def e76(x):
    return "{:.2%}".format(1/3)


def e77(x):
    return "{:E}".format(12345.678)


def e78(x):
    return "{:.3g}".format(0.0001234)


def e79(x):
    return "{:g}".format(1e16)


def e80(x):
    return "{:G}".format(float("nan"))


def e81(x):
    return "{:010.3f}".format(-2.5)


def e82(x):
    return "{:^10}".format(3.5)


def e83(x):
    return "{:<6}|".format(True)


def e84(x):
    return "{:>5}".format(None)


def e85(x):
    return "{{}}{}".format(1)


def e86(x):
    return "{".format()


def e87(x):
    return "}".format()


def e88(x):
    return format(255, "b")


def e89(x):
    return format(-255, "#x")


def e90(x):
    return format(1e100, ".2e")


def e91(x):
    return format(3.0, "")


def e92(x):
    return format(1/3, ".20f")


def e93(x):
    return format(2**70, ",")


def e94(x):
    return format(2**70, "x")


def e95(x):
    return format(True, "d")


def e96(x):
    return format("x", ">3s")


def e97(x):
    return format("x", "=5")


def e98(x):
    return format(5, "s")


def e99(x):
    return 1 + "a"


def e100(x):
    return "a" - "b"


def e101(x):
    return [1] + (2,)


def e102(x):
    return (1,) * 2.0


def e103(x):
    return [1, 2] * -1


def e104(x):
    return {"a": 1} + {"b": 2}


def e105(x):
    return None + 1


def e106(x):
    return 1 / 0.0


def e107(x):
    return 1 // 0


def e108(x):
    return 1.5 % 0


def e109(x):
    return 2 ** -1.5


def e110(x):
    return 0 ** -1


def e111(x):
    return 0.0 ** -1


def e112(x):
    return 10 ** 400 * 1.0


def e113(x):
    return 2 ** 1000 // 3 ** 100


def e114(x):
    return -(2 ** 100) % 7


def e115(x):
    return (2 ** 100) & (2 ** 99 + 1)


def e116(x):
    return -(2 ** 70) >> 3


def e117(x):
    return 5 >> 100


def e118(x):
    return 1 << 1000 > 0


def e119(x):
    return ~(2 ** 80)


def e120(x):
    return True & 3


def e121(x):
    return True | False


def e122(x):
    return True ^ True


def e123(x):
    return 1.5 & 1


def e124(x):
    return 3 << 1.0


def e125(x):
    return (-7) // 2.0


def e126(x):
    return 7 % -2.5


def e127(x):
    return divmod(5, 0)


def e128(x):
    return divmod(-7.5, 2)


def e129(x):
    return divmod(2 ** 80, -7)


def e130(x):
    return abs(-2 ** 80)


def e131(x):
    return abs(-0.0)


def e132(x):
    return round(0.5)


def e133(x):
    return round(1.5)


def e134(x):
    return round(-0.5)


def e135(x):
    return round(2.5, 0)


def e136(x):
    return round(1e300, 2)


def e137(x):
    return round(float("inf"))


def e138(x):
    return round(float("nan"), 1)


def e139(x):
    return round(123, -5)


def e140(x):
    return round(-15, -1)


def e141(x):
    return round(2 ** 70, -3)


def e142(x):
    return round(1.23456789, 10)


def e143(x):
    return round("1")


def e144(x):
    return int("  0b101  ", 0)


def e145(x):
    return int("0o17", 0)


def e146(x):
    return int("017", 0)


def e147(x):
    return int("1_2_3")


def e148(x):
    return int("_1")


def e149(x):
    return int("1__2")


def e150(x):
    return int("12", 1)


def e151(x):
    return int("12", 37)


def e152(x):
    return int(" 12 ", 3)


def e153(x):
    return int("zz", 36)


def e154(x):
    return int(3.99)


def e155(x):
    return int(-1e20)


def e156(x):
    return int(float("inf"))


def e157(x):
    return int(float("nan"))


def e158(x):
    return int("")


def e159(x):
    return int(None)


def e160(x):
    return float("  nan ")


def e161(x):
    return float("-Infinity")


def e162(x):
    return float("1_000.5")


def e163(x):
    return float("0x10")


def e164(x):
    return float("1e500")


def e165(x):
    return float(10 ** 400)


def e166(x):
    return float(True)


def e167(x):
    return float("")


def e168(x):
    return bool("False")


def e169(x):
    return str(b"x") if False else str(1.5e-7)


def e170(x):
    return repr(-1e-5)


def e171(x):
    return repr(123456789012345678.0)


def e172(x):
    return repr(0.1 + 0.7)


def e173(x):
    return repr(1e22)


def e174(x):
    return repr(5e-324)


def e175(x):
    return repr(float("-inf"))


def e176(x):
    return 1 < "a"


def e177(x):
    return [1] < [1, 2]


def e178(x):
    return (1, 2) < (1, "a")


def e179(x):
    return [] == ()


def e180(x):
    return {"a": 1} < {"a": 2}


def e181(x):
    return None < None


def e182(x):
    return 1 == "1"


def e183(x):
    return 1.0 == 1 == True


def e184(x):
    return float("nan") == float("nan")


def e185(x):
    return [float("nan")] == [float("nan")]


def e186(x):
    return (1, [2]) == (1, [2])


def e187(x):
    return "a" < "B"


def e188(x):
    return "abc" > "abd"


def e189(x):
    return 2 ** 64 > 1.8e19


def e190(x):
    return 2 ** 64 == 2.0 ** 64


def e191(x):
    return -0.0 == 0


def e192(x):
    return max([])


def e193(x):
    return min(1)


def e194(x):
    return max("")


def e195(x):
    return max(1, "a")


def e196(x):
    return min([], default=5)


def e197(x):
    return sorted([3, 1, 2], reverse=True)


def e198(x):
    return sorted([1, "a"])


def e199(x):
    return sorted("bca")


def e200(x):
    return list(reversed([1, 2, 3]))


def e201(x):
    return list(reversed("ab"))


def e202(x):
    return reversed(5)


def e203(x):
    return sum([[1], [2]], [])


def e204(x):
    return sum(["a"], "")


def e205(x):
    return sum([1.5, 2], 0.5)


def e206(x):
    return sum([2 ** 70, 1])


def e207(x):
    return any([0, "", None])


def e208(x):
    return all([1, "a", [0]])


def e209(x):
    return len(5)


def e210(x):
    return len(range(0, 10, 3))


def e211(x):
    return len({"a": 1, "b": 2})


def e212(x):
    return range(1, 10, 0)


def e213(x):
    return range(10)[-1]


def e214(x):
    return range(10)[20]


def e215(x):
    return list(range(10)[2:8:2])


def e216(x):
    return range(5) == range(0, 5)


def e217(x):
    return 3 in range(0, 10, 3)


def e218(x):
    return 4 in range(0, 10, 3)


def e219(x):
    return list(zip())


def e220(x):
    return list(zip([1, 2], [3]))


def e221(x):
    return list(enumerate([]))


def e222(x):
    return list(enumerate("ab", -1))


def e223(x):
    return dict([("a", 1), ("b",)])


def e224(x):
    return dict([(1, 2)], a=3)


def e225(x):
    return dict(a=1).get("a", 0)


def e226(x):
    return {"a": 1}["b"]


def e227(x):
    return {"a": 1}.pop("b")


def e228(x):
    return {}.popitem()


def e229(x):
    return [].pop()


def e230(x):
    return [1].pop(5)


def e231(x):
    return [1, 2, 3].index(4)


def e232(x):
    return [1, 2].insert(10, 3)


def e233(x):
    return (1, 2).count(1)


def e234(x):
    return (1, 2, 1).index(1, 1)


def e235(x):
    return [3, 1, 2].sort()


def e236(x):
    return list("abc").remove("z")


def e237(x):
    return [1, 2, 3][::-1][5:]


def e238(x):
    return [1, 2, 3][1:2] == [2]


def e239(x):
    return [[0] * 2] * 2


def e240(x):
    return tuple([1, 2]) + (3,)


def e241(x):
    return [1, 2] == [1, 2.0]


def e242(x):
    return (1,) == (1.0,)


def e243(x):
    return callable(len)


def e244(x):
    return callable(5)


def e245(x):
    return type(1.5).__name__


def e246(x):
    return type([]).__name__


def e247(x):
    return type(None).__name__


def e248(x):
    return isinstance(True, int)


def e249(x):
    return isinstance(1, (str, float))


def e250(x):
    return isinstance([], list)


def e251(x):
    return isinstance(1, bool)


def e252(x):
    return divmod(7, 2.5)


def e253(x):
    return pow(2, 0.5)


def e254(x):
    return pow(10, -2)


def e255(x):
    return pow(0, 0)


def e256(x):
    return pow(2, 3, 0)


def e257(x):
    return chr(-1)


def e258(x):
    return ord("ab")


def e259(x):
    return hex(1.5)


def e260(x):
    return bin(-5)


def e261(x):
    return oct(0)


def e262(x):
    return slice(1, 5, 2)


def e263(x):
    return [0, 1, 2, 3, 4, 5][slice(1, 5, 2)]


def e264(x):
    return "abcdef"[slice(None, None, -2)]


CASES = [
    ('e0', [1]),
    ('e1', [1]),
    ('e2', [1]),
    ('e3', [1]),
    ('e4', [1]),
    ('e5', [1]),
    ('e6', [1]),
    ('e7', [1]),
    ('e8', [1]),
    ('e9', [1]),
    ('e10', [1]),
    ('e11', [1]),
    ('e12', [1]),
    ('e13', [1]),
    ('e14', [1]),
    ('e15', [1]),
    ('e16', [1]),
    ('e17', [1]),
    ('e18', [1]),
    ('e19', [1]),
    ('e20', [1]),
    ('e21', [1]),
    ('e22', [1]),
    ('e23', [1]),
    ('e24', [1]),
    ('e25', [1]),
    ('e26', [1]),
    ('e27', [1]),
    ('e28', [1]),
    ('e29', [1]),
    ('e30', [1]),
    ('e31', [1]),
    ('e32', [1]),
    ('e33', [1]),
    ('e34', [1]),
    ('e35', [1]),
    ('e36', [1]),
    ('e37', [1]),
    ('e38', [1]),
    ('e39', [1]),
    ('e40', [1]),
    ('e41', [1]),
    ('e42', [1]),
    ('e43', [1]),
    ('e44', [1]),
    ('e45', [1]),
    ('e46', [1]),
    ('e47', [1]),
    ('e48', [1]),
    ('e49', [1]),
    ('e50', [1]),
    ('e51', [1]),
    ('e52', [1]),
    ('e53', [1]),
    ('e54', [1]),
    ('e55', [1]),
    ('e56', [1]),
    ('e57', [1]),
    ('e58', [1]),
    ('e59', [1]),
    ('e60', [1]),
    ('e61', [1]),
    ('e62', [1]),
    ('e63', [1]),
    ('e64', [1]),
    ('e65', [1]),
    ('e66', [1]),
    ('e67', [1]),
    ('e68', [1]),
    ('e69', [1]),
    ('e70', [1]),
    ('e71', [1]),
    ('e72', [1]),
    ('e73', [1]),
    ('e74', [1]),
    ('e75', [1]),
    ('e76', [1]),
    ('e77', [1]),
    ('e78', [1]),
    ('e79', [1]),
    ('e80', [1]),
    ('e81', [1]),
    ('e82', [1]),
    ('e83', [1]),
    ('e84', [1]),
    ('e85', [1]),
    ('e86', [1]),
    ('e87', [1]),
    ('e88', [1]),
    ('e89', [1]),
    ('e90', [1]),
    ('e91', [1]),
    ('e92', [1]),
    ('e93', [1]),
    ('e94', [1]),
    ('e95', [1]),
    ('e96', [1]),
    ('e97', [1]),
    ('e98', [1]),
    ('e99', [1]),
    ('e100', [1]),
    ('e101', [1]),
    ('e102', [1]),
    ('e103', [1]),
    ('e104', [1]),
    ('e105', [1]),
    ('e106', [1]),
    ('e107', [1]),
    ('e108', [1]),
    ('e109', [1]),
    ('e110', [1]),
    ('e111', [1]),
    ('e112', [1]),
    ('e113', [1]),
    ('e114', [1]),
    ('e115', [1]),
    ('e116', [1]),
    ('e117', [1]),
    ('e118', [1]),
    ('e119', [1]),
    ('e120', [1]),
    ('e121', [1]),
    ('e122', [1]),
    ('e123', [1]),
    ('e124', [1]),
    ('e125', [1]),
    ('e126', [1]),
    ('e127', [1]),
    ('e128', [1]),
    ('e129', [1]),
    ('e130', [1]),
    ('e131', [1]),
    ('e132', [1]),
    ('e133', [1]),
    ('e134', [1]),
    ('e135', [1]),
    ('e136', [1]),
    ('e137', [1]),
    ('e138', [1]),
    ('e139', [1]),
    ('e140', [1]),
    ('e141', [1]),
    ('e142', [1]),
    ('e143', [1]),
    ('e144', [1]),
    ('e145', [1]),
    ('e146', [1]),
    ('e147', [1]),
    ('e148', [1]),
    ('e149', [1]),
    ('e150', [1]),
    ('e151', [1]),
    ('e152', [1]),
    ('e153', [1]),
    ('e154', [1]),
    ('e155', [1]),
    ('e156', [1]),
    ('e157', [1]),
    ('e158', [1]),
    ('e159', [1]),
    ('e160', [1]),
    ('e161', [1]),
    ('e162', [1]),
    ('e163', [1]),
    ('e164', [1]),
    ('e165', [1]),
    ('e166', [1]),
    ('e167', [1]),
    ('e168', [1]),
    ('e169', [1]),
    ('e170', [1]),
    ('e171', [1]),
    ('e172', [1]),
    ('e173', [1]),
    ('e174', [1]),
    ('e175', [1]),
    ('e176', [1]),
    ('e177', [1]),
    ('e178', [1]),
    ('e179', [1]),
    ('e180', [1]),
    ('e181', [1]),
    ('e182', [1]),
    ('e183', [1]),
    ('e184', [1]),
    ('e185', [1]),
    ('e186', [1]),
    ('e187', [1]),
    ('e188', [1]),
    ('e189', [1]),
    ('e190', [1]),
    ('e191', [1]),
    ('e192', [1]),
    ('e193', [1]),
    ('e194', [1]),
    ('e195', [1]),
    ('e196', [1]),
    ('e197', [1]),
    ('e198', [1]),
    ('e199', [1]),
    ('e200', [1]),
    ('e201', [1]),
    ('e202', [1]),
    ('e203', [1]),
    ('e204', [1]),
    ('e205', [1]),
    ('e206', [1]),
    ('e207', [1]),
    ('e208', [1]),
    ('e209', [1]),
    ('e210', [1]),
    ('e211', [1]),
    ('e212', [1]),
    ('e213', [1]),
    ('e214', [1]),
    ('e215', [1]),
    ('e216', [1]),
    ('e217', [1]),
    ('e218', [1]),
    ('e219', [1]),
    ('e220', [1]),
    ('e221', [1]),
    ('e222', [1]),
    ('e223', [1]),
    ('e224', [1]),
    ('e225', [1]),
    ('e226', [1]),
    ('e227', [1]),
    ('e228', [1]),
    ('e229', [1]),
    ('e230', [1]),
    ('e231', [1]),
    ('e232', [1]),
    ('e233', [1]),
    ('e234', [1]),
    ('e235', [1]),
    ('e236', [1]),
    ('e237', [1]),
    ('e238', [1]),
    ('e239', [1]),
    ('e240', [1]),
    ('e241', [1]),
    ('e242', [1]),
    ('e243', [1]),
    ('e244', [1]),
    ('e245', [1]),
    ('e246', [1]),
    ('e247', [1]),
    ('e248', [1]),
    ('e249', [1]),
    ('e250', [1]),
    ('e251', [1]),
    ('e252', [1]),
    ('e253', [1]),
    ('e254', [1]),
    ('e255', [1]),
    ('e256', [1]),
    ('e257', [1]),
    ('e258', [1]),
    ('e259', [1]),
    ('e260', [1]),
    ('e261', [1]),
    ('e262', [1]),
    ('e263', [1]),
    ('e264', [1]),
]
