def leaf(x):
    return x


def unicode_prefix():
    label = "знижка ї 🎁"; return leaf(label)


def same_line_twice():
    return leaf(1) + leaf(1)


class Box:
    def __iter__(self):
        return iter([])

    def __enter__(self):
        return self

    def __exit__(self, *args):
        return False

    def __add__(self, other):
        return self


def implicit_calls():
    box = Box()
    for _ in box:
        pass
    with box:
        pass
    return box + box


def deco(fn):
    return fn


@deco
def decorated():
    return 1
