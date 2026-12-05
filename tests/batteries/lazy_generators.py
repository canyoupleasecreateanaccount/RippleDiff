"""Generators that change state run when they are created and are then
checked against Python's lazy order until they are exhausted: attributes
they change read as unknown in between, and known once the generator is
read to its end; a generator made and read inside another one, and a
generator over a fresh object, give their values."""


class Lexer:
    def __init__(self, text):
        self.text = text
        self.pos = 0
        self.count = 0

    def tokens(self):
        while self.pos < len(self.text):
            ch = self.text[self.pos]
            self.pos += 1
            self.count += 1
            yield ch


def lex_all(t):
    lx = Lexer(t)
    out = []
    for tok in lx.tokens():
        out.append(tok.upper())
    return out, lx.pos, lx.count


def lex_list(t):
    lx = Lexer(t)
    toks = [x for x in lx.tokens() if x != " "]
    return toks, lx.count


def lex_next(t):
    lx = Lexer(t)
    g = lx.tokens()
    first = next(g)
    rest = list(g)
    return first, rest, lx.pos


class Splitter:
    def __init__(self):
        self.level = 0

    def process(self, stream):
        for tok in stream:
            if tok == "(":
                self.level += 1
            elif tok == ")":
                self.level -= 1
            yield (tok, self.level)


def split(text):
    return [t for t in Splitter().process(iter(text))]


def run(sql):
    for stmt in split(sql):
        yield stmt[1]


def levels(sql):
    return list(run(sql))


def stream(sql):
    sp = Splitter()
    for tok, level in sp.process(sql):
        if level > 1:
            return tok, sp.level
    return None, sp.level


def outer(text):
    sp = Splitter()
    for item in sp.process(text):
        yield item[0] * 2
    yield sp.level


def nested(text):
    return list(outer(text))


CASES = [
    ("lex_all", ["abc"]),
    ("lex_all", [""]),
    ("lex_list", ["a b"]),
    ("lex_next", ["xyz"]),
    ("levels", ["a(b)c"]),
    ("levels", ["((x))"]),
    ("nested", ["(a)"]),
]
