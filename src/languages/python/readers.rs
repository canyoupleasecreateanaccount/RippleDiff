//! The functions a value made at import reaches: a module constant, a
//! class attribute, an attribute a constructor sets. They read it by its
//! name, through another such value made from it (`BIG = LIMIT * 2`), or
//! through a default value or a decorator of their own.
//!
//! A function that depends on such a value runs differently when the value
//! changes, as the callers of a changed function do. The call graph has no
//! edge for it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{CmpOp, Expr, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_text_size::Ranged;

use super::eval::SimEnv;
use super::{ParsedModule, PythonSnapshot, class_statements, effective_body, enums};
use crate::fast::HashMap;
use crate::model::NodeKind;
use crate::simulation::explore::{in_tests, is_test_or_example};

/// Values followed from one change, and functions found.
const MAX_VALUES: usize = 2_000;
const MAX_FUNCTIONS: usize = 400;
/// Methods of pydantic models that make an object.
const MAKE_MODELS: &[&str] = &[
    "construct",
    "from_orm",
    "model_construct",
    "model_validate",
    "model_validate_json",
    "model_validate_strings",
    "parse_file",
    "parse_obj",
    "parse_raw",
];
/// Classes below one whose constructor runs the same code.
const MAX_DERIVED: usize = 50;

/// What reads names.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Unit {
    /// The body of a function.
    Function(String),
    /// Its decorators and default values: what a call of it runs.
    Definition(String),
    /// A name of a module, or an attribute of a class.
    Value(String),
}

/// What the functions and the import-time values of a snapshot read.
pub struct Readers<'a> {
    snap: &'a PythonSnapshot,
    /// The top-level names of the analyzed modules.
    tops: BTreeSet<&'a str>,
    units: Vec<Unit>,
    /// By full name, those that read it or something below it
    /// (`conf.LIMITS.size` reads `conf.LIMITS`). With `()` after it, those
    /// that use the name itself, not something below it; `module:name` is
    /// a name a module imports.
    by_name: HashMap<String, Vec<u32>>,
    /// By module or class, those that read names of it that are not written
    /// out (`globals()[name]`, `getattr(conf, f"MAX_{kind}")`), with what
    /// such a name starts and ends with.
    computed: HashMap<String, Vec<(Ends, u32)>>,
}

/// The parts of a computed name that are written out: its start and its end.
type Ends = (String, String);

fn ends(name: &Expr) -> Ends {
    let text = |e: &Expr| match e {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        _ => None,
    };
    match name {
        Expr::FString(f) => {
            let mut parts = f.value.elements();
            let literal = |e: Option<&ruff_python_ast::InterpolatedStringElement>| {
                e.and_then(|e| e.as_literal())
                    .map(|l| l.value.to_string())
                    .unwrap_or_default()
            };
            let first = literal(parts.next());
            (first, literal(parts.last()))
        }
        Expr::BinOp(b) if b.op == ruff_python_ast::Operator::Add => (
            text(&b.left).unwrap_or_else(|| ends(&b.left).0),
            text(&b.right).unwrap_or_default(),
        ),
        _ => Default::default(),
    }
}

/// `sys.modules[__name__]`.
pub(super) fn is_own_module(e: &Expr) -> bool {
    matches!(e, Expr::Subscript(s)
        if chain(&s.value).0 == ["sys", "modules"]
            && matches!(&*s.slice, Expr::Name(n) if n.id.as_str() == "__name__"))
}

/// `globals()`.
fn is_globals(e: &Expr) -> bool {
    matches!(e, Expr::Call(c) if c.arguments.is_empty()
        && matches!(&*c.func, Expr::Name(n) if n.id.as_str() == "globals"))
}

/// The names a piece of code reads.
#[derive(Default)]
struct Reads<'a> {
    /// Name chains (`a`, `a.b.c`).
    chains: BTreeSet<Vec<&'a str>>,
    /// Attributes of what a call of the first chain gives (`Cfg().limit`),
    /// and the call that made a local name.
    made: BTreeSet<(Vec<&'a str>, Vec<&'a str>)>,
    /// Local name -> the callee whose result it holds.
    held: BTreeMap<&'a str, Vec<&'a str>>,
    /// Local name -> what it is assigned from.
    assigned: BTreeMap<&'a str, Vec<&'a Expr>>,
    imports: Vec<&'a Stmt>,
    /// Names read as items of `globals()`.
    named: BTreeSet<&'a str>,
    /// Computed names read of `globals()` (no chain) or of an object.
    computed: BTreeSet<(Vec<&'a str>, Ends)>,
}

impl<'a> Reads<'a> {
    /// `globals()` read by the name `key`.
    fn global(&mut self, key: &'a Expr) {
        match key {
            Expr::StringLiteral(s) => {
                self.named.insert(s.value.to_str());
            }
            _ => {
                self.computed.insert((Vec::new(), ends(key)));
                self.visit_expr(key);
            }
        }
    }
}

/// `a.b.c` as its parts, innermost first; what it is read from otherwise.
pub(super) fn chain(e: &Expr) -> (Vec<&str>, Option<&Expr>) {
    let mut parts = Vec::new();
    let mut at = e;
    loop {
        match at {
            Expr::Attribute(a) => {
                parts.push(a.attr.as_str());
                at = &a.value;
            }
            Expr::Name(n) => {
                parts.push(n.id.as_str());
                parts.reverse();
                return (parts, None);
            }
            _ => {
                parts.reverse();
                return (parts, Some(at));
            }
        }
    }
}

impl<'a> Visitor<'a> for Reads<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Import(_) | Stmt::ImportFrom(_) => self.imports.push(s),
            Stmt::Assign(a) => {
                for t in &a.targets {
                    if let Expr::Name(n) = t {
                        self.assigned
                            .entry(n.id.as_str())
                            .or_default()
                            .push(&a.value);
                        if let Expr::Call(c) = a.value.as_ref()
                            && let (of, None) = chain(&c.func)
                        {
                            self.held.insert(n.id.as_str(), of);
                        }
                    }
                }
            }
            _ => {}
        }
        walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Call(c) = e
            && let Expr::Name(f) = c.func.as_ref()
            && matches!(f.id.as_str(), "getattr" | "hasattr")
            && let [of, name, rest @ ..] = &*c.arguments.args
        {
            if is_own_module(of) {
                self.global(name);
                return rest.iter().for_each(|e| self.visit_expr(e));
            }
            let (mut parts, None) = chain(of) else {
                return walk_expr(self, e);
            };
            match name {
                Expr::StringLiteral(name) => {
                    parts.push(name.value.to_str());
                    self.chains.insert(parts);
                }
                _ => {
                    self.computed.insert((parts, ends(name)));
                    self.visit_expr(name);
                }
            }
            return rest.iter().for_each(|e| self.visit_expr(e));
        }
        match e {
            Expr::Subscript(s) if is_globals(&s.value) => self.global(&s.slice),
            Expr::Call(c)
                if let Expr::Attribute(a) = &*c.func
                    && is_globals(&a.value)
                    && matches!(a.attr.as_str(), "get" | "setdefault" | "pop")
                    && let [key, rest @ ..] = &*c.arguments.args =>
            {
                self.global(key);
                rest.iter().for_each(|e| self.visit_expr(e));
            }
            Expr::Compare(c)
                if matches!(&*c.ops, [CmpOp::In | CmpOp::NotIn]) && is_globals(&c.operands[1]) =>
            {
                self.global(&c.operands[0]);
            }
            // Used in another way: any of the names.
            _ if is_globals(e) => {
                self.computed.insert(Default::default());
            }
            Expr::Attribute(_) | Expr::Name(_) => {
                let (parts, from) = chain(e);
                match from {
                    None => {
                        self.chains.insert(parts);
                    }
                    Some(from) => {
                        if let Expr::Call(c) = from
                            && let (of, None) = chain(&c.func)
                        {
                            self.made.insert((of, parts));
                        }
                        self.visit_expr(from);
                    }
                }
            }
            _ => walk_expr(self, e),
        }
    }
}

/// Where names are looked up.
struct Place<'a> {
    module: &'a str,
    parsed: &'a ParsedModule,
    /// The class whose body or method the code is in.
    class: Option<&'a str>,
    /// Whether it is the class body itself: its names are read plainly.
    in_body: bool,
    /// Classes of parameters, as annotated.
    typed: BTreeMap<&'a str, Vec<String>>,
}

impl<'a> Readers<'a> {
    pub fn new(snap: &'a PythonSnapshot) -> Self {
        let mut out = Readers {
            snap,
            tops: snap
                .modules
                .keys()
                .map(|m| m.split('.').next().unwrap_or(m))
                .collect(),
            units: Vec::new(),
            by_name: HashMap::default(),
            computed: HashMap::default(),
        };
        for (symbol, callable) in &snap.callables {
            if callable.kind == NodeKind::Function
                && let Some((def, _, parsed)) = snap.function(symbol)
                && let Some(module) = snap.module_of(symbol)
            {
                out.function(symbol, def, module, parsed);
            }
        }
        for (name, m) in &snap.modules {
            if is_test_or_example(name) {
                continue;
            }
            let place = Place {
                module: name,
                parsed: m,
                class: None,
                in_body: false,
                typed: BTreeMap::new(),
            };
            out.body(effective_body(&m.ast.body), name, &place, &[]);
        }
        out
    }

    fn function(
        &mut self,
        symbol: &'a str,
        def: &'a StmtFunctionDef,
        module: &'a str,
        parsed: &'a ParsedModule,
    ) {
        let class = symbol
            .rsplit_once('.')
            .map(|(owner, _)| owner)
            .filter(|c| self.snap.class(c).is_some());
        let mut place = Place {
            module,
            parsed,
            class,
            in_body: false,
            typed: BTreeMap::new(),
        };
        for p in &def.parameters {
            if let Some(a) = p.annotation() {
                let classes = self.classes_named(a, &place);
                place.typed.insert(p.name().as_str(), classes);
            }
        }
        let mut reads = Reads::default();
        reads.visit_body(&def.body);
        let unit = self.unit(Unit::Function(symbol.to_owned()));
        // Explore gives it each member of an Enum.
        for c in place.typed.values().flatten() {
            if self.snap.enums.classes.contains_key(c) {
                self.add(format!("{c}()"), unit);
            }
        }
        self.register(&reads, &place, unit);
        // What the `def` itself evaluates, where it stands.
        let mut reads = Reads::default();
        for d in &def.decorator_list {
            reads.visit_expr(&d.expression);
        }
        for d in def.parameters.iter().filter_map(|p| p.default()) {
            reads.visit_expr(d);
        }
        let outside = Place {
            in_body: class.is_some(),
            typed: BTreeMap::new(),
            ..place
        };
        if !reads.chains.is_empty() {
            let unit = self.unit(Unit::Definition(symbol.to_owned()));
            self.register(&reads, &outside, unit);
        }
        if let Some(class) = class
            && matches!(def.name.as_str(), "__init__" | "__new__" | "__post_init__")
        {
            self.constructor(class, def, &outside);
        }
    }

    /// The attributes a constructor sets, with what it makes them from.
    fn constructor(&mut self, class: &str, def: &'a StmtFunctionDef, place: &Place<'a>) {
        let place = Place {
            in_body: false,
            typed: BTreeMap::new(),
            ..*place
        };
        for (name, values) in set_by_constructor(def) {
            let mut reads = Reads::default();
            values.iter().for_each(|v| reads.visit_expr(v));
            let unit = self.unit(Unit::Value(format!("{class}.{name}")));
            self.register(&reads, &place, unit);
        }
    }

    /// The analyzed classes an annotation names, also in a string.
    fn classes_named(&self, annotation: &Expr, place: &Place) -> Vec<String> {
        let mut reads = Reads::default();
        reads.visit_expr(annotation);
        let mut names: Vec<Vec<&str>> = reads.chains.into_iter().collect();
        if let Expr::StringLiteral(s) = annotation {
            names.extend(
                s.value
                    .to_str()
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
                    .filter(|w| !w.is_empty())
                    .map(|w| w.split('.').collect()),
            );
        }
        names
            .iter()
            .filter_map(|parts| self.full(parts, place, &BTreeMap::new()))
            .filter(|full| self.snap.class(full).is_some())
            .collect()
    }

    /// The full name a chain stands for.
    fn full(
        &self,
        parts: &[&str],
        place: &Place,
        imported: &BTreeMap<String, String>,
    ) -> Option<String> {
        if let Some(target) = imported.get(parts[0]) {
            let mut full = target.clone();
            for p in &parts[1..] {
                full.push('.');
                full.push_str(p);
            }
            return Some(self.snap.enums.resolve_dotted(full));
        }
        if place.in_body
            && let Some(class) = place.class
            && self.snap.enums.class_binds(class, parts[0])
        {
            return Some(format!("{class}.{}", parts.join(".")));
        }
        // A name the module does not import: one of its own.
        self.snap
            .enums
            .resolve(place.module, parts)
            .or_else(|| Some(format!("{}.{}", place.module, parts.join("."))))
    }

    fn unit(&mut self, unit: Unit) -> u32 {
        self.units.push(unit);
        self.units.len() as u32 - 1
    }

    fn add(&mut self, name: String, unit: u32) {
        let list = self.by_name.entry(name).or_default();
        if list.last() != Some(&unit) {
            list.push(unit);
        }
    }

    /// Note that `unit` reads the full name `full`: all it goes through,
    /// and an attribute of a class also as one of the classes it is
    /// looked up in.
    fn read(&mut self, full: &str, unit: u32) {
        let top = full.split('.').next().unwrap_or(full);
        if !self.tops.contains(top) {
            return;
        }
        for (at, _) in full.match_indices('.') {
            let rest = &full[at + 1..];
            let name = &rest[..rest.find('.').unwrap_or(rest.len())];
            self.add(full[..at + 1 + name.len()].to_owned(), unit);
            // `_Row__load` of a class `Row` is its method `__load`.
            let own = super::privates::own_name(&full[..at], name);
            if own != name {
                self.add(format!("{}.{own}", &full[..at]), unit);
            }
            // `Item.model_validate(row)` makes one.
            if MAKE_MODELS.contains(&name) && self.snap.enums.is_model(&full[..at]) {
                self.add(format!("{}()", &full[..at]), unit);
            }
            let line = self.snap.enums.line_of(&full[..at]).unwrap_or_default();
            for class in line.into_iter().skip(1) {
                let inherited = format!("{class}.{name}");
                self.add(inherited, unit);
                let own = super::privates::own_name(class, name);
                if own != name {
                    self.add(format!("{class}.{own}"), unit);
                }
            }
        }
        self.add(format!("{full}()"), unit);
    }

    /// Note that `unit` reads a name the module imports from elsewhere.
    fn read_imported(&mut self, name: &str, place: &Place, unit: u32) {
        let Some(target) = self.snap.enums.alias(place.module, name) else {
            return;
        };
        let target = target.to_owned();
        self.add(format!("{}:{name}", place.module), unit);
        // Imported there from elsewhere too.
        if let Some((through, name)) = target.rsplit_once('.')
            && self.snap.enums.alias(through, name).is_some()
        {
            self.add(format!("{through}:{name}"), unit);
        }
    }

    /// Note that `unit` reads names of the module or class `of` that are
    /// not written out.
    fn read_computed(&mut self, of: &str, ends: &Ends, unit: u32) {
        let mut line = self.snap.enums.line_of(of).unwrap_or_default();
        if line.is_empty() && self.snap.modules.contains_key(of) {
            line.push(of);
        }
        for of in line {
            let list = self.computed.entry(of.to_owned()).or_default();
            list.push((ends.clone(), unit));
        }
    }

    /// What reads the full name `name`.
    fn readers_of(&self, name: &str) -> impl Iterator<Item = &Unit> {
        let written = self.by_name.get(name).into_iter().flatten().copied();
        let (of, attribute) = name.rsplit_once('.').unwrap_or(("", name));
        let computed = self.computed.get(of).into_iter().flatten();
        let computed = computed
            .filter(|((start, end), _)| {
                attribute.len() >= start.len() + end.len()
                    && attribute.starts_with(start.as_str())
                    && attribute.ends_with(end.as_str())
            })
            .map(|(_, unit)| *unit);
        written.chain(computed).map(|i| &self.units[i as usize])
    }

    fn register(&mut self, reads: &Reads<'a>, place: &Place<'a>, unit: u32) {
        let package = enums::is_package(place.parsed);
        let imported: BTreeMap<String, String> = reads
            .imports
            .iter()
            .flat_map(|s| enums::import_aliases(place.module, package, s))
            .collect();
        let of_class = |parts: &[&str]| -> Option<&str> {
            let own = matches!(parts[0], "self" | "cls") && !place.in_body;
            place.class.filter(|_| own && parts.len() > 1)
        };
        for parts in &reads.chains {
            if let Some(class) = of_class(parts) {
                self.read(&format!("{class}.{}", parts[1..].join(".")), unit);
                continue;
            }
            // Of an object whose class is known.
            let mut classes = place.typed.get(parts[0]).cloned().unwrap_or_default();
            if let Some(callee) = reads.held.get(parts[0]) {
                classes.extend(self.full(callee, place, &imported));
            }
            if !classes.is_empty() {
                for class in classes.iter().filter(|_| parts.len() > 1) {
                    self.read(&format!("{class}.{}", parts[1..].join(".")), unit);
                }
                continue;
            }
            if !imported.contains_key(parts[0]) {
                self.read_imported(parts[0], place, unit);
            }
            if let Some(full) = self.full(parts, place, &imported) {
                // The module itself, given on: any of its names.
                if self.snap.modules.contains_key(&full) {
                    self.read_computed(&full, &Default::default(), unit);
                }
                self.read(&full, unit);
            }
        }
        for name in &reads.named {
            self.read_imported(name, place, unit);
            let full = (self.snap.enums.resolve(place.module, &[name]))
                .unwrap_or_else(|| format!("{}.{name}", place.module));
            self.read(&full, unit);
        }
        for (of, ends) in &reads.computed {
            let mut all: Vec<String> = Vec::new();
            match of.as_slice() {
                [] => all.push(place.module.to_owned()),
                ["self" | "cls"] if !place.in_body => {
                    all.extend(place.class.map(str::to_owned));
                }
                [name, ..] => {
                    all.extend(place.typed.get(name).cloned().unwrap_or_default());
                    let callee = reads.held.get(name).filter(|_| of.len() == 1);
                    all.extend(callee.and_then(|c| self.full(c, place, &imported)));
                    if all.is_empty() {
                        all.extend(self.full(of, place, &imported));
                    }
                }
            }
            for of in all {
                self.read_computed(&of, ends, unit);
            }
        }
        for (callee, attributes) in &reads.made {
            let class = match (callee.as_slice(), place.class) {
                (["super"], Some(class)) => Some(class.to_owned()),
                _ => self.full(callee, place, &imported),
            };
            if let Some(class) = class {
                self.read(&format!("{class}.{}", attributes.join(".")), unit);
            }
        }
    }

    /// The values the statements of a module or class body make. `under`
    /// are the conditions they stand under.
    fn body(
        &mut self,
        body: impl IntoIterator<Item = &'a Stmt>,
        symbol: &str,
        place: &Place<'a>,
        under: &[&'a Expr],
    ) {
        for s in body {
            let binds = place.in_body;
            match s {
                Stmt::Assign(a) => {
                    self.makes(&a.targets, &a.value, symbol, place, under, binds);
                }
                Stmt::AnnAssign(a) => {
                    if let Some(v) = &a.value {
                        let target = std::slice::from_ref(&*a.target);
                        self.makes(target, v, symbol, place, under, binds);
                    }
                }
                Stmt::AugAssign(a) => {
                    let target = std::slice::from_ref(&*a.target);
                    self.makes(target, &a.value, symbol, place, under, binds);
                }
                // `LIMITS.update(...)`
                Stmt::Expr(e) => {
                    if let Expr::Call(c) = e.value.as_ref()
                        && let Expr::Attribute(f) = c.func.as_ref()
                    {
                        let target = std::slice::from_ref(&*f.value);
                        self.makes(target, &e.value, symbol, place, under, false);
                    }
                }
                Stmt::If(i) => {
                    let mut under = under.to_vec();
                    under.push(&i.test);
                    self.body(&i.body, symbol, place, &under);
                    for c in &i.elif_else_clauses {
                        under.extend(c.test.as_ref());
                        self.body(&c.body, symbol, place, &under);
                    }
                }
                Stmt::Try(t) => {
                    for b in [&t.body, &t.orelse, &t.finalbody] {
                        self.body(b, symbol, place, under);
                    }
                    for h in &t.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(h) = h;
                        self.body(&h.body, symbol, place, under);
                    }
                }
                Stmt::With(w) => self.body(&w.body, symbol, place, under),
                Stmt::For(f) => {
                    let mut under = under.to_vec();
                    under.push(&f.iter);
                    self.body(&f.body, symbol, place, &under);
                }
                // Whether it is defined depends on the condition.
                Stmt::FunctionDef(d) if !under.is_empty() => {
                    let mut reads = Reads::default();
                    under.iter().for_each(|e| reads.visit_expr(e));
                    if !reads.chains.is_empty() {
                        let unit = Unit::Value(super::privates::symbol_in(symbol, &d.name));
                        let unit = self.unit(unit);
                        self.register(&reads, place, unit);
                    }
                }
                Stmt::ClassDef(c) => {
                    let class = super::privates::symbol_in(symbol, &c.name);
                    let Some((class, _)) = self.snap.callables.get_key_value(&class) else {
                        continue;
                    };
                    let mut reads = Reads::default();
                    under.iter().for_each(|e| reads.visit_expr(e));
                    for d in &c.decorator_list {
                        reads.visit_expr(&d.expression);
                    }
                    let header = c.arguments.as_deref();
                    for k in header.iter().flat_map(|a| a.keywords.iter()) {
                        reads.visit_expr(&k.value);
                    }
                    for b in header.iter().flat_map(|a| a.args.iter()) {
                        if !matches!(b, Expr::Name(_) | Expr::Attribute(_)) {
                            reads.visit_expr(b);
                        }
                    }
                    if !reads.chains.is_empty() {
                        let unit = self.unit(Unit::Value(class.clone()));
                        self.register(&reads, place, unit);
                    }
                    let inner = Place {
                        class: Some(class),
                        in_body: true,
                        typed: BTreeMap::new(),
                        ..*place
                    };
                    self.generated(class, c, &inner);
                    let body = class_statements(c, &place.parsed.ast.body);
                    self.body(body, class, &inner, &[]);
                }
                _ => {}
            }
        }
    }

    /// What making an object of `class` runs and reads when its constructor
    /// is a generated one: the default values, converters and validators of
    /// its fields, `__post_init__`, and the methods `attrs` and `pydantic`
    /// call. The call graph has no edge to them.
    fn generated(&mut self, class: &str, c: &'a StmtClassDef, place: &Place<'a>) {
        let mut reads = Reads::default();
        let mut runs = Vec::new();
        let model = self.snap.enums.is_model(class);
        let fields = model
            || self.snap.enums.record_def(class).is_some_and(|d| {
                matches!(
                    d.kind,
                    enums::RecordKind::Dataclass | enums::RecordKind::NamedTuple
                )
            });
        for s in &c.body {
            match s {
                Stmt::Assign(a) if fields => reads.visit_expr(&a.value),
                Stmt::AnnAssign(a) if fields => {
                    a.value.iter().for_each(|v| reads.visit_expr(v));
                    // The models among them make their objects from dicts.
                    if model {
                        reads.visit_expr(&a.annotation);
                    }
                }
                Stmt::FunctionDef(f) if run_by_constructor(f) => {
                    runs.push(format!("{class}.{}()", f.name));
                }
                _ => {}
            }
        }
        if !fields && runs.is_empty() {
            return;
        }
        let mut made = vec![class.to_owned()];
        let mut at = 0;
        while at < made.len() && made.len() < MAX_DERIVED {
            for d in self.snap.enums.derived_from(&made[at]) {
                if !made.contains(&d) {
                    made.push(d);
                }
            }
            at += 1;
        }
        let made_of = made[0].clone();
        for class in made {
            let unit = self.unit(Unit::Value(format!("{class}()")));
            self.register(&reads, place, unit);
            for f in &runs {
                self.add(f.clone(), unit);
            }
            if class != made_of {
                self.add(format!("{made_of}()"), unit);
            }
        }
    }

    /// `targets` are made from `value`; `binds`: a name among them is one of
    /// a class body, whatever the module calls by it.
    fn makes(
        &mut self,
        targets: &'a [Expr],
        value: &'a Expr,
        symbol: &str,
        place: &Place<'a>,
        under: &[&'a Expr],
        binds: bool,
    ) {
        let mut reads = Reads::default();
        reads.visit_expr(value);
        under.iter().for_each(|e| reads.visit_expr(e));
        if reads.chains.is_empty() {
            return;
        }
        let mut names = Vec::new();
        targets.iter().for_each(|t| target_chains(t, &mut names));
        for parts in names {
            let name = match parts.as_slice() {
                // Bound here, whatever an import of the module binds.
                [name] if binds || self.snap.enums.alias(place.module, name).is_none() => {
                    Some(format!("{symbol}.{name}"))
                }
                _ => self.full(&parts, place, &BTreeMap::new()),
            };
            if let Some(name) = name {
                let unit = self.unit(Unit::Value(name));
                self.register(&reads, place, unit);
            }
        }
    }

    /// The functions that read `name`, not through another value.
    pub fn direct(&self, name: &str) -> BTreeSet<String> {
        self.readers_of(name)
            .filter_map(|unit| match unit {
                Unit::Function(f) | Unit::Definition(f) => Some(f.clone()),
                Unit::Value(_) => None,
            })
            .collect()
    }

    /// The functions the names `from` reach, with the number of steps;
    /// `functions` says whether their direct readers count, or only those
    /// of the values made from them.
    pub fn reached(&self, from: &[String], functions: bool) -> BTreeMap<String, u32> {
        let mut out: BTreeMap<String, u32> = BTreeMap::new();
        let mut seen: BTreeSet<&str> = from.iter().map(String::as_str).collect();
        let mut queue: VecDeque<(&str, u32)> = seen.iter().map(|n| (*n, 1)).collect();
        while let Some((name, step)) = queue.pop_front() {
            for unit in self.readers_of(name) {
                match unit {
                    Unit::Function(_) if !functions && step == 1 => {}
                    Unit::Function(f) | Unit::Definition(f) => {
                        if out.len() < MAX_FUNCTIONS && !in_tests([&self.snap.modules], f) {
                            out.entry(f.clone()).or_insert(step);
                        }
                    }
                    Unit::Value(v) => {
                        if seen.len() < MAX_VALUES && seen.insert(v) {
                            queue.push_back((v, step + 1));
                        }
                    }
                }
            }
        }
        out
    }
}

/// Whether a generated constructor runs the method.
fn run_by_constructor(f: &StmtFunctionDef) -> bool {
    matches!(
        f.name.as_str(),
        "__post_init__" | "__attrs_post_init__" | "model_post_init"
    ) || f.decorator_list.iter().any(|d| match &d.expression {
        // `@size.validator` of `attrs`.
        Expr::Attribute(a) if a.value.is_name_expr() => {
            matches!(a.attr.as_str(), "default" | "validator")
        }
        // `@field_validator("size")` of `pydantic`.
        Expr::Call(c) => chain(&c.func).0.last().is_some_and(|name| {
            matches!(
                *name,
                "field_validator" | "model_validator" | "root_validator" | "validator"
            )
        }),
        Expr::Name(n) => n.id.as_str() == "root_validator",
        _ => false,
    })
}

/// The names assigned to, as chains: `A.limit = 5` sets `A.limit`, and an
/// item set in `LIMITS["a"]` changes `LIMITS`.
pub(super) fn target_chains<'a>(target: &'a Expr, out: &mut Vec<Vec<&'a str>>) {
    match target {
        Expr::Name(_) | Expr::Attribute(_) => {
            if let (parts, None) = chain(target) {
                out.push(parts);
            }
        }
        Expr::Subscript(s) => target_chains(&s.value, out),
        Expr::Tuple(t) => t.elts.iter().for_each(|e| target_chains(e, out)),
        Expr::List(l) => l.elts.iter().for_each(|e| target_chains(e, out)),
        Expr::Starred(s) => target_chains(&s.value, out),
        _ => {}
    }
}

/// The attributes a constructor sets on the new object, by name, with the
/// expressions they are made from: also those of the local names in them.
fn set_by_constructor(def: &StmtFunctionDef) -> BTreeMap<&str, Vec<&Expr>> {
    struct Sets<'a> {
        own: Vec<&'a str>,
        found: BTreeMap<&'a str, Vec<&'a Expr>>,
    }
    impl<'a> Visitor<'a> for Sets<'a> {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            let (targets, value) = match s {
                Stmt::Assign(a) => (a.targets.as_slice(), Some(&*a.value)),
                Stmt::AnnAssign(a) => (std::slice::from_ref(&*a.target), a.value.as_deref()),
                Stmt::AugAssign(a) => (std::slice::from_ref(&*a.target), Some(&*a.value)),
                _ => (&[][..], None),
            };
            if let Some(value) = value {
                let mut names = Vec::new();
                targets.iter().for_each(|t| target_chains(t, &mut names));
                for parts in names {
                    if let [root, name, ..] = parts.as_slice()
                        && self.own.contains(root)
                    {
                        self.found.entry(name).or_default().push(value);
                    }
                }
            }
            walk_stmt(self, s);
        }
    }
    let first = def.parameters.iter().next().map(|p| p.name().as_str());
    let mut sets = Sets {
        own: first.into_iter().chain(["self"]).collect(),
        found: BTreeMap::new(),
    };
    sets.visit_body(&def.body);
    let mut locals = Reads::default();
    locals.visit_body(&def.body);
    for values in sets.found.values_mut() {
        let mut at = 0;
        while at < values.len() && values.len() < 64 {
            let mut reads = Reads::default();
            reads.visit_expr(values[at]);
            for parts in &reads.chains {
                for v in locals.assigned.get(parts[0]).into_iter().flatten() {
                    if !values.iter().any(|x| x.range() == v.range()) {
                        values.push(v);
                    }
                }
            }
            at += 1;
        }
    }
    sets.found
}

/// The attributes a constructor sets, with the text of what they are made
/// from.
pub(super) fn constructor_texts(snap: &PythonSnapshot, symbol: &str) -> BTreeMap<String, String> {
    let Some((def, _, module)) = snap.function(symbol) else {
        return BTreeMap::new();
    };
    set_by_constructor(def)
        .into_iter()
        .map(|(name, values)| {
            let texts: Vec<String> = values
                .iter()
                .map(|v| {
                    let words = module.text[v.range()].split_whitespace();
                    words.collect::<Vec<_>>().join(" ")
                })
                .collect();
            (name.to_owned(), texts.join("; "))
        })
        .collect()
}
