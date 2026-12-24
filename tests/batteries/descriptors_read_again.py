"""Descriptors read twice, on the class, on a subclass and through `super()`."""


class Named:
    def __set_name__(self, owner, name):
        self.name = name

    def __get__(self, obj, owner=None):
        return (self.name, obj is None, owner.__name__)


class A:
    one = Named()

    def run(self):
        return "a"


class B(A):
    def read(self):
        return super().one, super().one

    @classmethod
    def ask(cls):
        return super().one, super().two


A.two = property(lambda self: "two")


def a1(x):
    return A.one, A.one, B.one, B.one, A().one, B().one


def a2(x):
    return B().read()


def a3(x):
    A.three = classmethod(lambda cls, y: (cls.__name__, y))
    return A.three(x), A.three(x), B.three(x), B().three(x)


def a4(x):
    p, q = A.one, A.one
    return p, q


def a5(x):
    one = B.ask()
    return one[0], type(one[1]).__name__


CASES = [
    ("a1", [1]),
    ("a2", [1]),
    ("a3", [1]),
    ("a4", [1]),
    ("a5", [1]),
]
