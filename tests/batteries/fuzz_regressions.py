"""Cases found by differential fuzzing (scripts/fuzz): unbound locals and
undefined names, live list iteration, dicts and sets changed while
iterated, big-int slice bounds, Unicode whitespace."""


def unbound_branch(c):
    if c:
        v1 = 1
    else:
        for v4 in "ab":
            v5 = v1 + 1
    return 3


def unbound_after_try():
    try:
        x = 1 // 0
    except ZeroDivisionError:
        pass
    return x


def undefined_unused():
    for x in [1]:
        y = undefined_name_xyz * 2
    return 1


def comprehension_var_not_local(xs):
    n = len(xs)
    return [n for n in xs if n > 1], n


def walrus_in_comprehension(xs):
    ys = [y for x in xs if (y := x * 2) > 2]
    return ys, y


def except_name_unbound():
    try:
        raise ValueError("x")
    except ValueError as e:
        pass
    return e


def pop_while_iterating(xs):
    for x in xs:
        xs.pop()
    return xs


def append_while_iterating(xs):
    out = []
    for x in xs:
        if len(xs) < 6:
            xs.append(x * 2)
        out.append(x)
    return out


def remove_while_iterating(xs):
    seen = []
    for x in xs:
        seen.append(x)
        if x % 2 == 0:
            xs.remove(x)
    return seen, xs


def dict_grows_while_iterating(d):
    for k in d:
        d["z"] = 1
    return d


def dict_values_set_while_iterating(d):
    for k in d:
        d[k] = 5
    return d


def dict_pop_then_break(d):
    for k in d:
        d.pop(k)
        break
    return d


def set_grows_while_iterating(s):
    t = set(s)
    for x in t:
        t.add(99)
    return 1


def bigint_slice(n):
    big = n ** 30
    return "abcdef"[1:big], [1, 2, 3][-big:2], "abc"[big:], "hello".find("l", 0, big)


def unicode_strip(s):
    t = " " + s + " \x1c"
    return t.strip(), t.lstrip(), t.rstrip(), t.split(), ("　a b c ").split(None, 1), "ÄÖ ".rstrip()


def name_error_caught():
    try:
        return undefined_name_q
    except NameError:
        return "caught"


def unbound_caught(c):
    try:
        if c:
            v = 1
        return v
    except NameError as e:
        return type(e).__name__


def connection_error_is_os_error():
    try:
        raise ConnectionResetError("x")
    except OSError as e:
        return [type(e).__name__, isinstance(e, ConnectionError)]


def non_ascii_numbers(s):
    out = []
    for f in (int, float):
        try:
            out.append(f(s))
        except ValueError as e:
            out.append(str(e))
    return out


def unicode_lines(s):
    t = s + "\u2028b\x85c\u2029d\r\ne"
    return t.splitlines(), t.splitlines(True)


CASES = [
    ("unbound_branch", [False]),
    ("unbound_branch", [True]),
    ("unbound_after_try", []),
    ("undefined_unused", []),
    ("comprehension_var_not_local", [[1, 2, 3]]),
    ("walrus_in_comprehension", [[1, 2, 3]]),
    ("except_name_unbound", []),
    ("pop_while_iterating", [[1, 2, 3, 4]]),
    ("pop_while_iterating", [[1, 2, 3, 4, 5]]),
    ("append_while_iterating", [[1, 2]]),
    ("remove_while_iterating", [[1, 2, 4, 5, 6]]),
    ("dict_grows_while_iterating", [{"a": 1}]),
    ("dict_grows_while_iterating", [{}]),
    ("dict_values_set_while_iterating", [{"a": 1, "b": 2}]),
    ("dict_pop_then_break", [{"a": 1}]),
    ("set_grows_while_iterating", [[1]]),
    ("bigint_slice", [10]),
    ("unicode_strip", ["x"]),
    ("name_error_caught", []),
    ("unbound_caught", [False]),
    ("unbound_caught", [True]),
    ("connection_error_is_os_error", []),
    ("non_ascii_numbers", ["\u00a012\u2003"]),
    ("non_ascii_numbers", ["ÄÖ"]),
    ("non_ascii_numbers", [" 1.5\u3000"]),
    ("non_ascii_numbers", ["x\u00a0y"]),
    ("unicode_lines", ["a"]),
]
