//! Decorators of the analyzed code that give back what they get:
//!
//! ```python
//! def register(name):
//!     def keep(cls):
//!         TOOLS[name] = cls
//!         return cls
//!     return keep
//!
//! @register("a")
//! class A: ...
//! @register("b")
//! class B(A): ...
//! ```
//!
//! The call graph has one `cls` for all calls of `keep`, so each decorated
//! name would be every decorated class: a call of `A` would reach `B`, and
//! with hundreds of them, that are bases of each other, the search for the
//! order of the bases does not end. The files it reads say it in another
//! way (see [`apart`]): the decorator is an expression of its own, and the
//! call with the class is written at the end of the file. What it gets
//! stays the same, what the name stands for is the class.

use std::collections::BTreeMap;

use pycg_analysis::results::{AnalysisPart, Construct};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Decorator, Expr, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::{ParsedModule, parse_site};
use crate::fast::HashMap;

/// What the calls of the functions of one name give, for `@name` and for
/// `@name(...)`: whether it is what they decorate.
#[derive(Clone, Copy)]
struct Gives {
    plain: bool,
    called: bool,
}

/// What one function returns and binds, not those in it.
#[derive(Default)]
struct Body<'a> {
    returned: Vec<Option<&'a Expr>>,
    /// Names set by plain assignments.
    set: HashMap<&'a str, Vec<&'a Expr>>,
    /// Names bound in any other way.
    bound: Vec<&'a str>,
    inner: Vec<&'a StmtFunctionDef>,
    yields: bool,
}

impl<'a> Visitor<'a> for Body<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Return(r) => self.returned.push(r.value.as_deref()),
            Stmt::FunctionDef(f) => return self.inner.push(f),
            Stmt::ClassDef(c) => return self.bound.push(c.name.as_str()),
            Stmt::Assign(a) => {
                if let [Expr::Name(n)] = &*a.targets {
                    self.set.entry(n.id.as_str()).or_default().push(&a.value);
                    return self.visit_expr(&a.value);
                }
            }
            _ => {}
        }
        walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if !n.ctx.is_load() => self.bound.push(n.id.as_str()),
            Expr::Yield(_) | Expr::YieldFrom(_) => self.yields = true,
            Expr::Lambda(_) => return,
            _ => {}
        }
        walk_expr(self, e);
    }
}

/// Whether every way out of the body that ends without an error is a
/// `return`.
fn ends_with_return(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return(_) | Stmt::Raise(_)) => true,
        Some(Stmt::If(i)) => {
            i.elif_else_clauses.last().is_some_and(|c| c.test.is_none())
                && ends_with_return(&i.body)
                && i.elif_else_clauses
                    .iter()
                    .all(|c| ends_with_return(&c.body))
        }
        Some(Stmt::With(w)) => ends_with_return(&w.body),
        _ => false,
    }
}

/// Decorators from outside that give back the class they get.
const SAME_CLASS: [&str; 4] = ["dataclass", "total_ordering", "runtime_checkable", "final"];

impl<'a> Body<'a> {
    fn of(f: &'a StmtFunctionDef) -> Option<Self> {
        let mut found = Body::default();
        found.visit_body(&f.body);
        (!f.is_async && !found.yields && ends_with_return(&f.body)).then_some(found)
    }

    /// Whether `e` is what the parameter `given` got: its name, another one
    /// for it, or what `dataclass` gives for it (`cls = dataclass(cls)`).
    fn is_given(&self, e: &Expr, given: &str, depth: usize) -> bool {
        const MAX_NAMES: usize = 6;
        if depth > MAX_NAMES {
            return false;
        }
        match e {
            Expr::Name(n) => {
                let name = n.id.as_str();
                let set = self.set.get(name).map_or(&[][..], Vec::as_slice);
                let other = self.bound.contains(&name)
                    || self.inner.iter().any(|f| f.name.as_str() == name);
                // The parameter's own name is taken for it on the way.
                let from = |v: &&Expr| match name == given {
                    true => self.passed(v).is_some_and(|x| names(x, given)),
                    false => self.is_given(v, given, depth + 1),
                };
                !other && (name == given || !set.is_empty()) && set.iter().all(from)
            }
            _ => (self.passed(e)).is_some_and(|x| self.is_given(x, given, depth + 1)),
        }
    }

    /// `x` of `dataclass(x)` and `dataclass(frozen=True)(x)`.
    fn passed<'e>(&self, e: &'e Expr) -> Option<&'e Expr> {
        let Expr::Call(c) = e else { return None };
        let maker = match &*c.func {
            Expr::Call(inner) => &*inner.func,
            f => f,
        };
        let name = match maker {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return None,
        };
        let first = c.arguments.args.first();
        first.filter(|_| SAME_CLASS.contains(&name))
    }

    /// Whether `e` is a function in this one that gives back what it gets.
    fn is_keeper(&self, e: &Expr) -> bool {
        let Expr::Name(n) = e else { return false };
        let name = n.id.as_str();
        let mut same = self.inner.iter().filter(|f| f.name.as_str() == name);
        let one = same.next().filter(|_| same.next().is_none());
        !self.set.contains_key(name)
            && !self.bound.contains(&name)
            && one.is_some_and(|f| f.decorator_list.is_empty() && gives(f, false).plain)
    }
}

fn names(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Name(n) if n.id.as_str() == name)
}

/// What `f(x)` and `f(...)(x)` are. A function may be used both ways
/// (`if cls is None: return keep`, then `return keep(cls)`).
fn gives(f: &StmtFunctionDef, bound: bool) -> Gives {
    let nothing = Gives {
        plain: false,
        called: false,
    };
    let Some(body) = Body::of(f) else {
        return nothing;
    };
    let p = &f.parameters;
    let first = p.posonlyargs.iter().chain(&p.args).nth(usize::from(bound));
    let given = first.map_or("", |p| p.parameter.name.as_str());
    let (mut plain, mut called) = (false, false);
    for value in &body.returned {
        let Some(e) = value else { return nothing };
        let kept = matches!(e, Expr::Call(c) if body.is_keeper(&c.func)
            && c.arguments.args.first().is_some_and(|x| body.is_given(x, given, 0)));
        if kept || !given.is_empty() && body.is_given(e, given, 0) {
            plain = true;
        } else if body.is_keeper(e) {
            called = true;
        } else {
            return nothing;
        }
    }
    Gives { plain, called }
}

/// The functions of the analyzed code by name.
#[derive(Default)]
struct Functions<'a> {
    by_name: HashMap<&'a str, Gives>,
    in_class: bool,
}

impl<'a> Visitor<'a> for Functions<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        let outer = self.in_class;
        match s {
            Stmt::FunctionDef(f) => {
                let by = |name: &str| {
                    f.decorator_list.iter().any(|d| match &d.expression {
                        Expr::Name(n) => n.id.as_str() == name,
                        Expr::Attribute(a) => a.attr.as_str() == name,
                        _ => false,
                    })
                };
                // The types of a function that follows say nothing.
                if !by("overload") {
                    let known = f.decorator_list.len()
                        == usize::from(by("classmethod")) + usize::from(by("staticmethod"));
                    let gives = match known {
                        true => gives(f, outer && !by("staticmethod")),
                        false => Gives {
                            plain: false,
                            called: false,
                        },
                    };
                    let all = self.by_name.entry(f.name.as_str()).or_insert(gives);
                    all.plain &= gives.plain;
                    all.called &= gives.called;
                }
                self.in_class = false;
            }
            Stmt::ClassDef(_) => self.in_class = true,
            _ => {}
        }
        walk_stmt(self, s);
        self.in_class = outer;
    }

    fn visit_expr(&mut self, _: &'a Expr) {}
}

impl Functions<'_> {
    /// Whether the decorator is one of the analyzed code that gives back
    /// what it gets, whichever function of that name it is.
    fn give_back(&self, d: &Decorator) -> bool {
        let (head, called) = match &d.expression {
            Expr::Call(c) => (&*c.func, true),
            e => (e, false),
        };
        let name = match head {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return false,
        };
        self.by_name
            .get(name)
            .is_some_and(|g| if called { g.called } else { g.plain })
            && !holds_code(&d.expression)
    }
}

/// Whether the expression has a scope of its own (a `lambda`), which has a
/// number in the call graph.
fn holds_code(e: &Expr) -> bool {
    struct Find(bool);
    impl<'a> Visitor<'a> for Find {
        fn visit_expr(&mut self, e: &'a Expr) {
            self.0 |= matches!(
                e,
                Expr::Lambda(_)
                    | Expr::ListComp(_)
                    | Expr::SetComp(_)
                    | Expr::DictComp(_)
                    | Expr::Generator(_)
                    | Expr::Named(_)
            );
            walk_expr(self, e);
        }
    }
    let mut find = Find(false);
    find.visit_expr(e);
    find.0
}

/// The decorated functions and classes of a module, not those in them.
fn decorated<'a>(body: &'a [Stmt], out: &mut Vec<(&'a str, &'a [Decorator])>) {
    for s in body {
        match s {
            Stmt::FunctionDef(f) if !f.decorator_list.is_empty() => {
                out.push((f.name.as_str(), &f.decorator_list));
            }
            Stmt::ClassDef(c) if !c.decorator_list.is_empty() => {
                out.push((c.name.as_str(), &c.decorator_list));
            }
            Stmt::If(i) => {
                decorated(&i.body, out);
                i.elif_else_clauses
                    .iter()
                    .for_each(|c| decorated(&c.body, out));
            }
            Stmt::Try(t) => {
                for part in [&t.body, &t.orelse, &t.finalbody] {
                    decorated(part, out);
                }
            }
            _ => {}
        }
    }
}

/// The calls written at the ends of files: by module, the line where they
/// start, and for each line the site of the decorator.
#[derive(Default)]
pub(super) struct Moved(HashMap<String, (u64, BTreeMap<u64, String>)>);

/// Writes such decorators apart from what they decorate, in the files the
/// call graph reads.
pub(super) fn apart(
    modules: &BTreeMap<String, ParsedModule>,
    read_as: &mut BTreeMap<String, String>,
) -> Moved {
    let mut functions = Functions::default();
    for m in modules.values() {
        if m.text.contains("return") {
            functions.visit_body(&m.ast.body);
        }
    }
    let mut moved = Moved::default();
    if !functions.by_name.values().any(|g| g.plain || g.called) {
        return moved;
    }
    for (name, m) in modules {
        if !m.text.contains('@') {
            continue;
        }
        let mut all = Vec::new();
        decorated(&m.ast.body, &mut all);
        all.retain(|(_, d)| d.iter().all(|d| functions.give_back(d)));
        if all.is_empty() {
            continue;
        }
        let text = read_as.get(name).unwrap_or(&m.text);
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let place = |r: TextRange| {
            let s = m.span(r);
            let col = |c: u64| c - 1;
            (
                (s.start_line, col(s.start_column)),
                (s.end_line, col(s.end_column)),
            )
        };
        let signs: Vec<(usize, usize)> = (all.iter())
            .flat_map(|(_, d)| d.iter())
            .map(|d| {
                let (line, col) = place(d.range()).0;
                (line as usize - 1, col as usize)
            })
            .collect();
        // The places of another rewriting (`property`) are not these.
        let at_sign = |&(line, col): &(usize, usize)| {
            lines.get(line).and_then(|l| l.as_bytes().get(col)) == Some(&b'@')
        };
        if !signs.iter().all(at_sign) {
            continue;
        }
        for (line, col) in signs {
            lines[line].replace_range(col..=col, "+");
        }
        let first = lines.len() as u64 + 1;
        let mut sites = BTreeMap::new();
        for (what, decorators) in &all {
            // The one next to the `def` gets it first.
            for d in decorators.iter().rev() {
                let (start, end) = place(d.expression.range());
                let line = lines.len() as u64 + 1;
                let site = format!("{name}:{}:{}#{}:{}", start.0, start.1, end.0, end.1);
                sites.insert(line, site);
                let call = format!("({})({what})", &m.text[d.expression.range()]);
                lines.extend(call.split('\n').map(str::to_owned));
            }
        }
        lines.push(String::new());
        read_as.insert(name.clone(), lines.join("\n"));
        moved.0.insert(name.clone(), (first, sites));
    }
    moved
}

impl Moved {
    /// The site a call of these files has in the code: its own, or that of
    /// the decorator; `None` for what is written a second time.
    fn site(&self, site: &str) -> Option<Option<&str>> {
        let (module, start, _) = parse_site(site)?;
        let (first, sites) = self.0.get(&module)?;
        if start.0 < *first {
            return None;
        }
        // The outer call starts with the line, in parentheses.
        let own = sites.get(&start.0).filter(|_| start.1 == 0);
        Some(own.map(String::as_str))
    }

    /// Puts the calls at the ends of the files where the decorators are.
    pub(super) fn put_back(&self, results: &mut AnalysisPart) {
        if self.0.is_empty() {
            return;
        }
        results.site_edges.retain_mut(|e| match self.site(&e.site) {
            None => true,
            Some(None) => false,
            Some(Some(at)) => {
                e.site = at.to_owned();
                e.construct = Construct::Decorator;
                true
            }
        });
        results.unresolved.retain_mut(|u| match self.site(&u.site) {
            None => true,
            Some(None) => false,
            Some(Some(at)) => {
                u.site = at.to_owned();
                true
            }
        });
    }
}
