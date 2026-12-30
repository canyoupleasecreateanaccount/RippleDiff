"""What every object has is found before `__getattr__`; `__func__` of methods; code objects."""

import inspect


class Config:
    def __init__(self, **options):
        self._parent = None
        self._options = self.build(options)

    def __getattr__(self, name):
        options = self.__getattribute__("_options")
        if name in options:
            return options[name]
        if self.parent:
            return getattr(self.parent, name)
        raise AttributeError('Attribute "{}" not found in {}'.format(name, self))

    def __repr__(self):
        return "{}{}".format(self.__class__.__name__, self._options)

    @property
    def parent(self):
        return self._parent

    @classmethod
    def get_options(cls):
        raise NotImplementedError

    @classmethod
    def build(cls, options):
        known = cls.get_options().copy()
        parents = [p for p in inspect.getmro(cls)[1:] if issubclass(p, Config) and p != Config]
        for p in parents:
            for k, v in p.get_options.__func__(cls).items():
                known.setdefault(k, v)
        return {**known, **options}


class Base(Config):
    @classmethod
    def get_options(cls):
        return {"host": "localhost", "name": cls.__name__}


class Http(Base):
    @classmethod
    def get_options(cls):
        return {"port": 80}


class Broken(Config):
    def __init__(self):
        self._parent = None


def option(name):
    try:
        return getattr(Http(port=8080), name)
    except AttributeError as e:
        return str(e)


def of_base():
    return Base().name, Http().name, Http().host


def broken():
    try:
        return Broken().x
    except AttributeError as e:
        return str(e)


def own_method():
    return Http.get_options.__func__(Base), Http().get_options.__func__(Http)


def of_instance():
    return Http().build.__func__(Base, {"a": 1})


def reader(f):
    return f


def lines():
    where = reader.__code__.co_firstlineno, reader.__code__.co_filename
    return len(where), reader.__code__ == reader.__code__, reader.__code__ is reader.__code__, reader.__code__ != lines.__code__


def closures():
    def make(n):
        def inner():
            return n
        return inner
    return make(1).__code__ is make(2).__code__, make(1).__code__ == make.__code__


class Proxy:
    def __init__(self, of):
        self._of = of

    def __getattr__(self, name):
        return ("asked", name)


def proxy():
    p = Proxy(3)
    return p.x, p.__class__.__name__, p.__module__ == Proxy.__module__, p.__doc__, p.__len__, p.__dict__


def proxy_compared():
    p = Proxy(3)
    return p.__eq__(p), p.__ne__(p)


def proxy_has(name):
    p = Proxy(3)
    return hasattr(p, name), type(getattr(p, name)).__name__


def proxy_reads(name):
    try:
        return Proxy(3).__getattribute__(name)
    except AttributeError as e:
        return "no", str(e)


CASES = [
    ("proxy", []),
    ("proxy_compared", []),
    ("proxy_has", ["__init__"]),
    ("proxy_has", ["__iter__"]),
    ("proxy_reads", ["_of"]),
    ("proxy_reads", ["other"]),
    ("option", ["port"]),
    ("option", ["host"]),
    ("option", ["other"]),
    ("of_base", []),
    ("broken", []),
    ("own_method", []),
    ("of_instance", []),
    ("closures", []),
    ("lines", []),
]
