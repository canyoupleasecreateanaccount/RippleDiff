//! Whether two versions have the same code: of one function or class, and
//! of everything a run of a function can execute.
//!
//! Docstrings, annotations and formatting are not executed by a call, so
//! they do not count, as long as none of the code reads them (`f.__doc__`,
//! `typing.get_type_hints(f)`).

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::comparable::ComparableStmt;
use ruff_python_ast::visitor::transformer::{self, Transformer};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Decorator, Expr, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::{Cause, Cx, Name, State, class_source, name_of_module};
use crate::fast::HashMap;
use crate::languages::python::PythonSnapshot;
use crate::languages::python::changed_code::ChangedCode;
use crate::languages::python::enums;
use crate::languages::python::eval::{ReadNames, SimEnv, enclosing_function};
use crate::languages::python::flow::target_names;
use crate::languages::python::rebinding::{To, visit_at};
use crate::languages::python::value::Value;
use crate::model::{ChangedSymbol, EdgeKind, Impact, NodeKind};

/// How the source of a function or a class of the two versions compares.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Code {
    /// The same but for formatting and comments.
    Same,
    /// The same code: a docstring or an annotation differs.
    Described,
    Changed,
}

/// Leaves out of a definition what running it does not execute: docstrings,
/// annotations of local variables and those of functions nothing decorates
/// but what does not look at them (see `ignores_annotations`). An annotation
/// that calls something stays.
struct Executed<'e> {
    in_class: Cell<bool>,
    /// Where the names of decorators are looked up.
    env: &'e dyn SimEnv,
    module: &'e str,
}

fn drop_docstring(body: &mut ruff_python_ast::Suite) {
    if let Some(Stmt::Expr(e)) = body.first()
        && e.value.is_string_literal_expr()
    {
        body.remove(0);
    }
}

/// Decorators of Python that do not read the annotations of what they
/// decorate, as a decorator in general may.
const IGNORE_ANNOTATIONS: &[&str] = &[
    "abc.abstractmethod",
    "contextlib.asynccontextmanager",
    "contextlib.contextmanager",
    "functools.cache",
    "functools.cached_property",
    "functools.lru_cache",
    "functools.wraps",
    "typing.final",
    "typing.override",
    "typing_extensions.final",
    "typing_extensions.override",
];

impl Executed<'_> {
    fn ignores_annotations(&self, d: &Decorator) -> bool {
        let named = match &d.expression {
            Expr::Call(c) => &*c.func,
            e => e,
        };
        let full = match named {
            Expr::Name(n) => {
                let name = n.id.as_str();
                match name_of_module(self.env, self.module, name) {
                    Some(full) => full,
                    None => return matches!(name, "classmethod" | "property" | "staticmethod"),
                }
            }
            Expr::Attribute(a) => {
                let Expr::Name(of) = &*a.value else {
                    return false;
                };
                match name_of_module(self.env, self.module, of.id.as_str()) {
                    Some(module) => format!("{module}.{}", a.attr),
                    // `@size.setter` below the property `size`.
                    None => return matches!(a.attr.as_str(), "deleter" | "getter" | "setter"),
                }
            }
            _ => return false,
        };
        IGNORE_ANNOTATIONS.contains(&full.as_str())
    }
}

fn calls(e: &Expr) -> bool {
    struct Calls(bool);
    impl<'a> Visitor<'a> for Calls {
        fn visit_expr(&mut self, e: &'a Expr) {
            self.0 |= matches!(e, Expr::Call(_) | Expr::Named(_));
            walk_expr(self, e);
        }
    }
    let mut c = Calls(false);
    c.visit_expr(e);
    c.0
}

impl Transformer for Executed<'_> {
    fn visit_stmt(&self, stmt: &mut Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                drop_docstring(&mut f.body);
                if f.decorator_list.iter().all(|d| self.ignores_annotations(d)) {
                    f.returns = f.returns.take().filter(|r| calls(r));
                    let p = f.parameters.as_mut();
                    for a in p
                        .posonlyargs
                        .iter_mut()
                        .chain(&mut p.args)
                        .chain(&mut p.kwonlyargs)
                        .map(|a| &mut a.parameter)
                        .chain(p.vararg.as_deref_mut())
                        .chain(p.kwarg.as_deref_mut())
                    {
                        a.annotation = a.annotation.take().filter(|r| calls(r));
                    }
                }
                let outer = self.in_class.replace(false);
                transformer::walk_stmt(self, stmt);
                self.in_class.set(outer);
            }
            Stmt::ClassDef(c) => {
                drop_docstring(&mut c.body);
                let outer = self.in_class.replace(true);
                transformer::walk_stmt(self, stmt);
                self.in_class.set(outer);
            }
            Stmt::AnnAssign(a) if !self.in_class.get() && a.target.is_name_expr() => {
                *a.annotation = Expr::NoneLiteral(Default::default());
                transformer::walk_stmt(self, stmt);
            }
            _ => transformer::walk_stmt(self, stmt),
        }
    }
}

/// The module that has `symbol`, or that is it.
fn module_with<'s>(env: &dyn SimEnv, symbol: &'s str) -> &'s str {
    let mut module = symbol;
    while env.parsed_module(module).is_none() {
        let Some((outer, _)) = module.rsplit_once('.') else {
            return "";
        };
        module = outer;
    }
    module
}

/// The statements are of the definition `symbol` of each version.
fn compare(mut b: Stmt, mut a: Stmt, envs: [&dyn SimEnv; 2], symbol: &str) -> Code {
    if ComparableStmt::from(&b) == ComparableStmt::from(&a) {
        return Code::Same;
    }
    for (stmt, env) in [&mut b, &mut a].into_iter().zip(envs) {
        let executed = Executed {
            in_class: Cell::new(false),
            env,
            module: module_with(env, symbol),
        };
        executed.visit_stmt(stmt);
    }
    if ComparableStmt::from(&b) == ComparableStmt::from(&a) {
        Code::Described
    } else {
        Code::Changed
    }
}

/// How the `def` of `symbol` compares ([`Code::Changed`] when a version has
/// none).
pub(crate) fn function_code(before: &dyn SimEnv, after: &dyn SimEnv, symbol: &str) -> Code {
    let (Some((b, _, bm)), Some((a, _, am))) = (before.function(symbol), after.function(symbol))
    else {
        return Code::Changed;
    };
    if bm.text[b.range()] == am.text[a.range()] {
        return Code::Same;
    }
    compare(
        Stmt::FunctionDef(b.clone()),
        Stmt::FunctionDef(a.clone()),
        [before, after],
        symbol,
    )
}

/// How the class statement `full` compares, without the bodies of its
/// methods; `None` when it is not one in both versions.
pub(super) fn class_code(before: &dyn SimEnv, after: &dyn SimEnv, full: &str) -> Option<Code> {
    let (text_b, _) = class_source(before, full)?;
    let (text_a, _) = class_source(after, full)?;
    if text_b == text_a {
        return Some(Code::Same);
    }
    let header = |class: &StmtClassDef| {
        let mut class = class.clone();
        for s in &mut class.body {
            if let Stmt::FunctionDef(f) = s {
                f.body.clear();
            }
        }
        Stmt::ClassDef(class)
    };
    Some(compare(
        header(class_statement(before, full)?),
        header(class_statement(after, full)?),
        [before, after],
        full,
    ))
}

fn class_statement<'e>(env: &'e dyn SimEnv, full: &str) -> Option<&'e StmtClassDef> {
    super::class_at(env, full).map(|(class, _)| class)
}

/// How the own statements of a changed definition compare: a `def`, or a
/// class or module body without the definitions in it.
pub(crate) fn definition_code(
    before: &PythonSnapshot,
    after: &PythonSnapshot,
    symbol: &str,
    kind: NodeKind,
) -> Code {
    fn own(body: &[Stmt]) -> Vec<Stmt> {
        body.iter()
            .filter(|s| !matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
            .cloned()
            .collect()
    }
    match kind {
        NodeKind::Function => function_code(before, after, symbol),
        NodeKind::Class => {
            let of = |env: &PythonSnapshot| {
                let mut class = class_statement(env, symbol)?.clone();
                class.body = own(&class.body).into();
                Some(Stmt::ClassDef(class))
            };
            match (of(before), of(after)) {
                (Some(b), Some(a)) => compare(b, a, [before, after], symbol),
                _ => Code::Changed,
            }
        }
        NodeKind::Module => {
            let of = |env: &PythonSnapshot| {
                let mut body: ruff_python_ast::Suite =
                    own(&env.parsed_module(symbol)?.ast.body).into();
                drop_docstring(&mut body);
                Some(body)
            };
            let (Some(b), Some(a)) = (of(before), of(after)) else {
                return Code::Changed;
            };
            if b.len() == a.len()
                && b.into_iter()
                    .zip(a)
                    .all(|(b, a)| compare(b, a, [before, after], symbol) != Code::Changed)
            {
                Code::Described
            } else {
                Code::Changed
            }
        }
        _ => Code::Changed,
    }
}

/// Whether product code of the snapshot may read docstrings, annotations or
/// the source of functions.
pub(crate) fn reads_descriptions(snap: &PythonSnapshot) -> bool {
    snap.modules.iter().any(|(name, m)| {
        INTROSPECTION.iter().any(|w| m.text.contains(w))
            && !crate::simulation::explore::is_test_or_example(name)
            && {
                let mut reads = Reads {
                    everything: true,
                    ..Reads::default()
                };
                reads.visit_body(&m.ast.body);
                reads.introspects
            }
    })
}

/// The name `except E as e` binds.
pub(super) fn handler_name(h: &ruff_python_ast::ExceptHandler) -> Option<&str> {
    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
    h.name.as_ref().map(|n| n.as_str())
}

/// The name a pattern of a `case` binds itself (`x`, `*rest`, `**rest`).
pub(super) fn pattern_name(p: &ruff_python_ast::Pattern) -> Option<&str> {
    use ruff_python_ast::Pattern;
    let name = match p {
        Pattern::MatchAs(p) => p.name.as_ref(),
        Pattern::MatchStar(p) => p.name.as_ref(),
        Pattern::MatchMapping(p) => p.rest.as_ref(),
        _ => None,
    };
    name.map(|n| n.as_str())
}

/// An attribute read of an object, with the class of the object where it is
/// the receiver of a method.
pub(super) type Member = (Option<String>, String);

/// What a name that code reads stands for.
pub(super) enum Read {
    /// One thing before the change, another one after it (`None`: a
    /// builtin).
    Moved {
        name: String,
        b: Option<String>,
        a: Option<String>,
    },
    Module(String),
    Name {
        full: String,
        /// The first attribute read of it.
        attr: Option<String>,
        /// In a decorator, an object made by code outside the repository.
        outside: bool,
    },
}

/// What code reads by name.
#[derive(Default)]
pub(super) struct Reads<'a> {
    /// Names with the attributes read through them (`config.limits.MAX`).
    pub(super) chains: BTreeSet<Vec<&'a str>>,
    /// Attributes read of what other expressions give (`make().x`).
    pub(super) loose: BTreeSet<&'a str>,
    /// Names the function binds itself, except by an import.
    pub(super) bound: BTreeSet<&'a str>,
    /// Names it declares `global`.
    pub(super) globals: BTreeSet<&'a str>,
    /// `import` statements in the function.
    pub(super) imports: Vec<&'a Stmt>,
    /// Functions and classes defined in it.
    pub(super) functions: Vec<&'a str>,
    pub(super) classes: Vec<&'a StmtClassDef>,
    /// It may read docstrings, annotations or the source of functions.
    pub(super) introspects: bool,
    /// It may reach any name of a module (`globals()`, `eval(...)`).
    pub(super) dynamic: bool,
    /// Visit the bodies of functions defined in the code too.
    everything: bool,
}

/// Attributes and functions that give what a definition says besides its
/// code.
const INTROSPECTION: &[&str] = &[
    "__doc__",
    "__annotations__",
    "__annotate__",
    "__signature__",
    "__wrapped__",
    "getdoc",
    "getcomments",
    "getsource",
    "getsourcelines",
    "getfullargspec",
    "getargspec",
    "get_annotations",
    "get_type_hints",
    "signature",
];

const DYNAMIC: &[&str] = &[
    "globals",
    "eval",
    "exec",
    "__import__",
    "import_module",
    "__globals__",
    "__code__",
];

impl<'a> Reads<'a> {
    fn word(&mut self, name: &str) {
        self.introspects |= INTROSPECTION.contains(&name);
        self.dynamic |= DYNAMIC.contains(&name);
    }

    /// The names an annotation holds, also in a string (`"Order | None"`).
    fn annotation(&mut self, e: &'a Expr) {
        if let Expr::StringLiteral(s) = e {
            self.chains.extend(
                s.value
                    .to_str()
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
                    .filter(|w| !w.is_empty())
                    .map(|w| w.split('.').collect()),
            );
        } else {
            self.visit_expr(e);
        }
    }

    /// What code inside a lambda or a comprehension reads and binds,
    /// except its `own` names.
    fn take(&mut self, inside: Reads<'a>, own: &BTreeSet<&'a str>) {
        for chain in inside.chains {
            if own.contains(chain[0]) {
                self.loose.extend(&chain[1..]);
            } else {
                self.chains.insert(chain);
            }
        }
        self.bound
            .extend(inside.bound.into_iter().filter(|n| !own.contains(n)));
        self.loose.extend(inside.loose);
        self.introspects |= inside.introspects;
        self.dynamic |= inside.dynamic;
    }

    pub(super) fn parameters(&mut self, p: &'a ruff_python_ast::Parameters) {
        for a in p {
            self.bound.insert(a.name().as_str());
        }
    }
}

impl<'a> Visitor<'a> for Reads<'a> {
    fn visit_except_handler(&mut self, h: &'a ruff_python_ast::ExceptHandler) {
        self.bound.extend(handler_name(h));
        ruff_python_ast::visitor::walk_except_handler(self, h);
    }

    fn visit_pattern(&mut self, p: &'a ruff_python_ast::Pattern) {
        self.bound.extend(pattern_name(p));
        ruff_python_ast::visitor::walk_pattern(self, p);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Attribute(_) => {
                let mut parts = Vec::new();
                let mut at = e;
                while let Expr::Attribute(a) = at {
                    self.word(a.attr.as_str());
                    parts.push(a.attr.as_str());
                    at = a.value.as_ref();
                }
                if let Expr::Name(n) = at {
                    parts.push(n.id.as_str());
                    parts.reverse();
                    self.word(n.id.as_str());
                    self.chains.insert(parts);
                } else {
                    self.loose.extend(parts);
                    self.visit_expr(at);
                }
            }
            Expr::Name(n) => {
                if n.ctx.is_load() {
                    self.word(n.id.as_str());
                    self.chains.insert(vec![n.id.as_str()]);
                } else {
                    self.bound.insert(n.id.as_str());
                }
            }
            Expr::StringLiteral(s) => {
                let text = s.value.to_str();
                if text.len() < 20 {
                    self.word(text);
                }
            }
            Expr::Lambda(l) => {
                let mut inside = Reads::default();
                inside.visit_expr(&l.body);
                let mut own = BTreeSet::new();
                for p in l.parameters.iter().flat_map(|p| p.iter()) {
                    own.insert(p.name().as_str());
                    if let Some(d) = p.default() {
                        self.visit_expr(d);
                    }
                }
                self.take(inside, &own);
            }
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::Generator(_) | Expr::DictComp(_) => {
                let (items, generators): (Vec<&Expr>, &[ruff_python_ast::Comprehension]) = match e {
                    Expr::ListComp(c) => (vec![&c.elt], &c.generators),
                    Expr::SetComp(c) => (vec![&c.elt], &c.generators),
                    Expr::Generator(c) => (vec![&c.elt], &c.generators),
                    Expr::DictComp(c) => (
                        c.key.iter().chain([&c.value]).map(|e| &**e).collect(),
                        &c.generators,
                    ),
                    _ => return,
                };
                let mut targets = Reads::default();
                let mut inside = Reads::default();
                for (i, g) in generators.iter().enumerate() {
                    targets.visit_expr(&g.target);
                    match i {
                        // Outside the comprehension's own names.
                        0 => self.visit_expr(&g.iter),
                        _ => inside.visit_expr(&g.iter),
                    }
                    for c in &g.ifs {
                        inside.visit_expr(c);
                    }
                }
                for e in items {
                    inside.visit_expr(e);
                }
                let own = std::mem::take(&mut targets.bound);
                self.take(targets, &own);
                self.take(inside, &own);
            }
            _ => walk_expr(self, e),
        }
    }

    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            _ if self.everything => walk_stmt(self, s),
            Stmt::FunctionDef(f) => {
                self.bound.insert(f.name.as_str());
                self.functions.push(f.name.as_str());
                for d in &f.decorator_list {
                    self.visit_expr(&d.expression);
                }
                for d in f.parameters.iter().filter_map(|p| p.default()) {
                    self.visit_expr(d);
                }
            }
            Stmt::ClassDef(c) => {
                self.bound.insert(c.name.as_str());
                self.classes.push(c);
                for d in &c.decorator_list {
                    self.visit_expr(&d.expression);
                }
                if let Some(args) = &c.arguments {
                    self.visit_arguments(args);
                }
                for s in &c.body {
                    if !matches!(s, Stmt::FunctionDef(_)) {
                        self.visit_stmt(s);
                    }
                }
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => self.imports.push(s),
            Stmt::Global(g) => {
                for n in &g.names {
                    self.chains.insert(vec![n.as_str()]);
                    self.globals.insert(n.as_str());
                }
            }
            _ => walk_stmt(self, s),
        }
    }
}

/// What the `import` statements among `reads`, code of `module`, bind.
fn imported(env: &dyn SimEnv, module: &str, reads: &Reads<'_>) -> BTreeMap<String, String> {
    let package = env
        .parsed_module(module)
        .is_some_and(|m| m.path.ends_with("__init__.py"));
    reads
        .imports
        .iter()
        .flat_map(|s| enums::import_aliases(module, package, s))
        .collect()
}

/// The full name `chain` stands for in code of `module`, through modules of
/// the analyzed code to the name in the last one, and how many of the
/// attributes read lead there. `None`: a builtin.
fn stands_for(
    env: &dyn SimEnv,
    module: &str,
    local: &BTreeMap<String, String>,
    chain: &[&str],
) -> Option<(String, usize)> {
    let index = env.enums();
    let mut full = match local.get(chain[0]) {
        Some(target) => index.resolve_dotted(target.clone()),
        None => name_of_module(env, module, chain[0])?,
    };
    let mut used = 0;
    while index.modules.contains(&full)
        && let Some(next) = chain.get(used + 1)
    {
        full = index.resolve_dotted(format!("{full}.{next}"));
        used += 1;
    }
    Some((full, used))
}

/// The attributes the function `symbol` reads of objects.
pub(super) fn members_read(
    env: &dyn SimEnv,
    symbol: &str,
    module: &str,
    reads: &Reads<'_>,
) -> Vec<Member> {
    let mut members = Vec::new();
    let this = env
        .is_method(symbol)
        .then(|| {
            let (def, _, _) = env.function(symbol)?;
            let first = def.parameters.iter().next()?.name().as_str();
            Some((first, symbol.rsplit_once('.')?.0))
        })
        .flatten();
    for chain in &reads.chains {
        let mut rest = &chain[1..];
        if let Some((name, class)) = this
            && name == chain[0]
            && let Some((first, more)) = rest.split_first()
        {
            members.push((Some(class.to_owned()), (*first).to_owned()));
            rest = more;
        } else if !reads.bound.contains(chain[0])
            && env.enums().resolve(module, &[chain[0]]).is_some()
        {
            // Of a module, a class or an object of the module: checked by
            // name (`check_reads`), at least the first one.
            rest = rest.get(1..).unwrap_or_default();
        }
        members.extend(rest.iter().map(|a| (None, (*a).to_owned())));
    }
    members.extend(reads.loose.iter().map(|a| (None, (*a).to_owned())));
    members
}

/// A module-level object of a class outside the analyzed code.
fn made_outside(env: &dyn SimEnv, full: &str) -> bool {
    let e = env.enums();
    e.module_objects.get(full).is_some_and(|o| {
        !e.records.contains_key(&o.class)
            && !e.classes.contains_key(&o.class)
            && env.function(&o.class).is_none()
            && class_source(env, &o.class).is_none()
    })
}

impl<'c> Cx<'c> {
    /// Whether `name`, a name of a module that stands for `b` before the
    /// change and for `a` after it, is the same nevertheless: a constant or
    /// a function that moved.
    pub(super) fn moved_unchanged(
        &mut self,
        name: &str,
        b: Option<String>,
        a: Option<String>,
    ) -> bool {
        let (Some(b), Some(a)) = (b, a) else {
            self.cause = Some(Cause::Changed(name.to_owned()));
            return false;
        };
        let (eb, ea) = (self.before.enums(), self.after.enums());
        if eb.plain_constant(&b)
            && ea.plain_constant(&a)
            && !super::changed_at_import(eb, &b)
            && !super::changed_at_import(ea, &a)
            && let (Some(x), Some(y)) = (eb.constant(&b), ea.constant(&a))
            && x.same(&y)
        {
            return true;
        }
        self.cause = Some(Cause::Changed(name.to_owned()));
        false
    }

    /// What the names `reads` holds stand for in `module`: the functions to
    /// check go to `todo`; `Err` names one that may differ. `decorator`:
    /// the names of a decorator, where an object from outside the analyzed
    /// code (`app` in `@app.get("/")`) runs no code of ours.
    pub(super) fn check_reads(
        &mut self,
        env: &dyn SimEnv,
        module: &str,
        reads: &Reads<'_>,
        decorator: bool,
        todo: &mut Vec<String>,
    ) -> Result<(), String> {
        let read = self.stand_for(env, module, reads, decorator);
        self.check_names(&read, todo)
    }

    /// What the names `reads` holds stand for in `module` (see
    /// [`Self::check_reads`]), as far as the source says.
    pub(super) fn stand_for(
        &self,
        env: &dyn SimEnv,
        module: &str,
        reads: &Reads<'_>,
        decorator: bool,
    ) -> Vec<Read> {
        let index = env.enums();
        let mut out = Vec::new();
        let sides = [self.before, self.after].map(|e| (e, imported(e, module, reads)));
        for chain in &reads.chains {
            let (root, rest) = (chain[0], &chain[1..]);
            // `global x`: the module's name, bound here or not.
            if reads.bound.contains(root)
                && !reads.globals.contains(root)
                && !sides.iter().any(|(_, local)| local.contains_key(root))
            {
                continue;
            }
            let [b, a] = sides
                .each_ref()
                .map(|(e, local)| stands_for(*e, module, local, chain));
            if b != a {
                out.push(Read::Moved {
                    name: format!("{module}.{root}"),
                    b: b.map(|x| x.0),
                    a: a.map(|x| x.0),
                });
                continue;
            }
            let Some((full, used)) = b else {
                continue;
            };
            out.push(if index.modules.contains(&full) {
                Read::Module(full)
            } else {
                Read::Name {
                    attr: rest.get(used).map(|a| (*a).to_owned()),
                    outside: decorator && made_outside(env, &full),
                    full,
                }
            });
        }
        out
    }

    /// Whether what `names` stand for is the same in both versions (see
    /// [`Self::check_reads`]).
    pub(super) fn check_names(
        &mut self,
        names: &[Read],
        todo: &mut Vec<String>,
    ) -> Result<(), String> {
        for read in names {
            match read {
                Read::Moved { name, b, a } => {
                    if !self.moved_unchanged(name, b.clone(), a.clone()) {
                        return Err(name.clone());
                    }
                }
                // The module itself is used (`getattr(handlers, name)`).
                Read::Module(full) => {
                    if !self.module_unchanged(full) {
                        return Err(full.clone());
                    }
                }
                Read::Name {
                    full,
                    attr,
                    outside,
                } => {
                    // `Settings.LIMIT`: that name of the class, not all of it.
                    if let Some(name) = attr
                        && self.class_name_unchanged(full, name, todo)
                    {
                        continue;
                    }
                    self.sure = false;
                    match self.module_name(full) {
                        Name::Function => todo.push(full.clone()),
                        Name::Ok => {}
                        Name::Unsafe if *outside => self.sure = false,
                        Name::Unsafe => return Err(full.clone()),
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the constant `name` of `class`, or the expression that gives
    /// it, is the same in both versions, and so are the values it reads.
    fn class_name_unchanged(&mut self, class: &str, name: &str, todo: &mut Vec<String>) -> bool {
        let mut given: [Option<(Option<Value>, String, String)>; 2] = Default::default();
        let mut called = Vec::new();
        for (env, given) in [self.before, self.after].into_iter().zip(&mut given) {
            let index = env.enums();
            if !index.records.contains_key(class) {
                return false;
            }
            let Some(line) = index.line_of(class) else {
                return false;
            };
            // Set by other code of the import, or found by a metaclass.
            if line.iter().any(|c| {
                index.class_changed.contains_key(&format!("{c}.{name}"))
                    || index.records.get(*c).is_none_or(|r| r.opaque.is_some())
            }) {
                return false;
            }
            if let Some(v) = index.class_attr(class, name) {
                if matches!(v, Value::Class(_)) {
                    return false;
                }
                *given = Some((Some(v), String::new(), String::new()));
                continue;
            }
            let Some((owner, [start, end])) = index.class_expr(class, name) else {
                return false;
            };
            let Some((module, parsed)) = env
                .module_of(&owner)
                .and_then(|m| Some((m, env.parsed_module(m)?)))
            else {
                return false;
            };
            let range = TextRange::new(start.into(), end.into());
            let mut reads = Reads::default();
            visit_at(&parsed.ast.body, range, &mut reads);
            // Another name of the class body.
            let body = index.body_of(&owner);
            if reads.dynamic
                || reads
                    .chains
                    .iter()
                    .any(|c| body.is_none_or(|b| b.body_names.contains(c[0])))
                || self
                    .check_reads(env, module, &reads, false, &mut called)
                    .is_err()
            {
                return false;
            }
            *given = Some((None, owner, parsed.text[range].to_owned()));
        }
        let [Some((vb, ob, tb)), Some((va, oa, ta))] = given else {
            return false;
        };
        let same = ob == oa
            && tb == ta
            && match (vb, va) {
                (Some(b), Some(a)) => b.same(&a),
                (None, None) => true,
                _ => false,
            };
        if same {
            todo.append(&mut called);
        }
        same
    }

    /// Whether the statements that bind the name of the function `symbol`
    /// again (`show = traced(show)`) and those that register others with
    /// it (`@show.register`) are the same. The functions and names they
    /// hold are to check: `todo`.
    pub(super) fn same_bindings(&mut self, symbol: &str, todo: &mut Vec<String>) -> bool {
        let name = symbol.split('#').next().unwrap_or(symbol);
        let sides = [self.before, self.after];
        if sides.iter().all(|e| {
            let e = e.enums();
            e.rebound.bindings(name).is_empty() && e.dispatch.registered(symbol).is_none()
        }) {
            return true;
        }
        let mut texts: [Vec<&str>; 2] = Default::default();
        for (env, texts) in sides.into_iter().zip(&mut texts) {
            let index = env.enums();
            let module = env.module_of(symbol).unwrap_or_default();
            let mut places: Vec<(&str, [u32; 2])> = Vec::new();
            for b in index.rebound.bindings(name) {
                match &b.to {
                    To::Def(s) => {
                        texts.push("def");
                        todo.push(s.clone());
                    }
                    To::Wrapped(at) | To::Value(at) | To::Block(at) => places.push((module, *at)),
                }
            }
            if index.rebound.has_blocks(name) {
                let numbered = (2..).map(|n| format!("{name}#{n}"));
                let all = std::iter::once(name.to_owned()).chain(numbered);
                todo.extend(all.take_while(|s| env.function(s).is_some()));
            }
            for r in index.dispatch.registered(symbol).unwrap_or_default() {
                places.push((&r.module, r.at));
                todo.extend(r.function.clone());
            }
            for (module, at) in places {
                let Some(parsed) = env.parsed_module(module) else {
                    return false;
                };
                let range = TextRange::new(at[0].into(), at[1].into());
                texts.push(&parsed.text[range]);
                let mut reads = Reads::default();
                visit_at(&parsed.ast.body, range, &mut reads);
                if let Err(full) = self.check_reads(env, module, &reads, true, todo) {
                    if self.cause.is_none() {
                        let who = format!("what the import makes of {symbol}");
                        self.cause = Some(self.read_cause(&who, &full));
                    }
                    return false;
                }
            }
        }
        let same = texts[0] == texts[1];
        if !same {
            self.cause = Some(Cause::Other(format!(
                "what the import makes of {symbol} may have changed"
            )));
        }
        same
    }

    /// Whether the statements of a module that change what its name `full`
    /// holds (`TABLE["a"] = f`, `TABLE.update(...)`) are the same and read
    /// the same values. The functions they name go to `todo`.
    pub(super) fn same_updates(&mut self, full: &str, todo: &mut Vec<String>) -> bool {
        let Some((module, _)) = full.rsplit_once('.') else {
            return false;
        };
        let mut texts: [Vec<&str>; 2] = Default::default();
        for (env, texts) in [self.before, self.after].into_iter().zip(&mut texts) {
            let Some(ranges) = env.enums().module_updates.get(full) else {
                continue;
            };
            let Some(parsed) = env.parsed_module(module) else {
                return false;
            };
            for at in ranges {
                let range = TextRange::new(at[0].into(), at[1].into());
                texts.push(&parsed.text[range]);
                let mut reads = Reads::default();
                visit_at(&parsed.ast.body, range, &mut reads);
                // The name itself.
                reads
                    .chains
                    .retain(|c| !full.ends_with(&format!(".{}", c[0])));
                if self.check_reads(env, module, &reads, false, todo).is_err() {
                    return false;
                }
            }
        }
        texts[0] == texts[1]
    }

    /// Whether the statements in the body of `class` that give its
    /// attributes are the same and read the same values. The functions they
    /// call go to `todo`.
    pub(super) fn same_class_body(&mut self, class: &str, todo: &mut Vec<String>) -> bool {
        let mut texts: [Vec<&str>; 2] = Default::default();
        for (env, texts) in [self.before, self.after].into_iter().zip(&mut texts) {
            let (Some(statement), Some(module)) =
                (class_statement(env, class), env.module_of(class))
            else {
                continue;
            };
            let Some(parsed) = env.parsed_module(module) else {
                continue;
            };
            let mut bound: BTreeSet<&str> = BTreeSet::new();
            for s in &statement.body {
                let mut reads = Reads::default();
                match s {
                    Stmt::FunctionDef(StmtFunctionDef { name, .. })
                    | Stmt::ClassDef(StmtClassDef { name, .. }) => {
                        bound.insert(name.as_str());
                        continue;
                    }
                    Stmt::Expr(e) if e.value.is_string_literal_expr() => continue,
                    Stmt::AnnAssign(a) => match &a.value {
                        Some(v) => reads.visit_expr(v),
                        None => continue,
                    },
                    Stmt::Assign(a) => {
                        reads.visit_expr(&a.value);
                        for t in a.targets.iter().filter(|t| !t.is_name_expr()) {
                            reads.visit_expr(t);
                        }
                    }
                    _ => reads.visit_stmt(s),
                }
                texts.push(&parsed.text[s.range()]);
                reads.chains.retain(|c| !bound.contains(c[0]));
                for f in &reads.functions {
                    let numbered = (2..).map(|n| format!("{class}.{f}#{n}"));
                    let all = std::iter::once(format!("{class}.{f}")).chain(numbered);
                    todo.extend(all.take_while(|s| env.function(s).is_some()));
                }
                self.dynamic |= reads.dynamic;
                self.members
                    .extend(members_read(env, class, module, &reads));
                self.cause = None;
                if let Err(full) = self.check_reads(env, module, &reads, false, todo) {
                    if self.cause.is_none() {
                        let who = format!("the body of {class}");
                        self.cause = Some(self.read_cause(&who, &full));
                    }
                    return false;
                }
                bound.extend(match s {
                    Stmt::Assign(a) => {
                        let mut names = Vec::new();
                        a.targets.iter().for_each(|t| target_names(t, &mut names));
                        names
                    }
                    Stmt::AnnAssign(a) => a
                        .target
                        .as_name_expr()
                        .map(|n| n.id.as_str())
                        .into_iter()
                        .collect(),
                    _ => reads.bound.iter().copied().collect(),
                });
            }
        }
        let same = texts[0] == texts[1];
        if !same {
            self.cause = Some(Cause::Changed(format!("the class {class}")));
        }
        same
    }

    fn module_unchanged(&self, name: &str) -> bool {
        match (
            self.before.parsed_module(name),
            self.after.parsed_module(name),
        ) {
            (Some(b), Some(a)) => b.text == a.text,
            _ => false,
        }
    }

    /// Whether code of the import outside its statement changes the
    /// attributes of `class` in the same way in both versions. What it does
    /// to docstrings counts as the docstrings of the statement do.
    pub(super) fn same_import_changes(&mut self, class: &str) -> bool {
        let (b, a) = (self.before.enums(), self.after.enums());
        let of = |e: &enums::EnumIndex| -> BTreeMap<String, String> {
            let from = format!("{class}.");
            e.class_changed
                .range(from.clone()..)
                .take_while(|(k, _)| k.starts_with(&from))
                .map(|(k, c)| (k.clone(), c.digest.clone()))
                .collect()
        };
        let (b, a) = (of(b), of(a));
        let names: BTreeSet<&String> = b.keys().chain(a.keys()).collect();
        for name in names {
            if b.get(name) == a.get(name) {
                continue;
            }
            if name.ends_with(".__doc__") {
                self.described = true;
            } else if !b.contains_key(name) || !a.contains_key(name) || !self.same_import_runs(name)
            {
                return false;
            }
        }
        true
    }

    /// What leaves it open whether the import sets the same attributes of
    /// `class` (see [`Self::same_import_changes`]).
    pub(super) fn import_change(&self, class: &str) -> Cause {
        let from = format!("{class}.");
        let of = |e: &'_ enums::EnumIndex| -> BTreeMap<String, String> {
            e.class_changed
                .range(from.clone()..)
                .take_while(|(k, _)| k.starts_with(&from))
                .filter(|(k, _)| !k.ends_with(".__doc__"))
                .map(|(k, c)| (k.clone(), c.digest.clone()))
                .collect()
        };
        let (b, a) = (of(self.before.enums()), of(self.after.enums()));
        let one_sided = b
            .keys()
            .find(|k| !a.contains_key(*k))
            .or_else(|| a.keys().find(|k| !b.contains_key(*k)));
        if let Some(name) = one_sided {
            return Cause::Changed(format!("the import-time code that sets {name}"));
        }
        let code = b
            .iter()
            .filter(|(k, digest)| a.get(*k) != Some(*digest))
            .find_map(|(k, _)| super::import_runs::changed(self.before, self.after, k));
        match code {
            Some(code) => Cause::Changed(code),
            None => Cause::Other(super::altered(class)),
        }
    }

    /// What leaves it open whether code (`who`) that reads the name `full`
    /// of a module is the same.
    pub(super) fn read_cause(&self, who: &str, full: &str) -> Cause {
        let value = |env: &dyn SimEnv| {
            let text = super::module_expr_text(env, full)?;
            crate::languages::python::nesting::parse_expression(&text)
        };
        let written = value(self.before)
            .zip(value(self.after))
            .is_some_and(|(b, a)| {
                use ruff_python_ast::comparable::ComparableExpr;
                ComparableExpr::from(b.expr()) != ComparableExpr::from(a.expr())
            });
        let constant = |env: &dyn SimEnv| env.enums().constant(full);
        let differ = constant(self.before)
            .zip(constant(self.after))
            .is_some_and(|(b, a)| !b.same(&a) && !super::holds_code(&b) && !super::holds_code(&a));
        if written || differ {
            return Cause::Changed(full.to_owned());
        }
        // A module as a value (`from app import server`).
        if self.before.parsed_module(full).is_some()
            && let Err(Some(changed)) = self.module_change(full)
        {
            return changed;
        }
        match super::import_runs::changed(self.before, self.after, full) {
            Some(code) => Cause::Changed(code),
            None => Cause::Other(format!("{who} reads {full}, which may differ")),
        }
    }

    /// Whether the classes of the analyzed code that the parameters of
    /// `entry` and the results of the functions it runs are declared to be
    /// of are the same in both versions.
    fn declared_same(&mut self, entry: &str) -> bool {
        let mut declared: BTreeSet<String> = BTreeSet::new();
        for env in [self.before, self.after] {
            for f in std::iter::once(entry).chain(self.checked.iter().map(String::as_str)) {
                let (Some((def, _, _)), Some(module)) = (env.function(f), env.module_of(f)) else {
                    continue;
                };
                let mut reads = Reads::default();
                if f == entry {
                    for p in &def.parameters {
                        if let Some(a) = p.annotation() {
                            reads.annotation(a);
                        }
                    }
                }
                if let Some(r) = &def.returns {
                    reads.annotation(r);
                }
                declared.extend(
                    reads
                        .chains
                        .iter()
                        .filter_map(|c| env.enums().resolve(module, c)),
                );
            }
        }
        declared.iter().all(|c| self.objects_same(c))
    }

    /// Whether an object of `class` behaves the same in both versions for
    /// code that reads only `names`: those members of the class, and what
    /// operators and statements call.
    pub(super) fn parts_unchanged(&mut self, class: &str, names: &ReadNames) -> bool {
        // They make another object of the class, or name its methods.
        const WHOLE: &[&str] = &["__class__", "type", "copy", "deepcopy", "replace", "dumps"];
        if names.open || WHOLE.iter().any(|n| names.names.contains(*n)) {
            return self.class_unchanged(class);
        }
        let (b, a) = (self.before.enums(), self.after.enums());
        let (Some(line), Some(other)) = (b.line_of(class), a.line_of(class)) else {
            return self.class_unchanged(class);
        };
        let bodies: Vec<_> = (line.iter().filter_map(|c| b.body_of(c)))
            .chain(line.iter().filter_map(|c| a.body_of(c)))
            .collect();
        let opaque = |e: &crate::languages::python::enums::EnumIndex| {
            line.iter()
                .any(|c| e.records.get(*c).is_none_or(|r| r.opaque.is_some()))
        };
        if line != other || bodies.len() != 2 * line.len() || opaque(b) || opaque(a) {
            return self.class_unchanged(class);
        }
        if !line.iter().all(|c| self.same_import_changes(c)) {
            return false;
        }
        let special = (bodies.iter().flat_map(|r| r.methods.keys()))
            .filter(|n| n.starts_with("__") && !EXPLICIT.contains(&n.as_str()));
        let mut seen: BTreeSet<String> = special.cloned().collect();
        seen.extend(names.names.iter().cloned());
        let mut todo: Vec<String> = seen.iter().cloned().collect();
        while let Some(name) = todo.pop() {
            let own = |m: Option<(String, &str)>| m.map(|(m, kind)| (m, kind.to_owned()));
            let methods = [b, a].map(|e| own(e.find_method(class, &name)));
            let read = match &methods {
                [Some((m, kind)), Some(same)] if (m, kind) == (&same.0, &same.1) => {
                    // What writing and deleting a property run.
                    let accessors = b.accessors(class, &name);
                    let all = std::iter::once(m).chain(accessors.iter().flatten());
                    (accessors == a.accessors(class, &name))
                        .then(|| all.map(|m| super::unchanged(self.before, self.after, m)))
                        .and_then(|parts| parts.collect::<Option<Vec<_>>>())
                }
                [None, None] => {
                    // An attribute of the class, or none of its members.
                    let mut called = Vec::new();
                    let ok = !bodies.iter().any(|r| r.body_names.contains(&name))
                        || self.class_name_unchanged(class, &name, &mut called)
                            && called.iter().all(|f| self.code_unchanged(f));
                    if !ok {
                        self.cause = Some(Cause::Other(format!("{class}.{name} may differ")));
                        return false;
                    }
                    continue;
                }
                _ => None,
            };
            let Some(read) = read else {
                self.cause = Some(Cause::Changed(format!("{class}.{name}")));
                return false;
            };
            if read.iter().any(|r| r.open) {
                return self.class_unchanged(class);
            }
            todo.extend(
                (read.iter().flat_map(|r| &r.names))
                    .filter(|n| seen.insert((*n).clone()))
                    .cloned(),
            );
        }
        true
    }

    /// Whether an object of `class` behaves the same in both versions
    /// (a class outside the analyzed code does).
    fn objects_same(&mut self, class: &str) -> bool {
        let (b, a) = (self.before.enums(), self.after.enums());
        if b.records.contains_key(class) || a.records.contains_key(class) {
            return self.class_unchanged(class);
        }
        if b.classes.contains_key(class) || a.classes.contains_key(class) {
            return self.enum_unchanged(class);
        }
        match self.plain_class_unchanged(class) {
            Some(same) => same,
            None => {
                class_source(self.before, class).is_none()
                    && class_source(self.after, class).is_none()
            }
        }
    }
}

/// Whether a run of `entry` executes the same code in both versions, so
/// that no input can tell them apart.
pub enum SameCode {
    No,
    /// On any input.
    Yes,
    /// On any input, but the change may give it other ones: it is not one
    /// of the functions that lead to the change.
    Given,
    /// Unless an input holds this: an object with a changed member of a class
    /// (`close` of `m.Client`), which the code may reach by its name, or a
    /// function that leads to the change.
    Unless(String),
}

/// See [`SameCode`]. `classes` are those of the objects the inputs to run
/// it on hold.
pub fn same_code(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    entry: &str,
    classes: &BTreeSet<String>,
    changed: &ChangedMembers,
) -> SameCode {
    let none = State::default();
    let mut cx = Cx::new(before, after, (&none, &none));
    cx.quick = true;
    let mut entries = vec![entry.to_owned()];
    // A function inside another one reads what that one computed.
    while let Some(outer) = enclosing_function(after, &entries[entries.len() - 1]) {
        entries.push(outer);
    }
    let owner = [before, after]
        .iter()
        .any(|e| e.is_method(entry))
        .then(|| entry.rsplit_once('.').map(|(class, _)| class.to_owned()))
        .flatten();
    if !entries.iter().all(|f| cx.code_unchanged(f))
        || !owner
            .iter()
            .chain(classes)
            .filter(|c| !c.starts_with('<'))
            .all(|c| cx.objects_same(c))
        || !cx.declared_same(entry)
        || cx.dynamic
    {
        return SameCode::No;
    }
    let object = |member: String| format!("an object with the changed {member}");
    if let Some((name, class)) = &changed.implicit {
        return SameCode::Unless(object(format!("`{name}` of {class}")));
    }
    let member = cx
        .members
        .iter()
        .find_map(|(class, name)| changed.owner(before, after, class.as_deref(), name));
    if let Some(member) = member {
        return SameCode::Unless(object(member));
    }
    // A call of a value (`o.run()`, `hook()`): where the analyzed code gets
    // such values leads to the change.
    let seen = |f: &String| cx.checked.contains(f) || entries.contains(f);
    let called = cx
        .checked
        .iter()
        .chain(&entries)
        .filter_map(|f| changed.calls.get(f))
        .flatten()
        .find(|f| !seen(f));
    let Some(called) = called else {
        return match changed.reaches(entry) || changed.told.contains(entry) {
            true => SameCode::Yes,
            false => SameCode::Given,
        };
    };
    SameCode::Unless(match called.rsplit_once('.') {
        Some((class, name)) if [before, after].iter().any(|e| e.is_method(called)) => {
            format!("an object of {class}, whose `{name}` leads to the change")
        }
        _ => format!("{called}, which leads to the change"),
    })
}

/// The members of classes the change adds, removes or changes: an object
/// whose class is not known may have them.
#[derive(Default)]
pub struct ChangedMembers {
    /// The classes, by the name of the member.
    by_name: BTreeMap<String, BTreeSet<String>>,
    /// A special method among them that an operator or a statement calls,
    /// and its class.
    implicit: Option<(String, String)>,
    /// The changed functions and all that call them.
    reached: BTreeSet<String>,
    /// The functions with another text (a docstring, an annotation).
    told: BTreeSet<String>,
    /// The calls among them, by the caller.
    calls: BTreeMap<String, BTreeSet<String>>,
    /// The classes whose constructor is among them.
    pub(crate) built: std::sync::Arc<BTreeSet<String>>,
}

/// The attributes a method reads of its own object, by the name of its
/// first parameter.
struct OfSelf<'a>(&'a str, Vec<&'a str>);

impl<'a> Visitor<'a> for OfSelf<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Attribute(a) = e
            && let Expr::Name(n) = a.value.as_ref()
            && n.id.as_str() == self.0
        {
            self.1.push(a.attr.id.as_str());
        }
        walk_expr(self, e);
    }
}

/// Special methods that run only where the class itself is named, or when
/// the object is copied or goes away.
const EXPLICIT: &[&str] = &[
    "__init__",
    "__new__",
    "__post_init__",
    "__init_subclass__",
    "__class_getitem__",
    "__del__",
    "__reduce__",
    "__getstate__",
    "__setstate__",
];

impl ChangedMembers {
    pub fn new(
        changed: &[ChangedSymbol],
        impacts: &[Impact],
        before: &PythonSnapshot,
        after: &PythonSnapshot,
    ) -> ChangedMembers {
        let mut out = ChangedMembers::default();
        let told = changed.iter().filter(|c| c.same_code);
        out.told = told.map(|c| c.symbol.clone()).collect();
        for (c, i) in changed.iter().zip(impacts).filter(|(c, _)| !c.same_code) {
            out.reached.insert(c.symbol.clone());
            out.reached
                .extend(i.callers.iter().map(|c| c.symbol.clone()));
        }
        for env in [before, after] {
            let symbols: HashMap<&str, &str> = env
                .graph
                .nodes
                .iter()
                .map(|n| (n.id.as_str(), n.symbol.as_str()))
                .collect();
            for e in env.graph.edges.iter().filter(|e| e.kind == EdgeKind::Calls) {
                if let (Some(from), Some(to)) =
                    (symbols.get(e.from.as_str()), symbols.get(e.to.as_str()))
                    && out.reached.contains(*from)
                    && out.reached.contains(*to)
                {
                    let from = out.calls.entry((*from).to_owned()).or_default();
                    from.insert((*to).to_owned());
                }
            }
        }
        let functions = (changed.iter())
            .filter(|c| !c.same_code && c.kind == NodeKind::Function)
            .map(|c| c.symbol.as_str());
        let [old, new] = ChangedCode::of_versions(before, after, functions);
        let _ = before.changed_code.set(old);
        let _ = after.changed_code.set(new);
        let built = crate::simulation::explore::built_differently(&out.reached, [before, after]);
        out.built = std::sync::Arc::new(built);
        let mut add = |class: &str, name: &str| {
            let name = name.split('#').next().unwrap_or(name);
            if name.starts_with("__") && name.ends_with("__") {
                if out.implicit.is_none() && !EXPLICIT.contains(&name) {
                    out.implicit = Some((name.to_owned(), class.to_owned()));
                }
            } else {
                out.by_name
                    .entry(name.to_owned())
                    .or_default()
                    .insert(class.to_owned());
            }
        };
        for c in changed.iter().filter(|c| {
            let modules = [&before.modules, &after.modules];
            !c.same_code && !crate::simulation::explore::in_tests(modules, &c.symbol)
        }) {
            match c.kind {
                NodeKind::Function => {
                    if let Some((owner, name)) = c.symbol.rsplit_once('.')
                        && [before, after].iter().any(|e| e.is_method(&c.symbol))
                    {
                        add(owner, name);
                    }
                }
                NodeKind::Class => {
                    for env in [before, after] {
                        let Some(class) = class_statement(env, &c.symbol) else {
                            continue;
                        };
                        let mut reads = Reads::default();
                        for s in &class.body {
                            if !matches!(s, Stmt::FunctionDef(_)) {
                                reads.visit_stmt(s);
                            }
                        }
                        for n in reads.bound {
                            add(&c.symbol, n);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The changed functions and callers of them `function` calls, on its
    /// own or through others of them.
    pub fn called_by(&self, function: &str) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        let mut todo = vec![function];
        while let Some(f) = todo.pop() {
            for callee in self.calls.get(f).into_iter().flatten() {
                if callee != function && out.insert(callee.as_str()) {
                    todo.push(callee);
                }
            }
        }
        out
    }

    /// Those of them `function` itself calls.
    pub fn calls_of(&self, function: &str) -> impl Iterator<Item = &str> {
        let called = self.calls.get(function).into_iter().flatten();
        called.map(String::as_str)
    }

    /// Whether the change is in the function or in what it calls.
    pub fn reaches(&self, function: &str) -> bool {
        self.reached.contains(function)
    }

    /// For the method `entry` with an object of `class`, which runs none of
    /// them: the nearest subclass that inherits the method and overrides
    /// what it reads through `self` with a changed one. On an object of
    /// `class` the change never shows, whatever the inputs.
    pub fn subclass_running(
        &self,
        class: &str,
        entry: &str,
        snaps: [&dyn SimEnv; 2],
    ) -> Option<String> {
        if self.by_name.is_empty() {
            return None;
        }
        let method = entry.rsplit('.').next()?;
        // The names read through `self` in what `method` runs on an object
        // of `receiver` include a changed member the receiver has.
        let runs = |env: &dyn SimEnv, receiver: &str| -> bool {
            let en = env.enums();
            let Some(line) = en.line_of(receiver) else {
                return false;
            };
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut todo = vec![method.to_owned()];
            while let Some(name) = todo.pop() {
                let Some((owner, r)) = line.iter().find_map(|c| {
                    let r = en.body_of(c)?;
                    (r.methods.contains_key(&name) || r.binds(&name)).then_some((c, r))
                }) else {
                    continue;
                };
                if self.by_name.get(&name).is_some_and(|o| o.contains(*owner)) {
                    return true;
                }
                let accessors = en.accessors(owner, &name).into_iter().flatten();
                for symbol in std::iter::once(r.symbol_of(owner, &name)).chain(accessors) {
                    let Some((def, _, _)) = env.function(&symbol) else {
                        continue;
                    };
                    let Some(own) = def.parameters.iter().next().map(|p| p.name().id.as_str())
                    else {
                        continue;
                    };
                    let mut read = OfSelf(own, Vec::new());
                    read.visit_body(&def.body);
                    for n in read.1 {
                        if seen.len() < 200 && seen.insert(n.to_owned()) {
                            todo.push(n.to_owned());
                        }
                    }
                }
            }
            false
        };
        if snaps.iter().any(|e| runs(*e, class)) {
            return None;
        }
        let of_class = snaps[1].enums().line_of(class)?;
        let changed: BTreeSet<&str> = self
            .by_name
            .values()
            .flatten()
            .map(String::as_str)
            .filter(|c| !of_class.contains(c))
            .collect();
        let records = &snaps[1].enums().records;
        let mut heirs: Vec<(usize, &str)> = records
            .iter()
            .filter(|(n, r)| {
                changed.contains(n.as_str()) || r.bases.iter().any(|b| changed.contains(b.as_str()))
            })
            .filter_map(|(n, r)| Some((r.bases.iter().position(|b| b == class)?, n.as_str())))
            .filter(|(_, n)| {
                snaps.iter().all(|e| {
                    let en = e.enums();
                    en.module_record(n).is_some_and(|d| d.opaque.is_none())
                        && en.abstract_left(n).is_empty()
                        && en.find_method(n, method).is_some_and(|(s, _)| s == entry)
                })
            })
            .collect();
        heirs.sort();
        heirs
            .into_iter()
            .take(20)
            .find(|(_, n)| snaps.iter().any(|e| runs(*e, n)))
            .map(|(_, n)| n.to_owned())
    }

    /// The one of them that `name` read of an object of `class` (`None`: of
    /// any) may be.
    fn owner(
        &self,
        before: &dyn SimEnv,
        after: &dyn SimEnv,
        class: Option<&str>,
        name: &str,
    ) -> Option<String> {
        let owners = self.by_name.get(name)?;
        let derives = |a: &str, b: &str| {
            [before, after].iter().any(|e| {
                e.enums()
                    .record_def(a)
                    .is_none_or(|r| r.bases.iter().any(|x| x == b))
            })
        };
        owners
            .iter()
            .find(|o| class.is_none_or(|c| *o == c || derives(o, c) || derives(c, o)))
            .map(|o| format!("`{name}` of {o}"))
    }
}
