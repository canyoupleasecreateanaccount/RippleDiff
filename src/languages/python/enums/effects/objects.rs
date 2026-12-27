//! What a call of a method changes on its own object: `deprecated.argument(
//! "3.0")` only reads the version `deprecated` was made with, `app.include(
//! routes)` fills `app.routes`. A module-level object whose methods the
//! import calls is still the object its constructor makes, but for those
//! attributes.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, CmpOp, Expr, ExprContext, Stmt};

use super::super::READING_METHODS;
use super::{Change, Decoration, Item, Runner};

/// How an attribute that is only changed in place, never bound to another
/// value, is written in [`Kept`].
pub(in crate::languages::python) const IN_PLACE: char = '~';

/// By method: the attributes of the object a call of it may bind again, or
/// change in place ([`IN_PLACE`]); `None`: it may do more.
pub(in crate::languages::python) type Kept = BTreeMap<String, Option<BTreeSet<String>>>;

/// Builtin functions that only read what they are given and do not give it
/// back.
const ONLY_READ: &[&str] = &[
    "all",
    "any",
    "bool",
    "callable",
    "float",
    "hasattr",
    "hash",
    "id",
    "int",
    "isinstance",
    "issubclass",
    "len",
    "print",
    "repr",
    "str",
    "sum",
    "type",
];

/// Decorators that leave what a method does as it is written.
const PLAIN_DECORATORS: &[&str] = &[
    "abstractmethod",
    "cache",
    "classmethod",
    "final",
    "lru_cache",
    "overload",
    "override",
    "property",
    "setter",
    "staticmethod",
];

/// Class decorators that leave the methods of the class as they are.
const PLAIN_CLASS_DECORATORS: &[&str] = &[
    "attrs",
    "dataclass",
    "define",
    "final",
    "frozen",
    "mutable",
    "runtime_checkable",
    "s",
    "total_ordering",
];

/// Methods of a class that answer for the use of any attribute.
const ANSWERS_ALL: &[&str] = &[
    "__delattr__",
    "__getattr__",
    "__getattribute__",
    "__new__",
    "__setattr__",
];

/// What one method does with its object.
struct Use<'a> {
    this: &'a str,
    /// The attributes it changes, as in [`Kept`].
    changed: BTreeSet<String>,
    /// The attributes it reads, some of them methods, and those it calls.
    read: BTreeSet<&'a str>,
    called: BTreeSet<&'a str>,
    /// It gives the object itself to something.
    given: bool,
}

impl<'a> Use<'a> {
    /// `e` is only read there: its value goes nowhere else.
    fn look(&mut self, e: &'a Expr) {
        match e {
            Expr::BoolOp(b) => b.values.iter().for_each(|v| self.look(v)),
            Expr::UnaryOp(u) => self.look(&u.operand),
            Expr::Attribute(a) if a.ctx == ExprContext::Load => {
                if self.on_this(a) {
                    self.reads(a.attr.as_str());
                } else {
                    self.look(&a.value);
                }
            }
            Expr::Subscript(s) if s.ctx == ExprContext::Load => {
                self.look(&s.value);
                self.look(&s.slice);
            }
            Expr::Compare(_) | Expr::FString(_) => self.visit_expr(e),
            Expr::BinOp(b) => {
                self.look(&b.left);
                self.look(&b.right);
            }
            Expr::Call(c)
                if matches!(c.func.as_ref(), Expr::Attribute(f)
                    if READING_METHODS.contains(&f.attr.as_str())
                        && !self.on_this(f)) =>
            {
                if let Expr::Attribute(f) = c.func.as_ref() {
                    self.look(&f.value);
                }
                self.arguments(c);
            }
            e => self.visit_expr(e),
        }
    }

    /// Whether `a` is an attribute of the object itself.
    fn on_this(&self, a: &ast::ExprAttribute) -> bool {
        matches!(a.value.as_ref(), Expr::Name(n) if n.id == self.this)
    }

    fn reads(&mut self, attr: &'a str) {
        self.read.insert(attr);
        self.given |= matches!(attr, "__dict__" | "__class__");
    }

    fn arguments(&mut self, c: &'a ast::ExprCall) {
        c.arguments.args.iter().for_each(|a| self.visit_expr(a));
        for k in &c.arguments.keywords {
            self.visit_expr(&k.value);
        }
    }
}

impl<'a> Visitor<'a> for Use<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::If(s) => {
                self.look(&s.test);
                s.body.iter().for_each(|s| self.visit_stmt(s));
                for clause in &s.elif_else_clauses {
                    if let Some(test) = &clause.test {
                        self.look(test);
                    }
                    clause.body.iter().for_each(|s| self.visit_stmt(s));
                }
            }
            Stmt::While(s) => {
                self.look(&s.test);
                s.body.iter().for_each(|s| self.visit_stmt(s));
                s.orelse.iter().for_each(|s| self.visit_stmt(s));
            }
            Stmt::Expr(s) => self.look(&s.value),
            // `self.count += 1` binds it again.
            Stmt::AugAssign(a) => {
                self.visit_expr(&a.value);
                self.visit_expr(&a.target);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(n) => self.given |= n.id == self.this,
            Expr::Compare(c) => {
                // `other is self`.
                let same = c
                    .ops
                    .iter()
                    .all(|op| matches!(op, CmpOp::Is | CmpOp::IsNot));
                for side in &c.operands {
                    if !(same && matches!(side, Expr::Name(_))) {
                        self.look(side);
                    }
                }
            }
            Expr::FString(f) => {
                for e in f.value.elements() {
                    let Some(i) = e.as_interpolation() else {
                        continue;
                    };
                    self.look(&i.expression);
                    if let Some(spec) = &i.format_spec {
                        for e in spec.elements.iter() {
                            self.visit_interpolated_string_element(e);
                        }
                    }
                }
            }
            Expr::If(i) => {
                self.look(&i.test);
                self.visit_expr(&i.body);
                self.visit_expr(&i.orelse);
            }
            Expr::Attribute(a) if self.on_this(a) => {
                let attr = a.attr.as_str();
                if a.ctx == ExprContext::Load {
                    self.reads(attr);
                    self.changed.insert(format!("{IN_PLACE}{attr}"));
                } else {
                    self.changed.insert(attr.to_owned());
                }
            }
            Expr::Call(c) => {
                match c.func.as_ref() {
                    // `self.method(...)`.
                    Expr::Attribute(f) if self.on_this(f) => {
                        self.called.insert(f.attr.as_str());
                    }
                    // It may be asked for any method of the object.
                    Expr::Name(f) if f.id == "super" => self.given = true,
                    Expr::Name(f) if ONLY_READ.contains(&f.id.as_str()) => {
                        for a in &c.arguments.args {
                            if !matches!(a, Expr::Name(n) if n.id == self.this)
                                || matches!(f.id.as_str(), "print" | "repr" | "str")
                            {
                                self.look(a);
                            }
                        }
                        for k in &c.arguments.keywords {
                            self.visit_expr(&k.value);
                        }
                        return;
                    }
                    f => self.visit_expr(f),
                }
                self.arguments(c);
            }
            _ => walk_expr(self, expr),
        }
    }
}

impl Runner<'_, '_> {
    /// What calling each method of the class of a module-level object does
    /// to that object, by the full name of the object. `set`: the class
    /// attributes the import changes.
    pub(super) fn objects(&self, set: &BTreeMap<String, Change>) -> BTreeMap<String, Rc<Kept>> {
        let mut of_class: BTreeMap<String, Rc<Kept>> = BTreeMap::new();
        let mut out = BTreeMap::new();
        for full in self.program.held.keys() {
            let Some(class) = self.class_of_held(full) else {
                continue;
            };
            let kept = of_class
                .entry(class)
                .or_insert_with_key(|class| Rc::new(self.kept(class, set)));
            out.insert(full.clone(), Rc::clone(kept));
        }
        out
    }

    /// The same by method of `class`: none where a base is not of the
    /// analyzed code or the class answers for all attributes itself.
    fn kept(&self, class: &str, set: &BTreeMap<String, Change>) -> Kept {
        let chain = self.chain(class);
        let known = chain.iter().all(|c| {
            self.program.classes.get(c).is_some_and(|k| {
                let decorators = self.program.decorated.get(c).into_iter().flatten();
                let plain = |d: &Decoration| {
                    let last = d.0.as_ref().and_then(|p| p.last());
                    last.is_some_and(|l| PLAIN_CLASS_DECORATORS.contains(&l.as_str()))
                };
                k.metaclass.is_none()
                    && decorators.into_iter().all(plain)
                    && k.bases.iter().all(|b| {
                        b == "object"
                            || matches!(self.item(&[k.module.clone(), b.clone()]),
                                Some(Item::Class(_, rest)) if rest.is_empty())
                    })
            })
        });
        if !known || ANSWERS_ALL.iter().any(|m| self.method(class, m).is_some()) {
            return Kept::new();
        }
        let names: BTreeSet<&str> = chain
            .iter()
            .flat_map(|c| {
                let prefix = format!("{c}.");
                let of = self.program.functions.keys();
                of.filter_map(move |f| f.strip_prefix(prefix.as_str()))
            })
            .filter(|name| !name.contains('.'))
            .collect();
        let uses: BTreeMap<&str, Option<Use<'_>>> = names
            .into_iter()
            .map(|name| {
                let other = chain
                    .iter()
                    .any(|c| set.contains_key(&format!("{c}.{name}")));
                let uses = (!other).then(|| self.uses(class, name)).flatten();
                (name, uses)
            })
            .collect();
        uses.keys()
            .map(|name| ((*name).to_owned(), all_changed(&uses, name)))
            .collect()
    }

    /// What the method `name` of `class` does itself.
    fn uses(&self, class: &str, name: &str) -> Option<Use<'_>> {
        let code = &self.program.codes[self.method(class, name)?];
        let def = code.def?;
        let plain = def.decorator_list.iter().all(|d| {
            let e = match &d.expression {
                Expr::Call(c) => c.func.as_ref(),
                e => e,
            };
            let last = match e {
                Expr::Name(n) => n.id.as_str(),
                Expr::Attribute(a) => a.attr.as_str(),
                _ => "",
            };
            PLAIN_DECORATORS.contains(&last)
        });
        if !plain {
            return None;
        }
        let mut found = Use {
            this: code.this.as_deref().unwrap_or(""),
            changed: BTreeSet::new(),
            read: BTreeSet::new(),
            called: BTreeSet::new(),
            given: false,
        };
        // A class method gets the class, whose attributes are not the
        // object's.
        if !code.on_class {
            def.body.iter().for_each(|s| found.visit_stmt(s));
        }
        Some(found)
    }
}

/// What the method `name` changes, with the methods it calls.
fn all_changed(uses: &BTreeMap<&str, Option<Use<'_>>>, name: &str) -> Option<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::from([name]);
    let mut todo = vec![name];
    while let Some(m) = todo.pop() {
        let of = uses.get(m)?.as_ref()?;
        if of.given {
            return None;
        }
        // A property that is set runs its setter.
        if of.changed.iter().any(|a| uses.contains_key(a.as_str())) {
            return None;
        }
        // What an attribute holds may know the object.
        if of.called.iter().any(|a| !uses.contains_key(a)) {
            return None;
        }
        out.extend(of.changed.iter().cloned());
        for attr in of.read.iter().chain(&of.called) {
            if let Some((next, _)) = uses.get_key_value(attr)
                && seen.insert(next)
            {
                todo.push(next);
            }
        }
    }
    // Its methods are not values it holds.
    out.retain(|attr| !uses.contains_key(attr.trim_start_matches(IN_PLACE)));
    Some(out)
}
