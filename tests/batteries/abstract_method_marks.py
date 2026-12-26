"""`__abstractmethods__` and marks on methods of abstract classes."""

import abc


def mark(f):
    setattr(f, "_others", [1])
    return f


class M(abc.ABCMeta):
    def __call__(cls, *a):
        return super().__call__(*a)


class A(abc.ABC):
    n: int = 1
    @abc.abstractmethod
    def f(self): ...
    @mark
    def g(self): ...
    @property
    def p(self): ...
    @property
    @abc.abstractmethod
    def q(self): ...
    @classmethod
    def c(cls): ...
    @staticmethod
    def s(): ...
    @mark
    def h(self): return 1
    __hash__ = None


class B(metaclass=M):
    @abc.abstractmethod
    def f(self): ...


class K:
    pass


def c1():
    return sorted(A.__abstractmethods__ | {"z"}), B.__abstractmethods__


def c2():
    B.__abstractmethods__ |= {"z"}
    r = sorted(B.__abstractmethods__)
    B.__abstractmethods__ = frozenset({"f"})
    return r


def c3():
    return [hasattr(getattr(A, n), "_others") for n in ("f", "g", "h")]


def c4():
    return [hasattr(getattr(A, n), "_others") for n in ("p", "q", "c", "s", "n", "__hash__", "__doc__", "__module__")]


def c5():
    return [getattr(getattr(A, n), "__isabstractmethod__", False) for n in ("f", "g", "p", "q", "c", "s", "n", "__hash__")]


def c6():
    return [hasattr(getattr(A, n), "_others") for n in ("__qualname__", "__firstlineno__", "__annotations__", "__static_attributes__")]


def c7():
    return hasattr(K, "__abstractmethods__"), getattr(K, "__abstractmethods__", 5), hasattr(A, "__abstractmethods__")


def c8():
    try:
        K.__abstractmethods__
    except AttributeError as e:
        return str(e)


def c9():
    return [getattr(getattr(A, n), "__isabstractmethod__", False) for n in ("__qualname__", "__firstlineno__", "__annotations__", "__static_attributes__")]


CASES = [
    ("c1", []),
    ("c2", []),
    ("c3", []),
    ("c4", []),
    ("c5", []),
    ("c6", []),
    ("c7", []),
    ("c8", []),
    ("c9", []),
]
