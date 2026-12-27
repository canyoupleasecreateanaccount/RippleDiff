"""The builtin containers as bases of classes of the analyzed code.

An object of such a class is not a plain container for the simulation: it
has its own attributes and methods. What `dict`, `list` and `set` keep is a
plain container in the attribute `__held__`, which the analyzed code does
not see. The methods here do with it what CPython's do with their storage:
they do not call what a subclass overrides.
"""

import collections


def raw(value):
    """The plain container of an object of these classes."""
    return value.__held__ if type(value) is not dict and hasattr(value, "__held__") else value


class dict_:
    def __new__(cls, *args, **kwargs):
        self = object.__new__(cls)
        object.__setattr__(self, "__held__", {})
        return self

    def __init__(self, *args, **kwargs):
        if len(args) > 1:
            raise TypeError(f"dict expected at most 1 argument, got {len(args)}")
        self.__held__.update(*args, **kwargs)

    def __len__(self):
        return len(self.__held__)

    def __getitem__(self, key, /):
        held = self.__held__
        if key in held:
            return held[key]
        if hasattr(type(self), "__missing__"):
            return type(self).__missing__(self, key)
        raise KeyError(key)

    def __setitem__(self, key, value, /):
        self.__held__[key] = value

    def __delitem__(self, key, /):
        del self.__held__[key]

    def __contains__(self, key, /):
        return key in self.__held__

    def __iter__(self):
        return iter(self.__held__)

    def __reversed__(self):
        return reversed(self.__held__)

    def __repr__(self):
        return repr(self.__held__)

    def __eq__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        return self.__held__ == raw(other)

    def __ne__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        return self.__held__ != raw(other)

    __hash__ = None

    def __or__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        made = dict(self)
        made.update(other)
        return made

    def __ror__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        made = dict(other)
        made.update(self)
        return made

    def __ior__(self, other, /):
        self.__held__.update(other)
        return self

    def get(self, key, default=None, /):
        return self.__held__.get(key, default)

    def setdefault(self, key, default=None, /):
        return self.__held__.setdefault(key, default)

    def pop(self, key, /, *default):
        return self.__held__.pop(key, *default)

    def popitem(self):
        return self.__held__.popitem()

    def update(self, /, *args, **kwargs):
        self.__held__.update(*args, **kwargs)

    def clear(self):
        self.__held__.clear()

    def keys(self):
        return self.__held__.keys()

    def values(self):
        return self.__held__.values()

    def items(self):
        return self.__held__.items()

    def copy(self):
        return dict(self)

    @classmethod
    def fromkeys(cls, iterable, value=None, /):
        made = cls()
        for key in iterable:
            made[key] = value
        return made


class OrderedDict(dict_):
    def __init__(self, *args, **kwargs):
        if len(args) > 1:
            raise TypeError(f"expected at most 1 arguments, got {len(args)}")
        OrderedDict.update(self, *args, **kwargs)

    def update(self, /, *args, **kwargs):
        if len(args) > 1:
            raise TypeError(f"update() takes at most 1 positional argument ({len(args)} given)")
        for other in args:
            if isinstance(other, dict) or hasattr(other, "keys"):
                for key in other.keys():
                    self[key] = other[key]
            else:
                for key, value in other:
                    self[key] = value
        for key, value in kwargs.items():
            self[key] = value

    def __repr__(self):
        name = type(self).__name__
        return f"{name}({dict(self)!r})" if self.__held__ else f"{name}()"

    def __eq__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        same = self.__held__ == raw(other)
        if same and isinstance(other, collections.OrderedDict):
            return list(self.__held__) == list(raw(other))
        return same

    def __ne__(self, other, /):
        same = OrderedDict.__eq__(self, other)
        return same if same is NotImplemented else not same

    def __or__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        made = type(self)(self)
        OrderedDict.update(made, other)
        return made

    def __ror__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        made = type(self)(other)
        OrderedDict.update(made, self)
        return made

    def __ior__(self, other, /):
        OrderedDict.update(self, other)
        return self

    def setdefault(self, key, default=None):
        if key in self:
            return self[key]
        self[key] = default
        return default

    def popitem(self, last=True):
        held = self.__held__
        if not held:
            raise KeyError("dictionary is empty")
        key = next(reversed(held) if last else iter(held))
        return (key, held.pop(key))

    def move_to_end(self, key, last=True):
        held = self.__held__
        if key not in held:
            raise KeyError(key)
        value = held.pop(key)
        if last:
            held[key] = value
        else:
            rest = held.copy()
            held.clear()
            held[key] = value
            held.update(rest)

    def copy(self):
        made = type(self)()
        for key in list(self.__held__):
            made[key] = self[key]
        return made


class defaultdict(dict_):
    def __init__(self, default_factory=None, /, *args, **kwargs):
        if default_factory is not None and not callable(default_factory):
            raise TypeError("first argument must be callable or None")
        object.__setattr__(self, "default_factory", default_factory)
        dict_.__init__(self, *args, **kwargs)

    def __missing__(self, key, /):
        if self.default_factory is None:
            raise KeyError(key)
        value = self.default_factory()
        return self.__held__.setdefault(key, value)

    def __repr__(self):
        return f"{type(self).__name__}({self.default_factory!r}, {self.__held__!r})"

    def __or__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        made = type(self)(self.default_factory, self)
        dict_.update(made, other)
        return made

    def __ror__(self, other, /):
        if not isinstance(other, dict):
            return NotImplemented
        made = type(self)(self.default_factory, other)
        dict_.update(made, self)
        return made

    def __copy__(self):
        return type(self)(self.default_factory, self)

    def copy(self):
        return type(self)(self.default_factory, self)


class list_:
    def __new__(cls, *args, **kwargs):
        self = object.__new__(cls)
        object.__setattr__(self, "__held__", [])
        return self

    def __init__(self, iterable=(), /):
        self.__held__[:] = list(iterable)

    def __len__(self):
        return len(self.__held__)

    def __getitem__(self, index, /):
        return self.__held__[index]

    def __setitem__(self, index, value, /):
        self.__held__[index] = value

    def __delitem__(self, index, /):
        del self.__held__[index]

    def __contains__(self, value, /):
        return value in self.__held__

    def __iter__(self):
        return iter(self.__held__)

    def __reversed__(self):
        return reversed(self.__held__)

    def __repr__(self):
        return repr(self.__held__)

    def __eq__(self, other, /):
        return self.__held__ == raw(other) if isinstance(other, list) else NotImplemented

    def __ne__(self, other, /):
        return self.__held__ != raw(other) if isinstance(other, list) else NotImplemented

    def __lt__(self, other, /):
        return self.__held__ < raw(other) if isinstance(other, list) else NotImplemented

    def __le__(self, other, /):
        return self.__held__ <= raw(other) if isinstance(other, list) else NotImplemented

    def __gt__(self, other, /):
        return self.__held__ > raw(other) if isinstance(other, list) else NotImplemented

    def __ge__(self, other, /):
        return self.__held__ >= raw(other) if isinstance(other, list) else NotImplemented

    __hash__ = None

    def __add__(self, other, /):
        return self.__held__ + raw(other)

    def __iadd__(self, other, /):
        self.__held__.extend(other)
        return self

    def __mul__(self, times, /):
        return self.__held__ * times

    def __rmul__(self, times, /):
        return self.__held__ * times

    def __imul__(self, times, /):
        self.__held__[:] = self.__held__ * times
        return self

    def append(self, value, /):
        self.__held__.append(value)

    def extend(self, iterable, /):
        self.__held__.extend(iterable)

    def insert(self, index, value, /):
        self.__held__.insert(index, value)

    def pop(self, index=-1, /):
        return self.__held__.pop(index)

    def remove(self, value, /):
        self.__held__.remove(value)

    def clear(self):
        self.__held__.clear()

    def index(self, value, /, *bounds):
        return self.__held__.index(value, *bounds)

    def count(self, value, /):
        return self.__held__.count(value)

    def sort(self, *, key=None, reverse=False):
        self.__held__.sort(key=key, reverse=reverse)

    def reverse(self):
        self.__held__.reverse()

    def copy(self):
        return self.__held__.copy()


class set_:
    def __new__(cls, *args, **kwargs):
        self = object.__new__(cls)
        object.__setattr__(self, "__held__", set())
        return self

    def __init__(self, iterable=(), /):
        self.__held__.clear()
        self.__held__.update(iterable)

    def __len__(self):
        return len(self.__held__)

    def __contains__(self, value, /):
        return value in self.__held__

    def __iter__(self):
        return iter(self.__held__)

    def __repr__(self):
        name = type(self).__name__
        return f"{name}({self.__held__!r})" if self.__held__ else f"{name}()"

    def __eq__(self, other, /):
        return self.__held__ == raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __ne__(self, other, /):
        return self.__held__ != raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __lt__(self, other, /):
        return self.__held__ < raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __le__(self, other, /):
        return self.__held__ <= raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __gt__(self, other, /):
        return self.__held__ > raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __ge__(self, other, /):
        return self.__held__ >= raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    __hash__ = None

    def __or__(self, other, /):
        return self.__held__ | raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __ror__(self, other, /):
        return raw(other) | self.__held__ if isinstance(other, (set, frozenset)) else NotImplemented

    def __and__(self, other, /):
        return self.__held__ & raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __rand__(self, other, /):
        return raw(other) & self.__held__ if isinstance(other, (set, frozenset)) else NotImplemented

    def __sub__(self, other, /):
        return self.__held__ - raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __rsub__(self, other, /):
        return raw(other) - self.__held__ if isinstance(other, (set, frozenset)) else NotImplemented

    def __xor__(self, other, /):
        return self.__held__ ^ raw(other) if isinstance(other, (set, frozenset)) else NotImplemented

    def __rxor__(self, other, /):
        return raw(other) ^ self.__held__ if isinstance(other, (set, frozenset)) else NotImplemented

    def __ior__(self, other, /):
        if not isinstance(other, (set, frozenset)):
            return NotImplemented
        self.__held__.update(raw(other))
        return self

    def __iand__(self, other, /):
        if not isinstance(other, (set, frozenset)):
            return NotImplemented
        self.__held__.intersection_update(raw(other))
        return self

    def __isub__(self, other, /):
        if not isinstance(other, (set, frozenset)):
            return NotImplemented
        self.__held__.difference_update(raw(other))
        return self

    def __ixor__(self, other, /):
        if not isinstance(other, (set, frozenset)):
            return NotImplemented
        self.__held__.symmetric_difference_update(raw(other))
        return self

    def add(self, value, /):
        self.__held__.add(value)

    def discard(self, value, /):
        self.__held__.discard(value)

    def remove(self, value, /):
        self.__held__.remove(value)

    def pop(self):
        return self.__held__.pop()

    def clear(self):
        self.__held__.clear()

    def copy(self):
        return self.__held__.copy()

    def update(self, /, *others):
        self.__held__.update(*others)

    def intersection_update(self, /, *others):
        self.__held__.intersection_update(*others)

    def difference_update(self, /, *others):
        self.__held__.difference_update(*others)

    def symmetric_difference_update(self, other, /):
        self.__held__.symmetric_difference_update(other)

    def union(self, /, *others):
        return self.__held__.union(*others)

    def intersection(self, /, *others):
        return self.__held__.intersection(*others)

    def difference(self, /, *others):
        return self.__held__.difference(*others)

    def symmetric_difference(self, other, /):
        return self.__held__.symmetric_difference(other)

    def issubset(self, other, /):
        return self.__held__.issubset(other)

    def issuperset(self, other, /):
        return self.__held__.issuperset(other)

    def isdisjoint(self, other, /):
        return self.__held__.isdisjoint(other)
