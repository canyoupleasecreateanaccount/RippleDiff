//! Errors of the new version that need no input to explain them: a call that
//! does not fit the function it calls, a name nobody binds, an attribute no
//! code sets. The run tells where Python itself raised the exception; what
//! is written there tells whether the code can be meant so.

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, ExprContext, Stmt};

use super::is_test_or_example;
use crate::languages::python::ParsedModule;
use crate::languages::python::enums::RecordDef;
use crate::languages::python::eval::SimEnv;
use crate::model::{Exploration, LikelyError, RaisedAt, RunStatus, TypedValue};

/// Names some program gives the code it runs (notebooks, build scripts,
/// `gettext.install()`) and those only Python 2 has.
const GIVEN_NAMES: &[&str] = &[
    "_",
    "ngettext",
    "get_ipython",
    "display",
    "spark",
    "sc",
    "sqlContext",
    "dbutils",
    "profile",
    "reveal_type",
    "WindowsError",
    "Import",
    "Environment",
    "unicode",
    "xrange",
    "raw_input",
    "basestring",
    "long",
    "unichr",
    "reduce",
    "file",
    "cmp",
    "execfile",
    "reload",
    "raw",
    "apply",
    "buffer",
    "intern",
    "coerce",
];

/// What an exception says is wrong.
#[derive(Debug, PartialEq, Eq)]
enum Wrong<'a> {
    Name(&'a str),
    /// The function as the message names it, without the brackets.
    Call(&'a str),
    ModuleAttr(&'a str),
    /// The class and the attribute, of the class or of its objects.
    Attr(&'a str, &'a str),
    Import,
}

fn wrong(error: &str) -> Option<Wrong<'_>> {
    let (kind, text) = error.split_once(": ")?;
    // `before A between B'`.
    fn parts<'t>(text: &'t str, before: &str, between: &str) -> Option<(&'t str, &'t str)> {
        let (a, b) = text.strip_prefix(before)?.split_once(between)?;
        Some((a, b.strip_suffix('\'')?))
    }
    match kind {
        "NameError" => {
            let name = text.strip_prefix("name '")?;
            Some(Wrong::Name(name.strip_suffix("' is not defined")?))
        }
        "TypeError" => {
            let (called, rest) = text.split_once('(')?;
            let rest = rest.split_once(')')?.1;
            let misfit = [
                " got an unexpected keyword argument '",
                " got multiple values for argument '",
                " got some positional-only arguments",
                " missing ",
                " takes ",
            ];
            let fits = misfit.iter().any(|m| rest.starts_with(m));
            (fits && !called.contains(' ')).then_some(Wrong::Call(called))
        }
        "AttributeError" => {
            let between = "' has no attribute '";
            if let Some((_, attr)) = parts(text, "module '", between) {
                return Some(Wrong::ModuleAttr(attr));
            }
            if let Some((class, attr)) = parts(text, "type object '", between) {
                return Some(Wrong::Attr(class, attr));
            }
            let (class, attr) = parts(text, "'", "' object has no attribute '")?;
            Some(Wrong::Attr(class, attr))
        }
        "ImportError" => text
            .starts_with("cannot import name '")
            .then_some(Wrong::Import),
        _ => None,
    }
}

/// An error of [`likely_errors`] before what is written there is looked at.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Suspect {
    pub error: String,
    pub at: RaisedAt,
}

/// The errors of that kind the cases of `e` end with in the new version
/// alone, with their number.
pub(super) fn suspects(e: &Exploration, after: &dyn SimEnv) -> Vec<(Suspect, u32)> {
    let mut out: BTreeMap<Suspect, u32> = BTreeMap::new();
    for c in &e.cases {
        let Some(at) = &c.raised_at else { continue };
        let Some(error) = c.after.reason.as_deref() else {
            continue;
        };
        let (RunStatus::Error, Some(what)) = (c.after.status, wrong(error)) else {
            continue;
        };
        if !e.new_code {
            let before = c.before.reason.as_deref().unwrap_or_default();
            let known = c.before.status != RunStatus::Unknown;
            if !known || c.before.status == RunStatus::Error && wrong(before).is_some() {
                continue;
            }
        }
        // An object made up for a parameter that does not say what it
        // takes, or for what outside code gives.
        let class = match &what {
            Wrong::Call(called) => called.split('.').next(),
            Wrong::Attr(class, _) => Some(*class),
            _ => None,
        };
        if class.is_some_and(|class| made_up(e, c, class, after)) {
            continue;
        }
        let suspect = Suspect {
            error: error.to_owned(),
            at: at.clone(),
        };
        *out.entry(suspect).or_default() += 1;
    }
    out.into_iter().collect()
}

/// Whether an input holds an object of the class `class` that the code does
/// not ask for by an annotation, or one whose constructor did not finish.
fn made_up(
    e: &Exploration,
    c: &crate::model::ExploreCase,
    class: &str,
    after: &dyn SimEnv,
) -> bool {
    let annotated = |name: &str| {
        after.function(&e.entry).is_some_and(|(def, _, _)| {
            def.parameters
                .iter()
                .any(|p| p.name().as_str() == name && p.annotation().is_some())
        })
    };
    let of_class = |text: &str| {
        text.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .any(|word| word == class)
    };
    let holds = |v: &TypedValue| {
        v.symbol.as_deref().is_some_and(of_class) || v.json.as_deref().is_some_and(of_class)
    };
    let given = c.inputs.iter().any(|(name, v)| {
        let unfinished = |json: &str| json.contains("\"unfinished\":true");
        holds(v)
            && (v.json.as_deref().is_some_and(unfinished) || name != "self" && !annotated(name))
    });
    given || c.stubs.values().any(holds)
}

/// The errors of `list` that what is written where they are raised bears
/// out, each once.
pub fn likely_errors(list: &[Exploration], after: &dyn SimEnv) -> Vec<LikelyError> {
    let mut all: BTreeMap<&Suspect, (u32, Vec<String>)> = BTreeMap::new();
    for e in list {
        for (suspect, cases) in &e.suspects {
            let found = all.entry(suspect).or_default();
            found.0 += cases;
            found.1.push(e.entry.clone());
        }
    }
    let mut out: Vec<LikelyError> = all
        .into_iter()
        .filter_map(|(s, (cases, entries))| {
            let (_, _, module) = after.function(&s.at.function)?;
            borne_out(s, after).then(|| LikelyError {
                error: s.error.clone(),
                function: s.at.function.clone(),
                path: module.path.to_string(),
                line: module.line(s.at.statement[0].into()),
                cases,
                entries,
            })
        })
        .collect();
    out.sort_by(|a, b| (&a.path, a.line, &a.error).cmp(&(&b.path, b.line, &b.error)));
    out
}

fn borne_out(s: &Suspect, env: &dyn SimEnv) -> bool {
    if super::test_in(env, &s.at.function) {
        return false;
    }
    let (Some(what), Some((def, _, _))) = (wrong(&s.error), env.function(&s.at.function)) else {
        return false;
    };
    let Some(written) = Written::at(def, s.at.statement) else {
        return false;
    };
    // The first name of `order.lines.add`, when it is a parameter: what it
    // is given is made up, unless its annotation names the class.
    let own = def.parameters.iter().next().map(|p| p.name().as_str());
    let method = env.is_method(&s.at.function);
    let guessed = |root: &Option<&str>, class: Option<&str>| {
        root.is_some_and(|root| {
            let mut parameters = def.parameters.iter();
            let of_class = |e: &Expr| class.is_none_or(|class| only_class(e, class));
            !(method && own == Some(root))
                && parameters
                    .any(|p| p.name().as_str() == root && !p.annotation().is_some_and(of_class))
        })
    };
    match what {
        Wrong::Name(name) => written.names.contains(name) && !GIVEN_NAMES.contains(&name),
        Wrong::Import => written.imports,
        Wrong::ModuleAttr(attr) => written.attrs.iter().any(|(a, _)| *a == attr),
        Wrong::Attr(class, attr) => {
            let dunder = attr.starts_with("__") && attr.ends_with("__");
            let read = |(a, root): &(&str, Option<&str>)| *a == attr && !guessed(root, Some(class));
            !dunder && written.attrs.iter().any(read) && never_set(class, attr, env)
        }
        Wrong::Call(called) => {
            let last = called.rsplit('.').next().unwrap_or(called);
            let makes = matches!(last, "__init__" | "__new__");
            let class = match makes {
                true => called.rsplit('.').nth(1),
                false => None,
            };
            let named = |tail: &str| match class {
                Some(class) => tail == class || tail == last || tail == "cls",
                None => tail == last,
            };
            let mut calls = written.calls.iter();
            if !calls.any(|c| named(c.tail) && !c.spread && !guessed(&c.root, None)) {
                return false;
            }
            // Another call of that name in the statement may be the one.
            if (written.calls.iter()).any(|c| named(c.tail) && c.spread) {
                return false;
            }
            match &s.at.callee {
                Some(callee) => env
                    .function(callee)
                    .is_some_and(|(def, _, _)| def.decorator_list.iter().all(is_plain)),
                // The constructor Python writes, or none.
                None => {
                    let class = class.unwrap_or(last);
                    let of = named_so(class, env);
                    !of.is_empty() && of.iter().all(|(_, r)| is_known(r))
                }
            }
        }
    }
}

/// Whether the annotation takes objects of the class named `class` and
/// `None` alone.
fn only_class(e: &Expr, class: &str) -> bool {
    match e {
        Expr::Name(n) => n.id.as_str() == class,
        Expr::Attribute(a) => a.attr.as_str() == class,
        Expr::StringLiteral(s) => {
            let text = s.value.to_str();
            text.rsplit('.').next() == Some(class)
        }
        Expr::Subscript(s) => {
            let optional = match s.value.as_ref() {
                Expr::Name(n) => n.id.as_str() == "Optional",
                Expr::Attribute(a) => a.attr.as_str() == "Optional",
                _ => false,
            };
            optional && only_class(&s.slice, class)
        }
        Expr::BinOp(b) => match (b.left.as_ref(), b.right.as_ref()) {
            (of, Expr::NoneLiteral(_)) | (Expr::NoneLiteral(_), of) => only_class(of, class),
            _ => false,
        },
        _ => false,
    }
}

/// Whether the decorator leaves what a function takes as it is written.
fn is_plain(d: &ast::Decorator) -> bool {
    let e = match &d.expression {
        Expr::Call(c) => c.func.as_ref(),
        e => e,
    };
    let last = match e {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.as_str(),
        _ => return false,
    };
    matches!(
        last,
        "staticmethod"
            | "classmethod"
            | "abstractmethod"
            | "override"
            | "final"
            | "cache"
            | "lru_cache"
            | "wraps"
            | "contextmanager"
            | "asynccontextmanager"
    )
}

/// What a statement says itself, without the statements in it.
#[derive(Default)]
struct Written<'a> {
    names: BTreeSet<&'a str>,
    /// The attributes it reads, each with the name its expression starts
    /// with.
    attrs: Vec<(&'a str, Option<&'a str>)>,
    calls: Vec<Called<'a>>,
    imports: bool,
    inside: bool,
}

struct Called<'a> {
    /// The last name of what is called.
    tail: &'a str,
    root: Option<&'a str>,
    /// It is given `*values` or `**options`.
    spread: bool,
}

impl<'a> Written<'a> {
    fn at(def: &'a ast::StmtFunctionDef, range: [u32; 2]) -> Option<Self> {
        struct Find<'a>([u32; 2], Option<&'a Stmt>);
        impl<'a> Visitor<'a> for Find<'a> {
            fn visit_stmt(&mut self, s: &'a Stmt) {
                let r = ruff_text_size::Ranged::range(s);
                let (start, end) = (u32::from(r.start()), u32::from(r.end()));
                if [start, end] == self.0 {
                    self.1 = Some(s);
                } else if start <= self.0[0] && self.0[1] <= end {
                    visitor::walk_stmt(self, s);
                }
            }
        }
        let mut find = Find(range, None);
        find.visit_body(&def.body);
        let mut out = Self::default();
        out.visit_stmt(find.1?);
        Some(out)
    }
}

/// The name `a.b[0].c()` starts with.
fn root(e: &Expr) -> Option<&str> {
    match e {
        Expr::Name(n) => Some(n.id.as_str()),
        Expr::Attribute(a) => root(&a.value),
        Expr::Subscript(s) => root(&s.value),
        Expr::Call(c) => root(&c.func),
        Expr::Await(a) => root(&a.value),
        _ => None,
    }
}

impl<'a> Visitor<'a> for Written<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        if std::mem::replace(&mut self.inside, true) {
            return;
        }
        self.imports = matches!(s, Stmt::ImportFrom(_));
        visitor::walk_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if n.ctx == ExprContext::Load => {
                self.names.insert(n.id.as_str());
            }
            Expr::Attribute(a) if a.ctx == ExprContext::Load => {
                self.attrs.push((a.attr.as_str(), root(&a.value)));
            }
            Expr::Call(c) => {
                let args = &c.arguments;
                let spread = args.args.iter().any(Expr::is_starred_expr)
                    || args.keywords.iter().any(|k| k.arg.is_none());
                let called = match c.func.as_ref() {
                    Expr::Name(n) => Some((n.id.as_str(), None)),
                    Expr::Attribute(a) => Some((a.attr.as_str(), root(&a.value))),
                    _ => None,
                };
                if let Some((tail, root)) = called {
                    self.calls.push(Called { tail, root, spread });
                }
            }
            _ => {}
        }
        visitor::walk_expr(self, e);
    }
}

/// The classes of the analyzed code with that short name.
fn named_so<'e>(class: &str, env: &'e dyn SimEnv) -> Vec<(&'e String, &'e RecordDef)> {
    let index = env.enums();
    [&index.records, &index.branch_records, &index.local_records]
        .into_iter()
        .flatten()
        .filter(|(symbol, _)| symbol.rsplit('.').next() == Some(class))
        .collect()
}

/// All of the class is known: its bases, and no decorator that may give
/// another one.
fn is_known(r: &RecordDef) -> bool {
    r.direct.is_some() && r.class_decorators.is_empty() && r.metaclass.is_none()
}

/// Whether no code gives objects of `class`, or the class, an attribute
/// `attr`: not the class itself, the classes it derives from or those that
/// derive from it, nor code that has such an object from elsewhere.
fn never_set(class: &str, attr: &str, env: &dyn SimEnv) -> bool {
    let of = named_so(class, env);
    if of.is_empty() {
        return false;
    }
    let index = env.enums();
    let mut family: BTreeMap<&str, &RecordDef> = BTreeMap::new();
    for (symbol, r) in &of {
        family.insert(symbol, r);
    }
    let derived = index.records.iter().filter(|(_, r)| {
        r.bases
            .iter()
            .any(|b| of.iter().any(|(symbol, _)| *symbol == b))
    });
    family.extend(derived.map(|(symbol, r)| (symbol.as_str(), r)));
    let mut bases: Vec<&str> = Vec::new();
    for r in family.values() {
        bases.extend(r.bases.iter().map(String::as_str));
    }
    for b in bases {
        let Some(r) = index.record_def(b) else {
            return false;
        };
        family.insert(b, r);
    }
    if !family.values().all(|r| is_known(r)) {
        return false;
    }
    let short: BTreeSet<&str> = family
        .keys()
        .filter_map(|symbol| symbol.rsplit('.').next())
        .collect();
    // What only a test gives an object, the code itself lacks.
    let own = index.modules.iter().filter(|m| !is_test_or_example(m));
    // A function that sets any attribute of what it gets, and code that has
    // the name as a text or a keyword to give it.
    let (mut any_name, mut as_key) = (false, false);
    for m in own.filter_map(|m| env.parsed_module(m)) {
        let found = sets(m, attr, &short);
        any_name |= found.any_name;
        as_key |= found.as_key;
        if found.found || any_name && as_key {
            return false;
        }
    }
    true
}

/// How the module sets `attr` on objects that may be of a class with one of
/// the names in `family`.
fn sets<'x>(m: &ParsedModule, attr: &'x str, family: &'x BTreeSet<&'x str>) -> Sets<'x> {
    let mut found = Sets {
        attr,
        family,
        names_family: family.iter().any(|c| m.text.contains(c)),
        class: Vec::new(),
        this: None,
        in_body: false,
        in_value: false,
        found: false,
        any_name: false,
        held: false,
        as_key: false,
    };
    let words = [attr, "setattr", "__dict__", "vars("];
    if words.iter().any(|w| m.text.contains(w)) {
        found.visit_body(&m.ast.body);
        found.found |= found.held && found.as_key;
    }
    found
}

/// The object `vars(x)` or `x.__dict__` holds the attributes of.
fn attributes_of(e: &Expr) -> Option<&Expr> {
    match e {
        Expr::Attribute(a) if a.attr.as_str() == "__dict__" => Some(&a.value),
        Expr::Call(c) => match (c.func.as_ref(), &*c.arguments.args) {
            (Expr::Name(n), [of]) if n.id.as_str() == "vars" => Some(of),
            _ => None,
        },
        _ => None,
    }
}

struct Sets<'x> {
    attr: &'x str,
    family: &'x BTreeSet<&'x str>,
    /// The module has the name of such a class.
    names_family: bool,
    /// Whether each of the classes around is of the family.
    class: Vec<bool>,
    /// The first parameter of the method around.
    this: Option<String>,
    /// In the body of a class of the family, not in a method.
    in_body: bool,
    /// In the value of a name of such a body that is not `__slots__`.
    in_value: bool,
    found: bool,
    /// It sets a computed name on a plain variable (`setattr(obj, k, v)`).
    any_name: bool,
    /// The same on what some object holds (`setattr(parser.values, k, v)`).
    held: bool,
    /// The name is there as a text or as a keyword.
    as_key: bool,
}

impl Sets<'_> {
    fn of_family(&self) -> bool {
        self.class.last() == Some(&true)
    }

    /// Whether an attribute stored on `e` may be of the family's objects.
    fn may_be(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(n) if Some(n.id.as_str()) == self.this.as_deref() => self.of_family(),
            // Another class.
            Expr::Name(n) if n.id.starts_with(char::is_uppercase) => {
                self.family.contains(n.id.as_str())
            }
            _ => true,
        }
    }

    /// A computed name set on `on`.
    fn computed(&mut self, on: &Expr) {
        let this = matches!(on, Expr::Name(n) if Some(n.id.as_str()) == self.this.as_deref());
        if !self.may_be(on) {
            return;
        }
        match on {
            _ if this || self.names_family => self.found = true,
            Expr::Name(_) => self.any_name = true,
            _ => self.held = true,
        }
    }
}

impl<'a> Visitor<'a> for Sets<'_> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::ClassDef(c) => {
                self.found |= self.in_body && c.name.as_str() == self.attr;
                let of_family = self.family.contains(c.name.as_str());
                self.class.push(of_family);
                let (this, body) = (self.this.take(), self.in_body);
                self.in_body = of_family;
                self.visit_body(&c.body);
                self.class.pop();
                (self.this, self.in_body) = (this, body);
            }
            Stmt::FunctionDef(f) => {
                self.found |= self.in_body && f.name.as_str() == self.attr;
                let first = f.parameters.iter().next();
                let (this, body) = (self.this.clone(), self.in_body);
                if !self.class.is_empty() && this.is_none() {
                    self.this = first.map(|p| p.name().to_string());
                }
                self.in_body = false;
                visitor::walk_stmt(self, s);
                (self.this, self.in_body) = (this, body);
            }
            Stmt::Assign(a) if self.in_body => {
                let slots = |t: &Expr| matches!(t, Expr::Name(n) if n.id.as_str() == "__slots__");
                self.in_value = !a.targets.iter().any(slots);
                visitor::walk_stmt(self, s);
                self.in_value = false;
            }
            Stmt::ImportFrom(i) if self.in_body => {
                let mut names = i.names.iter();
                self.found |= names.any(|a| a.asname.as_ref().unwrap_or(&a.name) == self.attr);
            }
            _ => visitor::walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        // `"size" in self.__dict__` and `vars(self).items()` only read.
        match e {
            Expr::Compare(c) if c.operands.iter().any(|e| attributes_of(e).is_some()) => return,
            Expr::Subscript(s)
                if s.ctx == ExprContext::Load && attributes_of(&s.value).is_some() =>
            {
                return self.visit_expr(&s.slice);
            }
            Expr::Call(c) => {
                let reads = match c.func.as_ref() {
                    Expr::Attribute(a) if attributes_of(&a.value).is_some() => {
                        matches!(
                            a.attr.as_str(),
                            "get" | "items" | "keys" | "values" | "copy"
                        )
                    }
                    Expr::Name(n) => {
                        matches!(
                            n.id.as_str(),
                            "dict" | "len" | "list" | "sorted" | "str" | "repr"
                        ) && c.arguments.args.iter().any(|e| attributes_of(e).is_some())
                    }
                    _ => false,
                };
                if reads {
                    return;
                }
            }
            _ => {}
        }
        if let Some(of) = attributes_of(e) {
            self.computed(of);
        }
        match e {
            Expr::Name(n) if self.in_body && n.ctx == ExprContext::Store => {
                self.found |= n.id.as_str() == self.attr;
            }
            // `__slots__ = ("size",)`.
            Expr::StringLiteral(s) if s.value.to_str() == self.attr => {
                self.found |= self.in_body && !self.in_value;
                self.as_key = true;
            }
            Expr::Attribute(a) if a.ctx == ExprContext::Store => {
                self.found |= a.attr.as_str() == self.attr && self.may_be(&a.value);
            }
            Expr::Call(c) => {
                let mut keywords = c.arguments.keywords.iter();
                self.as_key |= keywords.any(|k| k.arg.as_ref().is_some_and(|a| a == self.attr));
                let name = match c.func.as_ref() {
                    Expr::Name(n) => n.id.as_str(),
                    Expr::Attribute(a) => a.attr.as_str(),
                    _ => "",
                };
                if let ([on, key, _], "setattr" | "__setattr__") = (&*c.arguments.args, name)
                    && self.may_be(on)
                {
                    match key {
                        Expr::StringLiteral(s) => self.found |= s.value.to_str() == self.attr,
                        _ => self.computed(on),
                    }
                }
            }
            _ => {}
        }
        visitor::walk_expr(self, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_exception_says_is_wrong() {
        for (error, expected) in [
            (
                "NameError: name 'size' is not defined",
                Some(Wrong::Name("size")),
            ),
            (
                "TypeError: Loader._read() takes 1 positional argument but 2 were given",
                Some(Wrong::Call("Loader._read")),
            ),
            (
                "TypeError: load(...) got an unexpected keyword argument 'path'",
                Some(Wrong::Call("load")),
            ),
            (
                "TypeError: Box.__init__() missing 1 required positional argument: 'w'",
                Some(Wrong::Call("Box.__init__")),
            ),
            (
                "TypeError: Box() takes no arguments",
                Some(Wrong::Call("Box")),
            ),
            (
                "AttributeError: module 'shop.cart' has no attribute 'total'",
                Some(Wrong::ModuleAttr("total")),
            ),
            (
                "AttributeError: type object 'Cart' has no attribute 'RATE'",
                Some(Wrong::Attr("Cart", "RATE")),
            ),
            (
                "AttributeError: 'Cart' object has no attribute 'lines'",
                Some(Wrong::Attr("Cart", "lines")),
            ),
            (
                "ImportError: cannot import name 'x' from 'shop'",
                Some(Wrong::Import),
            ),
            (
                "TypeError: unsupported operand type(s) for +: 'int' and 'str'",
                None,
            ),
            ("TypeError: 'NoneType' object is not subscriptable", None),
            ("ValueError: name 'x' is not defined", None),
        ] {
            assert_eq!(wrong(error), expected, "{error}");
        }
    }
}
