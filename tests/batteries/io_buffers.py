"""In-memory streams: io.StringIO and io.BytesIO keep a buffer and a
position."""

import io
from io import BytesIO, StringIO


def render(rows):
    out = StringIO()
    for r in rows:
        out.write(str(r))
        out.write("\n")
    return out.getvalue()


def read_back(text):
    f = io.StringIO(text)
    first = f.readline()
    rest = f.read()
    return first, rest, f.tell(), f.read()


def overwrite(text, at):
    f = StringIO(text)
    f.seek(at)
    n = f.write("XY")
    return n, f.getvalue(), f.tell()


def lines(text):
    return StringIO(text).readlines()


def chunks(data, n):
    f = BytesIO(data.encode())
    out = []
    while True:
        c = f.read(n)
        if not c:
            break
        out.append(c)
    return out


def bytes_build(parts):
    b = io.BytesIO()
    for p in parts:
        b.write(p.encode())
    b.seek(0)
    head = b.read(2)
    return head, b.getvalue(), b.seek(0, 2)


def with_block(s):
    with StringIO() as f:
        f.write(s)
        v = f.getvalue()
    return v, f.closed


def closed_use(s):
    f = StringIO(s)
    f.close()
    try:
        return f.getvalue()
    except ValueError as e:
        return str(e)


def wrong_type(x):
    try:
        StringIO().write(x)
    except TypeError as e:
        return str(e)
    return "ok"


def padded(n):
    f = StringIO("ab")
    f.seek(n)
    f.write("z")
    return f.getvalue()


def truncated(text, n):
    f = StringIO(text)
    f.read()
    f.truncate(n)
    return f.getvalue(), f.tell()


def written_lines(items):
    f = StringIO()
    f.writelines(items)
    return f.getvalue()


CASES = [
    ("render", [[1, 2, "a"]]),
    ("render", [[]]),
    ("read_back", ["one\ntwo\nthree"]),
    ("read_back", ["single"]),
    ("read_back", [""]),
    ("overwrite", ["abcdef", 2]),
    ("overwrite", ["abcdef", 5]),
    ("overwrite", ["ab", 0]),
    ("lines", ["a\nb\n\nc"]),
    ("lines", [""]),
    ("chunks", ["abcdefg", 3]),
    ("chunks", ["", 2]),
    ("bytes_build", [["xy", "zw"]]),
    ("with_block", ["hi"]),
    ("closed_use", ["x"]),
    ("wrong_type", [3]),
    ("wrong_type", ["s"]),
    ("padded", [4]),
    ("padded", [1]),
    ("truncated", ["abcdef", 2]),
    ("written_lines", [["a", "b\n", "c"]]),
]
