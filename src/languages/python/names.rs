//! Which names a computed attribute name may be: `getattr(self, name)` in
//! `for name in ("rate", "limit")`.

use std::collections::BTreeSet;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{self as ast, Expr, ExprContext, Operator, Stmt};
use ruff_text_size::{Ranged, TextRange};

/// Most names told one by one.
const MAX_NAMES: usize = 64;
/// Names bound to names bound to names.
const MAX_DEPTH: usize = 6;

/// What is known of a computed name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Like {
    /// How it starts and ends.
    Ends(String, String),
    OneOf(BTreeSet<String>),
    /// The name of a class (`type(x).__name__`).
    Class,
}

impl Like {
    /// For the place of the attributes with such names, when they are not
    /// told one by one.
    pub(super) fn pattern(like: Option<&Self>) -> String {
        match like {
            Some(Like::Ends(start, end)) => format!("{start}*{end}"),
            Some(Like::Class) => "^*".to_owned(),
            Some(Like::OneOf(_)) | None => "*".to_owned(),
        }
    }

    /// Whether the name is one of the pattern.
    pub(super) fn in_pattern(pattern: &str, name: &str) -> bool {
        match pattern.split_once('*') {
            Some(("^", "")) => Like::Class.matches(name),
            Some((start, end)) => name.starts_with(start) && name.ends_with(end),
            None => pattern == name,
        }
    }

    pub(super) fn matches(&self, name: &str) -> bool {
        match self {
            Like::Ends(start, end) => {
                name.starts_with(start.as_str()) && name.ends_with(end.as_str())
            }
            Like::OneOf(names) => names.contains(name),
            Like::Class => name.trim_start_matches('_').starts_with(char::is_uppercase),
        }
    }
}

/// What is known of the name `e` gives, an expression of the module.
pub(super) fn like(module: &[Stmt], e: &Expr) -> Option<Like> {
    if let Expr::Attribute(a) = e
        && a.attr.as_str() == "__name__"
        && match a.value.as_ref() {
            Expr::Attribute(c) => c.attr.as_str() == "__class__",
            Expr::Call(c) => matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "type"),
            _ => false,
        }
    {
        return Some(Like::Class);
    }
    if matches!(
        e,
        Expr::Name(_) | Expr::If(_) | Expr::BinOp(_) | Expr::FString(_)
    ) && let Some(names) = Names::around(module, e).one(e, MAX_DEPTH)
    {
        return Some(Like::OneOf(names));
    }
    text_ends(e).map(|(start, end)| Like::Ends(start, end))
}

/// Whether a name holds a class: `for c in cls.__mro__`, `c = type(x)`.
pub(super) fn holds_class(module: &[Stmt], e: &Expr) -> bool {
    fn classes(e: &Expr) -> bool {
        match e {
            Expr::Attribute(a) => matches!(a.attr.as_str(), "__mro__" | "__bases__"),
            Expr::Subscript(s) => s.slice.is_slice_expr() && classes(&s.value),
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Name(f) => match &*c.arguments.args {
                    [of] => matches!(f.id.as_str(), "reversed" | "list" | "tuple") && classes(of),
                    _ => false,
                },
                Expr::Attribute(m) => {
                    matches!(m.attr.as_str(), "mro" | "getmro" | "__subclasses__")
                }
                _ => false,
            },
            _ => false,
        }
    }
    let class = |e: &Expr| match e {
        Expr::Attribute(a) => a.attr.as_str() == "__class__",
        Expr::Call(c) => {
            c.arguments.len() == 1
                && matches!(c.func.as_ref(), Expr::Name(f) if f.id.as_str() == "type")
        }
        _ => false,
    };
    let Expr::Name(n) = e else { return false };
    let bound = Names::around(module, e).bound(n.id.as_str());
    bound.is_some_and(|all| {
        let of_class = |b: &Bound| match b {
            Bound::Value(v) => class(v),
            Bound::Item(of, None) => classes(of),
            Bound::Item(..) => false,
        };
        !all.is_empty() && all.iter().all(of_class)
    })
}

/// How a computed name starts and ends (`"visit_" + kind`, `f"{kind}_id"`).
fn text_ends(e: &Expr) -> Option<(String, String)> {
    let of = |s: &str| (s.to_owned(), s.to_owned());
    match e {
        Expr::StringLiteral(s) => Some(of(s.value.to_str())),
        Expr::BinOp(b) if b.op == Operator::Add => {
            let ends = (text_ends(&b.left), text_ends(&b.right));
            let start = ends.0.map(|l| l.0).unwrap_or_default();
            let end = ends.1.map(|r| r.1).unwrap_or_default();
            (!start.is_empty() || !end.is_empty()).then_some((start, end))
        }
        Expr::FString(f) => {
            let parts: Vec<Option<&str>> = parts(f).map(|p| p.ok()).collect();
            let start = parts.first().copied().flatten().unwrap_or_default();
            let end = parts.last().copied().flatten().unwrap_or_default();
            (!start.is_empty() || !end.is_empty()).then(|| (start.to_owned(), end.to_owned()))
        }
        _ => None,
    }
}

/// The texts of an f-string, and the expressions in it.
fn parts(f: &ast::ExprFString) -> impl Iterator<Item = Result<&str, &ast::InterpolatedElement>> {
    f.value.iter().flat_map(|p| match p {
        ast::FStringPartRef::Literal(l) => vec![Ok(&*l.value)],
        ast::FStringPartRef::FString(f) => f
            .elements
            .iter()
            .map(|e| match e {
                ast::InterpolatedStringElement::Literal(l) => Ok(&*l.value),
                ast::InterpolatedStringElement::Interpolation(i) => Err(i),
            })
            .collect(),
    })
}

/// What a name is bound to.
#[derive(Clone, Copy)]
enum Bound<'a> {
    Value(&'a Expr),
    /// An item of it, or what each item has at the place.
    Item(&'a Expr, Option<usize>),
}

struct Names<'a> {
    module: &'a [Stmt],
    /// The functions around the expression, the nearest last.
    around: Vec<&'a ast::StmtFunctionDef>,
}

impl<'a> Names<'a> {
    fn around(module: &'a [Stmt], e: &Expr) -> Self {
        struct Around<'a> {
            at: TextRange,
            found: Vec<&'a ast::StmtFunctionDef>,
        }
        impl<'a> Visitor<'a> for Around<'a> {
            fn visit_stmt(&mut self, s: &'a Stmt) {
                if s.range().contains_range(self.at) {
                    if let Stmt::FunctionDef(f) = s {
                        self.found.push(f);
                    }
                    walk_stmt(self, s);
                }
            }
            fn visit_expr(&mut self, _: &'a Expr) {}
        }
        let mut found = Around {
            at: e.range(),
            found: Vec::new(),
        };
        found.visit_body(module);
        Self {
            module,
            around: found.found,
        }
    }

    /// The texts `e` may be, if all are known.
    fn one(&self, e: &Expr, deep: usize) -> Option<BTreeSet<String>> {
        let deep = deep.checked_sub(1)?;
        let mut out = BTreeSet::new();
        match e {
            Expr::StringLiteral(s) => {
                out.insert(s.value.to_str().to_owned());
            }
            Expr::NoneLiteral(_) => {}
            Expr::If(i) => {
                out = self.one(&i.body, deep)?;
                out.extend(self.one(&i.orelse, deep)?);
            }
            Expr::BoolOp(b) => {
                for v in &b.values {
                    out.extend(self.one(v, deep)?);
                }
            }
            Expr::BinOp(b) if b.op == Operator::Add => {
                out = joined(&self.one(&b.left, deep)?, &self.one(&b.right, deep)?)?;
            }
            Expr::FString(f) => {
                out.insert(String::new());
                for p in parts(f) {
                    let next = match p {
                        Ok(text) => BTreeSet::from([text.to_owned()]),
                        Err(i) if i.format_spec.is_none() && i.conversion.is_none() => {
                            self.one(&i.expression, deep)?
                        }
                        Err(_) => return None,
                    };
                    out = joined(&out, &next)?;
                }
            }
            Expr::Name(n) => {
                for b in self.bound(n.id.as_str())? {
                    out.extend(match b {
                        Bound::Value(v) => self.one(v, deep)?,
                        Bound::Item(v, None) => self.items(v, deep)?,
                        Bound::Item(v, Some(i)) => self.nth(v, i, deep)?,
                    });
                }
            }
            _ => return None,
        }
        (out.len() <= MAX_NAMES).then_some(out)
    }

    /// The texts that are the items of `e`.
    fn items(&self, e: &Expr, deep: usize) -> Option<BTreeSet<String>> {
        let deep = deep.checked_sub(1)?;
        let mut out = BTreeSet::new();
        match e {
            Expr::List(ast::ExprList { elts, .. })
            | Expr::Tuple(ast::ExprTuple { elts, .. })
            | Expr::Set(ast::ExprSet { elts, .. }) => {
                for e in elts {
                    out.extend(match e {
                        Expr::Starred(s) => self.items(&s.value, deep)?,
                        e => self.one(e, deep + 1)?,
                    });
                }
            }
            Expr::Dict(d) => {
                for i in &d.items {
                    out.extend(match &i.key {
                        Some(k) => self.one(k, deep + 1)?,
                        None => self.items(&i.value, deep)?,
                    });
                }
            }
            Expr::BinOp(b) if matches!(b.op, Operator::Add | Operator::BitOr) => {
                out = self.items(&b.left, deep)?;
                out.extend(self.items(&b.right, deep)?);
            }
            Expr::Name(n) => {
                for b in self.bound(n.id.as_str())? {
                    match b {
                        Bound::Value(v) => out.extend(self.items(v, deep)?),
                        Bound::Item(..) => return None,
                    }
                }
            }
            Expr::Call(c) => match (c.func.as_ref(), &*c.arguments.args) {
                (Expr::Name(f), [of, ..])
                    if matches!(
                        f.id.as_str(),
                        "sorted" | "list" | "tuple" | "set" | "frozenset" | "reversed"
                    ) =>
                {
                    out = self.items(of, deep)?;
                }
                (Expr::Attribute(m), []) if m.attr.as_str() == "keys" => {
                    out = self.items(&m.value, deep)?;
                }
                (Expr::Attribute(m), []) if m.attr.as_str() == "split" => {
                    let Expr::StringLiteral(s) = m.value.as_ref() else {
                        return None;
                    };
                    let words = s.value.to_str().split_whitespace();
                    out.extend(words.map(str::to_owned));
                }
                _ => return None,
            },
            _ => return None,
        }
        (out.len() <= MAX_NAMES).then_some(out)
    }

    /// The texts at a place of the items of `e`.
    fn nth(&self, e: &Expr, i: usize, deep: usize) -> Option<BTreeSet<String>> {
        let deep = deep.checked_sub(1)?;
        match e {
            Expr::List(ast::ExprList { elts, .. })
            | Expr::Tuple(ast::ExprTuple { elts, .. })
            | Expr::Set(ast::ExprSet { elts, .. }) => {
                let mut out = BTreeSet::new();
                for e in elts {
                    let Expr::Tuple(t) = e else { return None };
                    if t.elts.iter().any(Expr::is_starred_expr) {
                        return None;
                    }
                    out.extend(self.one(t.elts.get(i)?, deep)?);
                }
                (out.len() <= MAX_NAMES).then_some(out)
            }
            Expr::Name(n) => {
                let mut out = BTreeSet::new();
                for b in self.bound(n.id.as_str())? {
                    let Bound::Value(v) = b else { return None };
                    out.extend(self.nth(v, i, deep)?);
                }
                Some(out)
            }
            Expr::Call(c) => match (c.func.as_ref(), &*c.arguments.args) {
                (Expr::Name(f), [of, ..]) if f.id.as_str() == "enumerate" && i == 1 => {
                    self.items(of, deep)
                }
                (Expr::Name(f), args) if f.id.as_str() == "zip" => self.items(args.get(i)?, deep),
                (Expr::Attribute(m), []) if m.attr.as_str() == "items" && i == 0 => {
                    self.items(&m.value, deep)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Everything the name is bound to, if all is seen.
    fn bound(&self, name: &str) -> Option<Vec<Bound<'a>>> {
        for f in self.around.iter().rev() {
            let ps = &f.parameters;
            if ps.iter().any(|p| p.name().as_str() == name) {
                return None;
            }
            let found = Bindings::of(&f.body, name);
            if found.open {
                return None;
            }
            if !found.values.is_empty() || found.stores > 0 {
                return found.all();
            }
        }
        let found = Bindings::of(self.module, name);
        (!found.values.is_empty()).then(|| found.all()).flatten()
    }
}

fn joined(left: &BTreeSet<String>, right: &BTreeSet<String>) -> Option<BTreeSet<String>> {
    (left.len() * right.len() <= MAX_NAMES).then(|| {
        let all = left.iter().flat_map(|l| right.iter().map(move |r| (l, r)));
        all.map(|(l, r)| format!("{l}{r}")).collect()
    })
}

/// The bindings of a name in the statements of a function or a module.
struct Bindings<'a, 'n> {
    name: &'n str,
    values: Vec<Bound<'a>>,
    /// How often the name is bound, and how many of these are in `values`.
    stores: usize,
    seen: usize,
    /// Bound in another way, or what it holds may change.
    open: bool,
    /// Functions in the statements.
    inside: usize,
}

impl<'a, 'n> Bindings<'a, 'n> {
    fn of(body: &'a [Stmt], name: &'n str) -> Self {
        let mut found = Self {
            name,
            values: Vec::new(),
            stores: 0,
            seen: 0,
            open: false,
            inside: 0,
        };
        found.visit_body(body);
        found
    }

    fn all(self) -> Option<Vec<Bound<'a>>> {
        (!self.open && self.stores == self.seen).then_some(self.values)
    }

    fn is(&self, e: &Expr) -> bool {
        matches!(e, Expr::Name(n) if n.id.as_str() == self.name)
    }

    fn add(&mut self, b: Bound<'a>) {
        if self.inside == 0 {
            self.seen += 1;
            self.values.push(b);
        }
    }

    fn over(&mut self, target: &'a Expr, iter: &'a Expr) {
        if self.is(target) {
            self.add(Bound::Item(iter, None));
        } else if let Expr::Tuple(t) = target
            && !t.elts.iter().any(Expr::is_starred_expr)
            && let Some(i) = t.elts.iter().position(|e| self.is(e))
        {
            self.add(Bound::Item(iter, Some(i)));
        }
    }
}

impl<'a> Visitor<'a> for Bindings<'a, '_> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Global(ast::StmtGlobal { names, .. })
            | Stmt::Nonlocal(ast::StmtNonlocal { names, .. }) => {
                self.open |= names.iter().any(|n| n.as_str() == self.name);
            }
            Stmt::FunctionDef(f) => {
                self.open |= self.inside == 0 && f.name.as_str() == self.name;
                self.inside += 1;
                self.visit_body(&f.body);
                self.inside -= 1;
                return;
            }
            Stmt::ClassDef(c) => {
                self.open |= self.inside == 0 && c.name.as_str() == self.name;
                self.inside += 1;
                self.visit_body(&c.body);
                self.inside -= 1;
                return;
            }
            Stmt::Import(ast::StmtImport { names, .. })
            | Stmt::ImportFrom(ast::StmtImportFrom { names, .. }) => {
                let own =
                    |a: &ast::Alias| a.asname.as_ref().unwrap_or(&a.name).as_str() == self.name;
                self.open |= self.inside == 0 && names.iter().any(own);
            }
            Stmt::Assign(a) => {
                for t in &a.targets {
                    if self.is(t) {
                        self.add(Bound::Value(&a.value));
                    }
                }
            }
            Stmt::AnnAssign(a) if self.is(&a.target) => match &a.value {
                Some(v) => self.add(Bound::Value(v)),
                None => self.seen += usize::from(self.inside == 0),
            },
            Stmt::For(f) => self.over(&f.target, &f.iter),
            _ => {}
        }
        walk_stmt(self, s);
    }

    fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(e) = h;
        let own = e.name.as_ref().is_some_and(|n| n.as_str() == self.name);
        self.open |= self.inside == 0 && own;
        ast::visitor::walk_except_handler(self, h);
    }

    fn visit_pattern(&mut self, p: &'a ast::Pattern) {
        let name = match p {
            ast::Pattern::MatchAs(m) => m.name.as_ref(),
            ast::Pattern::MatchStar(m) => m.name.as_ref(),
            ast::Pattern::MatchMapping(m) => m.rest.as_ref(),
            _ => None,
        };
        let own = name.is_some_and(|n| n.as_str() == self.name);
        self.open |= self.inside == 0 && own;
        ast::visitor::walk_pattern(self, p);
    }

    fn visit_comprehension(&mut self, c: &'a ast::Comprehension) {
        self.over(&c.target, &c.iter);
        ast::visitor::walk_comprehension(self, c);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if n.ctx == ExprContext::Store && self.inside == 0 => {
                self.stores += usize::from(n.id.as_str() == self.name);
            }
            Expr::Named(n) if self.is(&n.target) => self.add(Bound::Value(&n.value)),
            Expr::Lambda(l) => {
                let own = |p: &ast::Parameters| p.iter().any(|p| p.name().as_str() == self.name);
                self.open |= self.inside == 0 && l.parameters.as_deref().is_some_and(own);
            }
            // `names.append(x)`, `names["rate"] = v`.
            Expr::Attribute(a) if self.is(&a.value) => {
                let reads = ["keys", "items", "values", "get", "index", "count", "copy"];
                let text = [
                    "startswith",
                    "endswith",
                    "lower",
                    "upper",
                    "strip",
                    "replace",
                    "split",
                    "removeprefix",
                    "removesuffix",
                    "title",
                    "capitalize",
                    "format",
                    "join",
                    "lstrip",
                    "rstrip",
                    "isupper",
                    "islower",
                    "isidentifier",
                ];
                self.open |= !reads.contains(&a.attr.as_str()) && !text.contains(&a.attr.as_str());
            }
            Expr::Subscript(s) if s.ctx != ExprContext::Load && self.is(&s.value) => {
                self.open = true;
            }
            _ => {}
        }
        walk_expr(self, e);
    }
}
