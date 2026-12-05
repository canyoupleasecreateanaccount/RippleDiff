"""Closures: late binding through cells, nonlocal, and comprehension scopes."""


def late(n):
    count = 0

    def get():
        return count

    count = n
    first = get()
    count += 1
    return [first, get()]


def counter(n):
    total = 0

    def add(k=1):
        nonlocal total
        total += k
        return total

    add()
    add(n)
    return [total, add()]


def loop_lambdas(n):
    fns = []
    for i in range(3):
        fns.append(lambda: i * n)
    return [f() for f in fns]


def comp_lambdas(n):
    fns = [lambda: i for i in range(3)]
    i = 100
    return [f() for f in fns] + [i]


def default_binding(n):
    fns = [lambda i=i: i + n for i in range(3)]
    return [f() for f in fns]


def nested(n):
    x = n

    def outer():
        def inner():
            return x * 2
        return inner()

    x = n + 1
    return outer()


def shadow(n):
    x = 1

    def f(x):
        return x + 1

    def g():
        x = 50
        return x

    return [f(n), g(), x]


def make_acc(start):
    acc = [start]

    def push(v):
        acc.append(v)
        return len(acc)

    return push


def factory(n):
    push = make_acc(n)
    push(1)
    return push(2)


def rebinding(n):
    def step():
        nonlocal n
        n = n * 2
    step()
    step()
    return n


def unbound_free(p):
    if p > 5:
        v1 = 1
    else:

        def h(k):
            return k + v1

        h(2)
    return 7


def late_binding(n):
    def get():
        return x

    x = n * 2
    return get()


def annotated_cell(n):
    def get():
        return y

    y: int = n + 1
    return get()


def except_cell(n):
    def get():
        return e

    try:
        1 // n
    except ZeroDivisionError as e:
        return str(get())
    return "ok"


def own_unbound(p):
    def get():
        return z

    if p:
        z = 1
    return z + 0 * len([get])


def self_registry(n):
    registry = {}

    def handler():
        return registry

    registry["h"] = handler
    copy = dict(registry)
    items = [registry]
    items.append(items)
    return copy == registry, items == items, len(handler()) + n

CASES = [
    ("late", [5]),
    ("counter", [4]),
    ("loop_lambdas", [10]),
    ("comp_lambdas", [1]),
    ("default_binding", [1]),
    ("nested", [3]),
    ("shadow", [7]),
    ("factory", [0]),
    ("rebinding", [3]),
    ("unbound_free", [1]),
    ("unbound_free", [9]),
    ("late_binding", [3]),
    ("annotated_cell", [3]),
    ("except_cell", [0]),
    ("except_cell", [1]),
    ("own_unbound", [0]),
    ("own_unbound", [1]),
    ("self_registry", [1]),
]
