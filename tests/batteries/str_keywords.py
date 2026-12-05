"""Keyword arguments of str methods."""


def split_named(s):
    return s.split(sep=",", maxsplit=1)


def split_mixed(s):
    return s.split(",", maxsplit=0)


def rsplit_maxsplit(s):
    return s.rsplit(maxsplit=1)


def splitlines_keep(s):
    return s.splitlines(keepends=True)


def expandtabs_size(s):
    return s.expandtabs(tabsize=4)


def format_named(s):
    return "{a}-{b}".format(a=s, b=2)


def split_unknown_keyword(s):
    return s.split(foo=1)


def split_twice(s):
    return s.split(",", sep=",")


def startswith_named(s):
    return s.startswith(prefix="a")


def strip_named(s):
    try:
        return s.strip(chars="a")
    except TypeError:
        return "type error"


CASES = [
    ("split_named", ["a,b,c"]),
    ("split_mixed", ["a,b"]),
    ("rsplit_maxsplit", ["a b  c"]),
    ("splitlines_keep", ["a\nb\r\n"]),
    ("expandtabs_size", ["a\tb"]),
    ("format_named", ["x"]),
    ("split_unknown_keyword", ["a"]),
    ("split_twice", ["a,b"]),
    ("startswith_named", ["abc"]),
    ("strip_named", ["abc"]),
]
