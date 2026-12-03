"""Module constants, class constants, Enum definitions and Decimal arithmetic."""
import datetime
from decimal import Decimal
from enum import Enum, IntEnum, auto

BASE = 10
SCALE = BASE * 2 + 1
NEG = -BASE
RATIO = BASE / 4
POWER = 2 ** BASE
MASK = 0xFF & ~0x0F
SHIFT = 1 << 4
NAME = "app"
GREETING = NAME + "-" + str(BASE) if False else NAME + "-v2"
REPEAT = "ab" * 3
CHOICES = ("a", "b", "c")
DOUBLE = CHOICES + ("d",)
NUMS = [1, 2, 3]
LOOKUP = {"one": 1, "two": 2}
NESTED = {"k": [1, (2, 3)], "n": None}
COUNT = len(CHOICES)
ORDERED = sorted((3, 1, 2))
AS_TUPLE = tuple(NUMS)
AS_LIST = list("xyz")
PRICE = Decimal("19.99")
TAX = Decimal("0.2")
TOTAL = PRICE * (1 + TAX)
START = datetime.date(2024, 1, 1)
STAMP = datetime.datetime(2024, 1, 1, 12, 30)
FLAG = not False
EITHER = BASE > 5 and NAME == "app"
COND = "big" if BASE > 5 else "small"
BIG = 2 ** 80
FLOATY = 1e-3 * 3
NEGF = -0.0
COMPLEX_KEY = {(1, 2): "pair", 3: "three"}


class Color(Enum):
    RED = "r"
    GREEN = "g"
    BLUE = "b"
    CRIMSON = "r"


class Level(IntEnum):
    LOW = 1
    MID = auto()
    HIGH = auto()


class Planet(Enum):
    MERCURY = (3.3e23, 2.44e6)
    EARTH = (5.97e24, 6.37e6)


DEFAULT_COLOR = Color.GREEN
ALIAS_COLOR = Color.CRIMSON
COLOR_NAMES = {"red": Color.RED, "blue": Color.BLUE}
LEVELS = (Level.LOW, Level.HIGH)
TOP = Level.HIGH + 1
WARM = {Color.RED, Color.CRIMSON}


def enum_default(name):
    return COLOR_NAMES.get(name, DEFAULT_COLOR)


def enum_identity(name):
    c = COLOR_NAMES.get(name)
    return c is Color.RED, ALIAS_COLOR is Color.RED, c in WARM


def enum_levels(n):
    return [lv for lv in LEVELS if lv >= n], TOP, repr(DEFAULT_COLOR)


class Config:
    RATE = 0.25
    LIMIT = BASE * 3
    TAGS = ("x", "y")
    LABEL = NAME.upper() if False else "CFG"

    def rate_for(self, n):
        return n * self.RATE + Config.LIMIT


def constants(x):
    return [BASE, SCALE, NEG, RATIO, POWER, MASK, SHIFT, GREETING, REPEAT, DOUBLE, NUMS, LOOKUP, NESTED, COUNT,
            ORDERED, AS_TUPLE, AS_LIST, TOTAL, START, STAMP, FLAG, EITHER, COND, BIG, FLOATY, NEGF, COMPLEX_KEY[(1, 2)],
            Config.RATE, Config.LIMIT, Config.TAGS, Config().rate_for(x)]


def enums(x):
    return [Color.CRIMSON is Color.RED, Color("g"), Color.BLUE.name, [c.name for c in Color], len(Color), Level.MID,
            Level.HIGH + 1, Level(3), Level.LOW < Level.HIGH, sorted([Level.HIGH, Level.LOW]), Planet.EARTH.value[0],
            Color.RED == "r", Level.LOW == 1, str(Level.MID), repr(Color.GREEN), Color["BLUE"], Color.RED != Color.BLUE,
            Level.MID.value * x, {Color.RED: 1}[Color.CRIMSON], Color.RED in (Color.RED, Color.BLUE)]


def enum_error(x):
    return Level(x * 100)


def decimals(x):
    a = Decimal(x)
    return [a / 3, Decimal(1) / Decimal(7), Decimal("10") / Decimal("4"), Decimal("-7") // 2, Decimal("-7") % 2,
            divmod(Decimal("7.5"), Decimal("2")), divmod(Decimal("-7"), 3), Decimal("1e5"), Decimal("1.0e-3"), Decimal("-0.00"),
            Decimal("123.4500").normalize(), Decimal("1E+3").normalize(), Decimal(0.5), Decimal(0.1), Decimal(-3),
            Decimal("2") ** 10, Decimal("1.5") ** 2, Decimal("9.99").quantize(Decimal("0.1")), Decimal("2.5").quantize(Decimal("1")),
            a.quantize(Decimal("0.001")), Decimal("1") == 1, Decimal("0.5") < 1, Decimal("1.5") > 1.4, max(Decimal("1"), 2),
            Decimal("3") * 2, 2 * Decimal("3"), Decimal("3") - 1, 1 - Decimal("3"), +Decimal("-2"), Decimal("12.5").to_integral_value() if False else int(Decimal("12.5")),
            Decimal("1.23456789012345678901234567890"), Decimal("1") / Decimal("3") * 3, str(Decimal("0E-7")), Decimal("100").is_zero()]


def decimal_div_zero(x):
    return Decimal(x) / Decimal(0)


def decimal_mod_zero(x):
    return Decimal(x) % 0


def decimal_bad(x):
    return Decimal("abc")


CASES = [
    ("enum_default", ["red"]),
    ("enum_default", ["x"]),
    ("enum_identity", ["red"]),
    ("enum_identity", ["blue"]),
    ("enum_levels", [2]),
    ("constants", [4]),
    ("enums", [2]),
    ("enum_error", [1]),
    ("decimals", ["2.5"]),
    ("decimals", ["-1.125"]),
    ("decimal_div_zero", ["1"]),
    ("decimal_mod_zero", ["1"]),
    ("decimal_bad", ["1"]),
]
