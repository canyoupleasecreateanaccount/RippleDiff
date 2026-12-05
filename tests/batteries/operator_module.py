"""The operator module: functions, getters and functions as values."""
import operator
from operator import attrgetter, itemgetter


class P:
    def __init__(self, x, y):
        self.x = x
        self.y = y

    def __add__(self, o):
        return P(self.x + o.x, self.y + o.y)

    def __neg__(self):
        return P(-self.x, -self.y)

    def __eq__(self, o):
        return isinstance(o, P) and (self.x, self.y) == (o.x, o.y)

    def __repr__(self):
        return f"P({self.x}, {self.y})"


def o1(n):
    return [operator.add(n, 2), operator.sub(n, 2), operator.mul(n, 3), operator.truediv(n, 4), operator.floordiv(n, 4),
            operator.mod(n, 4), operator.pow(n, 2), operator.neg(n), operator.pos(-n), operator.abs(-n), operator.not_(n),
            operator.truth(0), operator.index(True), operator.invert(n), operator.eq(n, n), operator.ne(n, 1), operator.lt(1, n),
            operator.le(n, n), operator.gt(n, 1), operator.ge(1, n), operator.contains([1, n], n), operator.getitem("abc", 1),
            operator.concat([1], [n]), operator.is_(None, None), operator.is_not(1, None), operator.and_(n, 3), operator.or_(n, 8),
            operator.xor(n, 1), operator.lshift(n, 2), operator.rshift(n, 1)]


def o2(n):
    rows = [(3, "c", n), (1, "a", 9), (2, "b", 0)]
    pts = [P(2, 1), P(1, 5)]
    return [sorted(rows, key=itemgetter(0)), sorted(rows, key=itemgetter(2, 1)), itemgetter(1)("xyz"), itemgetter("k")({"k": n}),
            sorted(pts, key=attrgetter("y")), attrgetter("x", "y")(pts[0]), list(map(operator.neg, [1, -2, n])),
            sorted(rows, key=operator.itemgetter(1), reverse=True)]


def o3(n):
    return [operator.add(P(1, 2), P(3, n)), operator.neg(P(1, n)), operator.eq(P(1, 1), P(1, 1))]


def o4(n):
    return operator.truediv(n, 0)


def o5(n):
    return itemgetter(5)([1, 2])


CASES = [
    ("o1", [6]),
    ("o2", [4]),
    ("o3", [2]),
    ("o4", [1]),
    ("o5", [1]),
]
