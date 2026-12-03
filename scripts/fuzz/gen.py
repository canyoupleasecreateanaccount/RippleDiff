"""Random Python functions for differential fuzzing of the evaluator.

    python3 scripts/fuzz/gen.py SEED N > module.py

Prints a module with N functions over ints, floats, strs, lists and dicts,
and a CASES list of (function, args) like tests/batteries/*.py. Generated
code is bounded (small loops, small powers) and only uses builtins.
"""
import random
import sys

INT, FLT, STR, BOOL, LST, DCT = "int", "float", "str", "bool", "list", "dict"


class Gen:
    def __init__(self, rng):
        self.r = rng
        self.vars = {}  # name -> type
        self.n = 0

    def pick(self, xs):
        return self.r.choice(xs)

    def fresh(self, t):
        self.n += 1
        name = f"v{self.n}"
        return name, t

    def var(self, t):
        names = [n for n, vt in self.vars.items() if vt == t]
        return self.pick(names) if names else None

    # ---- expressions -------------------------------------------------
    def expr(self, t, d=0):
        if d > 2 or self.r.random() < 0.25:
            return self.leaf(t)
        return getattr(self, "e_" + t)(d + 1)

    def leaf(self, t):
        v = self.var(t)
        if v and self.r.random() < 0.7:
            return v
        return {
            INT: lambda: str(self.r.randint(-5, 12)),
            FLT: lambda: self.pick(["0.5", "1.25", "-2.0", "3.75", "0.1", "1e3", "2.5"]),
            STR: lambda: repr(self.pick(["", "a", "Ab c", " x1 ", "hello", "a,b,,c", "ÄÖ", "42", "-7", "a b\tc",
                                         "straße", "x\u00a0y", "ǅungla", "3.5", "Hello World"])),
            BOOL: lambda: self.pick(["True", "False"]),
            LST: lambda: repr(self.r.sample(range(-3, 9), self.r.randint(0, 4))),
            DCT: lambda: repr({k: self.r.randint(-2, 5) for k in self.r.sample("abcd", self.r.randint(0, 3))}),
        }[t]()

    def e_int(self, d):
        e = self.expr
        c = self.r.randint(0, 17)
        if c == 0:
            return f"({e(INT, d)} {self.pick(['+', '-', '*'])} {e(INT, d)})"
        if c == 1:
            return f"({e(INT, d)} {self.pick(['//', '%'])} {self.pick(['3', '-2', '7', e(INT, d)])})"
        if c == 2:
            return f"len({e(self.pick([STR, LST, DCT]), d)})"
        if c == 3:
            return f"{self.pick(['min', 'max'])}({e(INT, d)}, {e(INT, d)})"
        if c == 4:
            return f"sum({e(LST, d)})"
        if c == 5:
            return f"abs({e(INT, d)})"
        if c == 6:
            return f"({e(INT, d)} if {e(BOOL, d)} else {e(INT, d)})"
        if c == 7:
            return f"{e(STR, d)}.{self.pick(['find', 'count', 'rfind'])}({e(STR, d)})"
        if c == 8:
            return f"int({e(FLT, d)})"
        if c == 9:
            return f"round({e(FLT, d)})"
        if c == 10:
            return f"{e(DCT, d)}.get({e(STR, d)}, {e(INT, d)})"
        if c == 11:
            return f"({e(INT, d)} {self.pick(['&', '|', '^', '<<', '>>'])} {self.r.randint(0, 4)})"
        if c == 12:
            return f"({e(INT, d)} ** {self.r.randint(0, 3)})"
        if c == 13:
            return f"{e(LST, d)}[{e(INT, d)}]"
        if c == 14:
            return f"divmod({e(INT, d)}, {self.pick(['3', '-4', e(INT, d)])})[{self.r.randint(0, 1)}]"
        if c == 15:
            return f"int({self.pick([repr(s) for s in ['12', ' 7 ', '-3', '0x1', '1_000', 'z']])})"
        if c == 16:
            return self.pick([f"(-{e(INT, d)})", f"{e(LST, d)}.index({e(INT, d)})", f"{e(LST, d)}.count({e(INT, d)})",
                              f"next(iter({e(LST, d)}), {e(INT, d)})", f"len(set({e(LST, d)}))",
                              f"sum(x * x for x in {e(LST, d)})", f"ord(({e(STR, d)} + 'a')[0])",
                              f"(lambda a, b=2: a * b)({e(INT, d)})", f"len({e(STR, d)}.encode())",
                              f"int({e(STR, d)})", f"{e(STR, d)}.index({e(STR, d)})"])
        return f"sorted({e(LST, d)}, reverse={e(BOOL, d)})[0]" if self.r.random() < 0.5 else f"max({e(LST, d)}, default={e(INT, d)})"

    def e_float(self, d):
        e = self.expr
        c = self.r.randint(0, 6)
        if c == 0:
            return f"({e(FLT, d)} {self.pick(['+', '-', '*'])} {e(self.pick([FLT, INT]), d)})"
        if c == 1:
            return f"({e(INT, d)} / {e(self.pick([INT, FLT]), d)})"
        if c == 2:
            return f"round({e(FLT, d)}, {self.r.randint(0, 3)})"
        if c == 3:
            return f"float({e(self.pick([INT, STR]), d)})"
        if c == 4:
            return f"({e(FLT, d)} // {e(FLT, d)})"
        if c == 5:
            return f"({e(FLT, d)} % {self.pick(['2.5', '-1.5', '3'])})"
        return f"abs({e(FLT, d)})"

    def e_bool(self, d):
        e = self.expr
        c = self.r.randint(0, 9)
        t = self.pick([INT, STR, FLT])
        if c == 0:
            return f"({e(t, d)} {self.pick(['<', '<=', '>', '>=', '==', '!='])} {e(t, d)})"
        if c == 1:
            return f"({e(BOOL, d)} {self.pick(['and', 'or'])} {e(BOOL, d)})"
        if c == 2:
            return f"(not {e(BOOL, d)})"
        if c == 3:
            return f"({e(INT, d)} in {e(LST, d)})"
        if c == 4:
            return f"({e(STR, d)} in {e(self.pick([STR, DCT]), d)})"
        if c == 5:
            return f"{e(STR, d)}.{self.pick(['startswith', 'endswith'])}({e(STR, d)})"
        if c == 6:
            return f"{e(STR, d)}.{self.pick(['isdigit', 'isalpha', 'isupper', 'islower', 'isspace', 'isalnum', 'istitle'])}()"
        if c == 7:
            return f"{self.pick(['any', 'all'])}({e(LST, d)})"
        if c == 8:
            return f"bool({e(self.pick([INT, STR, LST, DCT]), d)})"
        return f"({e(INT, d)} < {e(INT, d)} <= {e(INT, d)})"

    def e_str(self, d):
        e = self.expr
        c = self.r.randint(0, 16)
        if c == 0:
            return f"({e(STR, d)} + {e(STR, d)})"
        if c == 1:
            return f"{e(STR, d)}.{self.pick(['upper', 'lower', 'strip', 'title', 'capitalize', 'swapcase', 'lstrip', 'rstrip', 'casefold'])}()"
        if c == 2:
            return f"{e(STR, d)}[{e(INT, d)}:{e(INT, d)}]"
        if c == 3:
            return f"str({e(self.pick([INT, FLT, BOOL, LST, DCT]), d)})"
        if c == 4:
            return f"{e(STR, d)}.replace({e(STR, d)}, {e(STR, d)})"
        if c == 5:
            return f"{e(STR, d)}.join({self.pick([e(STR, d), '[str(x) for x in ' + e(LST, d) + ']'])})"
        if c == 6:
            spec = self.pick(["", ">5", "<4", "^7", "05d", "+d", ",", "x", "b", "o", "_"])
            return f"f'{{({e(INT, d)}):{spec}}}'" if spec else f"f'<{{({e(INT, d)})}}>'"
        if c == 7:
            spec = self.pick([".2f", ".1e", "8.3f", ".0%", "g", ".3g", "+.1f", ""])
            return f"f'{{({e(FLT, d)}):{spec}}}'"
        if c == 8:
            return f"{e(STR, d)}.{self.pick(['zfill', 'center', 'ljust', 'rjust'])}({self.r.randint(0, 8)})"
        if c == 9:
            return f"({e(STR, d)} * {self.r.randint(-1, 3)})"
        if c == 10:
            return f"repr({e(self.pick([STR, FLT, LST, DCT]), d)})"
        if c == 11:
            return f"'-'.join({e(STR, d)}.split({self.pick(['', repr(','), repr(' ')]) or ''}))"
        if c == 12:
            return f"{e(STR, d)}[::{self.pick(['-1', '2', '-2'])}]"
        if c == 13:
            return f"('%s=%d' % ({e(STR, d)}, {e(INT, d)}))"
        if c == 14:
            return f"'{{}}:{{!r}}'.format({e(STR, d)}, {e(STR, d)})"
        if c == 15:
            return f"{e(STR, d)}.{self.pick(['partition', 'rpartition'])}({self.pick([repr(','), repr(' '), repr('a')])})[{self.r.randint(0, 2)}]"
        return self.pick([f"(f'{{({e(STR, d)})!r:>8}}')", f"{e(STR, d)}.title()", f"{e(STR, d)}.center({self.r.randint(0, 9)}, '*')",
                          f"'{{:>6}}|{{:<4}}'.format({e(INT, d)}, {e(STR, d)})", f"'%5.2f|%-4s|%03d' % ({e(FLT, d)}, {e(STR, d)}, {e(INT, d)})",
                          f"str(({e(INT, d)}, {e(STR, d)}))", f"chr(65 + abs({e(INT, d)}) % 26)", f"{e(STR, d)}.upper()",
                          f"{e(STR, d)}.lower()", f"' '.join(sorted({e(STR, d)}.split(), key=len))",
                          f"{e(STR, d)}.removeprefix({e(STR, d)})", f"{e(STR, d)}.expandtabs(4)",
                          f"repr(({e(INT, d)}, None, {e(BOOL, d)}))", f"({e(STR, d)}.splitlines() or [''])[0]"])

    def e_list(self, d):
        e = self.expr
        c = self.r.randint(0, 10)
        if c == 0:
            return f"[{e(INT, d)}, {e(INT, d)}]"
        if c == 1:
            return f"({e(LST, d)} + {e(LST, d)})"
        if c == 2:
            return f"sorted({e(LST, d)})"
        if c == 3:
            return f"[x {self.pick(['*', '+', '-', '//', '%'])} {self.r.randint(1, 3)} for x in {e(LST, d)} if x {self.pick(['>', '<', '!='])} {e(INT, d)}]"
        if c == 4:
            return f"{e(LST, d)}[{e(INT, d)}:{e(INT, d)}]"
        if c == 5:
            return f"list(range({self.r.randint(-2, 3)}, {e(INT, d)}, {self.pick(['1', '2', '-1', '3'])}))[:6]"
        if c == 6:
            return f"[len(w) for w in {e(STR, d)}.split()]"
        if c == 7:
            return f"list(reversed({e(LST, d)}))"
        if c == 8:
            return f"sorted({e(DCT, d)}.values())"
        if c == 9:
            return f"[i * v for i, v in enumerate({e(LST, d)})]"
        if self.r.random() < 0.5:
            return f"[a - b for a, b in zip({e(LST, d)}, {e(LST, d)})]"
        return self.pick([f"sorted({e(LST, d)}, key=lambda x: (x % 3, -x))", f"list(map(lambda x: x * 2, {e(LST, d)}))",
                          f"list(filter(None, {e(LST, d)}))", f"[*{e(LST, d)}, *{e(LST, d)}]", f"sorted(set({e(LST, d)}))",
                          f"list(dict.fromkeys({e(LST, d)}))", f"({e(LST, d)} * 2)[:7]", f"sorted({e(DCT, d)}, reverse=True)",
                          f"[k for k, v in sorted({e(DCT, d)}.items(), key=lambda kv: kv[1])]",
                          f"list(range(len({e(STR, d)})))[::2]", f"[x for x in {e(LST, d)} if x not in {e(LST, d)}]",
                          f"sorted({e(LST, d)}, key=abs, reverse={e(BOOL, d)})",
                          f"[max(t) for t in zip({e(LST, d)}, {e(LST, d)})]"])

    def e_dict(self, d):
        e = self.expr
        c = self.r.randint(0, 4)
        if c == 0:
            return f"{{{e(STR, d)}: {e(INT, d)}}}"
        if c == 1:
            return f"{{**{e(DCT, d)}, **{e(DCT, d)}}}"
        if c == 2:
            return f"{{k: v * 2 for k, v in {e(DCT, d)}.items() if v {self.pick(['>', '<'])} {e(INT, d)}}}"
        if c == 3:
            return f"dict(zip({e(STR, d)}.split(), {e(LST, d)}))"
        return f"{{str(x): x for x in {e(LST, d)}}}"

    # ---- statements --------------------------------------------------
    def stmts(self, ind, n, depth=0):
        out = []
        for _ in range(n):
            out += self.extra_stmt(ind) if self.r.random() < 0.2 else self.stmt(ind, depth)
        return out

    def stmt(self, ind, depth):
        p = " " * ind
        c = self.r.randint(0, 11 if depth < 2 else 5)
        if c <= 2:
            t = self.pick([INT, STR, LST, DCT, FLT, BOOL])
            existing = self.var(t)
            if existing and self.r.random() < 0.4:
                return [f"{p}{existing} = {self.expr(t)}"]
            name, t = self.fresh(t)
            line = f"{p}{name} = {self.expr(t)}"
            self.vars[name] = t
            return [line]
        if c == 3:
            v = self.var(INT)
            if v:
                return [f"{p}{v} {self.pick(['+=', '-=', '*=', '//=', '%='])} {self.pick(['2', '3', '-1', self.expr(INT, 3)])}"]
            v = self.var(STR)
            return [f"{p}{v} += {self.expr(STR)}"] if v else []
        if c == 4:
            v = self.var(LST)
            if not v:
                return []
            m = self.r.randint(0, 6)
            return [p + [f"{v}.append({self.expr(INT)})", f"{v}.extend({self.expr(LST)})",
                         f"{v}.insert({self.expr(INT)}, {self.expr(INT)})", f"{v}.sort(reverse={self.expr(BOOL)})",
                         f"{v}.reverse()", f"{v}.pop()", f"{v}[{self.expr(INT)}] = {self.expr(INT)}"][m]]
        if c == 5:
            v = self.var(DCT)
            if not v:
                return []
            m = self.r.randint(0, 3)
            return [p + [f"{v}[{self.expr(STR)}] = {self.expr(INT)}", f"{v}.pop({self.expr(STR)}, None)",
                         f"{v}.setdefault({self.expr(STR)}, {self.expr(INT)})", f"{v}.update({self.expr(DCT)})"][m]]
        saved = dict(self.vars)
        if c in (6, 7):
            out = [f"{p}if {self.expr(BOOL)}:"] + (self.stmts(ind + 4, 2, depth + 1) or [f"{p}    pass"])
            # Names bound in the branch stay visible now and then, so reads of
            # unbound locals are generated too.
            if self.r.random() < 0.8:
                self.vars = dict(saved)
            if self.r.random() < 0.6:
                out += [f"{p}else:"] + (self.stmts(ind + 4, 2, depth + 1) or [f"{p}    pass"])
            self.vars = dict(saved)
            return out
        if c == 8:
            name, _ = self.fresh(INT)
            src = self.pick([self.expr(LST), f"range({self.r.randint(0, 5)})"])
            self.vars[name] = INT
            body = self.stmts(ind + 4, 2, depth + 1) or [f"{p}    pass"]
            if self.r.random() < 0.3:
                body.append(f"{p}    if {self.expr(BOOL)}:\n{p}        {self.pick(['break', 'continue'])}")
            self.vars = dict(saved)
            return [f"{p}for {name} in {src}:"] + body
        if c == 9:
            name, _ = self.fresh(STR)
            src = self.expr(STR)
            self.vars[name] = STR
            body = self.stmts(ind + 4, 2, depth + 1) or [f"{p}    pass"]
            self.vars = dict(saved)
            return [f"{p}for {name} in {src}[:5]:"] + body
        if c == 10:
            body = self.stmts(ind + 4, 2, depth + 1) or [f"{p}    pass"]
            self.vars = dict(saved)
            exc = self.pick(["ValueError", "IndexError", "KeyError", "ZeroDivisionError", "TypeError", "(ValueError, IndexError)", "Exception"])
            handler = self.stmts(ind + 4, 1, depth + 1) or [f"{p}    pass"]
            self.vars = dict(saved)
            return [f"{p}try:"] + body + [f"{p}except {exc}:"] + handler
        if c == 11:
            name, _ = self.fresh(INT)
            self.vars = dict(saved)
            return [f"{p}{name} = 0", f"{p}while {name} < {self.r.randint(0, 4)}:", f"{p}    {name} += 1"] + self.stmts(ind + 4, 1, depth + 1)
        return []

    def extra_stmt(self, ind):
        p = " " * ind
        c = self.r.randint(0, 7)
        a, b = self.var(INT), self.var(LST)
        if c == 0 and a:
            other = self.var(INT) or "0"
            return [f"{p}{a}, {other} = {other}, {a}"]
        if c == 1:
            v = self.var(DCT)
            return [f"{p}del {v}[{self.expr(STR)}]"] if v else []
        if c == 2:
            return [f"{p}assert {self.expr(BOOL)}, {self.expr(STR)}"]
        if c == 3:
            return [f"{p}if {self.expr(BOOL)}:", f"{p}    raise {self.pick(['ValueError', 'KeyError', 'TypeError'])}({self.expr(STR)})"]
        if c == 4:
            name, _ = self.fresh(INT)
            body = self.expr(INT)
            self.vars[name] = INT
            return [f"{p}def h{self.n}(k):", f"{p}    return k + {body}", f"{p}{name} = h{self.n}({self.expr(INT)})"]
        if c == 5 and b:
            return [f"{p}{b} += {self.expr(LST)}"]
        if c == 6:
            name, _ = self.fresh(INT)
            self.vars[name] = INT
            return [f"{p}{name} = 0", f"{p}while True:", f"{p}    {name} += 1",
                    f"{p}    if {name} > {self.r.randint(0, 3)}:", f"{p}        break"]
        if c == 7:
            name, _ = self.fresh(LST)
            self.vars[name] = LST
            n2, _ = self.fresh(INT)
            return [f"{p}{name} = []", f"{p}for {n2}, w in enumerate({self.expr(STR)}.split()):",
                    f"{p}    {name}.append({n2} * len(w))"]
        return []

    def function(self, idx):
        self.vars = {}
        self.n = 0
        params = []
        for i in range(self.r.randint(0, 3)):
            t = self.pick([INT, INT, STR, STR, LST, DCT, FLT])
            name = f"p{i}"
            params.append((name, t))
            self.vars[name] = t
        body = self.stmts(4, self.r.randint(1, 5))
        rt = self.pick([INT, STR, LST, DCT, BOOL, FLT, "tuple"])
        if rt == "tuple":
            body.append(f"    return ({self.expr(INT)}, {self.expr(STR)}, sorted({{{self.expr(INT)}, {self.expr(INT)}}}), None)")
        else:
            body.append(f"    return {self.expr(rt)}")
        src = f"def f{idx}({', '.join(n for n, _ in params)}):\n" + "\n".join(body)
        cases = []
        for _ in range(3):
            args = []
            for _, t in params:
                args.append(self.arg(t))
            cases.append((f"f{idx}", args))
        return src, cases

    def arg(self, t):
        r = self.r
        return {
            INT: lambda: r.choice([0, 1, -1, 2, 3, 7, 10, -4, 100]),
            FLT: lambda: r.choice([0.0, 0.5, -1.5, 2.25, 10.0, 1e-3, 3.14159]),
            STR: lambda: r.choice(["", "a", "Hello World", " pad ", "x,y,z", "123", "MiXeD", "ß", "a\nb"]),
            LST: lambda: r.sample(range(-4, 10), r.randint(0, 5)),
            DCT: lambda: {k: r.randint(-3, 6) for k in r.sample("abcde", r.randint(0, 4))},
        }[t]()


def main():
    seed, n = int(sys.argv[1]), int(sys.argv[2])
    g = Gen(random.Random(seed))
    srcs, cases = [], []
    for i in range(n):
        s, c = g.function(i)
        srcs.append(s)
        cases += c
    print("\n\n".join(srcs))
    print()
    print("CASES = " + repr(cases))


if __name__ == "__main__":
    main()
