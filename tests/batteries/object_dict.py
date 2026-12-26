"""`object.__dict__` and its descriptors."""

class Field:
    pass


def e1():
    return isinstance(object.__dict__["__init__"], Field)


def e2():
    return [k for k, v in object.__dict__.items() if isinstance(v, (type, Field))]


def e3():
    return sorted(object.__dict__)


def e4():
    try:
        return object.__dict__["__init__"].__my_hook__
    except AttributeError as e:
        return str(e)


def e5():
    return object.__init__ is object.__dict__["__init__"], object.__dict__["__init__"].__name__


def e6():
    return type(object.__dict__["__init__"]).__name__, type(object.__dict__["__new__"]).__name__


def e7():
    return hasattr(object.__dict__["__doc__"], "x"), hasattr(object.__dict__["__class__"], "_rule")


def e8():
    return type(object.__init__).__name__, type(object.__reduce__).__name__, type(object.__new__).__name__


def e9():
    return isinstance(object.__dict__["__doc__"], str), callable(object.__dict__["__class__"]), callable(object.__dict__["__eq__"])


CASES = [
    ("e1", []),
    ("e2", []),
    ("e3", []),
    ("e4", []),
    ("e5", []),
    ("e6", []),
    ("e7", []),
    ("e8", []),
    ("e9", []),
]
