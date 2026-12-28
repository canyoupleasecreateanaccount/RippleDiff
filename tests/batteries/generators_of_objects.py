"""Objects whose `__iter__` is a generator that changes what others read."""


class Rows:
    made = 0

    def __init__(self, n):
        self.n = n
        self.log = []

    def __iter__(self):
        for i in range(self.n):
            Rows.made += 1
            self.log.append(i)
            yield self.one(i)
        self.log.append("end")

    def one(self, i):
        return i * 2


class Both:
    def __init__(self, n):
        self.rows = Rows(n)

    def __iter__(self):
        return iter(self.rows.log)


class Words:
    said = 0

    def __iter__(self):
        for w in ("a", "b"):
            Words.said += 1
            yield w


class Fails:
    seen = []

    def __iter__(self):
        Fails.seen.append(1)
        yield "a"
        raise ValueError("no more")


def whole(n):
    rows = Rows(n)
    return [list(rows), rows.log, tuple(rows), sorted(rows), sum(rows), max(rows, default=None), rows.log]


def texts(n):
    rows = Rows(n)
    return [
        sorted(rows, key=lambda x: (-x, len(rows.log))),
        sorted(Rows(n), reverse=True),
        len(set(rows)),
        "-".join(Words()),
        Words.said,
    ]


def both(n):
    b = Both(n)
    return [list(b), list(b.rows), list(b)]


def fails():
    try:
        return list(Fails())
    except ValueError as e:
        return [str(e), Fails.seen]


CASES = [("whole", [0]), ("whole", [3]), ("texts", [2]), ("both", [2]), ("fails", [])]
