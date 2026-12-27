"""`inspect.signature(f).bind`, `bind_partial`, `apply_defaults` and their errors."""

import inspect


def spread(a, b=2, /, c=3, *args, d, e=5, **kw):
    pass


def plain(a, b, *, c):
    pass


def positional(a, /, b):
    pass


def noted(a: int, b: str = "x") -> bool:
    return True


class Tool:
    def run(self, name, times=1):
        return name * times


def shown(bound):
    return bound.arguments, bound.args, bound.kwargs


def bound(f, args, kwargs):
    return shown(inspect.signature(f).bind(*args, **kwargs))


def s1(args, kwargs):
    return bound(spread, args, kwargs)


def s2(args, kwargs):
    return bound(plain, args, kwargs)


def s3(args, kwargs):
    return bound(positional, args, kwargs)


def s4(args, kwargs):
    return shown(inspect.signature(spread).bind_partial(*args, **kwargs))


def s5(args, kwargs):
    return shown(inspect.signature(plain).bind_partial(*args, **kwargs))


def s6(args, kwargs):
    b = inspect.signature(spread).bind(*args, **kwargs)
    b.apply_defaults()
    return shown(b), b.signature.parameters["e"].default


def s7(x):
    b = inspect.signature(Tool().run).bind(x)
    b.apply_defaults()
    b.arguments["times"] += 1
    return Tool().run(*b.args, **b.kwargs)


def s8(x):
    sig = inspect.signature(noted)
    return str(sig), repr(sig), [str(p) for p in sig.parameters.values()], repr(sig.parameters["b"])


def s9(x):
    return str(inspect.signature(spread)), str(inspect.signature(plain)), str(inspect.signature(positional))


def s10(x):
    sig = inspect.signature(noted)
    params = [p for p in sig.parameters.values() if p.name != x]
    new = sig.replace(parameters=params)
    return list(new.parameters), str(new), new == sig, sig == inspect.signature(noted)


def s11(x):
    p = inspect.Parameter(x, inspect.Parameter.KEYWORD_ONLY, default=4, annotation=int)
    return str(p), p.name, p.kind == inspect.Parameter.KEYWORD_ONLY, p.replace(name="z", default=1).name


def s12(x):
    try:
        inspect.Parameter("k", inspect.Parameter.VAR_KEYWORD, default=x)
    except ValueError as e:
        return str(e)


def s13(x):
    a = inspect.Parameter("a", inspect.Parameter.KEYWORD_ONLY)
    b = inspect.Parameter("b", inspect.Parameter.POSITIONAL_ONLY)
    try:
        return str(inspect.Signature([a, b] if x else [b, a], return_annotation=x))
    except ValueError as e:
        return str(e)


def s14(x):
    try:
        return inspect.signature(noted).nope
    except AttributeError as e:
        return str(e), hasattr(inspect.signature(noted), "bind")


def s15(x):
    sig = inspect.signature(noted)
    return isinstance(sig, inspect.Signature), type(sig).__name__, type(sig.bind(1)).__name__, isinstance(
        sig.parameters["a"], inspect.Parameter
    ), sig.parameters["a"].default is inspect.Parameter.empty, sig.empty is inspect.Signature.empty


def s16(x):
    p = inspect.signature(noted).parameters
    return p["a"] == p["b"], p["a"] == inspect.signature(noted).parameters["a"], hash(p["a"]) == hash(p["a"]), len({p["a"], p["b"]})


CASES = [
    ("s1", [[1], {'d': 4}]),
    ("s1", [[], {}]),
    ("s1", [[1], {}]),
    ("s1", [[1, 2, 3, 4, 5], {'d': 1, 'z': 9}]),
    ("s1", [[1], {'b': 3, 'd': 1}]),
    ("s1", [[], {'a': 1, 'd': 1}]),
    ("s1", [[1, 2], {'c': 9, 'd': 1}]),
    ("s2", [[1, 2, 3], {'c': 1}]),
    ("s2", [[1], {'a': 2, 'c': 1}]),
    ("s2", [[1, 2], {'c': 1, 'z': 3}]),
    ("s2", [[1, 2], {}]),
    ("s2", [[], {'c': 1}]),
    ("s2", [[], {'b': 1, 'a': 5, 'c': 2}]),
    ("s3", [[], {'a': 1, 'b': 2}]),
    ("s3", [[1, 2], {'b': 3}]),
    ("s3", [[1], {'b': 3}]),
    ("s4", [[], {}]),
    ("s4", [[1], {}]),
    ("s4", [[], {'a': 1}]),
    ("s5", [[], {'c': 1}]),
    ("s5", [[], {'b': 1, 'c': 2}]),
    ("s5", [[1, 2], {'z': 3}]),
    ("s6", [[1], {'d': 4}]),
    ("s6", [[1, 5, 6, 7], {'d': 4, 'q': 1}]),
    ("s7", ['ab']),
    ("s8", [1]),
    ("s9", [1]),
    ("s10", ['a']),
    ("s10", ['q']),
    ("s11", ['n']),
    ("s11", ['1n']),
    ("s12", [1]),
    ("s13", [True]),
    ("s13", [False]),
    ("s14", [1]),
    ("s15", [1]),
]
