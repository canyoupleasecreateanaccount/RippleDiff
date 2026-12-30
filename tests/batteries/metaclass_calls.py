"""Metaclasses whose `__call__` builds objects through a method of the class."""


class Meta(type):
    def __new__(metacls, clsname, bases, dct, **kwargs):
        dct.setdefault("__slots__", ())
        return super().__new__(metacls, clsname, bases, dct, **kwargs)

    def __call__(cls, *args, **kwargs):
        return cls.__create__(*args, **kwargs)


class Abstract(metaclass=Meta):
    __slots__ = ("__weakref__",)
    __create__ = classmethod(type.__call__)


class Annotable(Abstract):
    @classmethod
    def __create__(cls, *args, **kwargs):
        return super().__create__(first=args, **kwargs)


class Concrete(Annotable):
    def __init__(self, **kwargs):
        self.kw = kwargs

    __slots__ = ("kw",)


class Plain(Annotable):
    __slots__ = ("kw",)

    def __init__(self, first, y=1):
        self.kw = first, y


class Meta2(type):
    def __call__(cls, *args, **kwargs):
        return cls.__create__(*args, **kwargs)


class Base2(metaclass=Meta2):
    __create__ = classmethod(type.__call__)


class Own(Base2):
    def __init__(self, a, b=2):
        self.a = a, b


class Over(Base2):
    @classmethod
    def __create__(cls, *args):
        return super().__create__(*args, b=7)

    def __init__(self, a, b=2):
        self.a = a, b


class Meta3(type):
    def __new__(metacls, clsname, bases, dct):
        return super().__new__(metacls, clsname, bases, dct)

    def __call__(cls, *args, **kwargs):
        return cls.make(*args, **kwargs)


class Base3(metaclass=Meta3):
    @classmethod
    def make(cls, *args, **kwargs):
        return type.__call__(cls, *args, extra=1, **kwargs)

    def __init__(self, a, extra):
        self.a = a, extra


class Child3(Base3):
    pass


def f1(a):
    return Concrete(a, y=2).kw


def f2(a):
    return Plain(a, y=2).kw


def f3(a):
    return Own(a).a, Own(a, b=5).a


def f4(a):
    return Over(a).a


def f5(a):
    return Base3(a).a, Child3(a).a


def f6(a):
    return type(Concrete).__name__, type(Abstract).__name__, type(Own).__name__, type(Child3).__name__, a


def f7(a):
    return Concrete.__create__(a, y=2).kw


CASES = [("f1", [3]), ("f2", [3]), ("f3", [3]), ("f4", [3]), ("f5", [3]), ("f6", [3]), ("f7", [3])]
