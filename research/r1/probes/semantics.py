"""Trusted synthetic probes for simulator semantics (R1). Each function is an
entry point; `side` and `rate` are boundary calls that the engines stub."""


def side():
    raise NotImplementedError("boundary: stubbed")


def rate():
    raise NotImplementedError("boundary: stubbed")


def short_circuit_and(a):
    return a and side()


def short_circuit_or(a):
    return a or side()


def or_returns_operand(a, b):
    return a or b


def chained(x):
    return 1 < x < 3


def true_division(a, b):
    return a / b


def floor_and_mod(a, b):
    return (a // b) * 10 + a % b


def zero_division(a):
    return 1 / a


def bool_arithmetic(a):
    return True + a


def float_sum(a):
    return a + 0.2


def big_int(a):
    return a * a


def recursion(n):
    return recursion(n + 1)


def loop_sum(n):
    total = 0
    while n > 0:
        total = total + n
        n = n - 1
    return total


def infinite_loop(a):
    while True:
        a = a + 1


def defaults(a, b=3):
    return a * b


def none_ordering(a):
    return a < 1


def min_tie(a):
    return min(a, 1.0)


def conditional_expression(a):
    return a if a > 0 else -a


def lazy_branch(a):
    return 1 if a else undefined_name


def string_value(a):
    return "x"


def elif_chain(x):
    if x < 0:
        kind = -1
    elif x == 0:
        kind = 0
    else:
        kind = 1
    return kind * rate()


def busy_loop(a):
    while True:
        pass
