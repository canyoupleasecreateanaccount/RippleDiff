"""Texts read as Python data: `ast.literal_eval` and `eval`."""

import ast
from ast import literal_eval


def lit(text):
    return ast.literal_eval(text)


def lit2(text):
    v = literal_eval(text)
    return type(v).__name__, v


def ev(text):
    return eval(text)


def ev2(text):
    return eval(text, {}, {})


def pairs(text):
    out = {}
    for k, v in ast.literal_eval(text).items():
        out[k] = v
    return out


def own(text):
    data = ast.literal_eval(text)
    data.append(1)
    return data, ast.literal_eval(text)


CASES = [
    ("lit", ['1']),
    ("lit", ['-1']),
    ("lit", ['+1']),
    ("lit", [' 1']),
    ("lit", ['\t 2 ']),
    ("lit", ['1\n']),
    ("lit", ["[1, 2.5, 'a', None, True]"]),
    ("lit", ['(1,)']),
    ("lit", ['()']),
    ("lit", ['{}']),
    ("lit", ["{'a': [1, {'b': (2, 3)}]}"]),
    ("lit", ['{1, 2}']),
    ("lit", ["{1: 'a', True: 'b'}"]),
    ("lit", ["'a' 'b'"]),
    ("lit", ["b'x'"]),
    ("lit", ['1_000']),
    ("lit", ['0x10']),
    ("lit", ['1 # c']),
    ("lit", ['-1.5']),
    ("lit", ['100000000000000000000']),
    ("lit", ["'\\n'"]),
    ("lit", ['1e3']),
    ("lit2", ['(1, 2)']),
    ("lit2", ['{1}']),
    ("lit2", ["'5'"]),
    ("lit2", ['None']),
    ("lit2", ['[[], {}]']),
    ("ev", ['1']),
    ("ev", ["'x'"]),
    ("ev", ['[1, (2, 3)]']),
    ("ev", ["{'k': -1}"]),
    ("ev", [5]),
    ("ev", [None]),
    ("ev", [[1]]),
    ("ev", [1.5]),
    ("ev2", ['(1, 2)']),
    ("ev2", [5]),
    ("ev2", ['True']),
    ("pairs", ["{'a': 1, 'b': 2}"]),
    ("own", ['[0]']),
]
