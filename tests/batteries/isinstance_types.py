"""isinstance with enum.Enum, re.Pattern and re.Match."""
import enum
import re
from enum import Enum


class Color(Enum):
    RED = 1


def e1(x):
    vals = [Color.RED, 1, "a", None, re.compile("a"), re.match("a", "a")]
    return [(isinstance(v, enum.Enum), isinstance(v, Enum), isinstance(v, (int, Enum)), isinstance(v, re.Pattern), isinstance(v, re.Match)) for v in vals]


CASES = [("e1", [1])]
