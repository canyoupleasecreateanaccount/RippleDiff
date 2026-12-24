"""Functions of the standard library that call back into analyzed code one
item at a time, and
classes code uses as values (`property`, `staticmethod`,
`functools.partial`)."""


def iter_until(function, sentinel):
    while True:
        value = function()
        if sentinel == value:
            return
        yield value


class property:
    def __init__(self, fget=None, fset=None, fdel=None, doc=None):
        self.fget = fget
        self.fset = fset
        self.fdel = fdel
        self._name = getattr(fget, "__name__", None)

    def __set_name__(self, owner, name):
        self._name = name

    def _of(self, obj):
        kind = type(obj).__name__
        if self._name is None:
            return f"property of {kind!r} object"
        return f"property {self._name!r} of {kind!r} object"

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        if self.fget is None:
            raise AttributeError(self._of(obj) + " has no getter")
        return self.fget(obj)

    def __set__(self, obj, value):
        if self.fset is None:
            raise AttributeError(self._of(obj) + " has no setter")
        self.fset(obj, value)

    def __delete__(self, obj):
        if self.fdel is None:
            raise AttributeError(self._of(obj) + " has no deleter")
        self.fdel(obj)

    def getter(self, fget):
        return self._changed(fget, self.fset, self.fdel)

    def setter(self, fset):
        return self._changed(self.fget, fset, self.fdel)

    def deleter(self, fdel):
        return self._changed(self.fget, self.fset, fdel)

    def _changed(self, fget, fset, fdel):
        made = property(fget, fset, fdel)
        made._name = self._name
        return made


class staticmethod:
    def __init__(self, function, /):
        self.__func__ = function
        self.__wrapped__ = function
        if hasattr(function, "__name__"):
            self.__name__ = function.__name__

    def __get__(self, obj, owner=None):
        return self.__func__

    def __call__(self, /, *args, **kwargs):
        return self.__func__(*args, **kwargs)


class classmethod:
    def __init__(self, function, /):
        self.__func__ = function
        self.__wrapped__ = function
        if hasattr(function, "__name__"):
            self.__name__ = function.__name__

    def __get__(self, obj, owner=None):
        return self.__func__.__get__(type(obj) if owner is None else owner)


class getset_descriptor:
    """`C.__dict__["__dict__"]` and `C.__dict__["__weakref__"]`."""

    def __init__(self, name, owner):
        self.__name__ = name
        self._owner = owner

    def __repr__(self):
        return f"<attribute {self.__name__!r} of {self._owner!r} objects>"

    def __get__(self, obj, owner=None):
        return self if obj is None else getattr(obj, self.__name__)

    def __set__(self, obj, value):
        setattr(obj, self.__name__, value)


class _abc_data:
    pass


class partial:
    def __init__(self, func, /, *args, **keywords):
        self.func = func
        self.args = args
        self.keywords = keywords

    def __call__(self, /, *args, **keywords):
        return self.func(*self.args, *args, **{**self.keywords, **keywords})
