"""Decorators that keep constructor arguments, registries of classes."""

import functools, inspect, logging
from collections import defaultdict
from typing import ClassVar, Dict, Type, TypeVar, Tuple

logger = logging.getLogger()
RT = TypeVar("RT", bound="Registrable")


class ConfigurationError(Exception):
    pass


def auto_setattr(func, self, args, kwargs):
    def try_setattr(attr, val):
        try:
            setattr(self, attr, val)
        except Exception as e:
            logger.warning(
                f"set attribute {attr} of type {type(self)} error, info: {e}"
            )

    attrs, varargs, varkw, defaults = (inspect.getfullargspec(func))[:4]
    if defaults:
        for attr, val in zip(reversed(attrs), reversed(defaults)):
            try_setattr(attr, val)
    positional_attrs = attrs[1:]
    for attr, val in zip(positional_attrs, args):
        try_setattr(attr, val)
    if kwargs:
        for attr, val in kwargs.items():
            try_setattr(attr, val)


def autoargs(func):
    @functools.wraps(func)
    def wrapper(self, *args, **kwargs):
        auto_setattr(func, self, args=args, kwargs=kwargs)
        try:
            ret = func(self, *args, **kwargs)
        except Exception as e:
            raise e
        return ret

    return wrapper


class Registrable:
    _registry: ClassVar[Dict[type, Dict[str, Tuple]]] = defaultdict(dict)
    default_implementation = None

    @classmethod
    def register(
        cls: Type[RT],
        name: str,
        constructor: str = None,
        exist_ok: bool = True,
        as_default=False,
    ):
        registry = Registrable._registry[cls]
        if as_default:
            cls.default_implementation = name

        def add_subclass_to_registry(subclass):
            if name in registry:
                if exist_ok:
                    message = f"{name} of class {subclass} has already been registered as {registry[name][0].__name__}, but exist_ok=True"
                    logger.info(message)
                else:
                    raise ConfigurationError(name)
            if inspect.isclass(subclass):
                if not hasattr(subclass.__init__, "__wrapped__"):
                    subclass.__init__ = autoargs(subclass.__init__)
            registry[name] = (subclass, constructor)
            return subclass

        return add_subclass_to_registry


class LLM(Registrable):
    def __init__(self, qps=None):
        self._limiter = qps

    def call(self, x):
        return x + 1


@LLM.register("ollama")
class Ollama(LLM):
    def __init__(self, model, url="u"):
        self.m = model

    def call(self, x):
        return (self.m, x, self.url)


@LLM.register("plain", as_default=True)
class PlainL(LLM):
    pass


class Mem(Registrable):
    pass


@Mem.register("m")
class M2(Mem):
    def go(self):
        return 5


def f1(n):
    o = Ollama("a")
    return o.call(n), o.m, o.model


def f2(n):
    o = Ollama("a", url="z")
    return o.call(n), o.url


def f3(n):
    return PlainL(3).call(n), PlainL(4).qps


def f4(n):
    return LLM.default_implementation, sorted(Registrable._registry[LLM])


def f5(n):
    return M2().go(), Registrable._registry[LLM]["ollama"][0]("q").m


CASES = [
    ("f1", [1]),
    ("f2", [1]),
    ("f3", [1]),
    ("f4", [1]),
    ("f5", [1]),
]
