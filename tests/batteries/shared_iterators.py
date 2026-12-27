"""Generators that share a list or an iterator with the code reading them:
recursive ones with a stack, two over one source, `next()` inside a
comprehension; class attributes computed from other names of the class
body."""


class Node:
    def __init__(self, name):
        self.name = name
        self.children = []

    def paths(self):
        def traverse(node, stack):
            stack.append(node.name)
            if not node.children:
                yield tuple(stack)
            for child in node.children:
                yield from traverse(child, stack)
            stack.pop()

        return traverse(self, [])


def tree():
    a, b, c, d = Node("a"), Node("b"), Node("c"), Node("d")
    a.children.append(b)
    a.children.append(c)
    c.children.append(d)
    return a


def t_paths(k: int):
    r = ["/".join(p) for p in tree().paths()]
    return r, k


def t_list(k: int):
    r = list(tree().paths())
    return r, k


def walk(node, stack):
    stack.append(node.name)
    yield len(stack)
    for c in node.children:
        yield from walk(c, stack)
    stack.pop()


def t_shared_end(k: int):
    s = []
    out = [n for n in walk(tree(), s)]
    r = (out, s)
    return r, k


def t_break_unused(k: int):
    s = []
    n = 0
    for n in walk(tree(), s):
        break
    r = n
    return r, k


def t_counter_end(k: int):
    n = 0

    def gen():
        nonlocal n
        for i in range(3):
            n += 1
            yield i

    r = (sum(gen()), n)
    return r, k


def each(it):
    for a in it:
        yield a


def fails(n):
    for i in range(n):
        yield i
    raise ValueError("end")


def outer(n):
    yield "a"
    yield from fails(n)


def t_fail(k: int):
    out = []
    try:
        for x in outer(2):
            out.append(x)
    except ValueError as e:
        out.append(str(e))
    r = out
    return r, k


def two(a, s):
    for x in a:
        s.append(x)
        yield x


class P:
    A = r"\d"
    B: str = "x"
    SPEC = {"a": A + "+", "b": B}
    ALL: dict = {**SPEC, "c": [A]}

    def one(self, x):
        return x + 1

    def two(self, x):
        return x * 2

    OPS = {"one": one, "two": two}
    COUNT: int = len(SPEC)


def t_class(k: int):
    p = P()
    r = (p.SPEC, P.ALL, P.COUNT, p.OPS["one"](p, k), [n for n in P.OPS])
    return r, k


def t_dict_view(k: int):
    n = Node("q")
    r = (dict(n.__dict__), sorted(vars(n)))
    return r, k


def t_comp_next(k: int):
    it = iter([1, 2, 3, 4, 5])
    r = [(a, next(it, None)) for a in it]
    return r, k


def t_comp_pairs(k: int):
    lines = iter(["a", "1", "b", "2"])
    r = {x: next(lines) for x in lines}
    return r, k


def t_pipeline(k: int):
    a = (x + 1 for x in range(4))
    b = (x * 2 for x in a if x != 2)
    r = [next(b), list(b), list(a)]
    return r, k


def take(it, n):
    for i, x in enumerate(it):
        if i == n:
            return
        yield x


CASES = [
    ("t_paths", [3]),
    ("t_list", [3]),
    ("t_shared_end", [3]),
    ("t_break_unused", [3]),
    ("t_counter_end", [3]),
    ("t_fail", [3]),
    ("t_class", [3]),
    ("t_dict_view", [3]),
    ("t_comp_next", [3]),
    ("t_comp_pairs", [3]),
    ("t_pipeline", [3]),
]
