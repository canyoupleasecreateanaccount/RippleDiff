"""Lambdas given to module names."""

K = lambda: 5
L = lambda x: x + 1
M = lambda: [1, 2]


class C:
    pass


N = lambda: C()


def a1():
    return K()


def a2():
    return L(2)


def a3():
    return M()


def a4():
    return type(N()).__name__


def a5():
    return K() + K(), K.__name__


CASES = [
    ("a1", []),
    ("a2", []),
    ("a3", []),
    ("a4", []),
    ("a5", []),
]
