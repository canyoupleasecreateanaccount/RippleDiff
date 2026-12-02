"""Module state: names rebound with `global`, module-level objects and sentinels."""

COUNTER = 0
CACHE = None
TOTAL = 1.5
MISSING = object()


class Sentinel:
    def __init__(self, name):
        self.name = name

    def __repr__(self):
        return f"<{self.name}>"


RAISE = Sentinel("RAISE")


def make_marker(name):
    class Marker:
        def __repr__(self):
            return name

    return Marker()


MIN = make_marker("MIN")
DEFAULT = Sentinel(name="DEFAULT")


def bump(k=1):
    global COUNTER
    COUNTER += k
    return COUNTER


def reset():
    global COUNTER, CACHE
    COUNTER = 0
    CACHE = None


def cached(n):
    global CACHE
    if CACHE is None:
        CACHE = n * 2
    return CACHE


def g1(n):
    reset()
    bump()
    bump(n)
    return [COUNTER, bump(), COUNTER]


def g2(n):
    reset()
    return [cached(n), cached(n + 100), CACHE]


def g3(n):
    global TOTAL
    TOTAL = TOTAL * n
    result = TOTAL
    TOTAL = 1.5
    return result


def lookup(d, key, default=MISSING):
    v = d.get(key, MISSING)
    if v is MISSING:
        if default is MISSING:
            raise KeyError(key)
        return default
    return v


def s1(n):
    return [lookup({"a": n}, "a"), lookup({}, "b", 0), lookup({}, "c", None), MISSING is MISSING]


def s2(n):
    return lookup({}, "x")


def pick(value, missing=RAISE):
    if value is None:
        if missing is RAISE:
            return "raise"
        return missing
    return value


def s3(n):
    return [pick(n), pick(None), pick(None, "fallback"), RAISE, repr(DEFAULT), RAISE is RAISE, RAISE == DEFAULT]


def low(value, floor=MIN):
    if floor is MIN:
        return value
    return max(value, floor)


def s4(n):
    return [low(n), low(n, 10), MIN is MIN, issubclass(bool, int), issubclass(KeyError, LookupError),
            issubclass(Sentinel, object), issubclass(int, (str, float)), issubclass(ValueError, Exception)]


CASES = [
    ("g1", [5]),
    ("g2", [3]),
    ("g3", [4]),
    ("s1", [7]),
    ("s2", [1]),
    ("s3", [2]),
    ("s4", [3]),
]
