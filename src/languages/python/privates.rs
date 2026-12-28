//! Names a class makes its own: in the body of `class Row`, `x.__cache` is
//! `x._Row__cache` wherever it is written, so a class and the one derived
//! from it each have their own `__cache`.
//!
//! The syntax tree is read that way from the start: the names of attributes
//! in the code of a class, and the names its body binds. Variables of its
//! functions keep the name they are written with, which nothing outside the
//! function sees, and so do the symbols of its methods (`m.Row.__load`), as
//! `__qualname__` has them.

use ruff_python_ast::visitor::transformer::{
    Transformer, walk_annotation, walk_expr, walk_parameters, walk_stmt,
};
use ruff_python_ast::{ExceptHandler, Expr, Identifier, ModModule, Stmt};
use ruff_text_size::TextRange;
use std::cell::{Cell, RefCell};

/// Whether `name` is one a class makes its own.
pub fn is_private(name: &str) -> bool {
    name.starts_with("__") && !name.ends_with("__") && !name.contains('.')
}

/// What `name` is in the code of the class called `class` (its last part
/// counts).
pub fn mangled(class: &str, name: &str) -> String {
    let short = class.rsplit('.').next().unwrap_or(class);
    let short = short.trim_start_matches('_');
    match is_private(name) && !short.is_empty() {
        true => format!("_{short}{name}"),
        false => name.to_owned(),
    }
}

/// Whether `name` has the look of one a class made its own: `_Row__cache`.
pub fn is_mangled(name: &str) -> bool {
    name.strip_prefix('_').is_some_and(|n| {
        let own = n.find("__").filter(|at| *at > 0);
        own.is_some() && !n.ends_with("__")
    })
}

/// The name the code of `class` has for its attribute `name` (see
/// [`mangled`]).
pub fn own_name<'a>(class: &str, name: &'a str) -> &'a str {
    let short = class.rsplit('.').next().unwrap_or(class);
    let short = short.trim_start_matches('_');
    name.strip_prefix('_')
        .filter(|_| !short.is_empty())
        .and_then(|n| n.strip_prefix(short))
        .filter(|n| is_private(n))
        .unwrap_or(name)
}

/// The name as written in the text.
pub fn written(name: &Identifier) -> &str {
    as_written(&name.id, name.range)
}

/// [`written`], of the name an expression ends in: `__load` of
/// `self.__load`.
pub fn last_written(e: &Expr) -> Option<&str> {
    match e {
        Expr::Name(n) => Some(as_written(&n.id, n.range)),
        Expr::Attribute(a) => Some(written(&a.attr)),
        _ => None,
    }
}

fn as_written(id: &str, at: TextRange) -> &str {
    let len = usize::from(at.len());
    match id.len().checked_sub(len) {
        Some(more) if more > 0 && id.starts_with('_') => {
            id.get(more..).filter(|n| is_private(n)).unwrap_or(id)
        }
        _ => id,
    }
}

/// The name attributes have for the function or class of a class by its
/// symbol: `_Row__load` of `m.Row.__load`.
pub fn attribute_of(symbol: &str) -> String {
    let base = symbol.split('#').next().unwrap_or(symbol);
    match base.rsplit_once('.') {
        Some((class, name)) => mangled(class, name),
        None => base.to_owned(),
    }
}

/// The symbol of the function or class `name` defined in `scope`.
pub fn symbol_in(scope: &str, name: &Identifier) -> String {
    format!("{scope}.{}", written(name))
}

/// Whether the text has a name a class would make its own.
fn has_private(text: &str) -> bool {
    let part = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(at) = text[from..].find("__").map(|at| from + at) {
        let end = (at..bytes.len())
            .find(|&i| !part(bytes[i]))
            .unwrap_or(bytes.len());
        let starts = at == 0 || !part(bytes[at - 1]);
        if starts && text.get(at..end).is_some_and(is_private) {
            return true;
        }
        from = end;
    }
    false
}

/// Reads the names classes make their own as Python does.
pub(super) fn read(ast: &mut ModModule, text: &str) {
    if has_private(text) {
        Reader::default().visit_body(&mut ast.body);
    }
}

#[derive(Default)]
struct Reader {
    /// The class the code is in, by its own name.
    class: RefCell<Option<String>>,
    /// Whether the code is the class body itself, and not a function in it.
    body: Cell<bool>,
}

impl Reader {
    fn own(&self, name: &str) -> Option<String> {
        if !is_private(name) {
            return None;
        }
        let class = self.class.borrow();
        Some(mangled(class.as_deref()?, name)).filter(|n| n != name)
    }

    /// A name the class body binds.
    fn bound(&self, name: &mut Identifier) {
        if self.body.get()
            && let Some(own) = self.own(&name.id)
        {
            name.id = own.into();
        }
    }

    fn inside(&self, body: &mut [Stmt], class_body: bool) {
        let was = self.body.replace(class_body);
        self.visit_body(body);
        self.body.set(was);
    }
}

impl Transformer for Reader {
    fn visit_stmt(&self, stmt: &mut Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                self.bound(&mut f.name);
                for d in &mut f.decorator_list {
                    self.visit_decorator(d);
                }
                walk_parameters(self, &mut f.parameters);
                if let Some(returns) = &mut f.returns {
                    walk_annotation(self, returns);
                }
                self.inside(&mut f.body, false);
            }
            Stmt::ClassDef(c) => {
                self.bound(&mut c.name);
                for d in &mut c.decorator_list {
                    self.visit_decorator(d);
                }
                if let Some(arguments) = &mut c.arguments {
                    self.visit_arguments(arguments);
                }
                let short = written(&c.name).to_owned();
                let around = self.class.replace(Some(short));
                self.inside(&mut c.body, true);
                self.class.replace(around);
            }
            Stmt::Import(i) => {
                for name in i.names.iter_mut().filter_map(|a| a.asname.as_mut()) {
                    self.bound(name);
                }
            }
            Stmt::ImportFrom(i) => {
                for name in i.names.iter_mut().filter_map(|a| a.asname.as_mut()) {
                    self.bound(name);
                }
            }
            Stmt::Try(t) => {
                for h in &mut t.handlers {
                    let ExceptHandler::ExceptHandler(h) = h;
                    if let Some(name) = &mut h.name {
                        self.bound(name);
                    }
                }
                walk_stmt(self, stmt);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&self, expr: &mut Expr) {
        match expr {
            Expr::Attribute(a) => {
                if let Some(own) = self.own(&a.attr.id) {
                    a.attr.id = own.into();
                }
                walk_expr(self, expr);
            }
            Expr::Name(n) => {
                if self.body.get()
                    && let Some(own) = self.own(&n.id)
                {
                    n.id = own.into();
                }
            }
            Expr::Lambda(l) => {
                if let Some(parameters) = &mut l.parameters {
                    walk_parameters(self, parameters);
                }
                let was = self.body.replace(false);
                self.visit_expr(&mut l.body);
                self.body.set(was);
            }
            _ => walk_expr(self, expr),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_classes() {
        assert_eq!(mangled("m.Row", "__cache"), "_Row__cache");
        assert_eq!(mangled("m.__Row", "__cache"), "_Row__cache");
        assert_eq!(mangled("m.___", "__cache"), "__cache");
        assert_eq!(mangled("m.Row", "__len__"), "__len__");
        assert_eq!(mangled("m.Row", "_cache"), "_cache");
    }

    #[test]
    fn a_text_without_such_names_is_left_alone() {
        for text in ["", "x.__len__()", "a__b = 1", "__", "____", "'__init__'"] {
            assert!(!has_private(text), "{text}");
        }
        for text in ["self.__x", "__x = 1", "def __f(self):", "x.___y"] {
            assert!(has_private(text), "{text}");
        }
    }

    fn read_as(text: &str) -> ModModule {
        let mut ast = ruff_python_parser::parse_module(text)
            .expect("a module")
            .into_syntax();
        read(&mut ast, text);
        ast
    }

    #[test]
    fn attributes_and_names_of_the_body() {
        let text = "\
class Row(base.__of):
    __size = 1
    twice = __size * 2
    __key = lambda __a: __a.__b
    def __load(self, __n=__size):
        __local = self.__size
        class In:
            def f(self):
                return self.__size
        return __local
def outside(row):
    return row.__size
";
        let ast = read_as(text);
        let mut names = Vec::new();
        struct Names<'a>(&'a mut Vec<String>);
        impl<'a> ruff_python_ast::visitor::Visitor<'a> for Names<'_> {
            fn visit_stmt(&mut self, s: &'a Stmt) {
                if let Stmt::FunctionDef(f) = s {
                    self.0
                        .push(format!("def {} {}", f.name.id, written(&f.name)));
                }
                ruff_python_ast::visitor::walk_stmt(self, s);
            }
            fn visit_expr(&mut self, e: &'a Expr) {
                match e {
                    Expr::Name(n) => self.0.push(n.id.to_string()),
                    Expr::Attribute(a) => self.0.push(format!(".{}", a.attr.id)),
                    _ => {}
                }
                ruff_python_ast::visitor::walk_expr(self, e);
            }
        }
        use ruff_python_ast::visitor::Visitor;
        Names(&mut names).visit_body(&ast.body);
        let has = |n: &str| names.iter().any(|x| x == n);
        for n in [
            ".__of",
            "_Row__size",
            "def _Row__load __load",
            "__a",
            "._Row__b",
            "__local",
            "._Row__size",
            "._In__size",
            ".__size",
            "_Row__key",
        ] {
            assert!(has(n), "{n} in {names:?}");
        }
        assert!(!has("__size") && !has("_Row__local") && !has("_Row__a"));
    }

    #[test]
    fn a_name_written_so() {
        let range = |n: u32| TextRange::up_to(n.into());
        assert_eq!(written(&Identifier::new("_Row__x", range(3))), "__x");
        assert_eq!(written(&Identifier::new("_Row__x", range(7))), "_Row__x");
        assert_eq!(written(&Identifier::new("x", range(1))), "x");
    }
}
