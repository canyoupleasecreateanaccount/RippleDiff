"""isinstance() of builtin values against standard-library classes."""
import io
import os
import pathlib
import fractions
import collections
import numbers
from io import StringIO, TextIOBase
from fractions import Fraction

FILE_TYPES = (StringIO, TextIOBase)
NUMS = (Fraction, numbers.Integral)

VALUES = [None, True, 0, 2**70, 1.5, "s", b"b", [1], (1,), {"a": 1}, {1}, range(3)]


def s1(i):
    v = VALUES[i]
    return (
        isinstance(v, io.TextIOBase), isinstance(v, io.IOBase), isinstance(v, pathlib.Path),
        isinstance(v, pathlib.PurePath), isinstance(v, fractions.Fraction), isinstance(v, os.PathLike),
        isinstance(v, collections.UserDict), isinstance(v, (str, io.TextIOBase)), isinstance(v, (io.BytesIO, bytes)),
        isinstance(v, numbers.Number),
    )


def s2(i):
    v = VALUES[i]
    return (isinstance(v, FILE_TYPES), isinstance(v, NUMS), isinstance(v, (FILE_TYPES, str)), FILE_TYPES[0] is StringIO, NUMS[0] == Fraction)


CASES = [
    ('s1', [0]),
    ('s1', [1]),
    ('s1', [2]),
    ('s1', [3]),
    ('s1', [4]),
    ('s1', [5]),
    ('s1', [6]),
    ('s1', [7]),
    ('s1', [8]),
    ('s1', [9]),
    ('s1', [10]),
    ('s1', [11]),
    ('s2', [0]),
    ('s2', [1]),
    ('s2', [2]),
    ('s2', [3]),
    ('s2', [4]),
    ('s2', [5]),
    ('s2', [6]),
    ('s2', [7]),
    ('s2', [8]),
    ('s2', [9]),
    ('s2', [10]),
    ('s2', [11]),
]
