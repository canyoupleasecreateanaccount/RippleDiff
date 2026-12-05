"""Abstract classes (abc.ABC, ABCMeta, collections.abc bases) cannot be
instantiated while abstract methods are left; @property with @abstractmethod;
a class attribute hides a base class property; __class__ of objects."""

import collections.abc
from abc import ABC, ABCMeta, abstractmethod
from collections.abc import Mapping, Sized


class Base(ABC):
    @property
    @abstractmethod
    def user_dir(self):
        """Doc."""

    @abstractmethod
    def run(self):
        pass

    def both(self):
        return [self.user_dir, self.run()]

    def gen(self):
        yield self.user_dir
        yield 2


class Half(Base):
    def run(self):
        return 1


class Full(Half):
    @property
    def user_dir(self):
        return "/u"


class Assigned(Half):
    user_dir = "/a"


class Meta(metaclass=ABCMeta):
    @abstractmethod
    def go(self):
        pass


class Plain:
    @abstractmethod
    def go(self):
        pass


def make_base():
    Base()


def make_half():
    Half()


def make_full():
    f = Full()
    return f.both(), list(f.gen())


def make_assigned():
    return Assigned().both()


def make_meta():
    Meta()


def make_plain():
    return Plain().go()


class GoodMap(Mapping):
    def __init__(self, d):
        self._d = d

    def __getitem__(self, k):
        return self._d[k]

    def __iter__(self):
        return iter(self._d)

    def __len__(self):
        return len(self._d)


class BadMap(Mapping):
    def __getitem__(self, k):
        return 1


class Sz(collections.abc.Sized):
    pass


class SpecLike(Mapping):
    def __getitem__(self, k):
        return 1

    def __iter__(self):
        return iter([])

    def __len__(self):
        return 0

    @classmethod
    @abstractmethod
    def make(cls):
        pass


def make_goodmap():
    return GoodMap({"a": 1})["a"]


def make_badmap():
    BadMap()


def make_sz():
    Sz()


def make_speclike():
    SpecLike()


class Grammar:
    def __init__(self):
        self.a = 1

    def name(self):
        return self.__class__.__name__

    def same(self, other):
        return self.__class__ is other.__class__, type(self) is self.__class__


class Sub(Grammar):
    pass


def d_name():
    return Grammar().name(), Sub().name()


def d_same():
    return Grammar().same(Sub()), Sub().same(Sub())


def d_has():
    g = Grammar()
    return hasattr(g, "a"), hasattr(g, "b"), hasattr(g, "__class__")


def d_missing():
    return Grammar().nope


class DirsABC(ABC):
    def __init__(self, name):
        self.name = name

    @property
    @abstractmethod
    def cache_dir(self):
        """Doc."""

    @property
    @abstractmethod
    def log_dir(self):
        """Doc."""

    def both(self):
        return self.cache_dir + "|" + self.log_dir


class Mixin(DirsABC):
    @property
    def log_dir(self):
        return "/log/" + self.name


class Defaults(DirsABC):
    @property
    def cache_dir(self):
        return "/cache/" + self.name

    @property
    def log_dir(self):
        return "/default-log"


class Unixish(Mixin, Defaults):
    pass


def mro_dirs(name):
    u = Unixish(name)
    return u.both(), u.log_dir


def mro_abstract(name):
    try:
        Mixin(name)
    except TypeError as e:
        return type(e).__name__
    return "built"


CASES = [
    ("make_goodmap", []),
    ("make_badmap", []),
    ("make_sz", []),
    ("make_speclike", []),
    ("make_base", []),
    ("make_half", []),
    ("make_full", []),
    ("make_assigned", []),
    ("make_meta", []),
    ("make_plain", []),
("d_name", []),
    ("d_same", []),
    ("d_has", []),
    ("d_missing", []),
    ("mro_dirs", ["app"]),
    ("mro_abstract", ["app"]),
]
