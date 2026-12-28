"""`json.loads` with functions for objects, numbers and constants."""
import json
from decimal import Decimal


def once(pairs):
    seen = {}
    for k, v in pairs:
        if k in seen:
            raise ValueError(f"twice: {k}")
        seen[k] = v
    return seen


def pairs(text):
    return json.loads(text, object_pairs_hook=lambda p: [(k, v) for k, v in p])


def no_twice(text):
    return json.loads(text, object_pairs_hook=once)


def objects(text):
    def named(d):
        return ("object", sorted(d.items(), key=str))

    return json.loads(text, object_hook=named)


def both(text):
    return json.loads(
        text, object_hook=lambda d: "object", object_pairs_hook=lambda p: len(p)
    )


def numbers(text):
    return json.loads(text, parse_float=Decimal, parse_int=lambda s: s + "i")


def constants(text):
    def refuse(name):
        raise ValueError(f"constant {name}")

    return json.loads(text, parse_constant=refuse)


def none(text):
    return json.loads(text, object_hook=None, parse_float=None, object_pairs_hook=None)


def order(text):
    calls = []

    def seen(d):
        calls.append(d)
        return len(calls)

    try:
        return json.loads(text, object_hook=seen), calls
    except ValueError as e:
        return str(e), calls


CASES = [
    ('pairs', ['{}']),
    ('pairs', ['[]']),
    ('pairs', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('pairs', ['{"a": 1, "a": 2}']),
    ('pairs', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('pairs', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('pairs', ['{"n": NaN, "i": -Infinity}']),
    ('pairs', ['[Infinity]']),
    ('pairs', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('pairs', ['{"a": 1,}']),
    ('pairs', ['x']),
    ('no_twice', ['{}']),
    ('no_twice', ['[]']),
    ('no_twice', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('no_twice', ['{"a": 1, "a": 2}']),
    ('no_twice', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('no_twice', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('no_twice', ['{"n": NaN, "i": -Infinity}']),
    ('no_twice', ['[Infinity]']),
    ('no_twice', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('no_twice', ['{"a": 1,}']),
    ('no_twice', ['x']),
    ('objects', ['{}']),
    ('objects', ['[]']),
    ('objects', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('objects', ['{"a": 1, "a": 2}']),
    ('objects', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('objects', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('objects', ['{"n": NaN, "i": -Infinity}']),
    ('objects', ['[Infinity]']),
    ('objects', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('objects', ['{"a": 1,}']),
    ('objects', ['x']),
    ('both', ['{}']),
    ('both', ['[]']),
    ('both', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('both', ['{"a": 1, "a": 2}']),
    ('both', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('both', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('both', ['{"n": NaN, "i": -Infinity}']),
    ('both', ['[Infinity]']),
    ('both', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('both', ['{"a": 1,}']),
    ('both', ['x']),
    ('numbers', ['{}']),
    ('numbers', ['[]']),
    ('numbers', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('numbers', ['{"a": 1, "a": 2}']),
    ('numbers', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('numbers', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('numbers', ['{"n": NaN, "i": -Infinity}']),
    ('numbers', ['[Infinity]']),
    ('numbers', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('numbers', ['{"a": 1,}']),
    ('numbers', ['x']),
    ('constants', ['{}']),
    ('constants', ['[]']),
    ('constants', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('constants', ['{"a": 1, "a": 2}']),
    ('constants', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('constants', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('constants', ['{"n": NaN, "i": -Infinity}']),
    ('constants', ['[Infinity]']),
    ('constants', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('constants', ['{"a": 1,}']),
    ('constants', ['x']),
    ('none', ['{}']),
    ('none', ['[]']),
    ('none', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('none', ['{"a": 1, "a": 2}']),
    ('none', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('none', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('none', ['{"n": NaN, "i": -Infinity}']),
    ('none', ['[Infinity]']),
    ('none', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('none', ['{"a": 1,}']),
    ('none', ['x']),
    ('order', ['{}']),
    ('order', ['[]']),
    ('order', ['{"a": 1, "b": {"c": 2.50, "d": [1, {"e": null}]}}']),
    ('order', ['{"a": 1, "a": 2}']),
    ('order', ['{"x": {"a": 1, "a": {}}, "y": 1e3}']),
    ('order', ['[1.10, -2, 1E2, 12345678901234567890, -0, -0.0]']),
    ('order', ['{"n": NaN, "i": -Infinity}']),
    ('order', ['[Infinity]']),
    ('order', ['{"a": {}, "b": {"c": 1} "d": 2}']),
    ('order', ['{"a": 1,}']),
    ('order', ['x']),
]
