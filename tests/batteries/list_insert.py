def insert_at(at, items=(1, 2, 3)):
    xs = list(items)
    try:
        xs.insert(at, "new")
    except TypeError as e:
        return xs, str(e)
    return xs


def moved(at):
    xs = [[], []]
    xs.insert(at, xs[0])
    xs[-1].append(at)
    return xs


CASES = [
    ("insert_at", [1]),
    ("insert_at", [-1]),
    ("insert_at", [-9]),
    ("insert_at", [9]),
    ("insert_at", [True]),
    ("insert_at", [False]),
    ("insert_at", [0.0]),
    ("insert_at", ["0"]),
    ("insert_at", [None]),
    ("insert_at", [[0]]),
    ("insert_at", [(1,), (True, True)]),
    ("moved", [2]),
    ("moved", [0]),
]
