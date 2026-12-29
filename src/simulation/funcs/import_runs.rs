//! What the import runs to give a module-level name or a class attribute
//! its value, function by function.
//!
//! The digests of the index (`enums::reach`) cover whole top-level
//! statements: a change of any method of a class the value has something to
//! do with changes them. Where two versions differ in such a digest, this
//! follows only the code that can run: the statements of the module and of
//! class bodies, the functions they name, and of the classes they use the
//! special methods and those whose names the code reads somewhere.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use ruff_python_ast::comparable::{ComparableExpr, ComparableStmt};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_text_size::Ranged;

use crate::fast::{HashMap, HashSet};
use crate::languages::python::ParsedModule;
use crate::languages::python::enums;
use crate::languages::python::eval::{PY_BUILTIN_NAMES, SimEnv, is_stdlib_path};

/// The most pieces of code followed for one name.
const MAX_PIECES: usize = 20_000;

/// Methods that code outside the repository calls on what it is given, by
/// convention: files, handlers, codecs, mappings, queues, importers.
const PROTOCOLS: &[&str] = &[
    "acquire",
    "append",
    "close",
    "create_module",
    "decode",
    "default",
    "emit",
    "encode",
    "exec_module",
    "extend",
    "fileno",
    "filter",
    "find_spec",
    "flush",
    "format",
    "get",
    "handle",
    "isatty",
    "items",
    "keys",
    "load_module",
    "mro",
    "read",
    "readline",
    "readlines",
    "release",
    "run",
    "seek",
    "send",
    "tell",
    "throw",
    "update",
    "values",
    "write",
];

/// Methods of containers and texts: they call nothing of what they are
/// given but its special methods.
const HOLDING: &[&str] = &[
    "add",
    "append",
    "appendleft",
    "count",
    "discard",
    "endswith",
    "extend",
    "format",
    "get",
    "index",
    "insert",
    "join",
    "pop",
    "remove",
    "setdefault",
    "split",
    "startswith",
    "update",
];

/// Code that can run for the value of `full` in both versions and is not
/// the same in them; `None` when none is found.
pub(super) fn changed(before: &dyn SimEnv, after: &dyn SimEnv, full: &str) -> Option<String> {
    let known = after.lookups().map(|l| &l.import_changes);
    if let Some(found) = known.and_then(|k| k.read().ok()?.get(full).cloned()) {
        return found;
    }
    let mut by_label: BTreeMap<String, [Vec<u64>; 2]> = BTreeMap::new();
    for (side, env) in [before, after].into_iter().enumerate() {
        for (label, digest) in Runs::new(env).of(full).into_iter().flatten() {
            by_label.entry(label).or_default()[side].push(digest);
        }
    }
    // What defines the value itself comes first, then functions and classes.
    let (own, _) = full.rsplit_once('.').unwrap_or((full, ""));
    let rank = |label: &str| match label.split_once(':') {
        Some((module, name)) => (
            format!("{module}.{name}") != full,
            module != own,
            name.is_empty(),
        ),
        None => (true, true, true),
    };
    let found = by_label
        .iter()
        .filter(|(_, [b, a])| !b.is_empty() && !a.is_empty() && b != a)
        .map(|(label, _)| label)
        .min_by_key(|label| rank(label))
        .and_then(|label| {
            let (module, name) = label.split_once(':')?;
            Some(match name.strip_prefix("def ").unwrap_or(name) {
                "" => format!("a statement of {module}"),
                name => format!("{module}.{name}"),
            })
        });
    if let Some(mut k) = known.and_then(|k| k.write().ok()) {
        k.insert(full.to_owned(), found.clone());
    }
    found
}

/// The digest of the code that can run for the value of `full`; `None` when
/// that code is not known. The same digest in two versions means the same
/// value.
pub(super) fn digest(env: &dyn SimEnv, full: &str) -> Option<u64> {
    let known = env.lookups().map(|l| &l.import_runs);
    if let Some(d) = known.and_then(|k| k.read().ok()?.get(full).copied()) {
        return d;
    }
    let found = Runs::new(env).of(full).map(|digests| {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        digests.hash(&mut hash);
        hash.finish()
    });
    if let Some(mut k) = known.and_then(|k| k.write().ok()) {
        k.insert(full.to_owned(), found);
    }
    found
}

/// A piece of code of a module.
#[derive(Clone, Copy)]
enum Piece<'e> {
    /// A statement run at import, with all that is in it.
    Stmt(&'e Stmt),
    /// A function: its `def`, which the import runs, and its body.
    Def(&'e StmtFunctionDef),
    /// The `def` alone.
    Header(&'e StmtFunctionDef),
    /// A class statement without the bodies of its methods.
    Class(&'e StmtClassDef),
}

impl Piece<'_> {
    /// Its place; a `def` alone is not the function.
    fn key(&self) -> (u32, bool) {
        match self {
            Piece::Stmt(s) => (s.range().start().to_u32(), false),
            Piece::Def(f) => (f.range().start().to_u32(), false),
            Piece::Header(f) => (f.range().start().to_u32(), true),
            Piece::Class(c) => (c.range().start().to_u32(), false),
        }
    }
}

/// Code that runs when an attribute of some name is read.
struct Waits<'e> {
    attr: String,
    /// The class it is an attribute of.
    class: String,
    module: &'e str,
    piece: Piece<'e>,
}

struct Runs<'e> {
    env: &'e dyn SimEnv,
    todo: Vec<(&'e str, Piece<'e>)>,
    /// The pieces followed, by module and place.
    seen: BTreeSet<(&'e str, u32, bool)>,
    /// Module-level names followed.
    names: BTreeSet<(&'e str, String)>,
    /// Classes whose statement is followed.
    stated: BTreeSet<String>,
    /// Classes the code has objects of, or uses in another way than in
    /// `isinstance`, `except` and annotations.
    used: BTreeSet<String>,
    /// The classes the methods followed are in.
    owners: BTreeMap<(&'e str, u32), String>,
    /// Names of attributes the code reads.
    attrs: BTreeSet<String>,
    waiting: Vec<Waits<'e>>,
    /// The code may read any attribute (`vars(x)`, `dir(x)`).
    any: bool,
    /// It reads attributes by names it computes (`getattr(x, "do_" + name)`):
    /// of any object, or of objects of these classes (`getattr(self, name)`).
    computed: bool,
    computed_of: BTreeSet<String>,
    /// Texts the code has that may be such names, or parts of them.
    words: HashSet<String>,
    /// All that the import of any module runs counts.
    everything: bool,
    /// Functions of any module are taken by computed names
    /// (`f.__globals__[name]`).
    by_name: bool,
    /// The code cannot be followed.
    lost: bool,
    digests: BTreeSet<(String, u64)>,
    binders: HashMap<&'e str, HashMap<String, Vec<&'e Stmt>>>,
}

impl<'e> Runs<'e> {
    fn new(env: &'e dyn SimEnv) -> Self {
        Runs {
            env,
            todo: Vec::new(),
            seen: BTreeSet::new(),
            names: BTreeSet::new(),
            stated: BTreeSet::new(),
            used: BTreeSet::new(),
            owners: BTreeMap::new(),
            attrs: PROTOCOLS.iter().map(|p| (*p).to_owned()).collect(),
            waiting: Vec::new(),
            any: false,
            computed: false,
            computed_of: BTreeSet::new(),
            words: HashSet::default(),
            everything: false,
            by_name: false,
            lost: false,
            digests: BTreeSet::new(),
            binders: HashMap::default(),
        }
    }

    /// The module of the code that `full` is in, and the rest of the name.
    fn split<'f>(&self, full: &'f str) -> Option<(&'e str, &'e ParsedModule, &'f str)> {
        let index = self.env.enums();
        let mut end = full.len();
        while let Some(i) = full[..end].rfind('.') {
            if let Some(module) = index.modules.get(&full[..i]) {
                let parsed = self.env.parsed_module(module)?;
                return Some((module, parsed, &full[i + 1..]));
            }
            end = i;
        }
        None
    }

    /// The statement of the class `full`.
    fn class_at(&self, full: &str) -> Option<(&'e str, &'e StmtClassDef)> {
        let (module, parsed, rest) = self.split(full)?;
        Some((module, super::find_class(&parsed.ast.body, rest)?))
    }

    /// The pieces of code that can run for the value of `full`: the module
    /// and what each defines, with a digest.
    fn of(mut self, full: &str) -> Option<BTreeSet<(String, u64)>> {
        let (module, parsed, rest) = self.split(full)?;
        match rest.split_once('.') {
            None => self.name(module, rest),
            // An attribute of a class: what the body of the class binds it
            // with.
            Some((class, attr)) => {
                let (class, attr) = match attr.rsplit_once('.') {
                    Some((inner, attr)) => (format!("{class}.{inner}"), attr),
                    None => (class.to_owned(), attr),
                };
                match super::find_class(&parsed.ast.body, &class) {
                    Some(c) => {
                        for s in &c.body {
                            if binds(s).contains(attr) {
                                self.todo.push((module, Piece::Stmt(s)));
                            }
                        }
                        self.class_body_names(module, c);
                    }
                    // An attribute of a function (`save.short_description`):
                    // only statements that name it give it.
                    None => {
                        self.env.function(&format!("{module}.{class}"))?;
                        let index = self.env.enums();
                        if !matches!(index.changed_at(full), enums::ChangedAt::Places(_)) {
                            return None;
                        }
                    }
                }
                self.changers(module, full);
            }
        }
        while let Some((module, piece)) = self.next() {
            if self.lost || self.seen.len() > MAX_PIECES {
                return None;
            }
            // A class of the module runs its body, not its methods.
            if let Piece::Stmt(Stmt::ClassDef(c)) = piece
                && of_module(self.env, module, c)
            {
                self.stated(&format!("{module}.{}", c.name));
                continue;
            }
            let (at, header) = piece.key();
            if self.seen.insert((module, at, header)) {
                self.follow(module, piece);
            }
        }
        (!self.lost).then_some(self.digests)
    }

    fn next(&mut self) -> Option<(&'e str, Piece<'e>)> {
        if self.todo.is_empty() && (self.computed || !self.computed_of.is_empty()) {
            let index = self.env.enums();
            let mut of: BTreeSet<&str> = BTreeSet::new();
            for used in &self.used {
                if let Some(line) = index.line_of(used)
                    && line.iter().any(|c| self.computed_of.contains(*c))
                {
                    of.extend(line);
                }
            }
            let of: BTreeSet<String> = of.into_iter().map(str::to_owned).collect();
            let computed = self.computed;
            let words = std::mem::take(&mut self.words);
            self.wake(|w| (computed || of.contains(&w.class)) && made_of(&w.attr, &words));
            self.words = words;
        }
        if self.todo.is_empty() && self.by_name {
            let modules = &self.env.enums().modules;
            for module in modules
                .iter()
                .filter(|m| !enums::not_imported_by_product(m))
            {
                let body = self.env.parsed_module(module).map(|m| &m.ast.body);
                for s in body.into_iter().flatten() {
                    let (Stmt::FunctionDef(ruff_python_ast::StmtFunctionDef { name, .. })
                    | Stmt::ClassDef(StmtClassDef { name, .. })) = s
                    else {
                        continue;
                    };
                    if made_of(name.as_str(), &self.words) {
                        self.name(module, name.as_str());
                    }
                }
            }
        }
        self.todo.pop()
    }

    /// The statements elsewhere that change `full` at import.
    fn changers(&mut self, module: &'e str, full: &str) {
        match self.env.enums().changed_at(full) {
            enums::ChangedAt::Nowhere => {}
            enums::ChangedAt::Unknown => {
                self.module_runs(module);
                self.everything();
            }
            enums::ChangedAt::Places(places) => {
                for (module, at) in places {
                    let found = self
                        .env
                        .enums()
                        .modules
                        .get(module)
                        .and_then(|name| Some((name, self.env.parsed_module(name)?)))
                        .and_then(|(name, m)| Some((name, statement_at(&m.ast.body, *at)?)));
                    let Some((name, (stmt, class))) = found else {
                        self.lost = true;
                        return;
                    };
                    self.statement(name, stmt);
                    if let Some(c) = class {
                        self.class_body_names(name, c);
                    }
                }
            }
        }
    }

    /// Follows all that the import of the modules runs that may change
    /// something.
    fn everything(&mut self) {
        if std::mem::replace(&mut self.everything, true) {
            return;
        }
        for module in &self.env.enums().modules {
            if !enums::not_imported_by_product(module) {
                self.module_runs(module);
            }
        }
    }

    fn module_runs(&mut self, module: &'e str) {
        let Some(parsed) = self.env.parsed_module(module) else {
            self.lost = true;
            return;
        };
        for s in &parsed.ast.body {
            if self.inert(module, s) {
                continue;
            }
            match s {
                Stmt::FunctionDef(f) if f.decorator_list.iter().all(plain_decorator) => {
                    self.todo.push((module, Piece::Header(f)));
                }
                Stmt::Import(_) | Stmt::ImportFrom(_) => {}
                _ => self.statement(module, s),
            }
        }
    }

    /// Whether running `stmt` only binds the names it says, to values that
    /// tell nothing of how they were made.
    fn inert(&self, module: &str, stmt: &Stmt) -> bool {
        let index = self.env.enums();
        let quiet = |e: &Expr| self.quiet(module, e);
        let body = |body: &[Stmt]| body.iter().all(|s| self.inert(module, s));
        let name = |e: &Expr| match e {
            Expr::Name(_) => true,
            Expr::Tuple(t) => t.elts.iter().all(Expr::is_name_expr),
            _ => false,
        };
        match stmt {
            Stmt::Import(_) | Stmt::ImportFrom(_) | Stmt::Pass(_) => true,
            Stmt::Expr(e) => quiet(&e.value),
            Stmt::Assign(a) => a.targets.iter().all(name) && quiet(&a.value),
            Stmt::AnnAssign(a) => name(&a.target) && a.value.as_deref().is_none_or(quiet),
            Stmt::AugAssign(a) => name(&a.target) && quiet(&a.value),
            Stmt::TypeAlias(_) => true,
            Stmt::FunctionDef(f) => {
                f.decorator_list.iter().all(plain_decorator)
                    && f.parameters.iter().all(|p| p.default().is_none_or(quiet))
            }
            Stmt::ClassDef(c) => {
                let full = format!("{module}.{}", c.name);
                index.records.contains_key(&full)
                    && self.plain_bases(module, c)
                    && !self.looked_at(&full, c)
                    && body(&c.body)
            }
            Stmt::If(s) => {
                quiet(&s.test)
                    && body(&s.body)
                    && s.elif_else_clauses
                        .iter()
                        .all(|c| c.test.as_ref().is_none_or(quiet) && body(&c.body))
            }
            Stmt::Try(t) => {
                body(&t.body)
                    && body(&t.orelse)
                    && body(&t.finalbody)
                    && t.handlers.iter().all(|h| {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        body(&h.body)
                    })
            }
            _ => false,
        }
    }

    /// Whether `e` calls nothing, or only the standard library with
    /// literals.
    fn quiet(&self, module: &str, e: &Expr) -> bool {
        struct Calls<'r, 'e>(&'r Runs<'e>, &'r str, bool);
        impl<'a> Visitor<'a> for Calls<'_, '_> {
            fn visit_expr(&mut self, e: &'a Expr) {
                match e {
                    Expr::Call(c) => {
                        let args = &c.arguments;
                        let values = args
                            .args
                            .iter()
                            .chain(args.keywords.iter().map(|k| &k.value));
                        let known = enums::dotted(&c.func).is_some_and(|parts| {
                            match self.0.env.enums().resolve(self.1, &parts) {
                                Some(f) => is_stdlib_path(self.0.env, &f),
                                None => {
                                    parts.len() == 1
                                        && PY_BUILTIN_NAMES.contains(&parts[0])
                                        && !matches!(parts[0], "exec" | "eval" | "__import__")
                                }
                            }
                        });
                        let mut names = Reads::default();
                        for v in values {
                            names.visit_expr(v);
                        }
                        let literal = names.chains.iter().all(|c| {
                            matches!(c[..], ["__name__" | "__file__"])
                                || self
                                    .0
                                    .env
                                    .enums()
                                    .resolve(self.1, c)
                                    .is_some_and(|f| is_stdlib_path(self.0.env, &f))
                                || c.len() == 1 && PY_BUILTIN_NAMES.contains(&c[0])
                        });
                        self.2 &= known && literal && names.calls_known;
                    }
                    Expr::Await(_) | Expr::Yield(_) | Expr::YieldFrom(_) => self.2 = false,
                    // Its body does not run.
                    Expr::Lambda(l) => {
                        if let Some(p) = &l.parameters {
                            self.visit_parameters(p);
                        }
                    }
                    _ => walk_expr(self, e),
                }
            }
        }
        let mut calls = Calls(self, module, true);
        calls.visit_expr(e);
        calls.2
    }

    /// Whether the bases of `class` are classes of the code, or outside ones
    /// that call no method by a name of its own.
    fn plain_bases(&self, module: &str, class: &StmtClassDef) -> bool {
        let known = |e: &Expr| {
            let Some(parts) = enums::dotted(e.as_subscript_expr().map_or(e, |s| &s.value)) else {
                return false;
            };
            match self.env.enums().resolve(module, &parts) {
                Some(f) => self.split(&f).is_some() || plain_base(&f),
                None => PY_BUILTIN_NAMES.contains(&parts[0]),
            }
        };
        class
            .arguments
            .as_ref()
            .is_none_or(|a| a.args.iter().all(known) && a.keywords.iter().all(|k| known(&k.value)))
    }

    fn statement(&mut self, module: &'e str, stmt: &'e Stmt) {
        self.todo.push(match stmt {
            Stmt::FunctionDef(f) => (module, Piece::Def(f)),
            _ => (module, Piece::Stmt(stmt)),
        });
    }

    /// Statements of a class body followed on their own read names the body
    /// binds: then all of it counts.
    fn class_body_names(&mut self, module: &'e str, class: &'e StmtClassDef) {
        let bound: BTreeSet<String> = class
            .body
            .iter()
            .filter(|s| !matches!(s, Stmt::FunctionDef(_)))
            .flat_map(binds)
            .collect();
        let own: Vec<&Stmt> = self
            .todo
            .iter()
            .filter_map(|(m, p)| match p {
                Piece::Stmt(s) if *m == module && class.range().contains_range(s.range()) => {
                    Some(*s)
                }
                _ => None,
            })
            .collect();
        let reads = own.iter().any(|s| {
            let mut r = Reads::default();
            r.visit_stmt(s);
            r.chains.iter().any(|c| bound.contains(c[0]))
        });
        if reads {
            self.todo.push((module, Piece::Class(class)));
        }
    }

    /// What binds the module-level name `name`, and what changes it.
    fn name(&mut self, module: &'e str, name: &str) {
        if !self.names.insert((module, name.to_owned())) {
            return;
        }
        let Some(parsed) = self.env.parsed_module(module) else {
            self.lost = true;
            return;
        };
        let by = self.binders.entry(module).or_insert_with(|| {
            let mut by: HashMap<String, Vec<&'e Stmt>> = HashMap::default();
            for s in &parsed.ast.body {
                for n in enums::bound_at_import(s) {
                    by.entry(n).or_default().push(s);
                }
            }
            by
        });
        let by = by.get(name).cloned().unwrap_or_default();
        let full = format!("{module}.{name}");
        let index = self.env.enums();
        // A constant counts by its value, in whatever module it is written.
        let target = index
            .resolve(module, &[name])
            .unwrap_or_else(|| full.clone());
        if by.len() <= 1
            && index.plain_constant(&target)
            && !super::changed_at_import(index, &target)
            && let Some(value) = index.constant(&target)
        {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            format!("{value:?}").hash(&mut hash);
            self.digests
                .insert((format!("{module}:{name}"), hash.finish()));
            return;
        }
        let nowhere = by.is_empty();
        for s in by {
            match s {
                Stmt::Import(_) | Stmt::ImportFrom(_) => {}
                Stmt::ClassDef(c) if c.name.as_str() == name => {
                    self.used(&format!("{module}.{name}"));
                }
                _ => self.statement(module, s),
            }
        }
        let fixed = self.env.function(&full).is_some() || index.plain_constant(&full);
        let here = index
            .resolve(module, &[name])
            .is_none_or(|target| target == full);
        if !nowhere && !fixed && here {
            self.changers(module, &full);
        }
        match index.resolve(module, &[name]) {
            Some(target) if target != full => {
                self.note(format!("{full} is {target}"));
                self.full(&target);
            }
            // From a module outside the code, with a `*`.
            None if nowhere && !PY_BUILTIN_NAMES.contains(&name) => {
                let stars = index.star_outside.get(module).cloned().unwrap_or_default();
                self.note(format!("{full} in {}", stars.join(" ")));
            }
            _ => {}
        }
    }

    /// Something that counts besides the code.
    fn note(&mut self, what: String) {
        self.digests.insert((what, 0));
    }

    /// Whether other code may look at `class` when its statement runs: a
    /// decorator, a metaclass, `__init_subclass__`.
    fn looked_at(&self, full: &str, class: &StmtClassDef) -> bool {
        let made = |c: &StmtClassDef| {
            !c.decorator_list.is_empty()
                || c.arguments.as_ref().is_some_and(|a| !a.keywords.is_empty())
                || c.body.iter().any(|s| {
                    matches!(s, Stmt::FunctionDef(f) if matches!(
                        f.name.as_str(),
                        "__init_subclass__" | "__prepare__" | "__subclasshook__"))
                })
        };
        made(class)
            || self.env.enums().line_of(full).is_none_or(|line| {
                line.iter()
                    .any(|c| self.class_at(c).is_some_and(|(_, c)| made(c)))
            })
    }

    fn full(&mut self, full: &str) {
        let Some((module, _, rest)) = self.split(full) else {
            return;
        };
        let mut parts = rest.split('.');
        let first = parts.next().unwrap_or(rest);
        self.name(module, first);
        for p in parts {
            self.attr(p);
        }
    }

    fn attr(&mut self, name: &str) {
        if self.attrs.insert(name.to_owned()) {
            self.wake(|w| w.attr == name);
        }
    }

    /// Follows what waits, where `now` says so.
    fn wake(&mut self, now: impl Fn(&Waits<'e>) -> bool) {
        let todo = &mut self.todo;
        self.waiting.retain(|w| {
            let run = now(w);
            if run {
                todo.push((w.module, w.piece));
            }
            !run
        });
    }

    /// The statement of the class `full` runs.
    fn stated(&mut self, full: &str) {
        let Some((module, class)) = self.class_at(full) else {
            return;
        };
        if !self.stated.insert(full.to_owned()) {
            return;
        }
        self.todo.push((module, Piece::Class(class)));
        // What makes a class outside the code may call the methods that
        // need no object.
        let plain = self.plain_bases(module, class);
        for s in &class.body {
            let Stmt::FunctionDef(f) = s else { continue };
            self.owners
                .insert((module, f.range().start().to_u32()), full.to_owned());
            let bare = f.decorator_list.iter().any(|d| {
                matches!(&d.expression, Expr::Name(n)
                    if matches!(n.id.as_str(), "classmethod" | "staticmethod"))
            });
            let made = !f.decorator_list.iter().all(plain_decorator);
            if made || !plain && (bare || special(f.name.as_str())) {
                self.todo.push((module, Piece::Def(f)));
            }
        }
        if self.looked_at(full, class) {
            self.used(full);
        }
    }

    /// The code uses the class `full`: its methods and those of its bases
    /// may run.
    fn used(&mut self, full: &str) {
        let Some((module, class)) = self.class_at(full) else {
            return;
        };
        if !self.used.insert(full.to_owned()) {
            return;
        }
        self.stated(full);
        let index = self.env.enums();
        let bases = class.arguments.as_ref().map_or(&[][..], |a| &a.args);
        for b in bases {
            let base = b.as_subscript_expr().map_or(b, |s| &s.value);
            if let Some(base) = enums::dotted(base).and_then(|p| index.resolve(module, &p)) {
                self.used(&base);
            }
        }
        // Code outside the repository that makes the class or that it
        // derives from may call any method.
        let every = !class.decorator_list.is_empty() || !self.plain_bases(module, class);
        let mut waiting = Vec::new();
        for s in &class.body {
            if let Stmt::FunctionDef(f) = s {
                waiting.push((f.name.as_str(), module, Piece::Def(f)));
            }
        }
        // What other code of the import gives the class.
        for (attr, places) in index.changed_attributes(full) {
            for (m, at) in places {
                let place = index.modules.get(m).and_then(|m| {
                    let parsed = self.env.parsed_module(m)?;
                    let (stmt, _) = statement_at(&parsed.ast.body, *at)?;
                    Some((m.as_str(), Piece::Stmt(stmt)))
                });
                let Some((module, piece)) = place else {
                    self.lost = true;
                    return;
                };
                waiting.push((attr, module, piece));
            }
        }
        for (attr, module, piece) in waiting {
            if every || self.any || special(attr) || self.attrs.contains(attr) {
                self.todo.push((module, piece));
            } else {
                self.waiting.push(Waits {
                    attr: attr.to_owned(),
                    class: full.to_owned(),
                    module,
                    piece,
                });
            }
        }
    }

    /// Notes the code of `piece` and what it reads.
    fn follow(&mut self, module: &'e str, piece: Piece<'e>) {
        let mut reads = Reads::default();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        let mut owner = None;
        let label = match piece {
            Piece::Stmt(s) => {
                ComparableStmt::from(s).hash(&mut hash);
                reads.visit_stmt(s);
                stated_name(s)
            }
            Piece::Def(f) => {
                let whole = Stmt::FunctionDef(f.clone());
                ComparableStmt::from(&whole).hash(&mut hash);
                reads.function(f, &BTreeSet::new());
                owner = self
                    .owners
                    .get(&(module, f.range().start().to_u32()))
                    .cloned();
                f.name.to_string()
            }
            Piece::Header(f) => {
                reads.header(f, &mut hash);
                format!("def {}", f.name)
            }
            Piece::Class(c) => {
                let full = format!("{module}.{}", c.name);
                let looked_at = self.looked_at(&full, c);
                let bases = c.arguments.as_ref().map_or(&[][..], |a| &a.args);
                for b in bases {
                    ComparableExpr::from(b).hash(&mut hash);
                    reads.weakly(b);
                }
                let keywords = c.arguments.as_ref().map_or(&[][..], |a| &a.keywords);
                let made = c.decorator_list.iter().map(|d| &d.expression);
                for e in made.chain(keywords.iter().map(|k| &k.value)) {
                    ComparableExpr::from(e).hash(&mut hash);
                    reads.visit_expr(e);
                }
                for s in &c.body {
                    match s {
                        Stmt::FunctionDef(f) => {
                            if looked_at {
                                f.name.as_str().hash(&mut hash);
                            }
                            reads.header(f, &mut hash);
                        }
                        _ => {
                            ComparableStmt::from(s).hash(&mut hash);
                            reads.visit_stmt(s);
                        }
                    }
                }
                c.name.to_string()
            }
        };
        self.digests
            .insert((format!("{module}:{label}"), hash.finish()));
        if reads.by_name {
            self.by_name = true;
            self.computed = true;
        }
        if reads.modules {
            self.everything();
        }
        let own = self.own_objects(owner.as_deref());
        if (reads.any || reads.own_dict && !own) && !std::mem::replace(&mut self.any, true) {
            self.wake(|_| true);
        }
        self.computed |= reads.computed;
        match &owner {
            _ if !reads.computed_self => {}
            Some(class) if own => {
                self.computed_of.insert(class.clone());
            }
            _ => self.computed = true,
        }
        self.words.extend(reads.words);
        if reads.names {
            let parsed = self.env.parsed_module(module);
            for s in parsed.iter().flat_map(|m| &m.ast.body) {
                for n in enums::bound_at_import(s) {
                    self.name(module, &n);
                }
            }
        }
        for a in reads.attrs {
            self.attr(a);
        }
        let index = self.env.enums();
        for chain in &reads.weak {
            if let Some(full) = index.resolve(module, chain) {
                if self.class_at(&full).is_some() {
                    self.note(format!("{module}.{} is {full}", chain.join(".")));
                    self.stated(&full);
                } else {
                    self.full(&full);
                }
            }
        }
        for chain in &reads.chains {
            for a in &chain[1..] {
                self.attr(a);
            }
            self.name(module, chain[0]);
            // `name` took the value of a constant.
            if let Some(full) = index.resolve(module, chain)
                && (chain.len() > 1 || !index.plain_constant(&full))
            {
                self.full(&full);
            }
        }
        let package = self
            .env
            .parsed_module(module)
            .is_some_and(|m| m.path.ends_with("__init__.py"));
        for s in reads.imports {
            for (_, target) in enums::import_aliases(module, package, s) {
                let target = index.resolve_dotted(target);
                self.full(&target);
            }
        }
        // An object or a class given to code outside the repository: any of
        // its methods may be called.
        for (callee, given) in reads.given {
            if !self.outside(module, &callee) {
                continue;
            }
            for g in given {
                if matches!(g[..], ["self" | "cls"]) {
                    if let Some(class) = &owner {
                        self.whole_class(class);
                    }
                    continue;
                }
                if g[0] == "*" {
                    // An object the function made.
                    for chain in &reads.chains {
                        if let Some(full) = index.resolve(module, chain) {
                            self.whole_class(&full);
                        }
                    }
                    continue;
                }
                let Some(full) = index.resolve(module, &g) else {
                    continue;
                };
                let class = index.module_objects.get(&full).map_or(&full, |o| &o.class);
                self.whole_class(class);
            }
        }
    }

    /// Whether `self` in the methods of `class` is an ordinary object, not a
    /// class.
    fn own_objects(&self, class: Option<&str>) -> bool {
        let Some(line) = class.and_then(|c| self.env.enums().line_of(c)) else {
            return false;
        };
        line.iter().all(|c| {
            self.class_at(c).is_none_or(|(_, c)| {
                let bases = c.arguments.as_ref().map_or(&[][..], |a| &a.args);
                bases.iter().all(|b| {
                    enums::dotted(b)
                        .is_none_or(|p| !p[p.len() - 1].ends_with("Meta") && p != ["type"])
                })
            })
        })
    }

    /// Whether `callee`, in code of `module`, may be code outside the
    /// repository that calls methods of what it is given.
    fn outside(&self, module: &str, callee: &[&str]) -> bool {
        let last = callee[callee.len() - 1];
        match self.env.enums().resolve(module, callee) {
            Some(full) if self.split(&full).is_none() => !is_stdlib_path(self.env, &full),
            Some(full) => {
                callee.len() > 1
                    && !HOLDING.contains(&last)
                    && self.env.function(&full).is_none()
                    && self.class_at(&full).is_none()
            }
            None if callee.len() == 1 => {
                let here = format!("{module}.{last}");
                !PY_BUILTIN_NAMES.contains(&last)
                    && self.env.function(&here).is_none()
                    && self.class_at(&here).is_none()
            }
            None => !HOLDING.contains(&last),
        }
    }

    /// Follows every method of `class` and its bases.
    fn whole_class(&mut self, class: &str) {
        self.used(class);
        let line = self.env.enums().line_of(class).unwrap_or_default();
        for c in line {
            let c = c.to_owned();
            self.wake(|w| w.class == c);
        }
    }
}

/// Whether the attribute `name` may be one computed from `words`: it is one
/// of them, or begins or ends with one (`"do_" + command`).
fn made_of(name: &str, words: &HashSet<String>) -> bool {
    const SHORTEST: usize = 3;
    let name = name.to_lowercase();
    words.contains(&name)
        || name.char_indices().any(|(i, _)| {
            i >= SHORTEST && words.contains(&name[..i])
                || i > 0 && name.len() - i >= SHORTEST && words.contains(&name[i..])
        })
}

fn special(name: &str) -> bool {
    name.starts_with("__") && name.ends_with("__")
}

/// Whether `class` is a statement of the module itself.
fn of_module(env: &dyn SimEnv, module: &str, class: &StmtClassDef) -> bool {
    env.parsed_module(module).is_some_and(|m| {
        m.ast
            .body
            .iter()
            .any(|s| matches!(s, Stmt::ClassDef(c) if c.range() == class.range()))
    })
}

/// Bases outside the code that call no method of a class derived from them
/// by a name of its own.
fn plain_base(full: &str) -> bool {
    let root = full.split('.').next().unwrap_or(full);
    matches!(
        root,
        "abc" | "typing" | "typing_extensions" | "enum" | "numbers" | "collections"
    ) || matches!(full, "threading.local" | "contextlib.ContextDecorator")
}

/// Decorators that only change how a method is read.
fn plain_decorator(d: &ruff_python_ast::Decorator) -> bool {
    enums::dotted(&d.expression).is_some_and(|parts| {
        matches!(
            parts[parts.len() - 1],
            "property"
                | "staticmethod"
                | "classmethod"
                | "abstractmethod"
                | "cached_property"
                | "setter"
                | "getter"
                | "deleter"
                | "overload"
                | "override"
        )
    })
}

/// What a statement is known by: a name it binds, or that of what it
/// calls (`parser.add_argument`).
fn stated_name(s: &Stmt) -> String {
    if let Some(name) = enums::bound_at_import(s).into_iter().min() {
        return name;
    }
    let mut parts = Vec::new();
    let mut at = match s {
        Stmt::Expr(e) => e.value.as_call_expr().map(|c| c.func.as_ref()),
        _ => None,
    };
    while let Some(e) = at {
        at = match e {
            Expr::Attribute(a) => {
                parts.push(a.attr.as_str());
                Some(a.value.as_ref())
            }
            Expr::Name(n) => {
                parts.push(n.id.as_str());
                None
            }
            _ => return String::new(),
        };
    }
    parts.reverse();
    parts.join(".")
}

/// The names a statement of a class body binds.
fn binds(s: &Stmt) -> BTreeSet<String> {
    enums::bound_at_import(s).into_iter().collect()
}

/// The statement at `at`, and the class whose body it is in.
fn statement_at(body: &[Stmt], at: [u32; 2]) -> Option<(&Stmt, Option<&StmtClassDef>)> {
    let holds =
        |s: &&Stmt| s.range().start().to_u32() <= at[0] && at[1] <= s.range().end().to_u32();
    let s = body.iter().find(holds)?;
    if s.range().start().to_u32() == at[0] && s.range().end().to_u32() == at[1] {
        return Some((s, None));
    }
    match s {
        Stmt::ClassDef(c) => match statement_at(&c.body, at) {
            Some((s, inner)) => Some((s, inner.or(Some(c)))),
            None => Some((s, None)),
        },
        _ => Some((s, None)),
    }
}

/// What code reads, with all that is defined in it.
struct Reads<'a> {
    chains: BTreeSet<Vec<&'a str>>,
    /// Names read only to ask what an object is, or in annotations.
    weak: BTreeSet<Vec<&'a str>>,
    attrs: BTreeSet<&'a str>,
    imports: Vec<&'a Stmt>,
    /// Calls with names among the arguments: what is called, and them; `*`
    /// for one the function binds itself.
    given: Vec<(Vec<&'a str>, Vec<Vec<&'a str>>)>,
    /// Names of the functions the code is in.
    local: BTreeSet<&'a str>,
    /// Second parameters of `__getattr__` and the like: the names that other
    /// code reads.
    asked: BTreeSet<&'a str>,
    /// Any attribute of any object may be read.
    any: bool,
    /// All that `self` itself holds is read.
    own_dict: bool,
    /// An attribute is read by a computed name; `computed_self`: of `self`.
    computed: bool,
    computed_self: bool,
    /// Texts that may be names, in lower case.
    words: BTreeSet<String>,
    /// Any name of the module (`globals()`).
    names: bool,
    /// Any module (`import_module(name)`).
    modules: bool,
    /// The names of any module (`f.__globals__`).
    by_name: bool,
    /// All that is called has a name.
    calls_known: bool,
}

impl Default for Reads<'_> {
    fn default() -> Self {
        Reads {
            chains: BTreeSet::new(),
            weak: BTreeSet::new(),
            attrs: BTreeSet::new(),
            imports: Vec::new(),
            given: Vec::new(),
            local: BTreeSet::new(),
            asked: BTreeSet::new(),
            any: false,
            own_dict: false,
            computed: false,
            computed_self: false,
            words: BTreeSet::new(),
            names: false,
            modules: false,
            by_name: false,
            calls_known: true,
        }
    }
}

/// Names a function binds itself, where nothing declares them `global`.
#[derive(Default)]
struct Locals<'a> {
    bound: BTreeSet<&'a str>,
    globals: BTreeSet<&'a str>,
}

impl<'a> Visitor<'a> for Locals<'a> {
    fn visit_except_handler(&mut self, h: &'a ruff_python_ast::ExceptHandler) {
        self.bound.extend(super::code::handler_name(h));
        ruff_python_ast::visitor::walk_except_handler(self, h);
    }
    fn visit_pattern(&mut self, p: &'a ruff_python_ast::Pattern) {
        self.bound.extend(super::code::pattern_name(p));
        ruff_python_ast::visitor::walk_pattern(self, p);
    }
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(f) => {
                self.bound.insert(f.name.as_str());
            }
            Stmt::ClassDef(c) => {
                self.bound.insert(c.name.as_str());
            }
            Stmt::Global(g) => self.globals.extend(g.names.iter().map(|n| n.as_str())),
            _ => walk_stmt(self, s),
        }
    }
    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            // Their targets are names of their own.
            Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_)
            | Expr::Lambda(_) => {}
            Expr::Name(n) if n.ctx.is_store() => {
                self.bound.insert(n.id.as_str());
            }
            _ => walk_expr(self, e),
        }
    }
}

impl<'a> Reads<'a> {
    fn function(&mut self, f: &'a StmtFunctionDef, outer: &BTreeSet<&'a str>) {
        for d in &f.decorator_list {
            self.visit_expr(&d.expression);
        }
        self.parameters(f);
        let mut own = Locals::default();
        own.visit_body(&f.body);
        own.bound
            .extend(f.parameters.iter().map(|p| p.name().as_str()));
        let mut local: BTreeSet<&str> = own.bound.difference(&own.globals).copied().collect();
        local.extend(outer.difference(&own.globals));
        let before = std::mem::replace(&mut self.local, local);
        let hook = matches!(
            f.name.as_str(),
            "__getattr__" | "__getattribute__" | "__setattr__" | "__delattr__"
        );
        let asked = f.parameters.iter().nth(1).filter(|_| hook);
        if let Some(asked) = asked {
            self.asked.insert(asked.name().as_str());
        }
        self.visit_body(&f.body);
        if let Some(asked) = asked {
            self.asked.remove(asked.name().as_str());
        }
        self.local = before;
    }

    /// Default values run with the `def`; annotations only name classes,
    /// unless a decorator reads them.
    fn parameters(&mut self, f: &'a StmtFunctionDef) {
        let bare = f.decorator_list.iter().all(plain_decorator);
        let annotations = f
            .parameters
            .iter()
            .filter_map(|p| p.annotation())
            .chain(f.returns.as_deref());
        for a in annotations {
            if bare {
                self.weakly(a);
            } else {
                self.visit_expr(a);
            }
        }
        for d in f.parameters.iter().filter_map(|p| p.default()) {
            self.visit_expr(d);
        }
    }

    /// The `def` alone: decorators and default values.
    fn header(&mut self, f: &'a StmtFunctionDef, hash: &mut impl Hasher) {
        for d in &f.decorator_list {
            ComparableExpr::from(&d.expression).hash(hash);
            self.visit_expr(&d.expression);
        }
        for d in f.parameters.iter().filter_map(|p| p.default()) {
            if !d.is_literal_expr() && !d.is_name_expr() {
                ComparableExpr::from(d).hash(hash);
            }
            self.visit_expr(d);
        }
    }

    /// The names in `e` count, but not as something it uses.
    fn weakly(&mut self, e: &'a Expr) {
        let mut of = Reads {
            local: std::mem::take(&mut self.local),
            ..Reads::default()
        };
        of.visit_expr(e);
        self.local = std::mem::take(&mut of.local);
        self.weak.extend(of.chains);
        self.weak.extend(of.weak);
        self.words.extend(of.words);
        // A call, or the like, runs.
        if !of.given.is_empty() || !of.calls_known || of.any || of.by_name {
            self.visit_expr(e);
        }
    }

    fn name(&mut self, w: &str) {
        self.names |= matches!(w, "globals" | "locals" | "eval" | "exec");
        self.any |= matches!(w, "eval" | "exec");
        self.modules |= matches!(w, "__import__" | "import_module");
        self.any |= matches!(w, "vars" | "dir" | "getmembers");
    }

    fn attribute(&mut self, w: &str) {
        self.by_name |= w == "__globals__";
        self.modules |= w == "import_module";
        self.any |= w == "getmembers";
    }

    /// `getattr(x, "name")` and the like.
    fn named(&mut self, of: Option<&'a Expr>, name: Option<&'a Expr>) {
        match name {
            Some(Expr::StringLiteral(s)) => self.attrs.extend(s.value.to_str().split('.')),
            Some(Expr::Name(n)) if self.asked.contains(n.id.as_str()) => {}
            _ if of.is_some_and(is_self) => self.computed_self = true,
            _ => self.computed = true,
        }
    }

    /// `x.__dict__`, and what is done with it.
    fn dict(&mut self, of: &'a Expr, then: Option<&str>, stored: bool) {
        match then {
            _ if is_self(of) => self.own_dict = true,
            None if stored => {}
            Some("copy" | "update" | "pop" | "setdefault" | "clear") => {}
            Some("get") => self.computed = true,
            _ => self.any = true,
        }
    }

    fn word(&mut self, text: &str) {
        if text.len() <= 100 && !text.contains(char::is_whitespace) {
            let part = |c: char| !c.is_alphanumeric() && c != '_';
            let parts = text.split(part).filter(|p| !p.is_empty());
            self.words.extend(parts.map(str::to_lowercase));
        }
    }
}

fn is_self(e: &Expr) -> bool {
    matches!(e, Expr::Name(n) if n.id.as_str() == "self")
}

impl<'a> Visitor<'a> for Reads<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(f) => {
                let outer = self.local.clone();
                self.function(f, &outer);
            }
            Stmt::Import(_) | Stmt::ImportFrom(_) => self.imports.push(s),
            // `global x`: what else binds it counts.
            Stmt::Global(g) => self.chains.extend(g.names.iter().map(|n| vec![n.as_str()])),
            Stmt::Try(t) => {
                for h in &t.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                    if let Some(e) = &h.type_ {
                        self.weakly(e);
                    }
                    self.visit_body(&h.body);
                }
                self.visit_body(&t.body);
                self.visit_body(&t.orelse);
                self.visit_body(&t.finalbody);
            }
            _ => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Attribute(_) => {
                let mut parts = Vec::new();
                let mut at = e;
                while let Expr::Attribute(a) = at {
                    if a.attr.as_str() == "__dict__" {
                        self.dict(&a.value, parts.last().copied(), !a.ctx.is_load());
                    }
                    self.attribute(a.attr.as_str());
                    parts.push(a.attr.as_str());
                    at = a.value.as_ref();
                }
                match at {
                    Expr::Name(n) if !self.local.contains(n.id.as_str()) => {
                        parts.push(n.id.as_str());
                        parts.reverse();
                        self.name(parts[0]);
                        self.chains.insert(parts);
                    }
                    _ => {
                        self.attrs.extend(parts);
                        self.visit_expr(at);
                    }
                }
            }
            Expr::Name(n) => {
                if n.ctx.is_load() && !self.local.contains(n.id.as_str()) {
                    self.name(n.id.as_str());
                    self.chains.insert(vec![n.id.as_str()]);
                }
            }
            Expr::Call(c) => {
                let callee = enums::dotted(&c.func);
                let args = &c.arguments;
                let last = callee.as_ref().map_or("", |p| p[p.len() - 1]);
                self.calls_known &= callee.is_some();
                match last {
                    "isinstance" | "issubclass" if args.args.len() == 2 => {
                        self.visit_expr(&args.args[0]);
                        self.weakly(&args.args[1]);
                        return;
                    }
                    // Only an accessor that the class gives runs.
                    "setattr" | "delattr" => {
                        if let Some(Expr::StringLiteral(s)) = args.args.get(1) {
                            self.attrs.insert(s.value.to_str());
                        }
                    }
                    "getattr" | "hasattr" => self.named(args.args.first(), args.args.get(1)),
                    "__getattribute__" => self.named(None, args.args.last()),
                    // With names of its own.
                    "eval" | "exec" if args.args.len() > 1 => {
                        self.any = true;
                        args.args.iter().for_each(|a| self.visit_expr(a));
                        return;
                    }
                    "attrgetter" | "methodcaller" => self.named(None, args.args.first()),
                    "vars" if args.args.first().is_some_and(is_self) => {
                        self.own_dict = true;
                        return;
                    }
                    _ => {}
                }
                let named = args.keywords.iter().filter_map(|k| k.arg.as_ref());
                named.for_each(|n| self.word(n.as_str()));
                if let Some(callee) = callee {
                    let names = args
                        .args
                        .iter()
                        .chain(args.keywords.iter().map(|k| &k.value))
                        .filter_map(|a| enums::dotted(a.as_call_expr().map_or(a, |c| &c.func)))
                        .map(|p| match p[..] {
                            ["self" | "cls"] => p,
                            [first, ..] if self.local.contains(first) => vec!["*"],
                            _ => p,
                        })
                        .collect::<Vec<_>>();
                    if !names.is_empty() {
                        self.given.push((callee, names));
                    }
                }
                walk_expr(self, e);
            }
            Expr::StringLiteral(s) => self.word(s.value.to_str()),
            Expr::FString(f) => {
                let parts = f.value.elements().filter_map(|e| e.as_literal());
                parts.for_each(|p| self.word(&p.value));
                walk_expr(self, e);
            }
            _ => walk_expr(self, e),
        }
    }
}
