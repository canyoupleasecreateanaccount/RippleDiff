//! What importing the modules of a snapshot changes through the functions
//! and methods it runs, in whatever module they are: `@register("csv")`
//! with `register` from another module fills its registry, `class Csv(Base)`
//! runs `Base.__init_subclass__`, `Conf.mode = "x"` changes a class of
//! another module. A run does not import modules, so it must not read such
//! a registry as it is written (empty).

mod fresh;
pub(super) mod objects;

use crate::fast::{HashMap, HashSet};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_comprehension, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, ExprContext, Stmt};
use ruff_text_size::Ranged;

use super::{READING_METHODS, dotted, not_imported_by_product};
use crate::languages::python::ParsedModule;
use crate::languages::python::privates::symbol_in;

/// Functions one module's import is followed into, at most.
const MAX_RUNS: usize = 4000;

/// Attributes a path has below the deepest module, at most. A function that
/// calls itself with `error.__cause__` gets a longer path each time; what
/// follows this many changes nothing in what the path starts at.
const MAX_ATTRIBUTES: usize = 8;

/// Something changed at import time.
#[derive(Default, Debug, Clone)]
pub(super) struct Change {
    /// The methods called on it; `None` when it changes in another way.
    pub methods: Option<BTreeSet<String>>,
    /// The modules whose import does it.
    pub importers: BTreeSet<String>,
    /// The modules of the code that runs then.
    pub code: BTreeSet<String>,
    /// The statements that do it (each at the top level of its module, or
    /// in a class there).
    pub statements: BTreeSet<[u32; 2]>,
    /// The same, each with its module.
    pub places: BTreeSet<(String, [u32; 2])>,
}

impl Change {
    /// Whether only the import of `module` does it.
    pub fn only_in(&self, module: &str) -> bool {
        self.importers.iter().all(|m| m == module)
    }

    fn add(&mut self, importer: &str, code: &str, at: [u32; 2]) {
        self.importers.insert(importer.to_owned());
        self.code.insert(code.to_owned());
        self.statements.insert(at);
        self.places.insert((importer.to_owned(), at));
    }
}

#[derive(Default, Debug)]
pub(super) struct Effects {
    /// Module-level containers and objects of classes of the analyzed code,
    /// by full symbol.
    pub names: BTreeMap<String, Change>,
    /// The same by a statement at the top level itself (`NAMES["a"] = 1`).
    pub direct: BTreeMap<String, Change>,
    /// The names among `names` a function assigns (`global ready`).
    pub rebound: BTreeSet<String>,
    /// Names given to a function outside the analyzed code, which may change
    /// them, with the statements that do.
    pub given_out: BTreeMap<String, BTreeSet<super::ImportPlace>>,
    /// What the decorators of a class do to it, for those with one of the
    /// analyzed code.
    pub decorated: BTreeMap<String, Decorated>,
    /// Classes with attributes stored under computed names, or given to a
    /// function outside the analyzed code.
    open: BTreeSet<String>,
    /// Class attributes, as `module.Class.attribute` of the class that binds
    /// them, and attributes of functions and methods (`module.f.attribute`)
    /// but for what their own decorators set.
    pub class_attrs: BTreeMap<String, Change>,
    /// Functions and methods with attributes stored under computed names, or
    /// given to a function outside the analyzed code.
    pub open_functions: BTreeSet<String>,
    /// The functions and methods among the owners in `class_attrs`.
    pub functions: BTreeSet<String>,
    /// The names of attributes stored on something the walk cannot tell,
    /// which may be a function; `*`: a computed name.
    pub loose: BTreeSet<String>,
    /// The names with an underscore the code gives attributes of something
    /// other than its own object: how it marks functions (`f._rule = text`).
    pub marks: BTreeSet<String>,
    /// What calling the methods of the module-level objects changes on them.
    pub objects: BTreeMap<String, Rc<objects::Kept>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Decorated {
    /// They give it back; the attributes they set are among
    /// `Effects::class_attrs`.
    Kept,
    /// Some are methods of objects from outside the analyzed code, named by
    /// what makes the object (`catalogue.create().register`); the others
    /// keep it.
    Outside(Vec<String>),
    /// One may do more.
    Changed,
}

/// A function, a method, a function in one, or the top level of a module.
#[derive(Default)]
struct Code<'a> {
    module: usize,
    def: Option<&'a ast::StmtFunctionDef>,
    /// The top-level statement (in a class: the statement of its body) that
    /// defines it, for one not in a function.
    at: [u32; 2],
    /// The class of a method, and its first parameter unless static.
    class: Option<String>,
    this: Option<String>,
    /// That parameter is the class: a classmethod, `__init_subclass__`,
    /// `__new__`.
    on_class: bool,
    parent: Option<usize>,
    params: Vec<String>,
    /// Names it binds; one bound once to a dotted path, with that path.
    locals: HashMap<String, Option<Vec<String>>>,
    /// What the names it binds may hold.
    sources: HashMap<String, Vec<Source>>,
    /// The defaults of its parameters, by the place of the parameter.
    defaults: HashMap<usize, Vec<Source>>,
    /// What it gives back.
    returns: Vec<Source>,
    globals: HashSet<String>,
    touches: Vec<Touched>,
    calls: Vec<Call>,
    nested: HashMap<String, usize>,
    /// The names it returns; `returns_other`: something else too.
    returned: Vec<String>,
    returns_other: bool,
}

impl Code<'_> {
    /// Whether it gives back what it is given; `called`: whether the
    /// function it returns does.
    fn gives_back(&self, called: bool) -> bool {
        use crate::languages::python::eval::returns_only;
        let first = |def: &ast::StmtFunctionDef, n: usize| {
            !def.is_async
                && def
                    .parameters
                    .iter_non_variadic_params()
                    .nth(n)
                    .is_some_and(|p| returns_only(def, p.parameter.name.as_str(), 0))
        };
        let Some(def) = self.def else {
            return false;
        };
        let plain = |def: &ast::StmtFunctionDef| {
            def.decorator_list.iter().all(|d| {
                matches!(&d.expression, Expr::Name(n)
                    if matches!(n.id.as_str(), "classmethod" | "staticmethod"))
            })
        };
        if !plain(def) {
            return false;
        }
        if !called {
            return first(def, usize::from(self.this.is_some()));
        }
        let Some(Stmt::Return(r)) = def.body.last() else {
            return false;
        };
        let Some(Expr::Name(n)) = r.value.as_deref() else {
            return false;
        };
        let inner = def.body.iter().find_map(|s| match s {
            Stmt::FunctionDef(f) if f.name.id == n.id => Some(f),
            _ => None,
        });
        inner.is_some_and(|f| f.decorator_list.is_empty() && first(f, 0))
            && returns_only(def, n.id.as_str(), 1)
    }
}

/// Whether a call of the function gives a context manager made of its
/// generator, and runs none of its body.
fn makes_manager(def: &ast::StmtFunctionDef) -> bool {
    def.decorator_list.iter().any(|d| {
        dotted(&d.expression)
            .is_some_and(|p| matches!(p.last(), Some(&("contextmanager" | "asynccontextmanager"))))
    })
}

/// An object of the program by the path that names it.
#[derive(Clone, PartialEq)]
struct Source {
    /// A first name `RESULT...` is what the function named there gives.
    path: Vec<String>,
    /// Something it holds, not the object itself.
    part: bool,
}

/// The start of a name that stands for the result of a call.
const RESULT: &str = "\0result:";

/// The place of a parameter a call does not give a value for.
const NOT_GIVEN: &str = "\0default";

/// How many objects one name may stand for, at most.
const MAX_SOURCES: usize = 12;

struct Touched {
    /// The object changed, or the one that holds it.
    of: Source,
    how: How,
    at: [u32; 2],
}

#[derive(Clone)]
enum How {
    /// The method called on it.
    Method(String),
    /// The attribute stored on it.
    Stored(String),
    /// A function assigns the module-level name.
    Rebound,
    Other,
}

struct Call {
    parts: Vec<String>,
    /// Its result is called as well (`@register("x")`).
    again: bool,
    /// The dotted arguments given by position, and those given by name.
    args: Vec<Option<Vec<String>>>,
    named: Vec<(Option<String>, Vec<String>)>,
    /// The class its result is called with.
    made: Option<String>,
    at: [u32; 2],
}

#[derive(Default)]
struct Class {
    module: String,
    bases: Vec<String>,
    metaclass: Option<String>,
    /// Names its body binds.
    body: BTreeSet<String>,
    /// Attributes its methods set on their object.
    on_self: BTreeSet<String>,
    /// Attributes in which it keeps an object of itself (`cls.only =
    /// super().__new__(cls)`).
    own_objects: BTreeSet<String>,
    at: [u32; 2],
}

/// What a module-level name is bound to.
enum Held {
    Container,
    /// The callee of `X = Class(...)`.
    Made(Vec<String>),
}

/// A decorator by the parts of its name (none: it is not a name), and whether
/// it is called.
type Decoration = (Option<Vec<String>>, bool);

/// A run of code: which, on what, with what, and how deep.
type Seen = (usize, Option<String>, Vec<Option<Vec<String>>>, [u32; 2]);

#[derive(Default)]
struct Program<'a> {
    codes: Vec<Code<'a>>,
    tops: Vec<usize>,
    names: Vec<&'a String>,
    functions: HashMap<String, usize>,
    classes: BTreeMap<String, Class>,
    held: HashMap<String, Held>,
    stars: HashMap<String, Vec<String>>,
    /// The names of the methods of its classes.
    methods: HashSet<String>,
    /// The decorators of a class of a module, and whether each is called.
    decorated: BTreeMap<String, Vec<Decoration>>,
}

/// The name written for the class a metaclass's `__new__` makes, and the
/// object of another `__new__`.
const MADE: &str = "\0made";

/// Builtin functions whose result holds what is in their arguments.
const PASSES_ON: &[&str] = &[
    "dict",
    "enumerate",
    "filter",
    "frozenset",
    "iter",
    "list",
    "map",
    "max",
    "min",
    "next",
    "reversed",
    "set",
    "sorted",
    "tuple",
    "vars",
    "zip",
];

/// The methods that change a list, dict, set or deque.
const CHANGING_METHODS: &[&str] = &[
    "add",
    "append",
    "appendleft",
    "clear",
    "difference_update",
    "discard",
    "extend",
    "extendleft",
    "insert",
    "intersection_update",
    "move_to_end",
    "pop",
    "popitem",
    "popleft",
    "remove",
    "reverse",
    "rotate",
    "setdefault",
    "sort",
    "subtract",
    "symmetric_difference_update",
    "update",
];

/// The objects `e` may give: named by a path (`cls.items`), held by one
/// (`cls.items[a].b`) or given by a function.
fn sources(e: &Expr, part: bool, out: &mut Vec<Source>) {
    if out.len() >= MAX_SOURCES {
        return;
    }
    if let Some(p) = dotted(e) {
        let path = p.iter().map(|x| (*x).to_owned()).collect();
        return out.push(Source { path, part });
    }
    match e {
        Expr::Attribute(a) => sources(&a.value, true, out),
        Expr::Subscript(s) => sources(&s.value, true, out),
        Expr::Call(c) => {
            if let Expr::Name(n) = c.func.as_ref()
                && PASSES_ON.contains(&n.id.as_str())
            {
                for a in &c.arguments.args {
                    sources(a, true, out);
                }
                return;
            }
            if let Some(p) = dotted(&c.func) {
                let path = vec![format!("{RESULT}{}", p.join("."))];
                out.push(Source { path, part });
            }
            if let Expr::Attribute(a) = c.func.as_ref() {
                sources(&a.value, true, out);
            }
        }
        Expr::If(i) => {
            sources(&i.body, part, out);
            sources(&i.orelse, part, out);
        }
        Expr::BoolOp(b) => b.values.iter().for_each(|v| sources(v, part, out)),
        Expr::Named(n) => sources(&n.value, part, out),
        Expr::Await(a) => sources(&a.value, part, out),
        Expr::Starred(x) => sources(&x.value, true, out),
        Expr::Tuple(t) => t.elts.iter().for_each(|v| sources(v, true, out)),
        Expr::List(t) => t.elts.iter().for_each(|v| sources(v, true, out)),
        _ => {}
    }
}

/// The dotted callee of a call; `Class().method` counts as `Class.method`.
fn callee(func: &Expr) -> Option<Vec<String>> {
    if let Some(p) = dotted(func) {
        return Some(p.iter().map(|x| (*x).to_owned()).collect());
    }
    let Expr::Attribute(a) = func else {
        return None;
    };
    let Expr::Call(c) = a.value.as_ref() else {
        return None;
    };
    let mut p: Vec<String> = dotted(&c.func)?.iter().map(|x| (*x).to_owned()).collect();
    p.push(a.attr.to_string());
    Some(p)
}

/// Builtin functions that do not change what they are given.
const KEEPS_ARGUMENTS: &[&str] = &[
    "abs",
    "all",
    "any",
    "bool",
    "callable",
    "dict",
    "enumerate",
    "filter",
    "frozenset",
    "getattr",
    "hasattr",
    "id",
    "int",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "list",
    "map",
    "max",
    "min",
    "print",
    "range",
    "repr",
    "reversed",
    "set",
    "sorted",
    "str",
    "sum",
    "super",
    "tuple",
    "type",
    "zip",
];

/// Modules outside the analyzed code whose functions do not change what they
/// are given.
const READING_MODULES: &[&str] = &[
    "copy",
    "inspect",
    "itertools",
    "json",
    "logging",
    "math",
    "os",
    "pprint",
    "re",
    "sys",
    "textwrap",
    "traceback",
    "typing",
    "warnings",
];

struct Walk<'a, 'p> {
    program: &'p mut Program<'a>,
    module: usize,
    cur: usize,
    /// The classes around, with the names their body bound so far.
    classes: Vec<(String, BTreeSet<String>)>,
    /// How many functions are around.
    depth: u32,
    /// The top-level statement.
    at: [u32; 2],
}

impl<'a> Walk<'a, '_> {
    fn code(&mut self) -> &mut Code<'a> {
        &mut self.program.codes[self.cur]
    }

    fn in_class_body(&self) -> bool {
        self.program.codes[self.cur].class.is_none() && !self.classes.is_empty()
            || self.classes.len() > 1
    }

    fn touch(&mut self, receiver: &Expr, how: How) {
        let mut found = Vec::new();
        sources(receiver, false, &mut found);
        for mut of in found {
            let at = self.at;
            if self.in_class_body()
                && let Some((class, names)) = self.classes.last()
                && names.contains(&of.path[0])
            {
                // `act.label = "A"` after `def act` in the class.
                let full = format!("{class}.{}", of.path[0]);
                if !self.program.functions.contains_key(&full) {
                    continue;
                }
                of.path[0] = full;
            }
            let how = how.clone();
            self.code().touches.push(Touched { of, how, at });
        }
    }

    /// `target` may hold what `value` gives; `part`: something it holds.
    fn holds(&mut self, target: &Expr, value: &Expr, part: bool) {
        match (target, value) {
            (Expr::Name(n), _) => {
                if self.in_class_body() || self.code().globals.contains(n.id.as_str()) {
                    return;
                }
                let mut found = Vec::new();
                sources(value, part, &mut found);
                let held = self.code().sources.entry(n.id.to_string()).or_default();
                for s in found {
                    if held.len() < MAX_SOURCES && !held.contains(&s) {
                        held.push(s);
                    }
                }
            }
            (Expr::Starred(s), _) => self.holds(&s.value, value, true),
            (Expr::Tuple(ast::ExprTuple { elts, .. }), Expr::Tuple(v))
            | (Expr::List(ast::ExprList { elts, .. }), Expr::Tuple(v))
                if elts.len() == v.elts.len() =>
            {
                for (t, v) in elts.iter().zip(&v.elts) {
                    self.holds(t, v, part);
                }
            }
            (
                Expr::Tuple(ast::ExprTuple { elts, .. }) | Expr::List(ast::ExprList { elts, .. }),
                _,
            ) => {
                for t in elts {
                    self.holds(t, value, true);
                }
            }
            _ => {}
        }
    }

    fn call(&mut self, func: &Expr, args: Option<&'a ast::Arguments>, again: bool) {
        let Some(parts) = callee(func) else { return };
        let at = self.at;
        let path = |e: &Expr| -> Option<Vec<String>> {
            dotted(e).map(|p| p.iter().map(|x| (*x).to_owned()).collect())
        };
        let named = args
            .iter()
            .flat_map(|a| a.keywords.iter())
            .filter_map(|k| Some((k.arg.as_ref().map(ToString::to_string), path(&k.value)?)))
            .collect();
        let args = args.iter().flat_map(|a| a.args.iter()).map(path).collect();
        self.code().calls.push(Call {
            parts,
            again,
            args,
            named,
            made: None,
            at,
        });
    }

    fn bind(&mut self, name: &str, path: Option<Vec<String>>) {
        if self.in_class_body() {
            if let Some((_, names)) = self.classes.last_mut() {
                names.insert(name.to_owned());
            }
            return;
        }
        let code = self.code();
        code.locals
            .entry(name.to_owned())
            .and_modify(|p| *p = None)
            .or_insert(path);
    }

    /// The decorators of a definition, which get the class or the function
    /// `made`.
    fn decorators(&mut self, list: &'a [ast::Decorator], made: Option<&str>) {
        for d in list {
            let (func, called) = match &d.expression {
                Expr::Call(c) => (c.func.as_ref(), Some(c)),
                e => (e, None),
            };
            if let Some(c) = called {
                for a in &c.arguments.args {
                    self.visit_expr(a);
                }
                for k in &c.arguments.keywords {
                    self.visit_expr(&k.value);
                }
            }
            if let Expr::Attribute(a) = func {
                self.touch(&a.value, How::Method(a.attr.to_string()));
            }
            self.call(func, called.map(|c| &c.arguments), called.is_some());
            if let Some(made) = made
                && let Some(call) = self.code().calls.last_mut()
            {
                if called.is_some() {
                    call.made = Some(made.to_owned());
                } else {
                    call.args = vec![Some(vec![made.to_owned()])];
                }
            }
        }
    }
}

impl<'a> Visitor<'a> for Walk<'a, '_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                let made = self.defined(f.name.as_str());
                self.decorators(&f.decorator_list, made.as_deref());
                for d in f.parameters.iter_non_variadic_params() {
                    if let Some(e) = &d.default {
                        self.visit_expr(e);
                    }
                }
                let in_body = self.in_class_body();
                let class = in_body
                    .then(|| self.classes.last().map(|(c, _)| c.clone()))
                    .flatten();
                let decorated = |name: &str| {
                    f.decorator_list
                        .iter()
                        .any(|d| matches!(&d.expression, Expr::Name(n) if n.id.as_str() == name))
                };
                let params: Vec<String> =
                    f.parameters.iter().map(|p| p.name().to_string()).collect();
                let name = f.name.as_str();
                let mut defaults: HashMap<usize, Vec<Source>> = HashMap::default();
                for p in f.parameters.iter_non_variadic_params() {
                    let mut found = Vec::new();
                    if let Some(e) = &p.default {
                        sources(e, false, &mut found);
                    }
                    let name = p.parameter.name.as_str();
                    if !found.is_empty()
                        && let Some(i) = params.iter().position(|p| p == name)
                    {
                        defaults.insert(i, found);
                    }
                }
                let code = Code {
                    module: self.module,
                    def: Some(f),
                    at: self.at,
                    this: class
                        .as_ref()
                        .filter(|_| !decorated("staticmethod"))
                        .and_then(|_| params.first().cloned()),
                    on_class: decorated("classmethod")
                        || matches!(name, "__new__" | "__init_subclass__"),
                    class: class.clone(),
                    parent: (self.depth > 0).then_some(self.cur),
                    params,
                    defaults,
                    ..Code::default()
                };
                self.program.codes.push(code);
                let at = self.program.codes.len() - 1;
                self.bind(name, None);
                if let Some(c) = &class {
                    self.program.methods.insert(name.to_owned());
                    if self.depth == 0 {
                        self.program.functions.insert(format!("{c}.{name}"), at);
                    }
                } else if self.depth == 0 {
                    let module = self.program.names[self.module];
                    self.program
                        .functions
                        .insert(format!("{module}.{name}"), at);
                } else {
                    self.code().nested.insert(name.to_owned(), at);
                }
                let saved = (self.cur, std::mem::take(&mut self.classes), self.depth);
                self.cur = at;
                self.depth += 1;
                for s in &f.body {
                    self.visit_stmt(s);
                }
                (self.cur, self.classes, self.depth) = saved;
            }
            Stmt::ClassDef(c) => {
                let module = self.program.names[self.module].clone();
                let full = match self.classes.last() {
                    Some((outer, _)) => symbol_in(outer, &c.name),
                    None => symbol_in(&module, &c.name),
                };
                self.bind(c.name.as_str(), None);
                let known = self.depth == 0;
                if known {
                    let path = |e: &Expr| dotted(e).map(|p| p.join("."));
                    self.program.classes.insert(
                        full.clone(),
                        Class {
                            module,
                            bases: c.bases().iter().filter_map(path).collect(),
                            metaclass: c
                                .arguments
                                .iter()
                                .flat_map(|a| a.keywords.iter())
                                .find(|k| k.arg.as_ref().is_some_and(|a| a == "metaclass"))
                                .and_then(|k| path(&k.value)),
                            at: self.at,
                            ..Class::default()
                        },
                    );
                }
                self.decorators(&c.decorator_list, known.then_some(full.as_str()));
                if known && !c.decorator_list.is_empty() {
                    let decorators = c.decorator_list.iter().map(|d| match &d.expression {
                        Expr::Call(c) => (callee(&c.func), true),
                        e => (callee(e), false),
                    });
                    self.program
                        .decorated
                        .insert(full.clone(), decorators.collect());
                }
                self.classes.push((full.clone(), BTreeSet::new()));
                let around = self.at;
                for s in &c.body {
                    let r = s.range();
                    if self.depth == 0 {
                        self.at = [r.start().to_u32(), r.end().to_u32()];
                    }
                    self.visit_stmt(s);
                }
                self.at = around;
                let (_, names) = self.classes.pop().unwrap_or_default();
                if known && let Some(k) = self.program.classes.get_mut(&full) {
                    k.body = names;
                }
            }
            // The module is imported, not run.
            Stmt::If(s) if is_main_check(&s.test) => {
                for clause in &s.elif_else_clauses {
                    for s in &clause.body {
                        self.visit_stmt(s);
                    }
                }
            }
            Stmt::Assign(a) => {
                self.visit_expr(&a.value);
                let path = match a.value.as_ref() {
                    Expr::Call(c) if is_new_call(c) => Some(vec![MADE.to_owned()]),
                    v => dotted(v).map(|p| p.iter().map(|x| (*x).to_owned()).collect()),
                };
                for t in &a.targets {
                    self.holds(t, &a.value, false);
                    if let Expr::Attribute(t) = t {
                        self.keeps_own(t, &a.value);
                    }
                    if let Expr::Name(n) = t
                        && !self.code().globals.contains(n.id.as_str())
                    {
                        self.bind(n.id.as_str(), path.clone());
                        self.hold(n.id.as_str(), &a.value);
                    } else {
                        self.visit_expr(t);
                    }
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    self.visit_expr(v);
                    self.holds(&a.target, v, false);
                }
                match a.target.as_ref() {
                    Expr::Name(n)
                        if a.value.is_some() && !self.code().globals.contains(n.id.as_str()) =>
                    {
                        self.bind(n.id.as_str(), None);
                        if let Some(v) = &a.value {
                            self.hold(n.id.as_str(), v);
                        }
                    }
                    Expr::Name(_) if a.value.is_none() => {}
                    t => self.visit_expr(t),
                }
            }
            Stmt::Global(g) => {
                let names: Vec<String> = g.names.iter().map(ToString::to_string).collect();
                self.code().globals.extend(names);
            }
            Stmt::Return(r) => {
                if let Some(e) = r.value.as_deref() {
                    self.gives(e, false);
                }
                match r.value.as_deref() {
                    Some(Expr::Name(n)) => {
                        let name = n.id.to_string();
                        self.code().returned.push(name);
                    }
                    Some(e) => {
                        self.code().returns_other = true;
                        self.visit_expr(e);
                    }
                    None => {}
                }
            }
            Stmt::For(f) => {
                self.holds(&f.target, &f.iter, true);
                walk_stmt(self, stmt);
            }
            Stmt::With(w) => {
                for item in &w.items {
                    if let Some(t) = &item.optional_vars {
                        self.holds(t, &item.context_expr, false);
                    }
                }
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            // Runs when it is called.
            Expr::Lambda(_) => return,
            Expr::Named(n) => self.holds(&n.target, &n.value, false),
            Expr::Yield(y) => {
                if let Some(v) = &y.value {
                    self.gives(v, true);
                }
            }
            Expr::Name(n) if n.ctx != ExprContext::Load => {
                if self.code().globals.contains(n.id.as_str()) {
                    self.touch(expr, How::Rebound);
                } else {
                    self.bind(n.id.as_str(), None);
                }
                return;
            }
            Expr::Attribute(a) if a.ctx != ExprContext::Load => {
                let attr = a.attr.to_string();
                if let Expr::Name(n) = a.value.as_ref()
                    && self.program.codes[self.cur].this.as_deref() == Some(n.id.as_str())
                    && !self.program.codes[self.cur].on_class
                    && let Some(c) = self.program.codes[self.cur].class.clone()
                    && let Some(k) = self.program.classes.get_mut(&c)
                {
                    k.on_self.insert(attr.clone());
                }
                self.touch(&a.value, How::Stored(attr));
            }
            Expr::Subscript(s) if s.ctx != ExprContext::Load => {
                self.touch(&s.value, How::Other);
            }
            Expr::Call(c) => {
                match c.func.as_ref() {
                    Expr::Name(n) if matches!(n.id.as_str(), "setattr" | "delattr") => {
                        if let [of, name, ..] = &*c.arguments.args {
                            let name = match name {
                                Expr::StringLiteral(s) => s.value.to_string(),
                                _ => "*".to_owned(),
                            };
                            self.touch(of, How::Stored(name));
                        }
                    }
                    Expr::Attribute(a) => {
                        self.touch(&a.value, How::Method(a.attr.to_string()));
                    }
                    _ => {}
                }
                match c.func.as_ref() {
                    // `register("x")(f)`: the result is called.
                    Expr::Call(inner) => {
                        self.call(&inner.func, Some(&inner.arguments), true);
                    }
                    f => self.call(f, Some(&c.arguments), false),
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn visit_comprehension(&mut self, c: &'a ast::Comprehension) {
        self.holds(&c.target, &c.iter, true);
        walk_comprehension(self, c);
    }
}

impl<'a> Walk<'a, '_> {
    /// The full name of the function `name` defined here; `None` inside a
    /// function.
    fn defined(&self, name: &str) -> Option<String> {
        (self.depth == 0).then(|| match self.classes.last() {
            Some((class, _)) => format!("{class}.{name}"),
            None => format!("{}.{name}", self.program.names[self.module]),
        })
    }

    /// The function returns `e`, or yields it (`part` of what it gives).
    fn gives(&mut self, e: &Expr, part: bool) {
        let mut found = Vec::new();
        sources(e, part, &mut found);
        let returns = &mut self.code().returns;
        for s in found {
            if returns.len() < MAX_SOURCES && !returns.contains(&s) {
                returns.push(s);
            }
        }
    }

    /// `cls.only = super().__new__(cls)`, `cls.only = cls()` in a method:
    /// the class keeps an object of itself.
    fn keeps_own(&mut self, t: &ast::ExprAttribute, value: &Expr) {
        let Expr::Name(of) = t.value.as_ref() else {
            return;
        };
        let code = &self.program.codes[self.cur];
        let Some(class) = code.class.clone() else {
            return;
        };
        let names_it = |n: &str| {
            code.on_class && code.this.as_deref() == Some(n) || class.rsplit('.').next() == Some(n)
        };
        let made = match value {
            Expr::Call(c) => {
                is_new_call(c)
                    || matches!(c.func.as_ref(), Expr::Name(n) if names_it(n.id.as_str()))
            }
            Expr::Name(n) => {
                let path = code.locals.get(n.id.as_str());
                matches!(path, Some(Some(p)) if p[..] == [MADE])
            }
            _ => false,
        };
        if made
            && names_it(of.id.as_str())
            && let Some(k) = self.program.classes.get_mut(&class)
        {
            k.own_objects.insert(t.attr.to_string());
        }
    }

    /// `name = value` at the top level of the module.
    fn hold(&mut self, name: &str, value: &Expr) {
        if self.depth > 0 || !self.classes.is_empty() {
            return;
        }
        let held = match value {
            Expr::Dict(_)
            | Expr::List(_)
            | Expr::Set(_)
            | Expr::DictComp(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_) => Held::Container,
            Expr::Call(c) => match dotted(&c.func).as_deref() {
                Some(
                    [
                        ..,
                        "dict" | "list" | "set" | "OrderedDict" | "defaultdict" | "Counter"
                        | "deque",
                    ],
                ) => Held::Container,
                Some(p) => Held::Made(p.iter().map(|x| (*x).to_owned()).collect()),
                None => return,
            },
            _ => return,
        };
        let full = format!("{}.{name}", self.program.names[self.module]);
        self.program.held.insert(full, held);
    }
}

/// `__name__ == "__main__"`.
fn is_main_check(test: &Expr) -> bool {
    match test {
        Expr::Compare(c) => {
            c.operands
                .iter()
                .any(|e| matches!(e, Expr::Name(n) if n.id.as_str() == "__name__"))
                && matches!(&*c.ops, [ast::CmpOp::Eq])
        }
        Expr::BoolOp(b) if b.op == ast::BoolOp::And => b.values.iter().any(is_main_check),
        _ => false,
    }
}

/// `super().__new__(...)`, `type.__new__(...)`.
fn is_new_call(c: &ast::ExprCall) -> bool {
    matches!(c.func.as_ref(), Expr::Attribute(a) if a.attr.as_str() == "__new__")
}

/// What a dotted path of the analyzed code names.
enum Item {
    Function(usize),
    /// A function and the attributes that follow it.
    OfFunction(usize, Vec<String>),
    /// A class and what follows it.
    Class(String, Vec<String>),
    /// Another module-level name and what follows it.
    Name(String, Vec<String>),
}

/// The values the parameters of the running functions have: full paths.
type Given = Rc<Vec<(usize, Vec<Option<Vec<String>>>)>>;

/// The value a call gave the parameter `n` of the code `i`: `None` when it
/// gave none, `Some(None)` when it is not a path.
fn given(run: &Run, i: usize, n: usize) -> Option<&Option<Vec<String>>> {
    let (_, given) = run.given.iter().find(|(c, _)| *c == i)?;
    given
        .get(n)
        .filter(|p| p.as_ref().is_none_or(|p| p[0] != NOT_GIVEN))
}

/// The names being looked up, each with the code it is used in.
#[derive(Default)]
struct Met {
    open: Vec<(usize, String)>,
    steps: usize,
}

/// An object by its full path, or something it holds (`part`).
#[derive(PartialEq)]
struct Place {
    path: Vec<String>,
    /// The path starts at an object of that class.
    instance: bool,
    part: bool,
}

/// One function the import runs.
#[derive(Clone)]
struct Run {
    code: usize,
    /// The class it runs on, or the class of the object it runs on
    /// (`instance`).
    on: Option<String>,
    instance: bool,
    /// The class a metaclass makes.
    made: Option<String>,
    given: Given,
    at: [u32; 2],
}

struct Runner<'a, 'p> {
    program: &'p Program<'a>,
    aliases: &'p BTreeMap<&'a String, BTreeMap<String, String>>,
    modules: HashSet<&'p str>,
    /// The first parts of the names of the modules.
    roots: HashSet<&'p str>,
    /// Parts of the longest module name.
    deepest: usize,
}

impl Runner<'_, '_> {
    /// Whether `name` is the full name of a class or a function.
    fn full_name(&self, name: &str) -> bool {
        name.contains('.')
            && (self.program.classes.contains_key(name)
                || self.program.functions.contains_key(name))
    }

    /// The function or method the full path `path` names, its full symbol
    /// and the attributes that follow it.
    fn function_at(&self, path: &[String]) -> Option<(usize, String, Vec<String>)> {
        let (f, rest) = match self.item(path)? {
            Item::Function(f) => (f, Vec::new()),
            Item::OfFunction(f, rest) => (f, rest),
            Item::Class(class, rest) => {
                let (first, rest) = rest.split_first()?;
                (self.method(&class, first)?, rest.to_vec())
            }
            Item::Name(..) => return None,
        };
        let code = &self.program.codes[f];
        let of = code
            .class
            .as_ref()
            .unwrap_or(self.program.names[code.module]);
        Some((f, format!("{of}.{}", code.def?.name), rest))
    }

    /// Whether the full path `path` names an object that is no function: a
    /// class, a container or an object of a class.
    fn no_function(&self, path: &[String]) -> bool {
        match self.item(path) {
            Some(Item::Class(_, rest)) => rest.is_empty(),
            Some(Item::Name(full, rest)) if rest.is_empty() => match self.program.held.get(&full) {
                Some(Held::Container) => true,
                Some(Held::Made(_)) => self.class_of_held(&full).is_some(),
                None => false,
            },
            _ => false,
        }
    }

    /// What the full path `parts` names, through imports and re-exports.
    fn item(&self, parts: &[String]) -> Option<Item> {
        let mut parts: Vec<String> = parts
            .iter()
            .flat_map(|p| p.split('.').map(str::to_owned))
            .collect();
        for _ in 0..8 {
            let mut module = parts[..self.deepest.min(parts.len().saturating_sub(1))].join(".");
            let mut at = self.deepest.min(parts.len().saturating_sub(1));
            while at > 0 && !self.modules.contains(module.as_str()) {
                at -= 1;
                module.truncate(module.rfind('.').unwrap_or(0));
            }
            if at == 0 {
                return None;
            }
            let full = format!("{module}.{}", parts[at]);
            let rest = parts[at + 1..].to_vec();
            if let Some(f) = self.program.functions.get(&full) {
                return Some(if rest.is_empty() {
                    Item::Function(*f)
                } else {
                    Item::OfFunction(*f, rest)
                });
            }
            if self.program.classes.contains_key(&full) {
                let (mut class, mut rest) = (full, rest);
                while let Some(first) = rest.first() {
                    let inner = format!("{class}.{first}");
                    if !self.program.classes.contains_key(&inner) {
                        break;
                    }
                    class = inner;
                    rest.remove(0);
                }
                return Some(Item::Class(class, rest));
            }
            let next = match self.aliases.get(&module).and_then(|a| a.get(&parts[at])) {
                Some(next) if *next != full => next.clone(),
                Some(_) => return Some(Item::Name(full, rest)),
                None => {
                    let star = self.program.stars.get(&module).and_then(|stars| {
                        stars.iter().find(|s| {
                            self.aliases
                                .get(s)
                                .is_some_and(|a| a.contains_key(&parts[at]))
                        })
                    });
                    format!("{}.{}", star?, parts[at])
                }
            };
            parts = next.split('.').map(str::to_owned).chain(rest).collect();
        }
        None
    }

    /// The class and its bases of the analyzed code, nearest first.
    fn chain(&self, class: &str) -> Vec<String> {
        let mut out = vec![class.to_owned()];
        let mut i = 0;
        while i < out.len() && out.len() < 64 {
            if let Some(c) = self.program.classes.get(&out[i]) {
                for b in &c.bases {
                    let path = [c.module.clone(), b.clone()];
                    if let Some(Item::Class(full, rest)) = self.item(&path)
                        && rest.is_empty()
                        && !out.contains(&full)
                    {
                        out.push(full);
                    }
                }
            }
            i += 1;
        }
        out
    }

    fn metaclass(&self, class: &str) -> Option<String> {
        self.chain(class).iter().find_map(|c| {
            let c = self.program.classes.get(c)?;
            match self.item(&[c.module.clone(), c.metaclass.clone()?])? {
                Item::Class(full, rest) if rest.is_empty() => Some(full),
                _ => None,
            }
        })
    }

    fn method(&self, class: &str, name: &str) -> Option<usize> {
        self.chain(class)
            .iter()
            .find_map(|c| self.program.functions.get(&format!("{c}.{name}")).copied())
    }

    /// The full path of what `parts` names in the code of `run`; the flag:
    /// it starts at an object of that class.
    fn path(&self, run: &Run, parts: &[String]) -> Option<(Vec<String>, bool)> {
        let (mut path, instance) = self.whole_path(run, parts)?;
        path.truncate(self.deepest + MAX_ATTRIBUTES);
        Some((path, instance))
    }

    fn whole_path(&self, run: &Run, parts: &[String]) -> Option<(Vec<String>, bool)> {
        let mut parts = parts.to_vec();
        let mut at = Some(run.code);
        for _ in 0..16 {
            let Some(i) = at else { break };
            let code = &self.program.codes[i];
            let root = parts[0].as_str();
            if code.globals.contains(root) {
                break;
            }
            if root == MADE {
                parts[0] = run.made.clone()?;
                return Some((parts, false));
            }
            if code.this.as_deref() == Some(root) {
                parts[0] = run.on.clone()?;
                return Some((parts, run.instance));
            }
            if let Some(n) = code.params.iter().position(|p| p == root) {
                let mut path = match given(run, i, n) {
                    Some(path) => path.clone()?,
                    None => match &code.defaults.get(&n)?[..] {
                        [one] if !one.part && !one.path[0].starts_with(RESULT) => {
                            let around = Run {
                                code: code.parent.unwrap_or(self.program.tops[code.module]),
                                ..run.clone()
                            };
                            self.path(&around, &one.path)?.0
                        }
                        _ => return None,
                    },
                };
                path.extend(parts.drain(1..));
                return Some((path, false));
            }
            // The top level of a module binds module-level names.
            if i != self.program.tops[code.module]
                && let Some(path) = code.locals.get(root)
            {
                let mut path = path.clone()?;
                if path[0] == root {
                    return None;
                }
                path.extend(parts.drain(1..));
                parts = path;
                continue;
            }
            at = code.parent;
        }
        let module = self.program.names[self.program.codes[run.code].module];
        // A decorator gets the full name.
        if self.full_name(&parts[0]) {
            return Some((parts, false));
        }
        parts.insert(0, module.clone());
        Some((parts, false))
    }

    /// The objects `of` may be in the code of `run`, which starts at
    /// `from` or around it.
    fn places(&self, run: &Run, of: &Source, met: &mut Met, out: &mut Vec<Place>) {
        let name = (run.code, of.path[0].clone());
        if out.len() >= MAX_SOURCES || met.steps >= 8 * MAX_SOURCES || met.open.contains(&name) {
            return;
        }
        met.steps += 1;
        met.open.push(name);
        self.places_of(run, of, met, out);
        met.open.pop();
    }

    fn places_of(&self, run: &Run, of: &Source, met: &mut Met, out: &mut Vec<Place>) {
        let rest = &of.path[1..];
        // What is left of `of` in what `s`, in the code of `run`, stands for.
        let go_on = |run: &Run, s: &Source, met: &mut Met, out: &mut Vec<Place>| {
            let mut path = s.path.clone();
            if !s.part {
                path.extend(rest.iter().cloned());
            }
            let part = s.part || of.part;
            self.places(run, &Source { path, part }, met, out);
        };
        if let Some(callee) = of.path[0].strip_prefix(RESULT) {
            let parts: Vec<String> = callee.split('.').map(str::to_owned).collect();
            let mut found = Vec::new();
            let callee = Source {
                path: parts,
                part: false,
            };
            self.places(run, &callee, met, &mut found);
            for place in found.iter().filter(|p| !p.part) {
                if let Some((code, on, instance)) = self.function(&place.path, place.instance) {
                    let of_callee = Run {
                        code,
                        on,
                        instance,
                        made: None,
                        given: Rc::default(),
                        at: run.at,
                    };
                    for s in &self.program.codes[code].returns {
                        go_on(&of_callee, s, met, out);
                    }
                }
            }
            return;
        }
        let root = of.path[0].as_str();
        let found = |path: Vec<String>, instance: bool, out: &mut Vec<Place>| {
            let place = Place {
                path,
                instance,
                part: of.part,
            };
            if !out.contains(&place) {
                out.push(place);
            }
        };
        let with = |first: &[String]| [first, rest].concat();
        let mut at = Some(run.code);
        while let Some(i) = at {
            let code = &self.program.codes[i];
            if code.globals.contains(root) {
                break;
            }
            if root == MADE {
                if let Some(made) = &run.made {
                    found(with(std::slice::from_ref(made)), false, out);
                }
                return;
            }
            if code.this.as_deref() == Some(root) {
                if let Some(on) = &run.on {
                    found(with(std::slice::from_ref(on)), run.instance, out);
                }
                return;
            }
            let top = i == self.program.tops[code.module];
            let here = Run {
                code: i,
                ..run.clone()
            };
            let around = Run {
                code: code.parent.unwrap_or(self.program.tops[code.module]),
                ..run.clone()
            };
            let param = code.params.iter().position(|p| p == root);
            if let Some(n) = param {
                match given(run, i, n) {
                    Some(Some(path)) => found(with(path), false, out),
                    Some(None) => {}
                    None => {
                        for s in code.defaults.get(&n).into_iter().flatten() {
                            go_on(&around, s, met, out);
                        }
                    }
                }
            }
            // The top level of a module binds module-level names.
            let bound = !top && code.locals.contains_key(root);
            if bound {
                for s in code.sources.get(root).into_iter().flatten() {
                    if s.path[0] != root {
                        go_on(&here, s, met, out);
                    }
                }
            }
            if bound || param.is_some() {
                return;
            }
            at = code.parent;
        }
        // A decorator gets the full name.
        if self.full_name(root) {
            return found(of.path.clone(), false, out);
        }
        let module = self.program.codes[run.code].module;
        let name = self.program.names[module];
        let top = self.program.tops[module];
        if !self.program.held.contains_key(&format!("{name}.{root}")) {
            let at_top = Run {
                code: top,
                ..run.clone()
            };
            for s in self.program.codes[top]
                .sources
                .get(root)
                .into_iter()
                .flatten()
            {
                if s.path[0] != root {
                    go_on(&at_top, s, met, out);
                }
            }
        }
        found(
            [std::slice::from_ref(name), &of.path[..]].concat(),
            false,
            out,
        );
    }

    /// The function or method `path` names, the class it runs on and
    /// whether it runs on an object of it.
    fn function(&self, path: &[String], instance: bool) -> Option<(usize, Option<String>, bool)> {
        let of_class = |class: String, m: &str, instance: bool| {
            let f = self.method(&class, m)?;
            let on_class = self.program.codes[f].on_class;
            Some((f, Some(class), instance && !on_class))
        };
        match self.item(path)? {
            Item::Function(f) => Some((f, None, false)),
            Item::OfFunction(..) => None,
            Item::Class(class, rest) => match &rest[..] {
                [m] => of_class(class, m, instance),
                _ => None,
            },
            Item::Name(full, rest) => {
                let ([m], Some(Held::Made(callee))) = (&rest[..], self.program.held.get(&full))
                else {
                    return None;
                };
                let module = full.rsplit_once('.').map_or("", |(m, _)| m);
                let mut path = vec![module.to_owned()];
                path.extend(callee.iter().cloned());
                match self.item(&path)? {
                    Item::Class(class, none) if none.is_empty() => of_class(class, m, true),
                    _ => None,
                }
            }
        }
    }

    /// The class that binds the attribute `attr` that code run on `class`
    /// changes; `None` for an attribute of the object.
    fn owner(&self, class: &str, attr: &str, instance: bool) -> Option<String> {
        let chain = self.chain(class);
        let get = |c: &String| self.program.classes.get(c);
        if instance
            && chain
                .iter()
                .filter_map(get)
                .any(|c| c.on_self.contains(attr))
        {
            return None;
        }
        chain
            .iter()
            .find(|c| get(c).is_some_and(|c| c.body.contains(attr)))
            .cloned()
    }

    /// What the decorators of the class `full` do to it.
    fn decorated(&self, full: &str, open: &BTreeSet<String>) -> Option<Decorated> {
        let module = &self.program.classes.get(full)?.module;
        let mut outside = Vec::new();
        for (parts, called) in self.program.decorated.get(full)? {
            let parts = parts.as_ref()?;
            let mut path = vec![module.clone()];
            path.extend(parts.iter().cloned());
            let code = match self.item(&path)? {
                Item::Function(f) => f,
                Item::OfFunction(..) => return None,
                Item::Class(class, rest) => match &rest[..] {
                    [m] => self.method(&class, m)?,
                    _ => return Some(Decorated::Changed),
                },
                Item::Name(name, rest) => {
                    let Some(Held::Made(callee)) = self.program.held.get(&name) else {
                        return Some(Decorated::Changed);
                    };
                    let module = name.rsplit_once('.').map_or("", |(m, _)| m).to_owned();
                    let mut path = vec![module.clone()];
                    path.extend(callee.iter().cloned());
                    match (self.item(&path), &rest[..]) {
                        (Some(Item::Class(class, none)), [m]) if none.is_empty() => {
                            self.method(&class, m)?
                        }
                        (None, [_, ..]) => {
                            let from = self
                                .aliases
                                .get(&module)
                                .and_then(|a| a.get(&callee[0]))
                                .filter(|from| !self.inside(from));
                            let Some(from) = from else {
                                return Some(Decorated::Changed);
                            };
                            let made = std::iter::once(from)
                                .chain(&callee[1..])
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(".");
                            let call = if *called { "()" } else { "" };
                            outside.push(format!("{made}().{}{call}", rest.join(".")));
                            continue;
                        }
                        _ => return Some(Decorated::Changed),
                    }
                }
            };
            if !self.program.codes[code].gives_back(*called) {
                return Some(Decorated::Changed);
            }
        }
        Some(if !outside.is_empty() {
            Decorated::Outside(outside)
        } else if open.contains(full) {
            Decorated::Changed
        } else {
            Decorated::Kept
        })
    }

    /// Whether `path` is of the analyzed code.
    fn inside(&self, path: &str) -> bool {
        self.roots.contains(path.split('.').next().unwrap_or(path))
    }

    /// Follows what the import of module `m` runs into `out`.
    fn import(&self, m: usize, out: &mut Effects) {
        let mut queue: VecDeque<Run> = VecDeque::new();
        let mut seen: HashSet<Seen> = HashSet::default();
        let top = self.program.tops[m];
        let name = self.program.names[m];
        let run = Run {
            code: top,
            on: None,
            instance: false,
            made: None,
            given: Rc::default(),
            at: [0, 0],
        };
        self.step(&run, true, name, out, &mut queue);
        // Making a class runs the hooks of its bases and its metaclass.
        let of_module = self
            .program
            .classes
            .iter()
            .filter(|(_, c)| c.module == *name);
        for (full, c) in of_module {
            let hook = self.chain(full)[1..].iter().find_map(|b| {
                self.program
                    .functions
                    .get(&format!("{b}.__init_subclass__"))
            });
            let meta = self.metaclass(full).filter(|meta| meta != full);
            let of_meta = |name: &str| meta.as_ref().and_then(|meta| self.method(meta, name));
            for (code, on) in [
                (hook.copied(), Some(full.clone())),
                (of_meta("__init__"), Some(full.clone())),
                (of_meta("__new__"), meta.clone()),
            ] {
                if let Some(code) = code {
                    queue.push_back(Run {
                        code,
                        on,
                        instance: false,
                        made: Some(full.clone()),
                        given: Rc::default(),
                        at: c.at,
                    });
                }
            }
        }
        while let Some(run) = queue.pop_front() {
            if seen.len() >= MAX_RUNS {
                break;
            }
            let given = run
                .given
                .iter()
                .flat_map(|(_, g)| g.iter().cloned())
                .collect();
            if seen.insert((run.code, run.on.clone().or(run.made.clone()), given, run.at)) {
                self.step(&run, false, name, out, &mut queue);
            }
        }
    }

    /// What the code of `run` itself changes, and the functions it calls.
    fn step(
        &self,
        run: &Run,
        top: bool,
        importer: &str,
        out: &mut Effects,
        queue: &mut VecDeque<Run>,
    ) {
        let code = &self.program.codes[run.code];
        let mut loose = BTreeSet::new();
        let mut touched = Vec::new();
        for t in &code.touches {
            let mut places = Vec::new();
            self.places(run, &t.of, &mut Met::default(), &mut places);
            if let How::Stored(attr) = &t.how {
                let told = |p: &Place| {
                    !p.part
                        && if p.instance {
                            p.path.len() == 1
                        } else {
                            self.no_function(&p.path) || self.function_at(&p.path).is_some()
                        }
                };
                // By convention `self` and `cls` are no functions.
                let an_object = matches!(&t.of.path[..], [me] if me == "self" || me == "cls");
                let other = || match &t.of.path[..] {
                    [name] => !t.of.part && self.program.no_own_function(run.code, name),
                    // A module, by its name.
                    [sys, modules] => t.of.part && sys == "sys" && modules == "modules",
                    _ => false,
                };
                if (places.is_empty() && !an_object || !places.iter().all(told)) && !other() {
                    loose.insert(attr.clone());
                }
            }
            touched.extend(places.into_iter().map(|p| (t, p)));
        }
        out.loose.extend(loose);
        for (t, place) in touched {
            let at = if top { t.at } else { run.at };
            let Place {
                path,
                instance,
                part,
            } = place;
            // `self.x = 1` on the object itself.
            if instance && path.len() == 1 {
                continue;
            }
            let how = match &t.how {
                // What an unknown thing it holds is asked to do: text has
                // no method that changes it.
                How::Method(m)
                    if part
                        && !CHANGING_METHODS.contains(&m.as_str())
                        && !self.program.methods.contains(m) =>
                {
                    continue;
                }
                _ if part => &How::Other,
                how => how,
            };
            let method = match how {
                How::Method(m) => Some(m.clone()),
                How::Stored(_) | How::Rebound | How::Other => None,
            };
            // An attribute of a function: `f.x = 1`, `f.x.append(1)`.
            if let Some((f, symbol, rest)) = self.function_at(&path) {
                let attr = match (rest.first(), how) {
                    (Some(attr), _) => attr,
                    (None, How::Stored(attr)) => attr,
                    (None, _) => continue,
                };
                let reads = rest.len() == 1
                    && method
                        .as_ref()
                        .is_some_and(|m| READING_METHODS.contains(&m.as_str()));
                if reads || self.program.codes[f].at == at && importer == self.module_name(f) {
                    continue;
                }
                if attr == "*" {
                    out.open_functions.insert(symbol);
                    continue;
                }
                let entry = out.class_attrs.entry(format!("{symbol}.{attr}"));
                out.functions.insert(symbol);
                entry
                    .or_default()
                    .add(importer, self.program.names[code.module], at);
                continue;
            }
            let entry = match self.item(&path) {
                Some(Item::Class(class, rest)) => {
                    let attr = match (rest.first(), how) {
                        // Its method is called: followed as a call.
                        (None, How::Method(_) | How::Rebound | How::Other) => continue,
                        (None, How::Stored(attr)) => {
                            if attr == "*" {
                                out.open.insert(class);
                                continue;
                            }
                            out.class_attrs
                                .entry(format!("{class}.{attr}"))
                                .or_default()
                        }
                        (Some(attr), _) => {
                            if rest.len() == 1
                                && method
                                    .as_ref()
                                    .is_some_and(|m| READING_METHODS.contains(&m.as_str()))
                            {
                                continue;
                            }
                            // One set on the class after its body.
                            let own = || (top && !instance).then(|| class.clone());
                            let Some(owner) = self.owner(&class, attr, instance).or_else(own)
                            else {
                                continue;
                            };
                            out.class_attrs
                                .entry(format!("{owner}.{attr}"))
                                .or_default()
                        }
                    };
                    attr.methods = None;
                    attr
                }
                Some(Item::Name(full, rest)) => {
                    let rebound = matches!(how, How::Rebound);
                    match self.program.held.get(&full) {
                        _ if rebound => {
                            out.rebound.insert(full.clone());
                        }
                        Some(Held::Container)
                            if rest.is_empty()
                                && method
                                    .as_ref()
                                    .is_some_and(|m| READING_METHODS.contains(&m.as_str())) =>
                        {
                            continue;
                        }
                        Some(Held::Container) => {}
                        Some(Held::Made(callee)) => {
                            let module = full.rsplit_once('.').map_or("", |(m, _)| m);
                            let mut path = vec![module.to_owned()];
                            path.extend(callee.iter().cloned());
                            if !matches!(self.item(&path), Some(Item::Class(..))) {
                                continue;
                            }
                        }
                        None => continue,
                    }
                    let names = if top { &mut out.direct } else { &mut out.names };
                    let new = !names.contains_key(&full);
                    let entry = names.entry(full).or_default();
                    match method.filter(|_| rest.is_empty()) {
                        Some(m) if new => entry.methods = Some(BTreeSet::from([m])),
                        Some(m) => {
                            if let Some(ms) = &mut entry.methods {
                                ms.insert(m);
                            }
                        }
                        None => entry.methods = None,
                    }
                    entry
                }
                _ => continue,
            };
            entry.add(importer, self.program.names[code.module], at);
        }
        for c in &code.calls {
            let at = if top { c.at } else { run.at };
            // `register(f)`, `@mod.register` with `register = Registry()`.
            if let Some(full) = self.called_object(run, &c.parts) {
                let new = !out.names.contains_key(&full);
                let entry = out.names.entry(full).or_default();
                if new {
                    entry.methods = Some(BTreeSet::new());
                }
                if let Some(methods) = &mut entry.methods {
                    methods.insert("__call__".to_owned());
                }
                entry.add(importer, self.program.names[code.module], at);
            }
            let keeps = match &c.parts[..] {
                [f] => KEEPS_ARGUMENTS.contains(&f.as_str()),
                [.., f] => matches!(f.as_str(), "getmembers" | "signature" | "wraps"),
                [] => false,
            } || self.reads_only(run, &c.parts);
            if !self.follow(run, c, at, queue) && !keeps {
                let named = c.named.iter().map(|(_, path)| path);
                let given = c.args.iter().flatten().chain(named);
                for a in given {
                    match self.path(run, a).and_then(|(path, _)| self.item(&path)) {
                        Some(Item::Name(full, _)) => {
                            let places = out.given_out.entry(full).or_default();
                            places.insert((importer.to_owned(), at));
                        }
                        Some(Item::Class(class, rest)) if rest.is_empty() => {
                            out.open.insert(class);
                        }
                        _ => {
                            let of = self.path(run, a).and_then(|(p, _)| self.function_at(&p));
                            if let Some((f, symbol, rest)) = of
                                && rest.is_empty()
                                && !(self.program.codes[f].at == at
                                    && importer == self.module_name(f))
                            {
                                out.open_functions.insert(symbol);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The module-level object of a class of the analyzed code that `callee`
    /// names itself.
    fn called_object(&self, run: &Run, callee: &[String]) -> Option<String> {
        let (path, _) = self.path(run, callee)?;
        let Some(Item::Name(full, rest)) = self.item(&path) else {
            return None;
        };
        (rest.is_empty() && self.class_of_held(&full).is_some()).then_some(full)
    }

    /// The class of the analyzed code the module-level object `full` is made
    /// of.
    fn class_of_held(&self, full: &str) -> Option<String> {
        let Held::Made(callee) = self.program.held.get(full)? else {
            return None;
        };
        let module = full.rsplit_once('.').map_or("", |(m, _)| m);
        let mut path = vec![module.to_owned()];
        path.extend(callee.iter().cloned());
        match self.item(&path)? {
            Item::Class(class, rest) if rest.is_empty() => Some(class),
            _ => None,
        }
    }

    /// The module of the code `i`.
    fn module_name(&self, i: usize) -> &str {
        self.program.names[self.program.codes[i].module]
    }

    /// Whether `callee` is a function of one of `READING_MODULES`.
    fn reads_only(&self, run: &Run, callee: &[String]) -> bool {
        let Some((path, _)) = self.path(run, callee) else {
            return false;
        };
        let [module, first, rest @ ..] = &path[..] else {
            return false;
        };
        let from = self.aliases.get(module).and_then(|a| a.get(first));
        from.is_some_and(|from| {
            let mut parts = from.split('.').chain(rest.iter().map(String::as_str));
            let of = parts.next().unwrap_or_default();
            READING_MODULES.contains(&of)
                && !self.inside(from)
                && !parts.any(|p| p.starts_with("set") || p.starts_with('_'))
                && !(of == "copy" && rest.last().is_some_and(|f| f == "replace"))
        })
    }

    /// Queues what the call `c` runs; whether it is code of the snapshot.
    fn follow(&self, run: &Run, c: &Call, at: [u32; 2], queue: &mut VecDeque<Run>) -> bool {
        let args: Vec<Option<Vec<String>>> = c
            .args
            .iter()
            .map(|a| self.path(run, a.as_ref()?).map(|(p, _)| p))
            .collect();
        let named: Vec<(Option<String>, Option<Vec<String>>)> = c
            .named
            .iter()
            .map(|(name, a)| (name.clone(), self.path(run, a).map(|(p, _)| p)))
            .collect();
        // A function defined in this one or around it.
        if let [name] = &c.parts[..] {
            let mut around = Some(run.code);
            while let Some(i) = around {
                let code = &self.program.codes[i];
                if let Some(&f) = code.nested.get(name) {
                    // Only the arguments of the functions around it: a
                    // function that calls itself has only its last ones.
                    let outer = |c: usize| {
                        let up = |c: &usize| self.program.codes[*c].parent;
                        std::iter::successors(Some(i), up).any(|o| o == c)
                    };
                    let around = run.given.iter().filter(|(c, _)| outer(*c));
                    let mut given: Vec<_> = around.cloned().collect();
                    given.push((f, args));
                    queue.push_back(Run {
                        code: f,
                        on: run.on.clone(),
                        instance: run.instance,
                        made: run.made.clone(),
                        given: Rc::new(given),
                        at,
                    });
                    return true;
                }
                around = code.parent;
            }
        }
        let Some((path, instance)) = self.path(run, &c.parts) else {
            return false;
        };
        let mut start = |code: usize, on: Option<String>, instance: bool| {
            let target = &self.program.codes[code];
            // `@timed("a")` of a `@contextmanager`: runs around the calls
            // of the function, not at import.
            if c.again && target.def.is_some_and(makes_manager) {
                return;
            }
            // `self` is not among the arguments of a method.
            let mut args = args.clone();
            if target.this.is_some() {
                args.insert(0, None);
            }
            for (name, path) in &named {
                let at = target.params.iter().position(|p| Some(p) == name.as_ref());
                if let Some(at) = at {
                    while args.len() <= at {
                        args.push(Some(vec![NOT_GIVEN.to_owned()]));
                    }
                    args[at] = path.clone();
                }
            }
            let given = vec![(code, args)];
            let new = |code: usize, given: Vec<_>| Run {
                code,
                on: on.clone(),
                instance: instance && !target.on_class,
                made: None,
                given: Rc::new(given),
                at,
            };
            queue.push_back(new(code, given.clone()));
            if c.again {
                for (name, inner) in &target.nested {
                    if target.returns_other || target.returned.contains(name) {
                        let mut given = given.clone();
                        if let Some(made) = &c.made {
                            given.push((*inner, vec![Some(vec![made.clone()])]));
                        }
                        queue.push_back(new(*inner, given));
                    }
                }
            }
        };
        match self.item(&path) {
            Some(Item::Function(f)) => start(f, None, false),
            Some(Item::Class(class, rest)) => match &rest[..] {
                [] => {
                    for m in ["__new__", "__init__", "__post_init__"] {
                        if let Some(f) = self.method(&class, m) {
                            start(f, Some(class.clone()), true);
                        }
                    }
                    if c.again
                        && let Some(f) = self.method(&class, "__call__")
                    {
                        start(f, Some(class.clone()), true);
                    }
                }
                [m] => {
                    if let Some(f) = self.method(&class, m) {
                        let on_class = self.program.codes[f].on_class;
                        start(f, Some(class), instance || !on_class);
                    }
                }
                // `cls.only.start()` of an object the class keeps.
                [attr, m] => {
                    let keeps = |c: &String| {
                        let k = self.program.classes.get(c);
                        k.is_some_and(|k| k.own_objects.contains(attr))
                    };
                    if self.chain(&class).iter().any(keeps)
                        && let Some(f) = self.method(&class, m)
                    {
                        start(f, Some(class), true);
                    }
                }
                _ => {}
            },
            Some(Item::Name(full, rest)) => {
                let Some(Held::Made(callee)) = self.program.held.get(&full) else {
                    return false;
                };
                let module = full.rsplit_once('.').map_or("", |(m, _)| m);
                let mut path = vec![module.to_owned()];
                path.extend(callee.iter().cloned());
                let Some(Item::Class(class, none)) = self.item(&path) else {
                    return false;
                };
                let m = match &rest[..] {
                    [] => "__call__",
                    [m] => m.as_str(),
                    _ => return false,
                };
                if none.is_empty()
                    && let Some(f) = self.method(&class, m)
                {
                    start(f, Some(class), true);
                }
            }
            Some(Item::OfFunction(..)) | None => return false,
        }
        true
    }
}

/// What the imports of all modules change (see the module comment).
pub(super) fn effects<'a>(
    modules: &'a BTreeMap<String, ParsedModule>,
    aliases: &BTreeMap<&'a String, BTreeMap<String, String>>,
    names: &BTreeSet<String>,
) -> Effects {
    let mut program = Program::default();
    for (i, (name, m)) in modules.iter().enumerate() {
        program.names.push(name);
        program.codes.push(Code {
            module: i,
            ..Code::default()
        });
        let top = program.codes.len() - 1;
        program.tops.push(top);
        let mut walk = Walk {
            program: &mut program,
            module: i,
            cur: top,
            classes: Vec::new(),
            depth: 0,
            at: [0, 0],
        };
        let mut stars = Vec::new();
        for stmt in crate::languages::python::effective_body(&m.ast.body) {
            let r = stmt.range();
            walk.at = [r.start().to_u32(), r.end().to_u32()];
            walk.visit_stmt(stmt);
            if let Stmt::ImportFrom(f) = stmt
                && f.names.iter().any(|a| a.name.id.as_str() == "*")
                && let Some(from) = super::absolute(
                    name,
                    super::is_package(m),
                    f.level,
                    f.module.as_ref().map(|x| x.id.as_str()),
                )
            {
                stars.push(from);
            }
        }
        if !stars.is_empty() {
            program.stars.insert(name.clone(), stars);
        }
    }
    let runner = Runner {
        program: &program,
        aliases,
        modules: names.iter().map(String::as_str).collect(),
        roots: names.iter().filter_map(|m| m.split('.').next()).collect(),
        deepest: names
            .iter()
            .map(|m| m.split('.').count())
            .max()
            .unwrap_or(0),
    };
    let mut out = Effects::default();
    for t in program.codes.iter().flat_map(|c| &c.touches) {
        if let How::Stored(attr) = &t.how
            && attr.starts_with('_')
            && !attr.starts_with("__")
            && !matches!(&t.of.path[..], [me] if me == "self" || me == "cls")
        {
            out.marks.insert(attr.clone());
        }
    }
    for (i, name) in modules.keys().enumerate() {
        if !not_imported_by_product(name) {
            runner.import(i, &mut out);
            continue;
        }
        // The names of such a module are what its own import makes them;
        // what it changes in others is left out.
        let mut own = Effects::default();
        runner.import(i, &mut own);
        let of_it = |full: &str| {
            full.strip_prefix(name.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
                && super::module_of(full, names).as_deref() == Some(name)
        };
        let changes = [
            (own.names, &mut out.names),
            (own.direct, &mut out.direct),
            (own.class_attrs, &mut out.class_attrs),
        ];
        for (from, to) in changes {
            to.extend(from.into_iter().filter(|(full, _)| of_it(full)));
        }
        for (from, to) in [
            (own.rebound, &mut out.rebound),
            (own.open, &mut out.open),
            (own.open_functions, &mut out.open_functions),
            (own.functions, &mut out.functions),
        ] {
            to.extend(from.into_iter().filter(|full| of_it(full)));
        }
        let given = own.given_out.into_iter();
        out.given_out.extend(given.filter(|(full, _)| of_it(full)));
    }
    out.objects = runner.objects(&out.class_attrs);
    for class in program.decorated.keys() {
        if let Some(what) = runner.decorated(class, &out.open) {
            out.decorated.insert(class.clone(), what);
        }
    }
    out
}
