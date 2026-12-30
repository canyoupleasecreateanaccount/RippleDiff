//! Which objects reached through an attribute or a name other code may
//! hold too.
//!
//! A write into an object an attribute holds (`self.items[k] = v`) is
//! followed to the reads of the attribute when no other code holds that
//! object (see `self_attributes` in the adapter). A write into an object
//! deeper in it (`self.items[k][j] = v`, `state = self.states[m];
//! state[k] = v`) needs the same of every object on the way: each was
//! made there as a new container or a literal, and no code handed it out
//! for other code to put its own objects in. This module finds, for each
//! attribute and name, the least depth at which that may not hold:
//! depth 0 is the attribute's (or name's) object itself, 1 an item or
//! attribute of it, and so on. Only the syntax is read, so the answer is
//! conservative: any doubt lowers the depth.

use crate::fast::{HashMap, HashSet};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprContext, Operator, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::flow::{adder, attributes_of, fresh_kind, is_literal, local_names, sets};

/// No depth: every object reached is new.
const ALL: usize = usize::MAX;

#[derive(Default, Debug)]
pub struct Sharing {
    /// Attribute -> the least depth of an object reached through it that
    /// other code may hold (absent: none).
    pub attrs: HashMap<String, usize>,
    /// The same for the names of the scope scanned (module-level names for
    /// `of_modules`, the function's own names for `of_function`).
    pub names: HashMap<String, usize>,
    /// Name of the scope scanned -> the least depth (1 or more) of an
    /// object reached through it that another name or code elsewhere may
    /// keep a reference to (`row = d[k]`, `f(d[k])`). A write into such an
    /// object is seen through that reference too, even before the write.
    pub refs: HashMap<String, usize>,
    /// The same for the references `for` loops over the name keep in
    /// their targets (`for row in rows`), with the loops (by the offset of
    /// the target).
    pub loop_refs: HashMap<String, (usize, std::collections::BTreeSet<u32>)>,
}

impl Sharing {
    /// Whether every object reached through the attribute down to `depth`
    /// is one no other code holds.
    pub fn attr_ok(&self, attr: &str, depth: usize) -> bool {
        self.attrs.get(attr).is_none_or(|d| *d > depth)
    }

    /// The same for a name of the scope scanned, and no other reference
    /// to those objects is kept.
    pub fn local_ok(&self, name: &str, depth: usize) -> bool {
        self.names.get(name).is_none_or(|d| *d > depth)
            && self.refs.get(name).is_none_or(|d| *d > depth)
            && self.loop_refs.get(name).is_none_or(|(d, _)| *d > depth)
    }

    /// The same for a write through the target of the one loop over the
    /// name (`for row in rows: row[k] = v`): that reference is the one
    /// written through.
    pub fn loop_item_ok(&self, name: &str, depth: usize) -> bool {
        self.names.get(name).is_none_or(|d| *d > depth)
            && self.refs.get(name).is_none_or(|d| *d > depth)
            && self
                .loop_refs
                .get(name)
                .is_none_or(|(d, loops)| *d > depth || loops.len() <= 1)
    }

    /// Scan the statements of module bodies (module-level names are
    /// recorded).
    pub fn of_modules<'a>(stmts: impl IntoIterator<Item = &'a Stmt>) -> Sharing {
        let mut scan = Scan::new(0);
        scan.scopes.push(Scope::module());
        let stmts: Vec<&Stmt> = stmts.into_iter().collect();
        scan.run(|s| {
            for stmt in &stmts {
                s.visit_stmt(stmt);
            }
        });
        scan.out
    }

    /// Scan one function (its own names are recorded).
    pub fn of_function(def: &StmtFunctionDef) -> Sharing {
        let mut scan = Scan::new(1);
        scan.scopes.push(Scope::module());
        scan.scopes.push(Scope::function(def));
        scan.run(|s| {
            for stmt in &def.body {
                s.visit_stmt(stmt);
            }
        });
        // What `*args` and `**kwargs` hold is the caller's.
        let packs = def.parameters.vararg.iter().chain(&def.parameters.kwarg);
        for p in packs {
            let depth = scan.out.names.entry(p.name.id.to_string()).or_insert(1);
            *depth = (*depth).min(1);
        }
        scan.out
    }
}

/// What an expression reaches an object through.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Root {
    Attr(String),
    /// A name of the scope scanned.
    Name(String),
}

/// How deep in one root the objects of a name are: whether they are the
/// root itself, and the least depth below it. A mark or a reference at some
/// depth holds for all below, so `node = node.parent` need not keep them all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Depths {
    itself: bool,
    below: Option<usize>,
}

impl Depths {
    /// Adds a depth; whether that says something new.
    fn add(&mut self, depth: usize) -> bool {
        let old = *self;
        if depth == 0 {
            self.itself = true;
        } else {
            self.below = Some(self.below.map_or(depth, |d| d.min(depth)));
        }
        *self != old
    }

    fn all(self) -> impl Iterator<Item = usize> {
        self.itself.then_some(0).into_iter().chain(self.below)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Module,
    Function,
    Class,
}

struct Scope {
    kind: Kind,
    /// Key of the scope's aliases (0: the module).
    id: u32,
    locals: HashSet<String>,
    globals: HashSet<String>,
    nonlocals: HashSet<String>,
}

impl Scope {
    fn module() -> Scope {
        Scope {
            kind: Kind::Module,
            id: 0,
            locals: HashSet::default(),
            globals: HashSet::default(),
            nonlocals: HashSet::default(),
        }
    }

    fn function(def: &StmtFunctionDef) -> Scope {
        let mut globals = HashSet::default();
        let mut nonlocals = HashSet::default();
        declared(&def.body, &mut globals, &mut nonlocals);
        Scope {
            kind: Kind::Function,
            id: def.range().start().to_u32() + 1,
            locals: local_names(def).into_iter().map(String::from).collect(),
            globals,
            nonlocals,
        }
    }

    fn class(c: &ruff_python_ast::StmtClassDef) -> Scope {
        let mut locals = HashSet::default();
        for s in &c.body {
            match s {
                Stmt::Assign(a) => {
                    for t in &a.targets {
                        names_in(t, &mut locals);
                    }
                }
                Stmt::AnnAssign(a) => names_in(&a.target, &mut locals),
                Stmt::AugAssign(a) => names_in(&a.target, &mut locals),
                Stmt::FunctionDef(f) => {
                    locals.insert(f.name.id.to_string());
                }
                Stmt::ClassDef(c) => {
                    locals.insert(c.name.id.to_string());
                }
                _ => {}
            }
        }
        Scope {
            kind: Kind::Class,
            id: c.range().start().to_u32() + 1,
            locals,
            globals: HashSet::default(),
            nonlocals: HashSet::default(),
        }
    }
}

fn names_in(target: &Expr, out: &mut HashSet<String>) {
    match target {
        Expr::Name(n) => {
            out.insert(n.id.to_string());
        }
        Expr::Tuple(t) => t.elts.iter().for_each(|e| names_in(e, out)),
        Expr::List(l) => l.elts.iter().for_each(|e| names_in(e, out)),
        Expr::Starred(s) => names_in(&s.value, out),
        _ => {}
    }
}

/// Names a body declares `global` and `nonlocal` (not in nested scopes).
fn declared(body: &[Stmt], globals: &mut HashSet<String>, nonlocals: &mut HashSet<String>) {
    use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
    struct D<'s>(&'s mut HashSet<String>, &'s mut HashSet<String>);
    impl<'a> StatementVisitor<'a> for D<'_> {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            match stmt {
                Stmt::Global(g) => self.0.extend(g.names.iter().map(|n| n.id.to_string())),
                Stmt::Nonlocal(n) => self.1.extend(n.names.iter().map(|n| n.id.to_string())),
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                _ => walk_stmt(self, stmt),
            }
        }
    }
    D(globals, nonlocals).visit_body(body);
}

/// Methods whose result is an item of the receiver.
const ITEM_METHODS: &[&str] = &["get", "pop", "setdefault", "popleft", "__getitem__"];

/// Methods whose result gives the receiver's items when iterated, or holds
/// them (`copy`).
const ITER_METHODS: &[&str] = &[
    "values",
    "items",
    "keys",
    "copy",
    "__iter__",
    "itervalues",
    "iteritems",
];

/// Methods that keep no reference to their receiver or arguments and put
/// nothing into the receiver.
const READERS: &[&str] = &[
    "get",
    "pop",
    "popitem",
    "popleft",
    "keys",
    "values",
    "items",
    "copy",
    "count",
    "index",
    "clear",
    "remove",
    "discard",
    "sort",
    "reverse",
    "__contains__",
    "__getitem__",
    "__len__",
    "__iter__",
    "itervalues",
    "iteritems",
    "issubset",
    "issuperset",
    "isdisjoint",
    "difference",
    "intersection",
    "union",
    "symmetric_difference",
    "startswith",
    "endswith",
    "strip",
    "split",
    "lower",
    "upper",
    "encode",
    "decode",
    "replace",
    "find",
    "tolist",
];

/// Calls (by name) that keep no reference to their arguments.
const PURE: &[&str] = &[
    "len",
    "str",
    "repr",
    "bool",
    "isinstance",
    "issubclass",
    "hasattr",
    "id",
    "hash",
    "int",
    "float",
    "any",
    "all",
    "sum",
    "print",
    "format",
    "type",
    "callable",
    "deepcopy",
    "asdict",
    "dump",
    "dumps",
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "log",
    "join",
];

/// Builtins whose result holds the items of their arguments (not the
/// arguments themselves).
const COPYING: &[&str] = &[
    "list",
    "tuple",
    "set",
    "frozenset",
    "sorted",
    "dict",
    "enumerate",
    "zip",
    "reversed",
    "iter",
    "filter",
    "map",
    "min",
    "max",
    "next",
];

/// Whether a call by this name keeps no reference to its arguments.
pub(super) fn keeps_nothing(name: &str) -> bool {
    PURE.contains(&name) || COPYING.contains(&name)
}

/// How deep a value is new: 0 when the value itself may be held elsewhere,
/// 1 when it is a new container whose items may be, `ALL` when every
/// object in it is new (a literal, an empty container).
pub fn fresh_depth(e: &Expr) -> usize {
    if is_literal(e) || scalar(e) {
        return ALL;
    }
    match e {
        // `sum(rows, [])` makes a new list of the rows' items.
        Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "sum") => 1,
        Expr::List(_)
        | Expr::Tuple(_)
        | Expr::Set(_)
        | Expr::Dict(_)
        | Expr::ListComp(_)
        | Expr::SetComp(_)
        | Expr::DictComp(_) => items_depth(e).saturating_add(1),
        Expr::BinOp(b) if b.op == Operator::Mult => match (b.left.as_ref(), b.right.as_ref()) {
            (l @ Expr::List(_), _) | (_, l @ Expr::List(_)) => items_depth(l).saturating_add(1),
            _ => 0,
        },
        Expr::If(i) => fresh_depth(&i.body).min(fresh_depth(&i.orelse)),
        Expr::Call(c) => {
            let Some(kind) = fresh_kind(e) else {
                return 0;
            };
            let empty = c.arguments.args.is_empty() && c.arguments.keywords.is_empty();
            let name = match c.func.as_ref() {
                Expr::Name(n) => n.id.as_str(),
                Expr::Attribute(a) => a.attr.as_str(),
                _ => "",
            };
            match name {
                "dict" | "list" | "set" | "frozenset" | "OrderedDict" | "Counter" | "deque"
                | "bytearray"
                    if empty =>
                {
                    ALL
                }
                "dict" | "OrderedDict" if c.arguments.args.is_empty() => c
                    .arguments
                    .keywords
                    .iter()
                    .map(given_depth)
                    .min()
                    .unwrap_or(ALL)
                    .saturating_add(1),
                "defaultdict" => {
                    let factory_new = match c.arguments.args.first() {
                        None => true,
                        Some(Expr::Name(f)) => matches!(
                            f.id.as_str(),
                            "list"
                                | "dict"
                                | "set"
                                | "int"
                                | "float"
                                | "str"
                                | "bool"
                                | "OrderedDict"
                                | "Counter"
                                | "deque"
                                | "defaultdict"
                        ),
                        Some(Expr::Lambda(l)) => fresh_depth(&l.body) == ALL,
                        Some(Expr::Attribute(a)) => {
                            matches!(a.attr.as_str(), "OrderedDict" | "Counter" | "deque")
                        }
                        Some(_) => false,
                    };
                    if factory_new && c.arguments.args.len() <= 1 && c.arguments.keywords.is_empty()
                    {
                        ALL
                    } else {
                        1
                    }
                }
                // Every object a parsed document or a deep copy holds is new.
                "deepcopy" | "asdict" | "loads" | "load" | "safe_load" | "full_load" => ALL,
                // Items of an array are numbers or views of it.
                "zeros" | "ones" | "empty" | "full" | "zeros_like" | "ones_like" | "empty_like"
                | "full_like" | "arange" | "linspace" | "eye" | "identity"
                    if kind == super::flow::Fresh::Array =>
                {
                    ALL
                }
                _ => 1,
            }
        }
        _ => fresh_kind(e).map_or(0, |_| 1),
    }
}

/// Builtins that give a number, a string or a bool.
const SCALAR_CALLS: &[&str] = &[
    "len",
    "round",
    "int",
    "float",
    "bool",
    "str",
    "repr",
    "abs",
    "hash",
    "id",
    "ord",
    "chr",
    "format",
    "ascii",
    "isinstance",
    "issubclass",
    "callable",
    "hasattr",
    "any",
    "all",
];

/// Methods of strings and dates that give a string, a number or a bool.
const SCALAR_METHODS: &[&str] = &[
    "join",
    "format",
    "strip",
    "lstrip",
    "rstrip",
    "lower",
    "upper",
    "title",
    "capitalize",
    "casefold",
    "startswith",
    "endswith",
    "isdigit",
    "isalpha",
    "isalnum",
    "isspace",
    "encode",
    "decode",
    "hexdigest",
    "isoformat",
    "strftime",
    "total_seconds",
];

/// A value that is a number, a string or a bool whatever its operands
/// are (or a new array of numbers): no code can put objects in it.
fn scalar(e: &Expr) -> bool {
    use ruff_python_ast::UnaryOp;
    match e {
        Expr::Compare(_) | Expr::FString(_) => true,
        Expr::UnaryOp(u) => u.op == UnaryOp::Not || scalar(&u.operand),
        // `a and b` gives one of them.
        Expr::BoolOp(b) => b.values.iter().all(|v| is_literal(v) || scalar(v)),
        Expr::BinOp(b) => match b.op {
            // `[x] + items`, `a | b` (dicts), `[row] * n` hold the operands'
            // items.
            Operator::Add => [&b.left, &b.right].iter().any(|o| {
                matches!(o.as_ref(), Expr::StringLiteral(_) | Expr::NumberLiteral(_)) || scalar(o)
            }),
            Operator::BitOr | Operator::Mult => false,
            _ => true,
        },
        Expr::Call(c) => match c.func.as_ref() {
            Expr::Name(n) => SCALAR_CALLS.contains(&n.id.as_str()),
            Expr::Attribute(a) => SCALAR_METHODS.contains(&a.attr.as_str()),
            _ => false,
        },
        _ => false,
    }
}

/// How deep the items of a display or comprehension are new (`ALL` for a
/// literal, whose items are new or immutable).
fn items_depth(e: &Expr) -> usize {
    match e {
        Expr::List(l) => l.elts.iter().map(fresh_depth).min().unwrap_or(ALL),
        Expr::Tuple(t) => t.elts.iter().map(fresh_depth).min().unwrap_or(ALL),
        Expr::Set(s) => s.elts.iter().map(fresh_depth).min().unwrap_or(ALL),
        Expr::Dict(d) => d
            .items
            .iter()
            .map(|i| match i.key {
                Some(_) => fresh_depth(&i.value),
                // `{**row}`
                None => items_depth(&i.value),
            })
            .min()
            .unwrap_or(ALL),
        Expr::ListComp(c) => fresh_depth(&c.elt),
        Expr::SetComp(c) => fresh_depth(&c.elt),
        Expr::Generator(c) => fresh_depth(&c.elt),
        Expr::DictComp(c) => fresh_depth(&c.value),
        e if is_literal(e) => ALL,
        _ => 0,
    }
}

/// The same for the keywords of `dict(a=x, **more)`.
fn given_depth(k: &ruff_python_ast::Keyword) -> usize {
    match k.arg {
        Some(_) => fresh_depth(&k.value),
        None => items_depth(&k.value),
    }
}

/// How deep the values of pairs are new (`[("a", {})]`).
fn pairs_depth(pairs: &[Expr]) -> usize {
    pairs.iter().map(pair_depth).min().unwrap_or(ALL)
}

/// The same for one pair, or an item that may be one.
fn pair_depth(pair: &Expr) -> usize {
    items_depth(pair).min(fresh_depth(pair))
}

struct Scan {
    scopes: Vec<Scope>,
    /// Index of the scope whose names are recorded.
    target: usize,
    /// (scope id, name) -> what the name may hold an object of, and how
    /// deep in it (`row = self.rows[k]`: `rows`, 1).
    aliases: HashMap<(u32, String), HashMap<Root, Depths>>,
    /// Aliases were added in this pass.
    grew: bool,
    /// Record depths (the last pass); earlier passes only find aliases.
    record: bool,
    /// The target offset of the `for` loop whose aliases are being made.
    loop_target: Option<u32>,
    /// The method of the call being read (`rows.append` in
    /// `rows.append(row)`).
    called: Option<TextRange>,
    out: Sharing,
}

impl Scan {
    fn new(target: usize) -> Scan {
        Scan {
            scopes: Vec::new(),
            target,
            aliases: HashMap::default(),
            grew: false,
            record: false,
            loop_target: None,
            called: None,
            out: Sharing::default(),
        }
    }

    /// Find the aliases first (a name may be used before the statement
    /// that binds it, in a loop), then record.
    fn run(&mut self, pass: impl Fn(&mut Scan)) {
        for _ in 0..3 {
            self.grew = false;
            pass(self);
            if !self.grew {
                break;
            }
        }
        self.record = true;
        pass(self);
    }

    /// The scope a name used in the current scope is bound in.
    fn resolve(&self, name: &str) -> usize {
        let top = self.scopes.len() - 1;
        for j in (1..=top).rev() {
            let s = &self.scopes[j];
            // A class body is no enclosing scope of its methods.
            if j != top && s.kind == Kind::Class {
                continue;
            }
            if s.globals.contains(name) {
                return 0;
            }
            if s.nonlocals.contains(name) {
                continue;
            }
            if s.locals.contains(name) {
                return j;
            }
        }
        0
    }

    fn name_root(&self, name: &str) -> Option<Root> {
        let j = self.resolve(name);
        if self.scopes[j].kind == Kind::Class {
            // A class attribute, read through instances too.
            Some(Root::Attr(name.to_owned()))
        } else {
            (j == self.target).then(|| Root::Name(name.to_owned()))
        }
    }

    fn alias_key(&self, name: &str) -> (u32, String) {
        (self.scopes[self.resolve(name)].id, name.to_owned())
    }

    /// What `e` reaches an object through, and how deep.
    fn roots(&self, e: &Expr) -> Vec<(Root, usize)> {
        let mut out = Vec::new();
        self.roots_into(e, 0, &mut out);
        out
    }

    fn roots_into(&self, e: &Expr, depth: usize, out: &mut Vec<(Root, usize)>) {
        match e {
            Expr::Attribute(a) => {
                out.push((Root::Attr(a.attr.to_string()), depth));
                self.roots_into(&a.value, depth + 1, out);
            }
            Expr::Subscript(s) => self.roots_into(&s.value, depth + 1, out),
            Expr::Call(c) => {
                if let Expr::Attribute(m) = c.func.as_ref() {
                    if ITEM_METHODS.contains(&m.attr.as_str()) {
                        self.roots_into(&m.value, depth + 1, out);
                    } else if ITER_METHODS.contains(&m.attr.as_str()) {
                        self.roots_into(&m.value, depth, out);
                    }
                }
            }
            Expr::Name(n) => {
                if let Some(r) = self.name_root(n.id.as_str()) {
                    out.push((r, depth));
                }
                if let Some(rs) = self.aliases.get(&self.alias_key(n.id.as_str())) {
                    for (r, depths) in rs {
                        out.extend(depths.all().map(|d| (r.clone(), d + depth)));
                    }
                }
            }
            // The value itself may be what the expression gives.
            Expr::If(i) => {
                self.roots_into(&i.body, depth, out);
                self.roots_into(&i.orelse, depth, out);
            }
            Expr::BoolOp(b) => b.values.iter().for_each(|v| self.roots_into(v, depth, out)),
            Expr::Named(n) => self.roots_into(&n.value, depth, out),
            Expr::Await(a) => self.roots_into(&a.value, depth, out),
            Expr::Starred(s) => self.roots_into(&s.value, depth, out),
            _ => {}
        }
    }

    /// Objects at `depth` and deeper through `root` may be held elsewhere.
    fn mark(&mut self, root: &Root, depth: usize) {
        if !self.record || depth == ALL {
            return;
        }
        let (map, key) = match root {
            Root::Attr(a) => (&mut self.out.attrs, a),
            Root::Name(n) => (&mut self.out.names, n),
        };
        let d = map.entry(key.clone()).or_insert(depth);
        *d = (*d).min(depth);
    }

    /// A reference to the object at `depth` through `root` is kept.
    fn keep(&mut self, root: &Root, depth: usize) {
        if !self.record || depth == 0 {
            return;
        }
        if let Root::Name(n) = root {
            if let Some(at) = self.loop_target {
                let (d, loops) = self
                    .out
                    .loop_refs
                    .entry(n.clone())
                    .or_insert((depth, Default::default()));
                *d = (*d).min(depth);
                loops.insert(at);
                return;
            }
            let d = self.out.refs.entry(n.clone()).or_insert(depth);
            *d = (*d).min(depth);
        }
    }

    /// A value whose own fresh depth is `fresh` becomes an item or an
    /// attribute of the object `object` gives.
    fn place(&mut self, object: &Expr, fresh: usize) {
        for (r, d) in self.roots(object) {
            self.mark(&r, (d + 1).saturating_add(fresh));
        }
    }

    /// The object `e` gives is handed to other code, which may put its own
    /// objects in it.
    fn escape(&mut self, e: &Expr) {
        for (r, d) in self.roots(e) {
            // A function's own container handed out is no longer its own
            // (see `Builder::own_container`): only what is in it counts.
            if !(self.target != 0 && d == 0 && matches!(r, Root::Name(_))) {
                self.mark(&r, d + 1);
            }
            self.keep(&r, d);
        }
    }

    /// The items of the object `e` gives are handed to other code.
    fn escape_items(&mut self, e: &Expr) {
        for (r, d) in self.roots(e) {
            self.mark(&r, d + 2);
            self.keep(&r, d + 1);
        }
    }

    /// `name` holds what `value` gives (when `items`, an item of it).
    fn alias(&mut self, name: &str, value: &Expr, items: bool) {
        let extra = usize::from(items);
        let rs: Vec<(Root, usize)> = self
            .roots(value)
            .into_iter()
            .map(|(r, d)| (r, d + extra))
            .collect();
        if rs.is_empty() {
            return;
        }
        for (r, d) in &rs {
            self.keep(r, *d);
        }
        let key = self.alias_key(name);
        let entry = self.aliases.entry(key).or_default();
        for (r, d) in rs {
            self.grew |= entry.entry(r).or_default().add(d);
        }
    }

    /// The names a loop or comprehension target binds hold items of what
    /// `iter` gives (also through `enumerate`, `zip`, `sorted`, ...).
    fn alias_items(&mut self, target: &Expr, iter: &Expr) {
        // `for i, row in enumerate(rows)`: the index is a number.
        if let (Expr::Tuple(t), Expr::Call(c)) = (target, iter)
            && let (Expr::Name(f), [_, item], Some(rows)) =
                (c.func.as_ref(), t.elts.as_slice(), c.arguments.args.first())
            && f.id.as_str() == "enumerate"
            && !matches!(rows, Expr::Starred(_))
        {
            return self.alias_items(item, rows);
        }
        let sources: Vec<&Expr> = match iter {
            Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if COPYING.contains(&n.id.as_str())) => {
                c.arguments.args.iter().collect()
            }
            e => vec![e],
        };
        let mut names = HashSet::default();
        names_in(target, &mut names);
        for n in &names {
            for s in &sources {
                self.alias(n, s, true);
            }
        }
    }

    /// An assignment of `value` (`None`: unknown, as in unpacking) to
    /// `target`.
    fn store(&mut self, target: &Expr, value: Option<&Expr>) {
        let fresh = value.map_or(0, fresh_depth);
        match target {
            Expr::Name(n) => {
                if let Some(r) = self.name_root(n.id.as_str()) {
                    self.mark(&r, fresh);
                }
                if let Some(v) = value {
                    self.alias(n.id.as_str(), v, false);
                }
            }
            Expr::Attribute(a) => {
                self.mark(&Root::Attr(a.attr.to_string()), fresh);
                self.place(&a.value, fresh);
            }
            // `rows[:] = [row]` puts in the items of the value.
            Expr::Subscript(s) if matches!(s.slice.as_ref(), Expr::Slice(_)) => {
                self.place(&s.value, value.map_or(0, items_depth));
            }
            Expr::Subscript(s) => {
                // `vars(x)["rate"] = v`.
                if let (Some(object), Expr::StringLiteral(name)) =
                    (attributes_of(&s.value), s.slice.as_ref())
                {
                    self.mark(&Root::Attr(name.value.to_string()), fresh);
                    self.place(object, fresh);
                }
                self.place(&s.value, fresh);
            }
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.store(e, None)),
            Expr::List(l) => l.elts.iter().for_each(|e| self.store(e, None)),
            Expr::Starred(s) => self.store(&s.value, None),
            _ => {}
        }
    }

    fn call(&mut self, c: &ruff_python_ast::ExprCall) {
        let args = &c.arguments;
        let (name, receiver) = match c.func.as_ref() {
            Expr::Name(n) => (n.id.as_str(), None),
            Expr::Attribute(a) => (a.attr.as_str(), Some(a.value.as_ref())),
            _ => ("", None),
        };
        if PURE.contains(&name) {
            return;
        }
        for set in sets(c) {
            let fresh = set.value.map_or(0, fresh_depth);
            if let Some(name) = set.name {
                self.mark(&Root::Attr(name.to_owned()), fresh);
            }
            self.place(set.object, fresh);
        }
        if receiver.is_none() && COPYING.contains(&name) {
            for a in &args.args {
                self.escape_items(a);
            }
            for k in &args.keywords {
                self.escape(&k.value);
            }
            return;
        }
        if let Some(r) = receiver {
            match name {
                "append" | "add" | "appendleft" => {
                    if let Some(v) = args.args.first() {
                        self.place(r, fresh_depth(v));
                    }
                }
                "insert" | "setdefault" | "__setitem__" => {
                    if let [key, v, ..] = &*args.args {
                        // `rows.__setitem__(slice(0, 1), [row])`.
                        let items = name == "__setitem__" && !is_literal(key);
                        let fresh = if items { items_depth(v) } else { ALL };
                        self.place(r, fresh_depth(v).min(fresh));
                    }
                }
                "extend" | "update" | "extendleft" | "__ior__" | "__iadd__" => {
                    for a in &args.args {
                        let items = match a {
                            Expr::Starred(_) => 0,
                            // `d.update([(k, v)])`.
                            Expr::List(l) if name == "update" => pairs_depth(&l.elts),
                            Expr::Tuple(t) if name == "update" => pairs_depth(&t.elts),
                            Expr::ListComp(c) if name == "update" => pair_depth(&c.elt),
                            Expr::Generator(c) if name == "update" => pair_depth(&c.elt),
                            a => items_depth(a),
                        };
                        self.place(r, items);
                    }
                    for k in &args.keywords {
                        self.place(r, given_depth(k));
                    }
                }
                m if READERS.contains(&m) => {}
                // Another method may put anything in its object.
                _ => self.escape(r),
            }
        }
        for a in &args.args {
            self.escape(a);
        }
        for k in &args.keywords {
            self.escape(&k.value);
        }
    }
}

impl<'a> Visitor<'a> for Scan {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                for d in &f.decorator_list {
                    self.visit_expr(&d.expression);
                }
                self.scopes.push(Scope::function(f));
                for s in &f.body {
                    self.visit_stmt(s);
                }
                self.scopes.pop();
            }
            Stmt::ClassDef(c) => {
                for d in &c.decorator_list {
                    self.visit_expr(&d.expression);
                }
                if let Some(a) = &c.arguments {
                    for e in &a.args {
                        self.visit_expr(e);
                    }
                }
                self.scopes.push(Scope::class(c));
                for s in &c.body {
                    self.visit_stmt(s);
                }
                self.scopes.pop();
            }
            Stmt::Assign(a) => {
                if !matches!(a.targets.as_slice(), [Expr::Name(_)]) {
                    self.escape(&a.value);
                }
                for t in &a.targets {
                    match (t, a.value.as_ref()) {
                        // `rows, seen = [], {}`: each name its own value.
                        (Expr::Tuple(t), Expr::Tuple(v))
                            if t.elts.len() == v.elts.len()
                                && !t.elts.iter().any(|e| matches!(e, Expr::Starred(_))) =>
                        {
                            for (t, v) in t.elts.iter().zip(&v.elts) {
                                self.store(t, Some(v));
                            }
                        }
                        (Expr::Tuple(_) | Expr::List(_), _) => self.store(t, None),
                        (t, v) => self.store(t, Some(v)),
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::AnnAssign(a) => {
                if let Some(v) = &a.value {
                    if !matches!(a.target.as_ref(), Expr::Name(_)) {
                        self.escape(v);
                    }
                    self.store(&a.target, Some(v));
                }
                walk_stmt(self, stmt);
            }
            Stmt::AugAssign(a) => {
                // `x += v` may add the items of `v` to the object of `x`.
                if !is_literal(&a.value) {
                    for (r, d) in self.roots(&a.target) {
                        self.mark(&r, d + 1);
                    }
                    if let Expr::Name(n) = a.target.as_ref()
                        && let Some(r) = self.name_root(n.id.as_str())
                    {
                        self.mark(&r, 0);
                    }
                }
                self.escape(&a.value);
                walk_stmt(self, stmt);
            }
            Stmt::For(f) => {
                self.loop_target = Some(f.target.range().start().to_u32());
                self.alias_items(&f.target, &f.iter);
                // `enumerate(rows)`: the references to the items it gives
                // are the loop's.
                let copying = matches!(f.iter.as_ref(), Expr::Call(c)
                    if matches!(c.func.as_ref(), Expr::Name(n) if COPYING.contains(&n.id.as_str()))
                        && c.arguments.keywords.is_empty()
                        && c.arguments.args.iter().all(|a| matches!(a, Expr::Name(_))));
                if !copying {
                    self.loop_target = None;
                }
                self.visit_expr(&f.iter);
                self.loop_target = None;
                self.store(&f.target, None);
                self.visit_expr(&f.target);
                self.visit_body(&f.body);
                self.visit_body(&f.orelse);
            }
            Stmt::With(w) => {
                for i in &w.items {
                    self.escape(&i.context_expr);
                    if let Some(v) = &i.optional_vars {
                        self.store(v, None);
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    self.escape(v);
                }
                walk_stmt(self, stmt);
            }
            Stmt::Raise(r) => {
                if let Some(v) = &r.exc {
                    self.escape(v);
                }
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Call(c) => {
                self.call(c);
                self.called = Some(c.func.range());
            }
            // `add = rows.append`: its calls may put anything in the object.
            Expr::Attribute(a)
                if a.ctx == ExprContext::Load
                    && self.called != Some(a.range())
                    && adder(a.attr.as_str()).is_some() =>
            {
                self.escape(&a.value);
            }
            Expr::List(l) if l.ctx == ExprContext::Load => {
                l.elts.iter().for_each(|e| self.escape(e));
            }
            Expr::Tuple(t) if t.ctx == ExprContext::Load => {
                t.elts.iter().for_each(|e| self.escape(e));
            }
            Expr::Set(s) => s.elts.iter().for_each(|e| self.escape(e)),
            Expr::Dict(d) => {
                for i in &d.items {
                    if let Some(k) = &i.key {
                        self.escape(k);
                    }
                    self.escape(&i.value);
                }
            }
            Expr::ListComp(c) => {
                for g in &c.generators {
                    self.alias_items(&g.target, &g.iter);
                }
                self.escape(&c.elt);
            }
            Expr::SetComp(c) => {
                for g in &c.generators {
                    self.alias_items(&g.target, &g.iter);
                }
                self.escape(&c.elt);
            }
            Expr::Generator(c) => {
                for g in &c.generators {
                    self.alias_items(&g.target, &g.iter);
                }
                self.escape(&c.elt);
            }
            Expr::DictComp(c) => {
                for g in &c.generators {
                    self.alias_items(&g.target, &g.iter);
                }
                if let Some(k) = &c.key {
                    self.escape(k);
                }
                self.escape(&c.value);
            }
            Expr::Yield(y) => {
                if let Some(v) = &y.value {
                    self.escape(v);
                }
            }
            Expr::YieldFrom(y) => self.escape(&y.value),
            Expr::Named(n) => self.store(&n.target, Some(&n.value)),
            Expr::Lambda(l) => self.escape(&l.body),
            _ => {}
        }
        walk_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(src: &str) -> Sharing {
        let parsed = ruff_python_parser::parse_module(src).expect("parses");
        Sharing::of_modules(parsed.syntax().body.iter())
    }

    fn function(src: &str) -> Sharing {
        let parsed = ruff_python_parser::parse_module(src).expect("parses");
        let Some(Stmt::FunctionDef(f)) = parsed.syntax().body.first() else {
            panic!("a function");
        };
        Sharing::of_function(f)
    }

    #[test]
    fn new_items_keep_the_depth() {
        let s = module(
            "class C:\n    def __init__(self):\n        self.rows = {}\n        self.seen = defaultdict(dict)\n\n    def add(self, k, j, v):\n        self.rows.setdefault(k, {})[j] = v\n        if k not in self.rows:\n            self.rows[k] = []\n        self.seen[k][j] = v\n        state = self.rows[k]\n        state[j] = v\n",
        );
        assert!(s.attr_ok("rows", 1), "{s:?}");
        assert!(s.attr_ok("seen", 1), "{s:?}");
        // `state[j] = v` puts `v` at depth 2 of `rows`.
        assert!(!s.attr_ok("rows", 2), "{s:?}");
    }

    #[test]
    fn items_from_elsewhere_or_handed_out_lower_it() {
        let s = module(
            "class C:\n    def a(self, x):\n        self.rows[0] = x\n\n    def b(self):\n        helper(self.cache)\n\n    def c(self, x):\n        for r in self.table.values():\n            r.append(x)\n\n    def d(self, x):\n        self.pairs.append([x])\n",
        );
        assert!(!s.attr_ok("rows", 1));
        assert!(!s.attr_ok("cache", 1));
        assert!(s.attr_ok("table", 1));
        assert!(!s.attr_ok("table", 2));
        assert!(s.attr_ok("pairs", 1));
        assert!(!s.attr_ok("pairs", 2));
    }

    #[test]
    fn module_names_and_locals() {
        let s = module(
            "CACHE = {}\nOTHER = {}\n\ndef put(a, b, v):\n    CACHE.setdefault(a, {})[b] = v\n\ndef share(x):\n    OTHER[1] = x\n",
        );
        assert!(s.names.get("CACHE").is_none_or(|d| *d > 1), "{s:?}");
        assert!(s.names.get("OTHER").is_some_and(|d| *d <= 1), "{s:?}");
        let f = function(
            "def f(rows):\n    d = {}\n    for r in rows:\n        d.setdefault(r.k, {})[r.j] = r.v\n    return d\n",
        );
        assert!(f.local_ok("d", 1), "{f:?}");
        let g = function(
            "def f(rows):\n    d = {}\n    for r in rows:\n        d[r.k] = {}\n        x = d[r.k]\n        d[r.k][r.j] = r.v\n        use(x)\n    return d\n",
        );
        // A reference to an item is kept in `x`.
        assert!(!g.local_ok("d", 1), "{g:?}");
    }
}
