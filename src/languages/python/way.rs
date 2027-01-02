//! The statements a call of a function comes to on its way to one of them.
//! Explore follows how far a run got, and which answers about values from
//! outside the analyzed code it used since: those turned it away.

use std::cell::RefCell;
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_body, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt, StmtFunctionDef};

use super::changed_code::address;
use crate::fast::{HashMap, HashSet};

/// The way to one statement (or `elif` or `case` clause) of a function.
#[derive(Debug, Default)]
pub struct Way {
    /// The place of each step, by the address of its statement or clause.
    steps: HashMap<usize, usize>,
    addresses: Vec<usize>,
    /// The other statements in blocks a run does not go on after (`if not
    /// row: return`): one that comes there has left the way.
    aside: HashSet<usize>,
}

impl Way {
    /// The way through `def` to what `is_target` tells by its address:
    /// what stands before it in its block, and before the statements
    /// around it. `None` for one in an `except` clause, which no answer
    /// leads to, and in a function defined in `def`.
    pub fn to(def: &StmtFunctionDef, is_target: &dyn Fn(usize) -> bool) -> Option<Way> {
        let mut addresses = Vec::new();
        if !find(&def.body, is_target, &mut addresses) {
            return None;
        }
        let steps: HashMap<usize, usize> = (addresses.iter().enumerate())
            .map(|(i, a)| (*a, i))
            .collect();
        struct Others<'w>(&'w HashMap<usize, usize>, HashSet<usize>);
        impl<'a> Visitor<'a> for Others<'_> {
            fn visit_body(&mut self, body: &'a [Stmt]) {
                let ends = |s| {
                    matches!(
                        s,
                        &Stmt::Return(_) | &Stmt::Raise(_) | &Stmt::Break(_) | &Stmt::Continue(_)
                    )
                };
                if body.iter().any(ends) {
                    let others = body.iter().map(address);
                    self.1.extend(others.filter(|a| !self.0.contains_key(a)));
                }
                walk_body(self, body);
            }
            fn visit_expr(&mut self, _: &'a Expr) {}
        }
        let mut others = Others(&steps, HashSet::default());
        others.visit_body(&def.body);
        let aside = others.1;
        Some(Way {
            steps,
            addresses,
            aside,
        })
    }

    /// The way through `def` to the first statement that calls its variable
    /// `name` (`return f(*args)` in what a decorator puts around `f`).
    pub fn to_call(def: &StmtFunctionDef, name: &str) -> Option<Way> {
        Way::to_call_by(
            def,
            &|f| matches!(f, Expr::Name(n) if n.id.as_str() == name),
        )
    }

    /// The way through `def` to the first statement that calls the function
    /// `name` (`name(x)`) or the method of that name (`self.name(x)`).
    pub fn to_call_of(def: &StmtFunctionDef, name: &str) -> Option<Way> {
        Way::to_call_by(def, &|f| match f {
            Expr::Name(n) => n.id.as_str() == name,
            Expr::Attribute(a) => a.attr.as_str() == name,
            _ => false,
        })
    }

    /// The way through `def` to the first statement with a call of what
    /// `is_it` tells.
    fn to_call_by(def: &StmtFunctionDef, is_it: &dyn Fn(&Expr) -> bool) -> Option<Way> {
        struct Calls<'c> {
            is_it: &'c dyn Fn(&Expr) -> bool,
            around: Vec<usize>,
            found: HashSet<usize>,
        }
        impl<'a> Visitor<'a> for Calls<'_> {
            fn visit_stmt(&mut self, stmt: &'a Stmt) {
                if matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
                    return;
                }
                self.around.push(address(stmt));
                walk_stmt(self, stmt);
                self.around.pop();
            }
            fn visit_expr(&mut self, expr: &'a Expr) {
                if let Expr::Call(c) = expr
                    && (self.is_it)(&c.func)
                {
                    self.found.extend(self.around.last());
                }
                walk_expr(self, expr);
            }
        }
        let mut calls = Calls {
            is_it,
            around: Vec::new(),
            found: HashSet::default(),
        };
        calls.visit_body(&def.body);
        Way::to(def, &|a| calls.found.contains(&a))
    }

    /// This way after the way `first`, which ends where this one begins.
    /// `None` when they share a step.
    pub fn after(&self, first: &Way) -> Option<Way> {
        if self.addresses.iter().any(|a| first.passes(*a)) {
            return None;
        }
        let addresses = [&first.addresses[..], &self.addresses[..]].concat();
        Some(Way {
            steps: (addresses.iter().enumerate())
                .map(|(i, a)| (*a, i))
                .collect(),
            addresses,
            aside: first.aside.union(&self.aside).copied().collect(),
        })
    }

    pub fn len(&self) -> usize {
        self.addresses.len()
    }

    pub fn is_empty(&self) -> bool {
        self.addresses.is_empty()
    }

    fn place<T>(&self, node: &T) -> Option<usize> {
        self.steps.get(&address(node)).copied()
    }

    /// The step after the first `n`, by its address.
    pub fn step(&self, n: usize) -> Option<usize> {
        self.addresses.get(n).copied()
    }

    pub fn passes(&self, step: usize) -> bool {
        self.steps.contains_key(&step)
    }
}

fn find(body: &[Stmt], is_target: &dyn Fn(usize) -> bool, out: &mut Vec<usize>) -> bool {
    for stmt in body {
        out.push(address(stmt));
        if is_target(address(stmt)) {
            return true;
        }
        let passed = out.len();
        let within = |body: &[Stmt], out: &mut Vec<usize>| {
            let before = out.len();
            find(body, is_target, out) || {
                out.truncate(before);
                false
            }
        };
        let found = match stmt {
            Stmt::If(s) => {
                within(&s.body, out)
                    || s.elif_else_clauses.iter().any(|c| {
                        if c.test.is_some() {
                            out.push(address(c));
                            if is_target(address(c)) {
                                return true;
                            }
                        }
                        within(&c.body, out)
                    })
            }
            Stmt::For(s) => within(&s.body, out) || within(&s.orelse, out),
            Stmt::While(s) => within(&s.body, out) || within(&s.orelse, out),
            Stmt::With(s) => within(&s.body, out),
            Stmt::Try(s) => {
                within(&s.body, out)
                    || {
                        out.extend(s.body.iter().map(address));
                        within(&s.orelse, out)
                    }
                    || {
                        out.truncate(passed);
                        within(&s.finalbody, out)
                    }
            }
            Stmt::Match(s) => s.cases.iter().any(|c| {
                out.push(address(c));
                is_target(address(c)) || within(&c.body, out)
            }),
            _ => false,
        };
        if found {
            return true;
        }
        out.truncate(passed);
    }
    false
}

/// How far a run got on its way.
#[derive(Debug, Default, Clone)]
pub struct Progress {
    /// The steps it came to.
    pub steps: usize,
    /// How many questions were answered before the last of them.
    pub answered: usize,
    /// The questions whose answers it used since, until it left the way,
    /// and the calls it took a given value for, in order.
    pub used: Vec<String>,
    left: bool,
    /// The step at which each question was first answered, and how many
    /// calls were open.
    pub asked: HashMap<String, (usize, usize)>,
}

impl Progress {
    /// Notes that the run came to `node`.
    pub fn came_to<T>(&mut self, way: &Way, node: &T, answered: usize) {
        match way.place(node) {
            Some(place) if place >= self.steps => {
                self.steps = place + 1;
                self.answered = answered;
                self.used.clear();
                self.left = false;
            }
            None if way.aside.contains(&address(node)) => self.left = true,
            _ => {}
        }
    }

    pub fn used(&mut self, name: &str, depth: usize) {
        if !self.asked.contains_key(name) {
            self.asked.insert(name.to_owned(), (self.steps, depth));
        }
        if self.left {
            return;
        }
        self.used.retain(|n| n != name);
        self.used.push(name.to_owned());
    }
}

thread_local! {
    static WAY: RefCell<Option<Rc<Way>>> = const { RefCell::new(None) };
}

/// The way the runs of this thread follow.
pub fn followed() -> Option<Rc<Way>> {
    WAY.with(|w| w.borrow().clone())
}

/// Has the runs of this thread follow a way as long as it lives.
pub struct Following;

impl Following {
    pub fn new(way: Rc<Way>) -> Following {
        WAY.with(|w| *w.borrow_mut() = Some(way));
        Following
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        WAY.with(|w| *w.borrow_mut() = None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruff_text_size::Ranged;

    /// The first lines of the steps to the statement that starts with
    /// `target`.
    fn way(source: &str, target: &str) -> Option<Vec<usize>> {
        lines(source, |def, places| {
            Way::to(def, &|a: usize| {
                let at = places.get(&a);
                at.is_some_and(|at| source[*at..].starts_with(target))
            })
        })
    }

    /// The first lines of the steps of the way `find` gives in the function
    /// `source` starts with.
    fn lines(
        source: &str,
        find: impl Fn(&StmtFunctionDef, &HashMap<usize, usize>) -> Option<Way>,
    ) -> Option<Vec<usize>> {
        let parsed = ruff_python_parser::parse_module(source).unwrap();
        let Stmt::FunctionDef(def) = &parsed.syntax().body[0] else {
            panic!("a function");
        };
        let line = |at: usize| source[..at].matches('\n').count() + 1;
        let mut places = HashMap::default();
        fn note(body: &[Stmt], places: &mut HashMap<usize, usize>) {
            for s in body {
                places.insert(address(s), s.start().to_usize());
                match s {
                    Stmt::If(s) => {
                        note(&s.body, places);
                        for c in &s.elif_else_clauses {
                            places.insert(address(c), c.start().to_usize());
                            note(&c.body, places);
                        }
                    }
                    Stmt::For(s) => {
                        note(&s.body, places);
                        note(&s.orelse, places);
                    }
                    Stmt::Try(s) => {
                        note(&s.body, places);
                        for ruff_python_ast::ExceptHandler::ExceptHandler(h) in &s.handlers {
                            note(&h.body, places);
                        }
                        note(&s.orelse, places);
                        note(&s.finalbody, places);
                    }
                    _ => {}
                }
            }
        }
        note(&def.body, &mut places);
        let way = find(def, &places)?;
        Some(way.addresses.iter().map(|a| line(places[a])).collect())
    }

    #[test]
    fn a_way_to_the_call_of_a_variable() {
        let source = "\
def inner(*args):
    user = find()
    if user is None:
        return None
    log(f)
    if args:
        return f(*args)
    return f()
";
        let to = |name: &'static str| move |def: &StmtFunctionDef, _: &_| Way::to_call(def, name);
        assert_eq!(lines(source, to("f")), Some(vec![2, 3, 5, 6, 7]));
        assert_eq!(lines(source, to("find")), Some(vec![2]));
        assert_eq!(lines(source, to("g")), None);
    }

    #[test]
    fn a_way_to_the_call_of_a_method() {
        let source = "\
def run(self, items):
    if not items:
        return None
    for item in items:
        self.log(item)
        self.store(item)
    return finish(items)
";
        let to = |name: &'static str| {
            move |def: &StmtFunctionDef, _: &HashMap<usize, usize>| Way::to_call_of(def, name)
        };
        assert_eq!(lines(source, to("store")), Some(vec![2, 4, 5, 6]));
        assert_eq!(lines(source, to("finish")), Some(vec![2, 4, 7]));
        assert_eq!(lines(source, to("items")), None);
    }

    #[test]
    fn a_way_after_another() {
        let source = "\
def f(a):
    if a:
        x = 1
    else:
        x = 2
    return x
";
        let ends = |def: &StmtFunctionDef, places: &HashMap<usize, usize>, text: &str| {
            Way::to(def, &|a| source[places[&a]..].starts_with(text)).unwrap()
        };
        let found = lines(source, |def, places| {
            // The same function twice: no way through both.
            let first = ends(def, places, "x = 1");
            assert!(ends(def, places, "return").after(&first).is_none());
            let own = Way::to(&def.clone(), &|_| true).unwrap();
            let both = first.after(&own).unwrap();
            assert_eq!(both.len(), first.len() + own.len());
            assert!(first.addresses.iter().all(|a| both.passes(*a)));
            Some(first)
        });
        assert_eq!(found, Some(vec![2, 3]));
    }

    #[test]
    fn a_way_has_what_stands_before_and_around() {
        let source = "\
def f(a, b):
    x = a.get()
    if x:
        y = 1
    elif b:
        y = 2
        for i in b:
            y += i
            target_1()
    try:
        load()
    except OSError:
        target_2()
    else:
        target_3()
    return y
";
        assert_eq!(way(source, "target_1"), Some(vec![2, 3, 5, 6, 7, 8, 9]));
        assert_eq!(way(source, "target_2"), None);
        assert_eq!(way(source, "target_3"), Some(vec![2, 3, 10, 11, 15]));
        assert_eq!(way(source, "return"), Some(vec![2, 3, 10, 16]));
    }
}
