"""Methods, special values and formats of Decimal."""

import decimal
from decimal import Decimal


class Money:
    def __init__(self, checks):
        self.checks = checks

    @property
    def check(self):
        checks = self.checks

        def run(value):
            for c in checks:
                c(value)
            return len(checks)

        return run

    @property
    def table(self):
        return {"a": 1}

    @property
    def missing(self):
        raise LookupError("no table")

    def go(self, value):
        return self.check(value)

    def wrong(self):
        return self.table("a")

    def gone(self, value):
        return self.missing(value)


NAN, INF = float("nan"), float("inf")


def c1(text):
    d = Decimal(text)
    return d.is_nan(), d.is_infinite(), d.is_finite(), d.is_zero(), d.is_signed()


def c2(text, places):
    return str(Decimal(text).quantize(Decimal(places)))


def c3(text, places, how):
    return str(Decimal(text).quantize(Decimal(places), rounding=how))


def c4(text, places, how):
    return str(Decimal(text).quantize(Decimal(places), how))


def c5(text):
    d = Decimal(text)
    return str(d.copy_abs()), str(d.copy_negate()), str(d.normalize()), d.adjusted()


def c6(a, b):
    a, b = Decimal(a), Decimal(b)
    return str(a.compare(b)), str(a.max(b)), str(a.min(b)), str(a.copy_sign(b))


def c7(text):
    d = Decimal(text)
    return int(d.to_integral_value()), str(d.to_integral()), str(d.to_integral_value(rounding=decimal.ROUND_UP))


def c8(text, places):
    return str(Decimal(text).quantize(Decimal(places), rounding=None))


def c9(text):
    return format(Decimal(text), "f"), f"{Decimal(text):.2f}", f"{Decimal(text):,.1f}", f"{Decimal(text):f}"


def c10(n):
    seen = []
    return Money([seen.append] * n).go(4), seen


def c11():
    try:
        return Money([]).wrong()
    except TypeError as e:
        return str(e)


def c12():
    try:
        return Money([]).gone(3)
    except LookupError as e:
        return str(e)


def c13(text):
    d = Decimal(text)
    return d.as_integer_ratio(), str(d.sqrt()), d.number_class(), str(d.scaleb(2)), d.canonical() == d


def c14(text):
    try:
        return str(Decimal(text))
    except decimal.InvalidOperation as e:
        return type(e).__name__


def c15(a, b):
    try:
        return a < b, a == b
    except decimal.InvalidOperation:
        return "invalid"


def c16(text):
    d = Decimal(text)
    return str(d + 1), str(-d), str(abs(d)), bool(d), d == d, repr(d)


def c17(text, spec):
    return format(Decimal(text), spec)


def c18(a, b, op):
    a, b = Decimal(a), Decimal(b)
    try:
        if op == "+":
            return repr(a + b)
        if op == "-":
            return repr(a - b)
        if op == "*":
            return repr(a * b)
        if op == "/":
            return repr(a / b)
        if op == "<":
            return a < b, a >= b
        if op == "==":
            return a == b, a != b
        if op == "max":
            return repr(a.max(b)), repr(a.min(b)), repr(a.compare(b)), a.same_quantum(b)
        return repr(a.quantize(b))
    except decimal.InvalidOperation as e:
        return "invalid " + str(e)


def c19(text):
    d, out = Decimal(text), []
    for f in (int, float, round, bool, str, abs, lambda n: n.is_nan()):
        try:
            out.append(f(d))
        except (ValueError, OverflowError, ArithmeticError) as e:
            out.append(type(e).__name__ + str(e))
    return repr(out)


def c20(f):
    out = []
    for g in (lambda: Decimal(float(f)), lambda: Decimal(1).quantize(Decimal(1), "X"), lambda: Decimal(5).max("x")):
        try:
            out.append(repr(g()))
        except TypeError as e:
            out.append(str(e))
    return out


CASES = [
    ("c17", ['1234567.891', ',.2f']),
    ("c17", ['1234567.891', '+,.1f']),
    ("c17", ['-1234.5', '015,.2f']),
    ("c17", ['-1234.5', '014,.2f']),
    ("c17", ['1234.5', '012,']),
    ("c17", ['1234.5', '*^20.3e']),
    ("c17", ['0.00001234', 'g']),
    ("c17", ['0.00001234', '.2G']),
    ("c17", ['0.0000001234', '']),
    ("c17", ['0.0000001234', '>20']),
    ("c17", ['12.5', '.1%']),
    ("c17", ['0', '.2f']),
    ("c17", ['0E+4', 'f']),
    ("c17", ['0E-8', '.2e']),
    ("c17", ['-0.004', '.2f']),
    ("c17", ['99.995', '.2f']),
    ("c17", ['999.5', '.3g']),
    ("c17", ['999.5', '.3e']),
    ("c17", ['5', ' .0f']),
    ("c17", ['5', 'e']),
    ("c17", ['5E+3', 'g']),
    ("c17", ['1234', '_']),
    ("c17", ['NaN', '8.2f']),
    ("c17", ['-Infinity', '012.2f']),
    ("c17", ['Infinity', '%']),
    ("c17", ['12345.678', '.0f']),
    ("c17", ['12345.678', '.2g']),
    ("c18", ['Infinity', '1', '+']),
    ("c18", ['Infinity', 'Infinity', '-']),
    ("c18", ['Infinity', '-2', '*']),
    ("c18", ['0', 'Infinity', '*']),
    ("c18", ['Infinity', '-2', '/']),
    ("c18", ['NaN', '2', '+']),
    ("c18", ['sNaN', '2', '+']),
    ("c18", ['NaN', '2', '<']),
    ("c18", ['NaN', 'NaN', '==']),
    ("c18", ['sNaN', '1', '==']),
    ("c18", ['-Infinity', '1', '<']),
    ("c18", ['Infinity', 'Infinity', '==']),
    ("c18", ['NaN', '2', 'max']),
    ("c18", ['3', '2.0', 'max']),
    ("c18", ['Infinity', '2.0', 'max']),
    ("c18", ['Infinity', '1', 'q']),
    ("c18", ['Infinity', 'Infinity', 'q']),
    ("c18", ['NaN', '1', 'q']),
    ("c19", ['NaN']),
    ("c19", ['-Infinity']),
    ("c19", ['sNaN']),
    ("c19", ['2.5']),
    ("c20", ['nan']),
    ("c20", ['-inf']),
    ("c13", ['2']),
    ("c13", ['0.0001']),
    ("c13", ['123456789.123456789']),
    ("c13", ['1E+10']),
    ("c14", ['__1']),
    ("c14", ['infinit']),
    ("c14", ['1.2.3']),
    ("c14", ['']),
    ("c1", ['1.50']),
    ("c1", ['NaN']),
    ("c1", ['-Infinity']),
    ("c1", ['-0']),
    ("c2", ['1.255', '0.01']),
    ("c2", ['12', '0.001']),
    ("c3", ['1.255', '0.01', 'ROUND_UP']),
    ("c4", ['1.255', '0.01', 'ROUND_HALF_UP']),
    ("c5", ['-12.500']),
    ("c5", ['0.00']),
    ("c6", ['1.5', '-2']),
    ("c6", ['2.0', '2.00']),
    ("c7", ['7.5']),
    ("c7", ['-2.3']),
    ("c8", ['1.255', '0.01']),
    ("c9", ['1234.5']),
    ("c9", ['1E+3']),
    ("c10", [2]),
    ("c11", []),
    ("c12", []),
    ("c13", ['2.25']),
    ("c14", ['abc']),
    ("c14", [' 1_000.5 ']),
    ("c14", ['inf']),
    ("c14", ['sNaN']),
    ("c16", ['NaN']),
    ("c16", ['Infinity']),
    ("c16", ['-2.50']),
]
