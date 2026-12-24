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


class singledispatch:
    def __init__(self, func):
        self._types = [object]
        self._functions = [func]
        self.__wrapped__ = func
        self.__name__ = func.__name__

    @property
    def registry(self):
        return dict(zip(self._types, self._functions))

    def register(self, cls, func=None):
        if func is None:
            return lambda f: self.register(cls, f)
        for i, known in enumerate(self._types):
            if known is cls:
                self._functions[i] = func
                return func
        self._types.append(cls)
        self._functions.append(func)
        return func

    def dispatch(self, cls):
        return self._best([t for t in self._types if issubclass(cls, t)], cls)

    def _for(self, obj):
        """The function for the first argument `obj`."""
        found = [t for t in self._types if t is object or isinstance(obj, t)]
        return self._best(found, type(obj) if len(found) > 2 else None)

    def _best(self, found, cls):
        best = object
        for t in found:
            if best is object or issubclass(t, best):
                best = t
            elif not issubclass(best, t):
                # None of the two derives from the other.
                best = self._first(found, cls)
                break
        for t, function in zip(self._types, self._functions):
            if t is best:
                return function

    def _first(self, found, cls):
        line = cls.__mro__
        for t in found:
            if t not in line:
                # An abstract class: its place in the line is not followed.
                return _not_followed(t)
        for t in line:
            if t in found:
                return t

    def __call__(self, /, *args, **kw):
        if not args:
            raise TypeError(f"{self.__name__} requires at least 1 positional argument")
        return self._for(args[0])(*args, **kw)


class singledispatchmethod:
    def __init__(self, func):
        self.dispatcher = singledispatch(func)
        self.func = func

    def register(self, cls, method=None):
        return self.dispatcher.register(cls, method)

    def __get__(self, obj, owner=None):
        return dispatched_method(self, obj, owner)


class dispatched_method:
    """`obj.method` of a `singledispatchmethod`."""

    def __init__(self, method, obj, owner):
        self._method = method
        self._obj = obj
        self._owner = owner
        self.register = method.register

    def __call__(self, /, *args, **kwargs):
        if not args:
            name = self._method.func.__name__
            raise TypeError(f"{name} requires at least 1 positional argument")
        found = self._method.dispatcher._for(args[0])
        return found.__get__(self._obj, self._owner)(*args, **kwargs)
