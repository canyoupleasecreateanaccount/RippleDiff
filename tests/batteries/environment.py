"""The platform the simulation assumes: POSIX, Linux, an empty environment
(os.environ, os.getenv) that the run can change, sys and string constants."""

import json
import os
import string
import sys
import warnings
from os import sep as SEP

WINDOWS = sys.platform == "win32"
POSIX = os.name == "posix"
IS_BIG = sys.maxsize > 2**32
PATH_SEP = os.sep + os.sep
LETTERS = string.ascii_lowercase[:3]
JOINER = SEP if not WINDOWS else "\\"


def m_environ(k):
    return os.environ.get(k, "dflt")


def m_getenv(k):
    return os.getenv(k)


def m_platform():
    return sys.platform.startswith("linux")


def m_maxsize():
    return sys.maxsize > 2**32



def m_json(d):
    return json.dumps(d)


def m_json_err():
    try:
        json.loads("{")
    except json.JSONDecodeError:
        return "bad"





def m_warn(x):
    warnings.warn("x", DeprecationWarning, stacklevel=2)
    return x




def m_sep(a):
    return a.split(os.sep)


def m_pathsep(a):
    return os.path.sep + a



def m_environ_in(k):
    return k in os.environ, os.environ.get(k), len(os.environ) >= 0


def m_environ_key(k):
    return os.environ[k]


def m_environ_set(k):
    os.environ[k] = "1"
    return os.environ.get(k), os.getenv(k)


def m_osname():
    return os.name == "posix", sys.platform == "win32", sys.version_info.major


def m_string(s):
    return [c for c in s if c in string.ascii_letters + string.digits], string.punctuation, string.whitespace, string.printable



def m_const_windows(x):
    if WINDOWS:
        return "win"
    return x


def m_const_misc():
    return POSIX, IS_BIG, PATH_SEP, LETTERS, JOINER


CASES = [
    ("m_const_windows", ["posix"]),
    ("m_const_misc", []),
    ("m_environ_in", ["RIPPLEDIFF_NOT_SET"]),
    ("m_environ_key", ["RIPPLEDIFF_NOT_SET"]),
    ("m_environ_set", ["RIPPLEDIFF_TMP_KEY"]),
    ("m_osname", []),
    ("m_string", ["a-b_9!"]),
    ("m_environ", ["RIPPLEDIFF_NOT_SET"]),
    ("m_getenv", ["RIPPLEDIFF_NOT_SET"]),
    ("m_platform", []),
    ("m_maxsize", []),
    ("m_json", [{"a": 1}]),
    ("m_json_err", []),
    ("m_warn", [1]),
    ("m_sep", ["a/b"]),
    ("m_pathsep", ["x"]),
]
