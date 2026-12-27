"""bytearray and int.to_bytes."""



def m1(a, b):
    ba = bytearray(b"abc")
    ba.append(a)
    ba += b"xy"
    ba.extend([b, 2])
    ba[0] = 90
    del ba[1]
    return (
        ba,
        len(ba),
        bytes(ba),
        ba[0],
        ba[-1],
        ba[1:3],
        ba == bytes(ba),
        bytes(ba) == ba,
    )


def m2(a, b):
    ba = bytearray(a)
    try:
        ba.append(300)
    except ValueError as e:
        return str(e), ba


def m3(a, b):
    ba = bytearray(b"hello world")
    ba[1:3] = b"--"
    return (
        ba.find(b"o"),
        ba.upper(),
        ba.split(b" "),
        ba.startswith(b"h"),
        ba.decode(),
        ba.hex(),
        b"w" in ba,
        104 in ba,
        repr(ba),
        str(ba),
    )


def m4(a, b):
    ba = bytearray("é", "utf-8")
    ba.insert(0, 1)
    ba.pop()
    ba.reverse()
    x = ba.copy()
    ba.clear()
    return (
        x,
        ba,
        bool(ba),
        type(x).__name__,
        isinstance(x, (bytes, bytearray)),
        isinstance(x, bytes),
    )


def m5(a, b):
    out = []
    for f in (
        lambda: bytearray(b"a")[9],
        lambda: bytearray().pop(),
        lambda: bytearray(b"a").remove(3),
        lambda: bytearray([a, 256]),
        lambda: bytearray(b"a").append("x"),
        lambda: bytearray(b"a") + "x",
        lambda: bytearray(-1),
        lambda: {bytearray(b"a"): 1},
        lambda: bytearray("x"),
    ):
        try:
            out.append(f())
        except Exception as e:
            out.append((type(e).__name__, str(e)))
    return out


def m7(a, b):
    ba = bytearray(b"abc")
    alias = ba
    ba += b"d"
    alias.extend(b"e")
    ba[1:1] = b"ZZ"
    return (
        alias,
        ba is alias,
        list(ba),
        sorted(ba),
        max(ba),
        sum(ba),
        [x for x in ba if x > 98],
        bytearray(ba) is ba,
        tuple(ba[::2]),
    )


def m8(a, b):
    return (
        (300).to_bytes(2, "big"),
        a.to_bytes(4, "little"),
        (5).to_bytes(),
        (-5).to_bytes(2, "big", signed=True),
        int.from_bytes(b"\x01\x02", "big"),
        int.from_bytes(b"\xff\xfe", byteorder="little", signed=True),
        int.from_bytes([1, 2]),
    )


def n1(a, b):
    return (
        (0.5).hex(),
        (a / 3).hex(),
        float.fromhex("0x1.8p+1"),
        (0.75).as_integer_ratio(),
        (5).as_integer_ratio(),
        (0.0).hex(),
        (-1e300).hex(),
        float("inf").hex(),
        (1e-310).hex(),
        (0.1).as_integer_ratio(),
        (1e20).as_integer_ratio(),
    )


def n2(a, b):
    out = []
    for f in (
        lambda: float("nan").as_integer_ratio(),
        lambda: float("inf").as_integer_ratio(),
    ):
        try:
            out.append(f())
        except Exception as e:
            out.append((type(e).__name__, str(e)))
    return out


def n3(a, b):
    buf = bytearray()
    for i in range(a):
        buf.append(i ^ 7)
    crc = 0
    for x in buf:
        crc = (crc << 1 ^ x) & 0xFF
    return (
        bytes(buf),
        crc,
        buf < b"zz",
        buf.count(3),
        buf.index(5) if 5 in buf else -1,
        buf.rstrip(b"\x01"),
        buf.replace(b"\x05", b"--"),
        "%d" % len(buf),
        f"{bytes(buf)}",
    )


CASES = [
    ("m1", [1, 1]),
    ("m1", [7, 2]),
    ("m2", [1, 1]),
    ("m2", [7, 2]),
    ("m3", [1, 1]),
    ("m3", [7, 2]),
    ("m4", [1, 1]),
    ("m4", [7, 2]),
    ("m5", [1, 1]),
    ("m5", [7, 2]),
    ("m7", [1, 1]),
    ("m7", [7, 2]),
    ("m8", [1, 1]),
    ("m8", [7, 2]),
    ("n1", [1, 1]),
    ("n1", [7, 2]),
    ("n2", [1, 1]),
    ("n2", [7, 2]),
    ("n3", [1, 1]),
    ("n3", [7, 2]),
]
