class CachedProperty:
    def __init__(self, func):
        self.func = func

    def __get__(self, obj, cls):
        if obj is None:
            return self
        value = obj.__dict__[self.func.__name__] = self.func(obj)
        return value


class Box:
    def __init__(self, n):
        self.n = n
        self.made = 0

    @CachedProperty
    def area(self):
        self.made += 1
        return self.n * self.n


def cached(n):
    b = Box(n)
    return [b.area, b.area, b.made, sorted(b.__dict__)]


def not_in_dict(n):
    out = []
    for x in (None, 1, "a", [n]):
        try:
            x.__dict__[1 // 0] = n
        except AttributeError as e:
            out.append(str(e))
    return out


def popped(x):
    try:
        return [3, 4].pop(x)
    except (TypeError, IndexError) as e:
        return type(e).__name__ + str(e)


def kinds(s):
    return [s.isdigit(), s.isdecimal(), s.isalpha(), s.isalnum()]


def numeric(s):
    return s.isnumeric()


CASES = [
    ("cached", [3]),
    ("not_in_dict", [3]),
    ("popped", ["genres"]),
    ("popped", [None]),
    ("popped", [1.5]),
    ("popped", [[1]]),
    ("popped", [0]),
    ("popped", [5]),
    ("kinds", ["请输入"]),
    ("kinds", ["请12"]),
    ("kinds", ["请 12"]),
    ("kinds", ["привіт"]),
    ("kinds", ["привіт!"]),
    ("kinds", ["٣٤"]),
    ("kinds", ["１２３"]),
    ("kinds", ["é1"]),
    ("kinds", ["🎉"]),
    ("kinds", ["한글"]),
    ("numeric", ["привіт"]),
    ("numeric", ["１２"]),
    ("numeric", ["é1"]),
]
