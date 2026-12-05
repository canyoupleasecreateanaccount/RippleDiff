"""Case operations and predicates of non-ASCII strs (CPython's Unicode data)."""

SAMPLES = [
    "straße", "ǅungla ǆ Ǆ", "ﬁne ﬂow", "İstanbul ı", "Ꭰꭰ Cherokee", "ﬓ արմ", "ǈǉǊ", "ΐ ά ᾳ ᾼ ῼ",
    "Ünïcödé ÀÉÎÕÜ", "ǰ ẞ", "ⓐⓑ ⒶⒷ", "ŉ ǅ", "მარტი Ⴀ", "ꞵ Ꞵ", "123 ä", "Ⅻ ⅻ", "ᾈ ᾀ", "",
]


def case_ops(i):
    s = SAMPLES[i]
    return [s.lower(), s.upper(), s.swapcase(), s.title(), s.capitalize(), s.islower(), s.isupper(),
            s.istitle(), s.isspace(), s.strip(), s.split()]


def mixed(s):
    t = s + " ÄöÜ ǅ"
    return [t.title(), t.swapcase(), t.upper().lower() == t.lower(), " ".isspace(), "a b".split()]


CASES = [
    ("case_ops", [0]),
    ("case_ops", [1]),
    ("case_ops", [2]),
    ("case_ops", [3]),
    ("case_ops", [4]),
    ("case_ops", [5]),
    ("case_ops", [6]),
    ("case_ops", [7]),
    ("case_ops", [8]),
    ("case_ops", [9]),
    ("case_ops", [10]),
    ("case_ops", [11]),
    ("case_ops", [12]),
    ("case_ops", [13]),
    ("case_ops", [14]),
    ("case_ops", [15]),
    ("case_ops", [16]),
    ("case_ops", [17]),
    ("mixed", ["x"]),
    ("mixed", ["Hello wORLD"]),
]
