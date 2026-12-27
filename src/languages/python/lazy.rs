//! Names a module gives through its own `__getattr__(name)` (PEP 562).
//!
//! ```python
//! _EXPORTS = {"load": ".reader"}
//!
//! def __getattr__(name):
//!     if name not in _EXPORTS:
//!         raise AttributeError(name)
//!     value = getattr(import_module(_EXPORTS[name], __name__), name)
//!     globals()[name] = value
//!     return value
//! ```
//!
//! `from package import load` is then `package.reader.load`, but nothing in
//! the module binds `load`. The function is run here for each name that may
//! be meant, over the literal tables of the module, and what it gives is
//! written as an import at the end of the module's text, so that the call
//! graph, the flow of values and the evaluator read it like any other
//! import. No code is executed: what these few forms do not cover gives no
//! name.

use super::{ParsedModule, enums};
use crate::fast::HashMap;
use ruff_python_ast::{
    BoolOp, CmpOp, Comprehension, Expr, ModModule, Operator, Pattern, Stmt, UnaryOp,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::rc::Rc;

/// The most steps spent on one module.
const MAX_STEPS: u32 = 2_000_000;
/// The most names one module gives.
const MAX_NAMES: usize = 5_000;
const MAX_DEPTH: u32 = 40;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Unknown,
    None,
    Bool(bool),
    Str(Rc<str>),
    /// A tuple, a list or a set.
    Items(Rc<Vec<Value>>),
    Dict(Rc<Vec<(Value, Value)>>),
    /// An imported module, by its absolute name.
    Module(Rc<str>),
    /// A name of another module.
    Member(Rc<str>, Rc<str>),
    /// A name of this module.
    Own(Rc<str>),
}

impl Value {
    fn str(s: &str) -> Value {
        Value::Str(s.into())
    }

    fn truth(&self) -> Option<bool> {
        Some(match self {
            Value::Unknown | Value::Own(_) | Value::Member(..) => return None,
            Value::None => false,
            Value::Bool(b) => *b,
            Value::Str(s) => !s.is_empty(),
            Value::Items(i) => !i.is_empty(),
            Value::Dict(d) => !d.is_empty(),
            Value::Module(_) => true,
        })
    }

    /// Whether two values are equal, when both are known.
    fn same(&self, other: &Value) -> Option<bool> {
        let plain = |v: &Value| matches!(v, Value::None | Value::Bool(_) | Value::Str(_));
        match (self, other) {
            (Value::Unknown, _) | (_, Value::Unknown) => None,
            (a, b) if plain(a) || plain(b) => match (plain(a), plain(b)) {
                (true, true) => Some(a == b),
                _ if matches!(a, Value::Own(_) | Value::Member(..))
                    || matches!(b, Value::Own(_) | Value::Member(..)) =>
                {
                    None
                }
                _ => Some(false),
            },
            (a, b) if a == b => Some(true),
            _ => None,
        }
    }

    fn items(&self) -> Option<Vec<Value>> {
        match self {
            Value::Items(i) => Some(i.to_vec()),
            Value::Dict(d) => Some(d.iter().map(|(k, _)| k.clone()).collect()),
            _ => None,
        }
    }

    fn entry(&self, key: &Value) -> Option<Value> {
        let Value::Dict(d) = self else { return None };
        // The last of equal keys counts.
        let found = d.iter().rev().find(|(k, _)| k == key);
        found.map(|(_, v)| v.clone())
    }
}

/// How a block ends.
enum End {
    Next,
    Return(Value),
    Raise,
    /// Something this reader does not know.
    Stuck,
    Break,
    Continue,
}

type Env = HashMap<String, Value>;

struct Reader<'m> {
    name: &'m str,
    package: bool,
    ast: &'m ModModule,
    /// What the statements of the module bind (the last assignment, the
    /// imports, the functions and classes).
    bound: BTreeMap<&'m str, Bound<'m>>,
    imports: BTreeMap<String, String>,
    /// What imports under `if TYPE_CHECKING:` say the names are. They do
    /// not run.
    declared: BTreeMap<String, String>,
    known: BTreeMap<&'m str, Value>,
    modules: &'m BTreeMap<String, ParsedModule>,
    steps: u32,
}

#[derive(Clone, Copy)]
enum Bound<'m> {
    Value(&'m Expr),
    Other,
}

/// What the `__getattr__` of a module gives.
#[derive(Default)]
pub(super) struct Exports {
    /// The statements that bind the names, to add to the module.
    pub lines: String,
    /// Whether they are all it gives to the analyzed code.
    pub all: bool,
}

/// What the modules with a `__getattr__` give through it.
pub(super) fn exports(modules: &BTreeMap<String, ParsedModule>) -> BTreeMap<String, Exports> {
    let named = modules.iter().filter(|(name, _)| !name.is_empty());
    let (lazy, other): (Vec<_>, Vec<_>) = named
        .map(|(name, m)| (name.as_str(), m))
        .partition(|(_, m)| m.text.contains("__getattr__"));
    let mut out = declared_exports(&other, modules);
    if lazy.is_empty() {
        return out;
    }
    let none = Asked::new();
    let mut asked: Option<BTreeMap<String, Asked>> = None;
    for (name, m) in lazy {
        let mut r = Reader::new(name, m, modules);
        let mut lines = String::new();
        let mut all = true;
        if let Some(def) = r.getattr() {
            let asked = asked.get_or_insert_with(|| imported_names(modules).0);
            let asked = asked.get(name).unwrap_or(&none);
            let mut names = own_strings(&m.ast);
            names.extend(asked.keys().cloned());
            for (count, n) in names.iter().enumerate() {
                if count == MAX_NAMES {
                    all = false;
                    break;
                }
                if r.bound.contains_key(n.as_str()) || r.imports.contains_key(n) {
                    continue;
                }
                // `from package import reader`: the submodule.
                if modules.contains_key(&format!("{name}.{n}")) {
                    continue;
                }
                let line = match r.export(def, n) {
                    End::Return(v) => r.line(n, &v),
                    End::Raise => continue,
                    _ => None,
                }
                .or_else(|| {
                    // Not followed: it is what the module tells type
                    // checkers, for a name other modules ask for.
                    let of = r.declared.get(n).filter(|_| asked.contains_key(n))?;
                    let (module, name) = of.rsplit_once('.')?;
                    r.line(n, &Value::Member(module.into(), name.into()))
                });
                match (line, asked.get(n)) {
                    (Some(line), _) => lines.push_str(&line),
                    (None, None) => {}
                    (None, Some(imported)) => {
                        all = false;
                        // A value the function computes. (The call graph has
                        // `package.name` as a call of it.)
                        if *imported && identifier(n) {
                            let _ = writeln!(lines, "{n} = __getattr__({n:?})");
                        }
                    }
                }
            }
        } else {
            all = false;
            for (n, v) in r.attached() {
                if !r.bound.contains_key(n.as_str())
                    && let Some(line) = r.line(&n, &v)
                {
                    lines.push_str(&line);
                }
            }
        }
        if all || !lines.is_empty() {
            out.insert(name.to_owned(), Exports { lines, all });
        }
    }
    out
}

/// What modules give that put another object in their place, one that
/// imports each name when it is first read:
///
/// ```python
/// if TYPE_CHECKING:
///     from .reader import load
/// else:
///     sys.modules[__name__] = _LazyModule(__name__, globals()["__file__"], _NAMES)
/// ```
///
/// How such an object finds a name is not followed. A name that nothing in
/// the module binds and that running code takes from it is what the module
/// tells type checkers.
fn declared_exports(
    others: &[(&str, &ParsedModule)],
    modules: &BTreeMap<String, ParsedModule>,
) -> BTreeMap<String, Exports> {
    let mut out = BTreeMap::new();
    let mut asked = None;
    for (name, m) in others {
        if !m.text.contains("TYPE_CHECKING") || !replaces_itself(&m.ast) {
            continue;
        }
        let r = Reader::new(name, m, modules);
        if r.declared.is_empty() {
            continue;
        }
        let asked = asked.get_or_insert_with(|| imported_names(modules).1);
        let mut lines = String::new();
        for n in asked.get(*name).into_iter().flatten() {
            if r.bound.contains_key(n.as_str())
                || r.imports.contains_key(n)
                || modules.contains_key(&format!("{name}.{n}"))
            {
                continue;
            }
            let of = r.declared.get(n).and_then(|of| of.rsplit_once('.'));
            if let Some((module, of)) = of
                && let Some(line) = r.line(n, &Value::Member(module.into(), of.into()))
            {
                lines.push_str(&line);
            }
        }
        if !lines.is_empty() {
            out.insert((*name).to_owned(), Exports { lines, all: false });
        }
    }
    out
}

/// Whether the statements of a module may put another object in its place:
/// they set `sys.modules[__name__]`, or give the name of the module to a
/// call with more than that.
fn replaces_itself(ast: &ModModule) -> bool {
    let own = |e: &Expr| e.as_name_expr().is_some_and(|n| n.id == "__name__");
    enums::statements_of(&ast.body)
        .into_iter()
        .any(|s| match s {
            Stmt::Assign(a) => {
                a.targets.iter().any(|t| {
                    t.as_subscript_expr().is_some_and(|s| {
                        own(&s.slice) && enums::dotted(&s.value) == Some(vec!["sys", "modules"])
                    })
                }) || gives_name(&a.value, own)
            }
            Stmt::Expr(e) => gives_name(&e.value, own),
            _ => false,
        })
}

fn gives_name(e: &Expr, own: impl Fn(&Expr) -> bool) -> bool {
    e.as_call_expr()
        .is_some_and(|c| c.arguments.len() > 1 && c.arguments.args.iter().any(own))
}

fn identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !keyword(s)
}

fn keyword(s: &str) -> bool {
    matches!(
        s,
        "False"
            | "None"
            | "True"
            | "and"
            | "as"
            | "assert"
            | "async"
            | "await"
            | "break"
            | "class"
            | "continue"
            | "def"
            | "del"
            | "elif"
            | "else"
            | "except"
            | "finally"
            | "for"
            | "from"
            | "global"
            | "if"
            | "import"
            | "in"
            | "is"
            | "lambda"
            | "nonlocal"
            | "not"
            | "or"
            | "pass"
            | "raise"
            | "return"
            | "try"
            | "while"
            | "with"
            | "yield"
    )
}

fn dunder(s: &str) -> bool {
    s.len() > 4 && s.starts_with("__") && s.ends_with("__")
}

/// The text constants of a module that may be names.
fn own_strings(ast: &ModModule) -> BTreeSet<String> {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct Strings(BTreeSet<String>);
    impl<'a> Visitor<'a> for Strings {
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::StringLiteral(s) = e {
                let s = s.value.to_str();
                if identifier(s) && !dunder(s) {
                    self.0.insert(s.to_owned());
                }
            }
            walk_expr(self, e);
        }
    }
    let mut v = Strings(BTreeSet::new());
    v.visit_body(&ast.body);
    v.0
}

/// The names other modules take from a module: whether one does it with
/// `from package import name`, or all with `package.name`.
type Asked = BTreeMap<String, bool>;

/// The names other modules take from each module, and those of them that
/// code which runs takes: not in `if TYPE_CHECKING:`, not in annotations.
type Names = (BTreeMap<String, Asked>, BTreeMap<String, BTreeSet<String>>);

fn imported_names(modules: &BTreeMap<String, ParsedModule>) -> Names {
    use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
    struct Uses<'a> {
        module: &'a str,
        package: bool,
        /// Local name -> module or name it stands for, in any scope.
        aliases: HashMap<String, String>,
        /// `alias.name`, and whether that runs.
        attributes: Vec<(&'a str, &'a str, bool)>,
        /// How many blocks and annotations around do not run.
        idle: u32,
        out: Names,
    }
    impl<'a> Visitor<'a> for Uses<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            for (local, target) in enums::import_aliases(self.module, self.package, stmt) {
                if let (Some((m, n)), Stmt::ImportFrom(_)) = (target.rsplit_once('.'), stmt) {
                    let of = self.out.0.entry(m.to_owned()).or_default();
                    of.insert(n.to_owned(), true);
                    if self.idle == 0 {
                        let of = self.out.1.entry(m.to_owned()).or_default();
                        of.insert(n.to_owned());
                    }
                }
                self.aliases.insert(local, target);
            }
            match stmt {
                Stmt::If(s) if type_checking(&s.test) => {
                    self.idle += 1;
                    self.visit_body(&s.body);
                    self.idle -= 1;
                    for clause in &s.elif_else_clauses {
                        self.visit_elif_else_clause(clause);
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_annotation(&mut self, e: &'a Expr) {
            self.idle += 1;
            self.visit_expr(e);
            self.idle -= 1;
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            if let Expr::Attribute(a) = e
                && let Expr::Name(n) = a.value.as_ref()
            {
                let runs = self.idle == 0;
                self.attributes.push((n.id.as_str(), a.attr.as_str(), runs));
            }
            walk_expr(self, e);
        }
    }
    let mut out = Names::default();
    for (name, m) in modules {
        let mut v = Uses {
            module: name,
            package: enums::is_package(m),
            aliases: HashMap::default(),
            attributes: Vec::new(),
            idle: 0,
            out: std::mem::take(&mut out),
        };
        v.visit_body(&m.ast.body);
        for (n, attr, runs) in &v.attributes {
            if let Some(t) = v.aliases.get(*n)
                && modules.contains_key(t)
                && !dunder(attr)
            {
                let of = v.out.0.entry(t.clone()).or_default();
                of.entry((*attr).to_owned()).or_insert(false);
                if *runs {
                    let of = v.out.1.entry(t.clone()).or_default();
                    of.insert((*attr).to_owned());
                }
            }
        }
        out = v.out;
    }
    out
}

fn type_checking(test: &Expr) -> bool {
    enums::dotted(test).is_some_and(|p| p.last() == Some(&"TYPE_CHECKING"))
}

/// The statements of a module that run when it is imported, in blocks too,
/// and the imports in `if TYPE_CHECKING:`, which do not.
fn run_and_declared(body: &[Stmt]) -> (Vec<&Stmt>, Vec<&Stmt>) {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    #[derive(Default)]
    struct All<'a>(Vec<&'a Stmt>, Vec<&'a Stmt>);
    impl<'a> StatementVisitor<'a> for All<'a> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            self.0.push(stmt);
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::If(s) if type_checking(&s.test) => {
                    let import = |s: &&Stmt| matches!(s, Stmt::Import(_) | Stmt::ImportFrom(_));
                    self.1.extend(s.body.iter().filter(import));
                    for clause in &s.elif_else_clauses {
                        self.visit_body(&clause.body);
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut all = All::default();
    all.visit_body(body);
    (all.0, all.1)
}

impl<'m> Reader<'m> {
    fn new(
        name: &'m str,
        m: &'m ParsedModule,
        modules: &'m BTreeMap<String, ParsedModule>,
    ) -> Reader<'m> {
        let package = enums::is_package(m);
        let mut bound = BTreeMap::new();
        let mut imports = BTreeMap::new();
        let (run, typing) = run_and_declared(&m.ast.body);
        let declared = typing
            .into_iter()
            .flat_map(|s| enums::import_aliases(name, package, s))
            .collect();
        for s in run {
            match s {
                Stmt::Assign(a) => {
                    for t in &a.targets {
                        match t {
                            Expr::Name(n) => {
                                bound.insert(n.id.as_str(), Bound::Value(&a.value));
                            }
                            Expr::Tuple(t) => {
                                for n in t.elts.iter().filter_map(Expr::as_name_expr) {
                                    bound.insert(n.id.as_str(), Bound::Other);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Stmt::AnnAssign(a) => {
                    if let (Expr::Name(n), Some(v)) = (a.target.as_ref(), &a.value) {
                        bound.insert(n.id.as_str(), Bound::Value(v));
                    }
                }
                Stmt::AugAssign(a) => {
                    if let Expr::Name(n) = a.target.as_ref() {
                        bound.insert(n.id.as_str(), Bound::Other);
                    }
                }
                Stmt::For(f) => {
                    if let Expr::Name(n) = f.target.as_ref() {
                        bound.insert(n.id.as_str(), Bound::Other);
                    }
                }
                Stmt::FunctionDef(f) => {
                    bound.insert(f.name.id.as_str(), Bound::Other);
                }
                Stmt::ClassDef(c) => {
                    bound.insert(c.name.id.as_str(), Bound::Other);
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => {
                    imports.extend(enums::import_aliases(name, package, s));
                }
                _ => {}
            }
        }
        Reader {
            name,
            package,
            ast: &m.ast,
            bound,
            imports,
            declared,
            known: BTreeMap::new(),
            modules,
            steps: 0,
        }
    }

    /// The module's own `__getattr__`.
    fn getattr(&self) -> Option<&'m ruff_python_ast::StmtFunctionDef> {
        let all = enums::statements_of(&self.ast.body);
        let mut defs = all.into_iter().filter_map(|s| match s {
            Stmt::FunctionDef(f) if f.name.id.as_str() == "__getattr__" => Some(f),
            _ => None,
        });
        defs.next_back()
    }

    /// `__getattr__, __dir__, __all__ = lazy_loader.attach(__name__, ...)`.
    fn attached(&mut self) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        for s in &self.ast.body {
            let Stmt::Assign(a) = s else { continue };
            let ([Expr::Tuple(t)], Expr::Call(c)) = (a.targets.as_slice(), a.value.as_ref()) else {
                continue;
            };
            let first = t.elts.first().and_then(Expr::as_name_expr);
            if first.is_none_or(|n| n.id.as_str() != "__getattr__") {
                continue;
            }
            let given = |i: usize, name: &str| {
                let k = c.arguments.keywords.iter();
                let mut k = k.filter(|k| k.arg.as_ref().is_some_and(|a| a.id.as_str() == name));
                k.next().map(|k| &k.value).or(c.arguments.args.get(i))
            };
            let mut env = Env::default();
            if let Some(e) = given(1, "submodules")
                && let Some(items) = self.eval(e, &mut env, 0).items()
            {
                for i in items {
                    if let Value::Str(s) = i {
                        out.push((s.to_string(), Value::Module(self.join(&s))));
                    }
                }
            }
            if let Some(e) = given(2, "submod_attrs")
                && let Value::Dict(d) = self.eval(e, &mut env, 0)
            {
                for (m, names) in d.iter() {
                    let (Value::Str(m), Some(names)) = (m, names.items()) else {
                        continue;
                    };
                    for n in names {
                        if let Value::Str(n) = n {
                            out.push((n.to_string(), Value::Member(self.join(m), n)));
                        }
                    }
                }
            }
        }
        out
    }

    fn join(&self, sub: &str) -> Rc<str> {
        let sub = sub.trim_start_matches('.');
        format!("{}.{sub}", self.name).into()
    }

    /// What `__getattr__(name)` gives.
    fn export(&mut self, def: &'m ruff_python_ast::StmtFunctionDef, name: &str) -> End {
        let Some(p) = def.parameters.iter_non_variadic_params().next() else {
            return End::Stuck;
        };
        let mut env = Env::default();
        env.insert(p.name().id.to_string(), Value::str(name));
        self.block(&def.body, &mut env, 0)
    }

    /// The statement that binds `name` to a value.
    fn line(&self, name: &str, v: &Value) -> Option<String> {
        if !identifier(name) {
            return None;
        }
        let dotted = |s: &str| s.split('.').all(identifier);
        let mut out = String::new();
        match v {
            Value::Module(m) if dotted(m) => writeln!(out, "import {m} as {name}").ok()?,
            Value::Member(m, a) if dotted(m) && identifier(a) => {
                let sub = format!("{m}.{a}");
                if self.modules.contains_key(&sub) {
                    writeln!(out, "import {sub} as {name}").ok()?;
                } else if **m == *self.name {
                    return None;
                } else {
                    writeln!(out, "from {m} import {a} as {name}").ok()?;
                }
            }
            Value::Own(o) if **o != *name && identifier(o) => writeln!(out, "{name} = {o}").ok()?,
            _ => return None,
        }
        Some(out)
    }

    fn block(&mut self, body: &'m [Stmt], env: &mut Env, depth: u32) -> End {
        for s in body {
            match self.stmt(s, env, depth) {
                End::Next => {}
                end => return end,
            }
        }
        End::Next
    }

    fn stmt(&mut self, s: &'m Stmt, env: &mut Env, depth: u32) -> End {
        self.steps += 1;
        if self.steps > MAX_STEPS || depth > MAX_DEPTH {
            return End::Stuck;
        }
        match s {
            Stmt::Return(r) => End::Return(match &r.value {
                // `return VERSION`: the name, whatever it holds.
                Some(v) => match v.as_name_expr().map(|n| n.id.as_str()) {
                    Some(n) if !env.contains_key(n) && self.bound.contains_key(n) => {
                        Value::Own(n.into())
                    }
                    _ => self.eval(v, env, depth + 1),
                },
                None => Value::None,
            }),
            Stmt::Raise(_) => End::Raise,
            Stmt::Break(_) => End::Break,
            Stmt::Continue(_) => End::Continue,
            Stmt::Assign(a) => {
                let v = self.eval(&a.value, env, depth + 1);
                for t in &a.targets {
                    bind(t, &v, env);
                }
                End::Next
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    let v = self.eval(v, env, depth + 1);
                    bind(&a.target, &v, env);
                }
                End::Next
            }
            Stmt::AugAssign(a) => {
                bind(&a.target, &Value::Unknown, env);
                End::Next
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                for (local, t) in enums::import_aliases(self.name, self.package, s) {
                    let v = self.imported(&t);
                    env.insert(local, v);
                }
                End::Next
            }
            Stmt::If(i) => {
                let mut tests: Vec<(Option<&'m Expr>, &'m [Stmt])> =
                    vec![(Some(&i.test), i.body.as_slice())];
                for c in &i.elif_else_clauses {
                    tests.push((c.test.as_ref(), c.body.as_slice()));
                }
                self.branches(&tests, env, depth + 1)
            }
            Stmt::Try(t) => match self.block(&t.body, env, depth + 1) {
                End::Next => {
                    let end = self.block(&t.orelse, env, depth + 1);
                    match (end, self.block(&t.finalbody, env, depth + 1)) {
                        (end, End::Next) => end,
                        (_, end) => end,
                    }
                }
                End::Raise => End::Stuck,
                end => end,
            },
            Stmt::With(w) => self.block(&w.body, env, depth + 1),
            Stmt::For(f) => {
                let over = self.eval(&f.iter, env, depth + 1);
                let Some(items) = over.items() else {
                    return End::Stuck;
                };
                for i in items {
                    bind(&f.target, &i, env);
                    match self.block(&f.body, env, depth + 1) {
                        End::Next | End::Continue => {}
                        End::Break => return End::Next,
                        end => return end,
                    }
                }
                self.block(&f.orelse, env, depth + 1)
            }
            Stmt::Match(m) => {
                let subject = self.eval(&m.subject, env, depth + 1);
                for c in &m.cases {
                    match pattern(&c.pattern, &subject, self, env, depth + 1) {
                        Some(true) if c.guard.is_none() => {
                            return self.block(&c.body, env, depth + 1);
                        }
                        Some(false) => {}
                        _ => return End::Stuck,
                    }
                }
                End::Next
            }
            // Calls for their effects (`warnings.warn(...)`), `global`.
            Stmt::Expr(_)
            | Stmt::Global(_)
            | Stmt::Pass(_)
            | Stmt::Assert(_)
            | Stmt::Delete(_)
            | Stmt::FunctionDef(_)
            | Stmt::ClassDef(_) => End::Next,
            _ => End::Stuck,
        }
    }

    /// `if`: of branches this reader cannot decide, the one that does not
    /// raise.
    fn branches(
        &mut self,
        tests: &[(Option<&'m Expr>, &'m [Stmt])],
        env: &mut Env,
        depth: u32,
    ) -> End {
        let Some(((test, body), rest)) = tests.split_first() else {
            return End::Next;
        };
        let known = match test {
            None => Some(true),
            Some(t) => self.eval(t, env, depth).truth(),
        };
        match known {
            Some(true) => self.block(body, env, depth),
            Some(false) => self.branches(rest, env, depth),
            None => {
                let mut then = env.clone();
                let a = self.block(body, &mut then, depth);
                let mut other = env.clone();
                let b = self.branches(rest, &mut other, depth);
                match (a, b) {
                    (End::Raise, b) => {
                        *env = other;
                        b
                    }
                    (a, End::Raise) => {
                        *env = then;
                        a
                    }
                    (End::Next, End::Next) => {
                        *env = then
                            .into_iter()
                            .map(|(k, v)| {
                                let same = other.get(&k) == Some(&v);
                                (k, if same { v } else { Value::Unknown })
                            })
                            .collect();
                        End::Next
                    }
                    (End::Return(a), End::Return(b)) if a == b => End::Return(a),
                    _ => End::Stuck,
                }
            }
        }
    }

    fn imported(&self, target: &str) -> Value {
        if self.modules.contains_key(target) {
            return Value::Module(target.into());
        }
        match target.rsplit_once('.') {
            Some((m, n)) => Value::Member(m.into(), n.into()),
            None => Value::Module(target.into()),
        }
    }

    /// The value of a name of the module.
    fn global(&mut self, name: &'m str, depth: u32) -> Value {
        if let Some(v) = self.known.get(name) {
            return v.clone();
        }
        match name {
            "__name__" => return Value::str(self.name),
            "__package__" => {
                let own = match self.package {
                    true => self.name,
                    false => self.name.rsplit_once('.').map_or("", |(p, _)| p),
                };
                return Value::str(own);
            }
            _ => {}
        }
        if let Some(t) = self.imports.get(name) {
            return self.imported(t);
        }
        let v = match self.bound.get(name).copied() {
            Some(Bound::Value(e)) => {
                // `TABLE = {**TABLE, ...}`
                self.known.insert(name, Value::Unknown);
                match self.eval(e, &mut Env::default(), depth + 1) {
                    v @ (Value::None | Value::Bool(_) | Value::Str(_)) => v,
                    v @ (Value::Items(_) | Value::Dict(_) | Value::Module(_)) => v,
                    _ => Value::Own(name.into()),
                }
            }
            Some(Bound::Other) => Value::Own(name.into()),
            None => Value::Unknown,
        };
        self.known.insert(name, v.clone());
        v
    }

    fn eval(&mut self, e: &'m Expr, env: &mut Env, depth: u32) -> Value {
        self.steps += 1;
        if self.steps > MAX_STEPS || depth > MAX_DEPTH {
            return Value::Unknown;
        }
        let d = depth + 1;
        match e {
            Expr::StringLiteral(s) => Value::str(s.value.to_str()),
            Expr::NoneLiteral(_) => Value::None,
            Expr::BooleanLiteral(b) => Value::Bool(b.value),
            Expr::Name(n) => match env.get(n.id.as_str()) {
                Some(v) => v.clone(),
                None => self.global(n.id.as_str(), d),
            },
            Expr::Tuple(ast) => self.items(&ast.elts, env, d),
            Expr::List(ast) => self.items(&ast.elts, env, d),
            Expr::Set(ast) => self.items(&ast.elts, env, d),
            Expr::Dict(ast) => {
                let mut out = Vec::with_capacity(ast.items.len());
                for i in &ast.items {
                    let v = self.eval(&i.value, env, d);
                    match &i.key {
                        Some(k) => out.push((self.eval(k, env, d), v)),
                        None => match v {
                            Value::Dict(more) => out.extend(more.iter().cloned()),
                            _ => return Value::Unknown,
                        },
                    }
                }
                Value::Dict(Rc::new(out))
            }
            Expr::DictComp(c) => {
                let mut out = Vec::new();
                let Some(key) = &c.key else {
                    return Value::Unknown;
                };
                let done = self.comprehension(&c.generators, env, d, &mut |r, env| {
                    let k = r.eval(key, env, d);
                    let v = r.eval(&c.value, env, d);
                    out.push((k, v));
                });
                match done {
                    true => Value::Dict(Rc::new(out)),
                    false => Value::Unknown,
                }
            }
            Expr::SetComp(c) => self.collected(&c.elt, &c.generators, env, d),
            Expr::ListComp(c) => self.collected(&c.elt, &c.generators, env, d),
            Expr::Generator(c) => self.collected(&c.elt, &c.generators, env, d),
            Expr::FString(f) => {
                let mut out = String::new();
                for part in f.value.elements() {
                    match part {
                        ruff_python_ast::InterpolatedStringElement::Literal(l) => {
                            out.push_str(&l.value);
                        }
                        ruff_python_ast::InterpolatedStringElement::Interpolation(i) => {
                            match self.eval(&i.expression, env, d) {
                                Value::Str(s)
                                    if i.format_spec.is_none() && i.conversion.is_none() =>
                                {
                                    out.push_str(&s);
                                }
                                _ => return Value::Unknown,
                            }
                        }
                    }
                }
                Value::Str(out.into())
            }
            Expr::BinOp(b) if b.op == Operator::Add => {
                match (self.eval(&b.left, env, d), self.eval(&b.right, env, d)) {
                    (Value::Str(a), Value::Str(b)) => Value::Str(format!("{a}{b}").into()),
                    (Value::Items(a), Value::Items(b)) => {
                        Value::Items(Rc::new(a.iter().chain(b.iter()).cloned().collect()))
                    }
                    _ => Value::Unknown,
                }
            }
            Expr::BinOp(b) if b.op == Operator::BitOr => {
                match (self.eval(&b.left, env, d), self.eval(&b.right, env, d)) {
                    (Value::Dict(a), Value::Dict(b)) => {
                        Value::Dict(Rc::new(a.iter().chain(b.iter()).cloned().collect()))
                    }
                    (Value::Items(a), Value::Items(b)) => {
                        Value::Items(Rc::new(a.iter().chain(b.iter()).cloned().collect()))
                    }
                    _ => Value::Unknown,
                }
            }
            Expr::UnaryOp(u) if u.op == UnaryOp::Not => {
                match self.eval(&u.operand, env, d).truth() {
                    Some(b) => Value::Bool(!b),
                    None => Value::Unknown,
                }
            }
            Expr::BoolOp(b) => {
                let stop = b.op == BoolOp::Or;
                let mut last = Value::Unknown;
                let mut unknown = false;
                for v in &b.values {
                    last = self.eval(v, env, d);
                    match last.truth() {
                        Some(t) if t == stop => {
                            return if unknown { Value::Bool(stop) } else { last };
                        }
                        Some(_) => {}
                        None => unknown = true,
                    }
                }
                if unknown { Value::Unknown } else { last }
            }
            Expr::If(i) => match self.eval(&i.test, env, d).truth() {
                Some(true) => self.eval(&i.body, env, d),
                Some(false) => self.eval(&i.orelse, env, d),
                None => Value::Unknown,
            },
            Expr::Named(n) => {
                let v = self.eval(&n.value, env, d);
                bind(&n.target, &v, env);
                v
            }
            Expr::Compare(c) => {
                let ([op], [left, right]) = (&*c.ops, &*c.operands) else {
                    return Value::Unknown;
                };
                let a = self.eval(left, env, d);
                let b = self.eval(right, env, d);
                let within = || -> Option<bool> {
                    if let (Value::Str(a), Value::Str(b)) = (&a, &b) {
                        return Some(b.contains(&**a));
                    }
                    let items = b.items()?;
                    let mut unknown = false;
                    for i in &items {
                        match a.same(i) {
                            Some(true) => return Some(true),
                            Some(false) => {}
                            None => unknown = true,
                        }
                    }
                    (!unknown).then_some(false)
                };
                let known = match op {
                    CmpOp::Eq | CmpOp::Is => a.same(&b),
                    CmpOp::NotEq | CmpOp::IsNot => a.same(&b).map(|x| !x),
                    CmpOp::In => within(),
                    CmpOp::NotIn => within().map(|x| !x),
                    _ => None,
                };
                known.map_or(Value::Unknown, Value::Bool)
            }
            Expr::Subscript(s) => {
                let of = self.eval(&s.value, env, d);
                if let Expr::NumberLiteral(n) = s.slice.as_ref()
                    && let ruff_python_ast::Number::Int(i) = &n.value
                    && let (Some(i), Value::Items(items)) = (i.as_usize(), &of)
                {
                    return items.get(i).cloned().unwrap_or(Value::Unknown);
                }
                let key = self.eval(&s.slice, env, d);
                if self.is_globals(&s.value) {
                    return self.named(&key, d);
                }
                match &s.value.as_ref() {
                    // `sys.modules[__name__]`
                    Expr::Attribute(a) if a.attr.as_str() == "modules" => match key {
                        Value::Str(s) => Value::Module(s),
                        _ => Value::Unknown,
                    },
                    _ => of.entry(&key).unwrap_or(Value::Unknown),
                }
            }
            Expr::Attribute(a) => match self.eval(&a.value, env, d) {
                Value::Module(m) => self.member(&m, a.attr.as_str()),
                _ => Value::Unknown,
            },
            Expr::Call(c) => self.call(c, env, d),
            _ => Value::Unknown,
        }
    }

    fn is_globals(&self, e: &Expr) -> bool {
        matches!(e, Expr::Call(c) if c.arguments.is_empty()
            && matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "globals"))
    }

    /// A name of this module given as text.
    fn named(&mut self, key: &Value, _depth: u32) -> Value {
        match key {
            Value::Str(s) => match self.imports.get(&**s) {
                Some(t) => self.imported(t),
                None if self.bound.contains_key(&**s) => Value::Own(s.clone()),
                None => Value::Unknown,
            },
            _ => Value::Unknown,
        }
    }

    fn member(&self, module: &str, name: &str) -> Value {
        if module == self.name {
            return match self.imports.get(name) {
                Some(t) => self.imported(t),
                None if self.bound.contains_key(name) => Value::Own(name.into()),
                None => Value::Unknown,
            };
        }
        let sub = format!("{module}.{name}");
        match self.modules.contains_key(&sub) {
            true => Value::Module(sub.into()),
            false => Value::Member(module.into(), name.into()),
        }
    }

    fn items(&mut self, elts: &'m [Expr], env: &mut Env, depth: u32) -> Value {
        let mut out = Vec::with_capacity(elts.len());
        for e in elts {
            match e {
                Expr::Starred(s) => match self.eval(&s.value, env, depth).items() {
                    Some(more) => out.extend(more),
                    None => return Value::Unknown,
                },
                e => out.push(self.eval(e, env, depth)),
            }
        }
        Value::Items(Rc::new(out))
    }

    fn collected(
        &mut self,
        elt: &'m Expr,
        generators: &'m [Comprehension],
        env: &mut Env,
        depth: u32,
    ) -> Value {
        let mut out = Vec::new();
        let done = self.comprehension(generators, env, depth, &mut |r, env| {
            out.push(r.eval(elt, env, depth));
        });
        match done {
            true => Value::Items(Rc::new(out)),
            false => Value::Unknown,
        }
    }

    fn comprehension(
        &mut self,
        generators: &'m [Comprehension],
        env: &mut Env,
        depth: u32,
        each: &mut dyn FnMut(&mut Self, &mut Env),
    ) -> bool {
        let Some((g, rest)) = generators.split_first() else {
            each(self, env);
            return true;
        };
        let Some(items) = self.eval(&g.iter, env, depth).items() else {
            return false;
        };
        for i in items {
            let mut inner = env.clone();
            bind(&g.target, &i, &mut inner);
            let mut keep = true;
            for c in &g.ifs {
                match self.eval(c, &mut inner, depth).truth() {
                    Some(true) => {}
                    Some(false) => keep = false,
                    None => return false,
                }
            }
            if keep && !self.comprehension(rest, &mut inner, depth, each) {
                return false;
            }
        }
        true
    }

    fn call(&mut self, c: &'m ruff_python_ast::ExprCall, env: &mut Env, d: u32) -> Value {
        let args = &c.arguments.args;
        let named = |name: &str| {
            let mut k = c.arguments.keywords.iter();
            k.find(|k| k.arg.as_ref().is_some_and(|a| a.id.as_str() == name))
                .map(|k| &k.value)
        };
        let (object, name) = match c.func.as_ref() {
            Expr::Name(n) => (None, n.id.as_str()),
            Expr::Attribute(a) => (Some(a.value.as_ref()), a.attr.as_str()),
            _ => return Value::Unknown,
        };
        match (name, args.first()) {
            ("import_module" | "__import__" | "_import_module", Some(m)) => {
                let Value::Str(m) = self.eval(m, env, d) else {
                    return Value::Unknown;
                };
                let level = m.chars().take_while(|c| *c == '.').count();
                if level == 0 {
                    return Value::Module(m);
                }
                let package = args.get(1).or_else(|| named("package"));
                let package = match package {
                    Some(p) => match self.eval(p, env, d) {
                        Value::Str(p) => p,
                        // `__spec__.parent`
                        _ => match self.global("__package__", d) {
                            Value::Str(p) => p,
                            _ => return Value::Unknown,
                        },
                    },
                    None => return Value::Unknown,
                };
                let mut base: Vec<&str> = package.split('.').collect();
                if level > base.len() {
                    return Value::Unknown;
                }
                base.truncate(base.len() + 1 - level);
                let rest = &m[level..];
                if !rest.is_empty() {
                    base.push(rest);
                }
                Value::Module(base.join(".").into())
            }
            ("getattr", Some(of)) if object.is_none() => {
                let Some(attr) = args.get(1) else {
                    return Value::Unknown;
                };
                match (self.eval(of, env, d), self.eval(attr, env, d)) {
                    (Value::Module(m), Value::Str(a)) => self.member(&m, &a),
                    _ => Value::Unknown,
                }
            }
            ("get", Some(key)) if let Some(o) = object => {
                let key = self.eval(key, env, d);
                if self.is_globals(o) {
                    return self.named(&key, d);
                }
                let of = self.eval(o, env, d);
                if !matches!(of, Value::Dict(_)) || matches!(key, Value::Unknown) {
                    return Value::Unknown;
                }
                match (of.entry(&key), args.get(1)) {
                    (Some(v), _) => v,
                    (None, Some(e)) => self.eval(e, env, d),
                    (None, None) => Value::None,
                }
            }
            ("items" | "keys" | "values", None) if let Some(o) = object => {
                let Value::Dict(of) = self.eval(o, env, d) else {
                    return Value::Unknown;
                };
                let each = of.iter().map(|(k, v)| match name {
                    "items" => Value::Items(Rc::new(vec![k.clone(), v.clone()])),
                    "keys" => k.clone(),
                    _ => v.clone(),
                });
                Value::Items(Rc::new(each.collect()))
            }
            ("startswith" | "endswith", Some(a)) if let Some(o) = object => {
                match (self.eval(o, env, d), self.eval(a, env, d)) {
                    (Value::Str(s), Value::Str(a)) => Value::Bool(match name {
                        "startswith" => s.starts_with(&*a),
                        _ => s.ends_with(&*a),
                    }),
                    _ => Value::Unknown,
                }
            }
            ("split" | "rsplit" | "partition" | "rpartition", Some(a)) if let Some(o) = object => {
                let (Value::Str(s), Value::Str(by)) = (self.eval(o, env, d), self.eval(a, env, d))
                else {
                    return Value::Unknown;
                };
                if by.is_empty() {
                    return Value::Unknown;
                }
                let halves = |found: Option<(&str, &str)>, whole: bool| match found {
                    Some((a, b)) if whole => {
                        vec![Value::str(a), Value::Str(by.clone()), Value::str(b)]
                    }
                    Some((a, b)) => vec![Value::str(a), Value::str(b)],
                    None => vec![Value::Str(s.clone())],
                };
                let once = matches!(args.get(1), Some(Expr::NumberLiteral(n))
                    if matches!(&n.value, ruff_python_ast::Number::Int(i) if i.as_u8() == Some(1)));
                let out = match name {
                    "partition" | "rpartition" if !s.contains(&*by) => return Value::Unknown,
                    "partition" => halves(s.split_once(&*by), true),
                    "rpartition" => halves(s.rsplit_once(&*by), true),
                    "split" if once => halves(s.split_once(&*by), false),
                    "rsplit" if once => halves(s.rsplit_once(&*by), false),
                    _ if args.len() == 1 => s.split(&*by).map(Value::str).collect(),
                    _ => return Value::Unknown,
                };
                Value::Items(Rc::new(out))
            }
            ("list" | "tuple" | "set" | "frozenset" | "sorted", Some(a)) if object.is_none() => {
                match self.eval(a, env, d).items() {
                    Some(i) => Value::Items(Rc::new(i)),
                    None => Value::Unknown,
                }
            }
            ("dict" | "MappingProxyType", Some(a)) => match self.eval(a, env, d) {
                v @ Value::Dict(_) if c.arguments.keywords.is_empty() => v,
                _ => Value::Unknown,
            },
            _ => Value::Unknown,
        }
    }
}

/// Binds the names of an assignment target.
fn bind(target: &Expr, v: &Value, env: &mut Env) {
    match target {
        Expr::Name(n) => {
            env.insert(n.id.to_string(), v.clone());
        }
        Expr::Tuple(ruff_python_ast::ExprTuple { elts, .. })
        | Expr::List(ruff_python_ast::ExprList { elts, .. }) => {
            let items = match v {
                Value::Items(i) if i.len() == elts.len() => Some(i),
                _ => None,
            };
            for (i, t) in elts.iter().enumerate() {
                bind(t, items.map_or(&Value::Unknown, |x| &x[i]), env);
            }
        }
        _ => {}
    }
}

/// Whether a `case` takes the value.
fn pattern<'m>(
    p: &'m Pattern,
    v: &Value,
    r: &mut Reader<'m>,
    env: &mut Env,
    depth: u32,
) -> Option<bool> {
    match p {
        Pattern::MatchValue(x) => {
            let x = r.eval(&x.value, env, depth);
            v.same(&x)
        }
        Pattern::MatchOr(o) => {
            let mut unknown = false;
            for p in &o.patterns {
                match pattern(p, v, r, env, depth) {
                    Some(true) => return Some(true),
                    Some(false) => {}
                    None => unknown = true,
                }
            }
            (!unknown).then_some(false)
        }
        Pattern::MatchAs(a) if a.pattern.is_none() => {
            if let Some(n) = &a.name {
                env.insert(n.id.to_string(), v.clone());
            }
            Some(true)
        }
        _ => None,
    }
}
