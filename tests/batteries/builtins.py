"""Builtins, str methods, %-formatting, numbers, comparisons and containers."""

def str_more(x):
    return [x.isupper(), x.istitle(), x.isnumeric(), x.isdecimal(), x.isidentifier(), x.isprintable(),
            x.count("a", 1), x.find("a", 2), x.rfind("a", 0, 5), x.index("b"), x.rindex("a"),
            x.split(",", 1), x.rsplit(" ", 1), x.splitlines(True), x.center(12), x.ljust(3), x.rjust(12, "-"),
            x.strip("a "), x.lstrip("a"), x.rstrip(" a"), x.title(), x.swapcase(), x.zfill(3), x.endswith(("x", "c ")),
            x[::-2], x[1:-1:2], x[-100:100], x * 0, "%" in x, x.upper().lower() == x.lower()]


def str_errors(x):
    return x.index("zzz")


def str_split_errors(x):
    return x.split("")


def pct(x):
    return ["%s|%r|%d|%i" % (x, x, x, x), "%5d|%-5d|%05d|%+d" % (x, x, x, x), "%x|%X|%o|%#x|%#o" % (x, x, x, x, x),
            "%f|%.2f|%8.3f|%-8.1f|%e|%.3e|%g|%G" % (x, x, x, x, x, x, x / 7, x * 1e10),
            "%c" % 65, "%%|%s" % ("p",), "%(a)s-%(b)d" % {"a": "A", "b": x}, "%s and %s" % ("one", [x, 2]),
            "%.3s|%10s|%-10s|" % ("abcdef", "r", "l"), "%5.1f%%" % (x / 3)]


def pct_errors(x):
    return "%d %d" % (x,)


def nums(x):
    return [x + True, x * 2.5, x / 4, x // -3, x % -3, -x // 3, -x % 3, 2 ** -1, (-2) ** 2, abs(x) ** 0.5, 7.5 // 2, -7.5 // 2,
            7.5 % -2, True + True, True * 3, 10 ** 20 * x, (10 ** 20 + x) // 7, (10 ** 20) % 97, -(10 ** 20) // 3,
            10 ** 20 + 0.5, 10 ** 20 == 10 ** 20, 10 ** 20 > x, abs(-(10 ** 20)), int(1e3), int(-2.5), int("  -42 "), int("1_000"),
            float("1e3"), float(" -2.5 "), float("inf") > 10 ** 30, round(2.675, 2), round(-1.5), round(1234.5678, -2),
            round(5, -1), round(15, -1), round(10 ** 20 + 5, -1), divmod(-7, 2), divmod(7.5, 2), max(1, 2.5, -3), min([3, 1, 2])]


def num_errors1(x):
    return x / 0


def num_errors2(x):
    return x % 0


def num_errors3(x):
    return int("abc")


def num_errors4(x):
    return float("abc")


def cmps(x):
    return [[1, 2] < [1, 3], (1, 2) <= (1, 2), [1, [2, 3]] == [1, [2, 3]], {"a": 1} == {"a": 1.0}, (1, "a") < (1, "b"),
            [] < [0], "abc" < "abd", "B" < "a", 1 == 1.0 == True, None is None, x is not None, [x] != [x + 1],
            1 < 2 < 3 > 2, (1, 2) == [1, 2], {1: "a"} != {1: "b"}, 2 in {1: 0, 2: 0}, "bc" in "abcd", [1] in [[1], [2]],
            sorted([(2, "b"), (1, "z"), (2, "a")]), max(["aa", "b"]), min((3, 1), (2, 9))]


def cmp_errors(x):
    return x < "a"


def cmp_errors2(x):
    return [1] < [None]


def containers(x):
    a = [1, 2, 3, 4, 5]
    t = (1, 2, 3)
    d = {"a": 1}
    d.update(b=2)
    return [a[::2], a[-2:], a[:-10], a[1:4:2], a[::-1][1:3], t[1:], t * 2, t + (4,), [0] * 3, len(d), list(d.items()),
            bool([]), bool([0]), bool({}), bool(""), bool(0.0), bool(None), not a, a.index(3), a.count(9), list(reversed(t)),
            sum([0.1] * 10), sum([1, 2], 10), any([]), all([]), list(range(10, 0, -3)), range(5)[2], len(range(1, 10, 2)),
            list(zip([1, 2, 3], "ab")), list(enumerate("ab", 1)), dict(zip("ab", [1, 2])), dict([("k", 1)]), [*a[:2], *t]]


def container_errors(x):
    return [1, 2][5]


def container_errors2(x):
    return {"a": 1}["b"]


def container_errors3(x):
    return (1, 2).index(9)


CASES = [
    ('str_more', ["abc a, Cab "]),
    ('str_more', ["Title Case"]),
    ('str_errors', ["abc"]),
    ('str_split_errors', ["a b"]),
    ('pct', [7]),
    ('pct', [-12]),
    ('pct_errors', [1]),
    ('nums', [7]),
    ('nums', [-4]),
    ('num_errors1', [1]),
    ('num_errors2', [1]),
    ('num_errors3', [1]),
    ('num_errors4', [1]),
    ('cmps', [3]),
    ('cmp_errors', [1]),
    ('cmp_errors2', [1]),
    ('containers', [0]),
    ('container_errors', [0]),
    ('container_errors2', [0]),
    ('container_errors3', [0]),
]
