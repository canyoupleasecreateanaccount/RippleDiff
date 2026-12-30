"""What operators and builtins do with a class whose metaclass has special
methods."""

import abc
import enum


class Listed(type):
    def __iter__(cls):
        for name in cls.NAMES:
            yield name.upper()

    def __len__(cls):
        return len(cls.NAMES)

    def __contains__(cls, name):
        return name in cls.NAMES

    def __getitem__(cls, key):
        if isinstance(key, slice):
            return cls.NAMES[key]
        return cls.NAMES[key % len(cls.NAMES)]

    def __repr__(cls):
        return "<listed " + cls.__name__ + ">"


class Port(metaclass=Listed):
    NAMES = ["ssh", "http", "dns"]

    def __init__(self, n):
        self.n = n

    def __repr__(self):
        return "port " + str(self.n)


class Bare(Port):
    NAMES = []


class Shown(abc.ABCMeta):
    def __str__(cls):
        return "shown " + cls.__name__

    def __reversed__(cls):
        return iter([3, 2, 1])


class Base(metaclass=Shown):
    size = 2


class Counted(type):
    def __getitem__(cls, i):
        if i > 2:
            raise IndexError(i)
        return i * 10


class Row(metaclass=Counted):
    def __class_getitem__(cls, item):
        return "never"


def listed(n):
    return list(Port), len(Port), [x for x in Port][n], sorted(Port), tuple(Bare)


def held(name):
    return name in Port, name not in Port, name in Bare, name in Port(1).NAMES


def items(i):
    return Port[i], Port[1:], Port[-1]


def texts(n):
    return repr(Port), str(Port), f"{Port}", f"{Port!r}", str([Port, n]), repr(Port(n)), "%s" % Port


def true(n):
    return bool(Port), bool(Bare), (Bare or n), (Port and n), not Bare


def shown(n):
    return str(Base), f"{Base}", list(reversed(Base)), Base().size + n


def counted(i):
    return Row[i], list(Row), 20 in Row, 25 in Row


def unpacked(n):
    first, *rest = Port
    return first, rest, dict.fromkeys(Port, n), "-".join(Port), list(enumerate(Port, n)), list(zip(Port, range(n)))


def iterated(n):
    it = iter(Port)
    return next(it), list(it), max(Port), any(x == "SSH" for x in Port)


def plain(n):
    try:
        return len(Row)
    except TypeError as e:
        return str(e)


def not_there(n):
    try:
        return list(Base)
    except TypeError as e:
        return str(e)


class Color(enum.Enum):
    RED = 1


class Bits(enum.Flag):
    A = 1


class Shape(abc.ABC):
    @abc.abstractmethod
    def area(self): ...


def in_containers(n):
    return str([Color, n]), f"{(Bits, Color)}", str({Color: Bits}), str([Shape]), f"{Shape}", "{}".format(Color)


def refused(n):
    said = []
    for use in (len, list, iter, sorted):
        for c in (Shape, int, Color):
            try:
                said.append(str(use(c)) if use is len else "taken")
            except TypeError as e:
                said.append(str(e))
    return said


CASES = [
    ("in_containers", [1]),
    ("refused", [0]),
    ("listed", [0]),
    ("listed", [2]),
    ("listed", [5]),
    ("held", ["ssh"]),
    ("held", ["SSH"]),
    ("items", [0]),
    ("items", [4]),
    ("texts", [1]),
    ("true", [7]),
    ("shown", [1]),
    ("counted", [1]),
    ("counted", [3]),
    ("unpacked", [2]),
    ("iterated", [0]),
    ("plain", [0]),
    ("not_there", [0]),
]
