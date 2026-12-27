"""Loops over io.StringIO and io.BytesIO."""

import io


def a1(text):
    out = []
    for line in io.StringIO(text):
        out.append(line)
    return out


def a2(text):
    b = io.StringIO(text)
    seen = []
    for line in b:
        seen.append(line.strip())
        if line.startswith("b"):
            break
    return seen, b.read(), b.tell()


def a3(text):
    b = io.StringIO(text)
    first = next(b)
    rest = list(b)
    return first, rest, next(b, "end"), b.readline()


def a4(text):
    b = io.StringIO(text)
    return [x for x in b], list(b), iter(b) is b


def a5(text):
    return [line.strip().split(",") for line in io.StringIO(text)]


def a6():
    b = io.BytesIO(b"one\ntwo\n")
    return [x for x in b], b.read()


def a7(text):
    return list(enumerate(io.StringIO(text))), list(zip(io.StringIO(text), range(2)))


def a8(text):
    b = io.StringIO(text)
    a, c = b
    return a, c, "q\n" in io.StringIO(text), sorted(io.StringIO(text), reverse=True)


def a9():
    b = io.StringIO("x")
    b.close()
    try:
        for line in b:
            return line
    except ValueError as e:
        return str(e)


def b1():
    b = io.StringIO()
    b.write("a\nb\n")
    first = list(b)
    b.seek(0)
    return first, list(b), max(io.StringIO("a\nc\nb"))


CASES = [
    ("a1", ["a\nb\nc"]),
    ("a1", [""]),
    ("a1", ["\n\nx\n"]),
    ("a2", ["a\nb\nc\nd"]),
    ("a3", ["a\nb\nc"]),
    ("a4", ["a\nb\n"]),
    ("a5", ["1,2\n3,4\n"]),
    ("a6", []),
    ("a7", ["x\ny\nz"]),
    ("a8", ["q\nr"]),
    ("a9", []),
    ("b1", []),
]
