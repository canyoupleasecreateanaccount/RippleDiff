"""`os.path.commonprefix` of names: what they share from the start."""

import os
import os.path as osp
import posixpath
from os.path import commonprefix


def shared(names):
    return os.path.commonprefix(names)


def of_tuple(names):
    return commonprefix(tuple(names))


def alias(names):
    return osp.commonprefix(names)


def posix(names):
    return posixpath.commonprefix(names)


def held(names):
    find = os.path.commonprefix
    return find(names)


def rest(names):
    start = len(commonprefix(names))
    return [n[start:] for n in names]


def parts(names):
    return commonprefix([n.split("/") for n in names])


def failing(names):
    try:
        return commonprefix(names)
    except (TypeError, AttributeError) as e:
        return type(e).__name__


def names_kept(names):
    commonprefix(names)
    return names


CASES = [
    ("shared", [[]]),
    ("shared", [["abc"]]),
    ("shared", [["abc", "abd"]]),
    ("shared", [["abc", "abd", "xy"]]),
    ("shared", [["abc", "ab", "abcd"]]),
    ("shared", [["", "ab"]]),
    ("shared", [["ab", "ab"]]),
    ("shared", [["\u00e9a", "\u00e9b"]]),
    ("of_tuple", [["/usr/lib", "/usr/local"]]),
    ("alias", [["b1", "a1"]]),
    ("alias", [["b1", "b12", "b1"]]),
    ("posix", [["x/y", "x/z"]]),
    ("held", [["one.py", "one.txt"]]),
    ("rest", [["img_01", "img_02", "img_10"]]),
    ("parts", [["a/b/c", "a/b/d"]]),
    ("parts", [["a/b", "c/b"]]),
    ("failing", [["a", 1]]),
    ("failing", [[1, 2]]),
    ("failing", [[]]),
    ("failing", [""]),
    ("failing", ["abc"]),
    ("names_kept", [["zz", "za", "zb"]]),
]
