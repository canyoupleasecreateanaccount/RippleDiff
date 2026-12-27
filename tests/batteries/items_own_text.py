"""`__repr__` of items in the text of containers."""


class Item:
    def __init__(self, n):
        self.n = n

    def __repr__(self):
        return "I%d" % self.n


def f1(n):
    return (
        str([Item(n)]),
        str((Item(n),)),
        str({1: Item(n)}),
        f"{[Item(n)]}",
        "%s" % [Item(n)],
        "{}".format([Item(n)]),
    )


def f2(n):
    return str({Item(n)}), str(None), str([1, "a"])


CASES = [
    ("f1", [1]),
    ("f2", [1]),
]
