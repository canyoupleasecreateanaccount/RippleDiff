//! The keys of the containers a function looks its parameter up in
//! (`HANDLERS[kind]`, `self.codes.get(code)`, `name in NAMES`): the inputs
//! that reach an entry. An entry the versions write differently, or whose
//! function or class changed, is the one to try first.

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, Stmt, StmtFunctionDef};
use ruff_text_size::Ranged;

use crate::languages::python::enums::dotted;
use crate::languages::python::eval::{SimEnv, literal_default};
use crate::languages::python::flow::target_names;
use crate::languages::python::value::Value;
use crate::simulation::funcs::class_at;

/// Entries read of one container, and containers it is made from.
const MAX_ENTRIES: usize = 400;
const MAX_STEPS: usize = 4;

/// A key and what the code gives for it: its text and that of the
/// functions and classes it names.
pub(super) type Entry = (Value, u64);

/// The entries of the containers `def`, the function `symbol`, looks its
/// parameter `param` up in.
pub(super) fn looked_up(
    env: &dyn SimEnv,
    symbol: &str,
    def: &StmtFunctionDef,
    param: &str,
) -> Vec<Entry> {
    let mut found = Lookups {
        param,
        tables: Vec::new(),
    };
    found.visit_body(&def.body);
    let mut out = Tables {
        env,
        out: Vec::new(),
        seen: BTreeSet::new(),
    };
    let Some(module) = env.module_of(symbol) else {
        return Vec::new();
    };
    let scope = Scope {
        module,
        function: Some((symbol, def)),
    };
    for table in found.tables {
        out.expr(table, &scope, 0);
    }
    out.out
}

/// The containers a parameter is looked up in.
struct Lookups<'a> {
    param: &'a str,
    tables: Vec<&'a Expr>,
}

impl Lookups<'_> {
    /// The parameter, or a text made of it alone (`p.lower()`, `str(p)`).
    fn is_param(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(n) => n.id.as_str() == self.param,
            Expr::Call(c) if c.arguments.keywords.is_empty() => {
                match (&*c.func, &*c.arguments.args) {
                    (Expr::Attribute(a), []) => {
                        matches!(a.attr.as_str(), "lower" | "upper" | "strip" | "casefold")
                            && self.is_param(&a.value)
                    }
                    (Expr::Name(f), [x]) => {
                        matches!(f.id.as_str(), "str" | "int") && self.is_param(x)
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

impl<'a> Visitor<'a> for Lookups<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Subscript(s) if self.is_param(&s.slice) => self.tables.push(&s.value),
            Expr::Call(c) => {
                if let Expr::Attribute(a) = c.func.as_ref()
                    && matches!(a.attr.as_str(), "get" | "pop" | "index" | "count")
                    && c.arguments.args.first().is_some_and(|x| self.is_param(x))
                {
                    self.tables.push(&a.value);
                }
            }
            Expr::Compare(c) => {
                let mut left: &Expr = &c.operands[0];
                for (op, right) in c.ops.iter().zip(&c.operands[1..]) {
                    if matches!(op, ast::CmpOp::In | ast::CmpOp::NotIn) && self.is_param(left) {
                        self.tables.push(right);
                    }
                    left = right;
                }
            }
            _ => {}
        }
        walk_expr(self, e);
    }

    fn visit_stmt(&mut self, s: &'a Stmt) {
        // `for name, value in PAIRS: if name == p:`.
        if let Stmt::For(f) = s
            && let Some(first) = match f.target.as_ref() {
                Expr::Tuple(t) => t.elts.first(),
                other => Some(other),
            }
            && let Expr::Name(n) = first
            && compares(&f.body, n.id.as_str(), self.param)
        {
            self.tables.push(match f.iter.as_ref() {
                // `TABLE.items()`.
                Expr::Call(c) if c.arguments.args.is_empty() => match c.func.as_ref() {
                    Expr::Attribute(a) if matches!(a.attr.as_str(), "items" | "keys") => &a.value,
                    _ => &f.iter,
                },
                other => other,
            });
        }
        walk_stmt(self, s);
    }
}

/// Whether `body` compares the names `a` and `b` with each other.
fn compares(body: &[Stmt], a: &str, b: &str) -> bool {
    struct Pair<'a>(&'a str, &'a str, bool);
    impl Visitor<'_> for Pair<'_> {
        fn visit_expr(&mut self, e: &Expr) {
            if let Expr::Compare(c) = e {
                let is = |e: &Expr, n: &str| matches!(e, Expr::Name(x) if x.id.as_str() == n);
                self.2 |= c.operands.windows(2).any(|w| {
                    is(&w[0], self.0) && is(&w[1], self.1) || is(&w[0], self.1) && is(&w[1], self.0)
                });
            }
            walk_expr(self, e);
        }
    }
    let mut p = Pair(a, b, false);
    p.visit_body(body);
    p.2
}

/// Where names are looked up.
struct Scope<'a> {
    module: &'a str,
    function: Option<(&'a str, &'a StmtFunctionDef)>,
}

struct Tables<'e> {
    env: &'e dyn SimEnv,
    out: Vec<Entry>,
    /// Containers read, by full name.
    seen: BTreeSet<String>,
}

impl<'e> Tables<'e> {
    fn add(&mut self, key: &Expr, value: Option<&Expr>, scope: &Scope<'_>) {
        let known = match key {
            Expr::StringLiteral(s) => s.value.to_str().len() <= 200,
            Expr::NumberLiteral(_) | Expr::UnaryOp(_) => true,
            _ => false,
        };
        // A constant (`{conf.KIND: f}`).
        let named = || {
            let full = self.env.enums().resolve(scope.module, &dotted(key)?)?;
            let v = self.env.enums().constant(&full)?;
            matches!(v, Value::Str(_) | Value::Int(_)).then_some(v)
        };
        let key = match known {
            true => literal_default(key),
            false => named(),
        };
        let Some(key) = key else {
            return;
        };
        if self.out.len() >= MAX_ENTRIES || self.out.iter().any(|(k, _)| k.same(&key)) {
            return;
        }
        let mut hash = DefaultHasher::new();
        if let Some(v) = value {
            self.text(v, scope, &mut hash);
        }
        self.out.push((key, hash.finish()));
    }

    /// The source of `e` and of the functions and classes it names.
    fn text(&self, e: &Expr, scope: &Scope<'_>, hash: &mut DefaultHasher) {
        let Some(parsed) = self.env.parsed_module(scope.module) else {
            return;
        };
        for word in parsed.text[e.range()].split_whitespace() {
            word.hash(hash);
        }
        let mut names = Dotted(Vec::new());
        names.visit_expr(e);
        for parts in names.0 {
            let Some(full) = self.env.enums().resolve(scope.module, &parts) else {
                continue;
            };
            if let Some((def, _, m)) = self.env.function(&full) {
                m.text[def.range()].hash(hash);
            } else if let Some((class, m)) = class_at(self.env, &full) {
                m.text[class.range()].hash(hash);
            }
        }
    }

    /// The entries of the container `e` gives.
    fn expr(&mut self, e: &Expr, scope: &Scope<'_>, steps: usize) {
        if steps > MAX_STEPS {
            return;
        }
        match e {
            Expr::Dict(d) => {
                for item in &d.items {
                    match &item.key {
                        Some(k) => self.add(k, Some(&item.value), scope),
                        None => self.expr(&item.value, scope, steps + 1),
                    }
                }
            }
            Expr::List(ast::ExprList { elts, .. })
            | Expr::Tuple(ast::ExprTuple { elts, .. })
            | Expr::Set(ast::ExprSet { elts, .. }) => {
                for x in elts {
                    match x {
                        Expr::Starred(s) => self.expr(&s.value, scope, steps + 1),
                        // `("name", value)`.
                        Expr::Tuple(t) => {
                            if let Some(first) = t.elts.first() {
                                self.add(first, Some(x), scope);
                            }
                        }
                        x => self.add(x, None, scope),
                    }
                }
            }
            Expr::BinOp(b) => {
                self.expr(&b.left, scope, steps + 1);
                self.expr(&b.right, scope, steps + 1);
            }
            Expr::BoolOp(b) => b.values.iter().for_each(|v| self.expr(v, scope, steps + 1)),
            Expr::If(i) => {
                self.expr(&i.body, scope, steps + 1);
                self.expr(&i.orelse, scope, steps + 1);
            }
            Expr::Call(c) => {
                // `dict(a=1)`, `frozenset({...})`, `MappingProxyType(T)`,
                // `TABLE.keys()`.
                let name = dotted(&c.func).and_then(|p| p.last().copied());
                if name == Some("dict") {
                    for k in &c.arguments.keywords {
                        match &k.arg {
                            Some(arg) => {
                                let mut hash = DefaultHasher::new();
                                self.text(&k.value, scope, &mut hash);
                                self.out.push((Value::str(arg.as_str()), hash.finish()));
                            }
                            None => self.expr(&k.value, scope, steps + 1),
                        }
                    }
                }
                match c.func.as_ref() {
                    Expr::Attribute(a) if matches!(a.attr.as_str(), "keys" | "items" | "copy") => {
                        self.expr(&a.value, scope, steps + 1);
                    }
                    _ if name.is_some_and(|n| WRAPPERS.contains(&n)) => {
                        if let Some(x) = c.arguments.args.last() {
                            self.expr(x, scope, steps + 1);
                        }
                    }
                    _ => {}
                }
            }
            Expr::Name(_) | Expr::Attribute(_) => {
                if let Some(parts) = dotted(e) {
                    self.name(&parts, scope, steps);
                }
            }
            _ => {}
        }
    }

    /// The entries of the container the name `parts` holds.
    fn name(&mut self, parts: &[&str], scope: &Scope<'_>, steps: usize) {
        if let Some((symbol, def)) = scope.function {
            let mut names = def.parameters.iter().map(|p| p.name().as_str());
            // `self.codes`, `cls.codes`.
            if let [me, attr] = parts
                && self.env.is_method(symbol)
                && names.next() == Some(me)
                && let Some((class, _)) = symbol.rsplit_once('.')
            {
                return self.attribute(class, attr, steps);
            }
            if let [name] = parts {
                let is = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == *name);
                if binds(&def.body, &is) {
                    return self.held(&def.body, &is, scope, steps);
                }
            }
        }
        if let Some(full) = self.env.enums().resolve(scope.module, parts) {
            self.full(&full, steps);
        }
    }

    /// The entries of the module-level name or class attribute `full`.
    fn full(&mut self, full: &str, steps: usize) {
        let Some((owner, name)) = full.rsplit_once('.') else {
            return;
        };
        if self.env.parsed_module(owner).is_none() {
            return self.attribute(owner, name, steps);
        }
        let env = self.env;
        if let Some(parsed) = env.parsed_module(owner)
            && self.seen.insert(full.to_owned())
        {
            let scope = Scope {
                module: owner,
                function: None,
            };
            let is = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == name);
            self.held(&parsed.ast.body, &is, &scope, steps);
        }
    }

    /// The entries of the attribute `name` the class `class` gives its
    /// objects: in its body, or in its constructor.
    fn attribute(&mut self, class: &str, name: &str, steps: usize) {
        let env = self.env;
        for c in env.enums().line_of(class).unwrap_or_default() {
            if !self.seen.insert(format!("{c}.{name}")) {
                return;
            }
            let Some(module) = env.module_of(c) else {
                continue;
            };
            let before = self.out.len();
            if let Some((statement, _)) = class_at(env, c) {
                let scope = Scope {
                    module,
                    function: None,
                };
                let is = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == name);
                self.held(&statement.body, &is, &scope, steps);
            }
            let init = format!("{c}.__init__");
            if let Some((def, _, _)) = env.function(&init)
                && let Some(me) = def.parameters.iter().next().map(|p| p.name().as_str())
            {
                let is = |e: &Expr| {
                    matches!(e, Expr::Attribute(a) if a.attr.as_str() == name
                        && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == me))
                };
                let scope = Scope {
                    module,
                    function: Some((&init, def)),
                };
                self.held(&def.body, &is, &scope, steps);
            }
            if self.out.len() > before {
                return;
            }
        }
    }

    /// The entries statements of `body` put into what `is` names.
    fn held(&mut self, body: &[Stmt], is: &dyn Fn(&Expr) -> bool, scope: &Scope<'_>, steps: usize) {
        for s in body {
            match s {
                Stmt::Assign(a) => {
                    for t in &a.targets {
                        match t {
                            t if is(t) => self.expr(&a.value, scope, steps + 1),
                            Expr::Subscript(x) if is(&x.value) => {
                                self.set(&x.slice, &a.value, scope);
                            }
                            _ => {}
                        }
                    }
                }
                Stmt::AnnAssign(a) if is(&a.target) => {
                    if let Some(v) = &a.value {
                        self.expr(v, scope, steps + 1);
                    }
                }
                Stmt::AugAssign(a) if is(&a.target) => self.expr(&a.value, scope, steps + 1),
                Stmt::Expr(e) => {
                    if let Expr::Call(c) = e.value.as_ref()
                        && let Expr::Attribute(f) = c.func.as_ref()
                        && is(&f.value)
                    {
                        match (f.attr.as_str(), &*c.arguments.args) {
                            ("update" | "extend", [x]) => self.expr(x, scope, steps + 1),
                            ("append" | "add", [x]) => self.add(x, None, scope),
                            ("setdefault", [k, v]) => self.set(k, v, scope),
                            _ => {}
                        }
                    }
                }
                Stmt::If(i) => {
                    self.held(&i.body, is, scope, steps);
                    for c in &i.elif_else_clauses {
                        self.held(&c.body, is, scope, steps);
                    }
                }
                Stmt::Try(t) => {
                    self.held(&t.body, is, scope, steps);
                    self.held(&t.orelse, is, scope, steps);
                }
                Stmt::With(w) => self.held(&w.body, is, scope, steps),
                // `for name in NAMES: table[name] = f(name)`.
                Stmt::For(f) => {
                    let mut own = Vec::new();
                    target_names(&f.target, &mut own);
                    let by_name = f.body.iter().any(|s| match s {
                        Stmt::Assign(a) => a.targets.iter().any(|t| match t {
                            Expr::Subscript(x) if is(&x.value) => {
                                matches!(x.slice.as_ref(), Expr::Name(n) if own.contains(&n.id.as_str()))
                            }
                            _ => false,
                        }),
                        _ => false,
                    });
                    if by_name {
                        let items = match f.iter.as_ref() {
                            Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "enumerate") => {
                                c.arguments.args.first().unwrap_or(&f.iter)
                            }
                            other => other,
                        };
                        self.expr(items, scope, steps + 1);
                    }
                    self.held(&f.body, is, scope, steps);
                }
                _ => {}
            }
        }
    }

    /// `table[key] = value`: the last one counts.
    fn set(&mut self, key: &Expr, value: &Expr, scope: &Scope<'_>) {
        if let Some(k) = literal_default(key) {
            self.out.retain(|(x, _)| !x.same(&k));
        }
        self.add(key, Some(value), scope);
    }
}

/// Calls that give the entries of their last argument.
const WRAPPERS: &[&str] = &[
    "dict",
    "list",
    "set",
    "tuple",
    "frozenset",
    "sorted",
    "OrderedDict",
    "MappingProxyType",
    "defaultdict",
    "deque",
    "Counter",
];

/// Whether an assignment in `body` binds what `is` names.
fn binds(body: &[Stmt], is: &dyn Fn(&Expr) -> bool) -> bool {
    struct Find<'a>(&'a dyn Fn(&Expr) -> bool, bool);
    impl Visitor<'_> for Find<'_> {
        fn visit_stmt(&mut self, s: &Stmt) {
            match s {
                Stmt::Assign(a) => self.1 |= a.targets.iter().any(self.0),
                Stmt::AnnAssign(a) => self.1 |= (self.0)(&a.target),
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, s),
            }
        }
        fn visit_expr(&mut self, _: &Expr) {}
    }
    let mut f = Find(is, false);
    f.visit_body(body);
    f.1
}

/// The dotted names an expression reads.
struct Dotted<'a>(Vec<Vec<&'a str>>);

impl<'a> Visitor<'a> for Dotted<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        match dotted(e) {
            Some(parts) => self.0.push(parts),
            None => walk_expr(self, e),
        }
    }
}
