"""`del obj.name` of properties and other descriptors."""


class Field:
    def __init__(self, name):
        self.name = name

    def __get__(self, obj, owner=None):
        if obj is None:
            return self
        return obj.__dict__.get(self.name, "nothing")

    def __set__(self, obj, value):
        obj.__dict__[self.name] = value + 1

    def __delete__(self, obj):
        obj.__dict__[self.name] = "deleted"


class Marked:
    def __init__(self, f):
        self.f = f

    def __get__(self, obj, owner=None):
        return self if obj is None else self.f(obj)

    def __set__(self, obj, value):
        obj.kept = value

    def __delete__(self, obj):
        obj.kept = -1


class Row:
    size = Field("size")

    def __init__(self):
        self.kept = 0
        self._n = 1
        self._side = 2

    @Marked
    def mark(self):
        return self.kept

    def _get(self):
        return self._n

    def _set(self, v):
        self._n = v

    def _del(self):
        self._n = 0

    n = property(_get, _set, _del)
    ro = property(_get)

    @property
    def side(self):
        return self._side

    @side.setter
    def side(self, v):
        self._side = v

    @side.deleter
    def side(self):
        del self._side

    @property
    def only(self):
        return 1


def runs(k):
    r = Row()
    r.size = k
    out = [r.size]
    del r.size
    out.append(r.size)
    r.mark = k
    out.append(r.mark)
    del r.mark
    out.append(r.mark)
    r.n = k
    out.append(r.n)
    del r.n
    out.append(r.n)
    return out


def sides(k):
    r = Row()
    r.side = k
    out = [r.side]
    del r.side
    try:
        out.append(r.side)
    except AttributeError as e:
        out.append(str(e))
    try:
        del r.side
    except AttributeError as e:
        out.append(str(e))
    return out


def none(k):
    out = []
    for name in ("ro", "only", "missing"):
        try:
            delattr(Row(), name)
        except AttributeError as e:
            out.append(str(e))
    try:
        Row().only = 2
    except AttributeError as e:
        out.append(str(e))
    try:
        del Row().ro
    except AttributeError as e:
        out.append(str(e))
    return out


def values(k):
    p = Row.side
    r = Row()
    p.fset(r, k)
    out = [p.fget(r), p.fdel is None, Row.only.fset is None, Row.only.fdel is None]
    p.__delete__(r)
    out.append(hasattr(r, "side"))
    return out


CASES = [("runs", [3]), ("sides", [4]), ("none", [0]), ("values", [6])]
