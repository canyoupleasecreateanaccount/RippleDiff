//! The functions a class handles its attributes by: `__setattr__` and
//! `__getattribute__`.
//!
//! Most of them check the name and then do what Python would do without
//! them: `super().__setattr__(name, value)` keeps the value the attribute is
//! set to under its own name. The write is followed where the attribute is
//! set (`self.rate = v`), where the name is known; in the hook, which sees
//! the values of all attributes, it would lead to the reads of all.

use crate::fast::HashSet;

use ruff_python_ast::visitor::{Visitor, walk_except_handler, walk_expr, walk_stmt};
use ruff_python_ast::{CmpOp, ExceptHandler, Expr, ExprContext, Stmt, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange};

use super::flow;

/// What a `__setattr__(self, name, value)` does with the value.
#[derive(Debug, Default)]
pub(super) struct Setter {
    /// The calls and targets that keep it on the object under the name.
    pub own: HashSet<TextRange>,
    /// Those of them that are items of the object (`self[name] = value`):
    /// a class may have a method for them.
    pub items: HashSet<TextRange>,
    /// Where it looks at the value only to decide whether to keep it or to
    /// raise an exception: a reader of the attribute sees that, too.
    pub looks: HashSet<TextRange>,
    /// It does something else with it than keep it and look at it.
    pub more: bool,
}

/// The names of the first parameters of a function that takes just them and
/// never binds them again.
fn parameters<const N: usize>(def: &StmtFunctionDef) -> Option<[&str; N]> {
    let ps = &def.parameters;
    if ps.vararg.is_some() || ps.kwarg.is_some() || !ps.kwonlyargs.is_empty() {
        return None;
    }
    let mut names = ps.posonlyargs.iter().chain(&ps.args);
    let mut out = [""; N];
    for n in &mut out {
        *n = names.next()?.parameter.name.id.as_str();
    }
    if names.next().is_some() {
        return None;
    }
    let mut bound = Bound {
        names: &out,
        found: false,
    };
    bound.visit_body(&def.body);
    (!bound.found).then_some(out)
}

/// Whether code binds one of the names.
struct Bound<'n> {
    names: &'n [&'n str],
    found: bool,
}

impl<'a> Visitor<'a> for Bound<'_> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        // A function in a hook and what `match` binds are not worth a look.
        self.found |= matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_) | Stmt::Match(_));
        walk_stmt(self, s);
    }

    fn visit_except_handler(&mut self, h: &'a ExceptHandler) {
        let ExceptHandler::ExceptHandler(e) = h;
        let name = e.name.as_ref().map(|n| n.id.as_str());
        self.found |= name.is_some_and(|n| self.names.contains(&n));
        walk_except_handler(self, h);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Name(n) = e {
            self.found |= n.ctx != ExprContext::Load && self.names.contains(&n.id.as_str());
        }
        self.found |= e.is_lambda_expr();
        walk_expr(self, e);
    }
}

fn is_name(e: &Expr, name: &str) -> bool {
    matches!(e, Expr::Name(n) if n.id.as_str() == name)
}

/// The object of a method called through a class: `super().f(…)`,
/// `Base.f(self, …)`. The arguments after it.
fn of_base<'e>(c: &'e ruff_python_ast::ExprCall, method: &str, this: &str) -> Option<&'e [Expr]> {
    let Expr::Attribute(f) = c.func.as_ref() else {
        return None;
    };
    let args = &*c.arguments.args;
    if f.attr.as_str() != method
        || !c.arguments.keywords.is_empty()
        || args.iter().any(Expr::is_starred_expr)
    {
        return None;
    }
    match args {
        _ if flow::is_super(&f.value) => Some(args),
        [first, rest @ ..] if is_name(first, this) && !is_name(&f.value, this) => Some(rest),
        _ => None,
    }
}

impl Setter {
    /// It keeps the value as the attribute it is set to, and does nothing
    /// else with it.
    pub(super) fn is_plain(&self) -> bool {
        !self.own.is_empty() && self.items.is_empty() && !self.more
    }

    /// None: not a `__setattr__`, or one that is not looked at.
    pub(super) fn of(def: &StmtFunctionDef) -> Option<Self> {
        if def.name.id.as_str() != "__setattr__" {
            return None;
        }
        let [this, name, value] = parameters::<3>(def)?;
        let mut uses = SetterUses {
            this,
            name,
            value,
            found: Self::default(),
        };
        uses.visit_body(&def.body);
        uses.looks(&def.body, true);
        // Now but for those.
        uses.found.more = false;
        uses.visit_body(&def.body);
        Some(uses.found)
    }
}

struct SetterUses<'n> {
    this: &'n str,
    name: &'n str,
    value: &'n str,
    found: Setter,
}

impl SetterUses<'_> {
    /// Notes the tests in some statements that decide about nothing but
    /// whether the value is kept. `rest`: that holds for what comes after
    /// these statements. Gives whether it does for all of them.
    fn looks(&mut self, body: &[Stmt], rest: bool) -> bool {
        let mut only = rest;
        for s in body.iter().rev() {
            only = match s {
                Stmt::If(i) => {
                    let or_else = i.elif_else_clauses.last();
                    let mut branches = self.looks(&i.body, only);
                    branches &= only || or_else.is_some_and(|c| c.test.is_none());
                    for c in &i.elif_else_clauses {
                        branches &= self.looks(&c.body, only);
                    }
                    if branches {
                        let tests = i.elif_else_clauses.iter().filter_map(|c| c.test.as_ref());
                        for t in tests.chain([&*i.test]) {
                            self.look(t);
                        }
                    }
                    branches
                }
                Stmt::Expr(e) => {
                    only && self.keeps(&e.value) || e.value.is_string_literal_expr() && only
                }
                Stmt::Assign(a) => only && a.targets.iter().all(|t| self.keeps(t)),
                Stmt::Return(r) => r.value.as_deref().is_none_or(|v| self.keeps(v)),
                Stmt::Raise(_) => true,
                Stmt::Pass(_) => only,
                _ => false,
            };
        }
        only
    }

    fn keeps(&self, e: &Expr) -> bool {
        self.found.own.contains(&e.range())
    }

    /// The value in a test, but for what it is given to.
    fn look(&mut self, test: &Expr) {
        let names = looked_at(test)
            .into_iter()
            .filter(|e| is_name(e, self.value));
        self.found.looks.extend(names.map(Ranged::range));
    }
}

/// What a test compares or asks for its class.
pub(super) fn looked_at(test: &Expr) -> Vec<&Expr> {
    fn of(e: &[Expr]) -> Vec<&Expr> {
        e.iter().flat_map(looked_at).collect()
    }
    match test {
        Expr::BoolOp(b) => of(&b.values),
        Expr::UnaryOp(u) => looked_at(&u.operand),
        Expr::Compare(c) => of(&c.operands),
        Expr::Call(c)
            if matches!(c.func.as_ref(), Expr::Name(f)
                if matches!(f.id.as_str(), "isinstance" | "type" | "callable" | "len")) =>
        {
            of(&c.arguments.args)
        }
        e => vec![e],
    }
}

impl<'a> Visitor<'a> for SetterUses<'_> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Assign(a) if is_name(&a.value, self.value) => {
                for t in &a.targets {
                    let Expr::Subscript(at) = t else {
                        self.found.more = true;
                        continue;
                    };
                    let named = is_name(&at.slice, self.name);
                    let attributes = flow::attributes_of(&at.value);
                    if named && attributes.is_some_and(|o| is_name(o, self.this)) {
                        self.found.own.insert(t.range());
                    } else if named && is_name(&at.value, self.this) {
                        self.found.own.insert(t.range());
                        self.found.items.insert(t.range());
                    } else {
                        self.found.more = true;
                    }
                }
            }
            // `raise TypeError(value)`
            Stmt::Raise(_) => {}
            s => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) => {
                self.found.more |=
                    n.id.as_str() == self.value && !self.found.looks.contains(&n.range());
            }
            Expr::Call(c) => {
                if let Some([name, value]) = of_base(c, "__setattr__", self.this)
                    && is_name(name, self.name)
                    && is_name(value, self.value)
                {
                    self.found.own.insert(c.range());
                    return;
                }
                // `isinstance(value, str)`
                if let (Expr::Name(f), [first, rest @ ..]) = (c.func.as_ref(), &*c.arguments.args)
                    && matches!(f.id.as_str(), "isinstance" | "type" | "callable")
                    && is_name(first, self.value)
                {
                    rest.iter().for_each(|e| self.visit_expr(e));
                    return;
                }
                walk_expr(self, e);
            }
            // `value is None`
            Expr::Compare(c) if c.ops.iter().all(|o| matches!(o, CmpOp::Is | CmpOp::IsNot)) => {
                for e in c.operands.iter().filter(|e| !is_name(e, self.value)) {
                    self.visit_expr(e);
                }
            }
            e => walk_expr(self, e),
        }
    }
}

/// The calls of a `__getattribute__(self, name)` that give what the object
/// has by the name (`super().__getattribute__(name)`), when it only gives
/// that on: what it does with the value is what the read would do without
/// it.
pub(super) fn own_reads(def: &StmtFunctionDef) -> Option<HashSet<TextRange>> {
    if def.name.id.as_str() != "__getattribute__" {
        return None;
    }
    let [this, name] = parameters::<2>(def)?;
    let mut uses = GetterUses {
        this,
        name,
        found: HashSet::default(),
        plain: true,
    };
    uses.visit_body(&def.body);
    (uses.plain && !uses.found.is_empty()).then_some(uses.found)
}

struct GetterUses<'n> {
    this: &'n str,
    name: &'n str,
    found: HashSet<TextRange>,
    /// Every such call is directly in a `return`.
    plain: bool,
}

impl GetterUses<'_> {
    fn reads(&self, e: &Expr) -> bool {
        matches!(e, Expr::Call(c)
            if matches!(of_base(c, "__getattribute__", self.this),
                Some([n]) if is_name(n, self.name)))
    }
}

impl<'a> Visitor<'a> for GetterUses<'_> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        if let Stmt::Return(r) = s
            && let Some(e) = r.value.as_deref()
            && self.reads(e)
        {
            self.found.insert(e.range());
            return;
        }
        walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        self.plain &= !self.reads(e);
        walk_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(code: &str) -> StmtFunctionDef {
        let parsed = ruff_python_parser::parse_module(code).unwrap();
        match parsed.into_syntax().body.into_iter().next() {
            Some(Stmt::FunctionDef(f)) => f,
            _ => panic!("not a function"),
        }
    }

    fn setter(body: &str) -> Option<(usize, bool)> {
        let f = def(&format!("def __setattr__(self, name, value):\n{body}"));
        Setter::of(&f).map(|s| (s.own.len(), s.more))
    }

    #[test]
    fn a_setter_that_checks_the_name_keeps_the_value() {
        let checked = "    if name == 'a':\n        raise TypeError(value)\n    super().__setattr__(name, value)\n";
        assert_eq!(setter(checked), Some((1, false)));
        for way in [
            "object.__setattr__(self, name, value)",
            "super(Box, self).__setattr__(name, value)",
            "self.__dict__[name] = value",
            "vars(self)[name] = value",
            "self[name] = value",
        ] {
            assert_eq!(setter(&format!("    {way}\n")), Some((1, false)), "{way}");
        }
    }

    #[test]
    fn what_else_a_setter_does_with_the_value_is_seen() {
        for way in [
            "super().__setattr__(name, [value])",
            "super().__setattr__(name + '_', value)",
            "setattr(self.inner, name, value)",
            "self.data[name] = value",
            "log.append(value)",
        ] {
            assert_eq!(setter(&format!("    {way}\n")), Some((0, true)), "{way}");
        }
        assert_eq!(
            setter("    name = 'x'\n    super().__setattr__(name, value)\n"),
            None
        );
    }

    #[test]
    fn tests_that_only_decide_whether_to_keep_the_value() {
        let looks = |body: &str| {
            let f = def(&format!("def __setattr__(self, name, value):\n{body}"));
            Setter::of(&f).map(|s| (s.looks.len(), s.more))
        };
        let keep = "object.__setattr__(self, name, value)\n";
        let raises = format!("    if value > 5:\n        raise ValueError(name)\n    {keep}");
        assert_eq!(looks(&raises), Some((1, false)));
        let skips = format!("    if len(value) == 0:\n        return\n    {keep}");
        assert_eq!(looks(&skips), Some((1, false)));
        let one =
            format!("    if value > 5:\n        {keep}    else:\n        {keep}    log(name)\n");
        assert_eq!(looks(&one), Some((0, true)));
        let logs = format!("    if value > 5:\n        log(name)\n    {keep}");
        assert_eq!(looks(&logs), Some((0, true)));
        let asks = format!("    if check(value):\n        {keep}");
        assert_eq!(looks(&asks), Some((0, true)));
    }

    #[test]
    fn a_reader_that_gives_the_value_as_it_is() {
        let reads = |body: &str| {
            let f = def(&format!("def __getattribute__(self, name):\n{body}"));
            own_reads(&f).map(|r| r.len())
        };
        let plain = "    log(name)\n    return super().__getattribute__(name)\n";
        assert_eq!(reads(plain), Some(1));
        let changed = "    v = object.__getattribute__(self, name)\n    return fix(v)\n";
        assert_eq!(reads(changed), None);
    }
}
