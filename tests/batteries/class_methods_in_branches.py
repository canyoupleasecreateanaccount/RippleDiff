"""Class and static methods, properties and plain methods defined by an `if` or a loop of the class body."""

import enum

FLAG = True


class A:
    if FLAG:

        @classmethod
        def build(cls, x):
            return cls.__name__, x

        @staticmethod
        def make(x):
            return [x]

        @property
        def size(self):
            return 5

        def plain(self, x):
            return type(self).__name__, x

    for _ in range(1):

        @classmethod
        def loop(cls):
            return cls.__name__


class B(A):
    @classmethod
    def build(cls, x):
        return super().build(x + 1), "B"

    @classmethod
    def ask(cls, x):
        return super().make(x), super().loop(), super().plain(cls(), x)

    def own(self, x):
        return super().build(x), super().plain(x), super().size, super().loop()


class Color(enum.Enum):
    RED = 1

    if FLAG:

        @classmethod
        def first(cls):
            return cls.RED

        @staticmethod
        def twice(x):
            return x * 2

        def label(self):
            return self.name


def a1(x):
    return (
        A.build(x),
        A.make(x),
        A.loop(),
        A().build(x),
        A().make(x),
        A().size,
        A().plain(x),
    )


def a2(x):
    f, g, h = A.build, A.make, A.loop
    return f(x), g(x), h(), A.plain(A(), x)


def b1(x):
    return B.build(x), B().build(x)


def b2(x):
    return B.ask(x)


def b3(x):
    return B().own(x)


def b4(x):
    return B.loop(), getattr(B, "loop")(), [m(x) for m in (B.build, B.make)]


CASES = [
    ("a1", [1]),
    ("a2", [1]),
    ("b1", [1]),
    ("b2", [1]),
    ("b3", [1]),
    ("b4", [1]),
]
