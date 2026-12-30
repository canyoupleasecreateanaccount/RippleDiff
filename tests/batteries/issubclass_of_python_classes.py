"""`issubclass` of classes of Python against classes of the module."""

import abc
import enum
import io
import json
import pathlib


class Config:
    pass


class Strict(Config):
    pass


class Shape(abc.ABC):
    @abc.abstractmethod
    def area(self):
        ...


class Sized(abc.ABC):
    pass


Sized.register(list)
Sized.register(io.StringIO)


class Color(enum.Enum):
    RED = 1


class Text(str):
    pass


KNOWN = {
    "none": type(None),
    "object": object,
    "int": int,
    "bool": bool,
    "bytes": bytearray,
    "range": range,
    "list": list,
    "io": io.IOBase,
    "text": io.StringIO,
    "path": pathlib.Path,
    "decoder": json.JSONDecoder,
    "error": ValueError,
    "own": Strict,
    "str": str,
    "type": type,
}
OWN = {"config": Config, "shape": Shape, "sized": Sized, "color": Color, "string": Text}


def check(name, of):
    return issubclass(KNOWN[name], OWN[of])


def check_any(name):
    return issubclass(KNOWN[name], (Config, Color, int))


def closest(name):
    kinds = [k for k, c in OWN.items() if issubclass(KNOWN[name], c)]
    return kinds or "none of them"


CASES = [
    ("check", ["none", "config"]),
    ("check", ["object", "config"]),
    ("check", ["object", "shape"]),
    ("check", ["int", "color"]),
    ("check", ["list", "sized"]),
    ("check", ["text", "sized"]),
    ("check", ["io", "sized"]),
    ("check", ["str", "string"]),
    ("check", ["own", "config"]),
    ("check_any", ["none"]),
    ("check_any", ["bool"]),
    ("check_any", ["type"]),
    ("closest", ["none"]),
    ("closest", ["object"]),
    ("closest", ["bytes"]),
    ("closest", ["range"]),
    ("closest", ["list"]),
    ("closest", ["io"]),
    ("closest", ["path"]),
    ("closest", ["decoder"]),
    ("closest", ["error"]),
    ("closest", ["own"]),
]
