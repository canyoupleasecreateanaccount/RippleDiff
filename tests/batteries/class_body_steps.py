"""Names a class body binds more than once, and what later lines of it read."""
import sys


class Steps:
    x = 1
    a = x + 1
    x = 10
    b = x + 1
    for i in range(3):
        x += i
    c = [x, i]
    if x > 5:
        d = "big"
    else:
        d = "small"
    e = {"d": d, "x": x}
    f = None if x < 5 else d

    def read(self):
        return [self.a, self.b, self.c, self.e, self.f]


class Next(Steps):
    e = {"d": Steps.e["d"] + "!"}

    def also(self):
        return [self.a, self.e, self.c]


class Settings:
    encoding = "utf-8"
    if sys.platform == "none":
        encoding = "x"
    table = dict(user=dict(encoding=encoding, level="INFO"))
    level = table["user"]["level"]
    level = level.lower()

    def read(self, name):
        return [self.table["user"][name], self.level]


def steps():
    return [Steps().read(), Next().read(), Next().also(), Steps.x]


def settings(name):
    return Settings().read(name)


CASES = [("steps", []), ("settings", ["level"]), ("settings", ["encoding"]), ("settings", ["none"])]
