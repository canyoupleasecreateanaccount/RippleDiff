"""`pow` with a modulus and `isinstance` with something that is no type."""


def power(a, b, m):
    try:
        return pow(a, b, m)
    except (ValueError, TypeError) as e:
        return type(e).__name__, str(e)


def large(exponent, sign):
    return pow(12345678901234567890123, exponent, sign * 98765432109876543210987)


def is_a(value, kind):
    kinds = {"int": 0, "text": "int", "list": [int], "dict": {}, "bytes": b"int", "both": (int, str)}
    try:
        return isinstance(value, kinds[kind])
    except TypeError as e:
        return str(e)


CASES = [
    ("power", [3, 5, 7]),
    ("power", [3, -1, 7]),
    ("power", [3, -4, -7]),
    ("power", [2, -1, 4]),
    ("power", [2, 3, 0]),
    ("power", [2, -3, 1]),
    ("power", [-5, 3, 7]),
    ("power", [-5, 3, -7]),
    ("power", [True, 3, 7]),
    ("large", [65537, 1]),
    ("large", [-65537, -1]),
    ("power", [2.0, 3, 5]),
    ("power", [2, 3, 5.0]),
    ("is_a", [1, "int"]),
    ("is_a", [1, "text"]),
    ("is_a", [1, "list"]),
    ("is_a", [1, "dict"]),
    ("is_a", [1, "bytes"]),
    ("is_a", [1, "both"]),
    ("is_a", [1.5, "both"]),
]
