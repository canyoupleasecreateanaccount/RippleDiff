//! Decorators from outside the analyzed code that make a method an
//! attribute, read as `@property`.
//!
//! ```python
//! class Box:
//!     @cached_property
//!     def area(self): ...
//!
//! Box().area   # runs Box.area
//! ```
//!
//! The call graph knows what `property` does; of `cached_property` it knows
//! that it calls the method, not that reading the attribute does. The files
//! it reads have `@property` in its place (see [`as_property`]); the code
//! that is reported and run is the one written.

use std::collections::{BTreeMap, HashMap};

use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt as walk_all};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::ParsedModule;
use super::enums::{dotted, import_aliases, is_package};
use super::implicit::makes_attribute;

/// What the names of a module are at its top level, also in `if` and `try`.
#[derive(Default)]
struct Names {
    imported: HashMap<String, Vec<String>>,
    /// Defined or set there.
    own: Vec<String>,
}

struct Collect<'m> {
    module: &'m str,
    package: bool,
    names: Names,
}

impl<'a> StatementVisitor<'a> for Collect<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => self.names.own.push(f.name.id.to_string()),
            Stmt::ClassDef(c) => self.names.own.push(c.name.id.to_string()),
            Stmt::Assign(a) => {
                for t in &a.targets {
                    if let Expr::Name(n) = t {
                        self.names.own.push(n.id.to_string());
                    }
                }
            }
            _ => {
                for (name, full) in import_aliases(self.module, self.package, stmt) {
                    self.names.imported.entry(name).or_default().push(full);
                }
                walk_stmt(self, stmt);
            }
        }
    }
}

struct Resolve<'m> {
    modules: &'m BTreeMap<String, ParsedModule>,
    names: HashMap<&'m str, Names>,
}

impl<'m> Resolve<'m> {
    fn names(&mut self, module: &str) -> Option<&Names> {
        let (module, m) = self.modules.get_key_value(module)?;
        Some(self.names.entry(module.as_str()).or_insert_with(|| {
            let mut all = Collect {
                module,
                package: is_package(m),
                names: Names::default(),
            };
            all.visit_body(&m.ast.body);
            all.names
        }))
    }

    /// Whether `parts`, read in `module`, is a decorator from outside that
    /// makes an attribute, whichever import binds it.
    fn makes_attribute(&mut self, module: &str, parts: &[&str], depth: usize) -> bool {
        const MAX_IMPORTS: usize = 8;
        let Some((first, rest)) = parts.split_first() else {
            return false;
        };
        let Some(names) = self.names(module) else {
            return false;
        };
        if depth > MAX_IMPORTS || names.own.iter().any(|n| n == first) {
            return false;
        }
        let Some(from) = names.imported.get(*first).cloned() else {
            return false;
        };
        from.iter().all(|base| {
            let mut full = base.clone();
            for r in rest {
                full.push('.');
                full.push_str(r);
            }
            match full.rsplit_once('.') {
                Some((of, name)) if self.modules.contains_key(of) => {
                    self.makes_attribute(of, &[name], depth + 1)
                }
                _ => makes_attribute(&full),
            }
        })
    }
}

/// The places of a module that may be such a decorator.
#[derive(Default)]
struct Places<'a> {
    /// `@cached_property`, `@cached_property(ttl=5)`.
    decorators: Vec<&'a Expr>,
    /// `area = cached_property(_area)`.
    calls: Vec<&'a Expr>,
    /// `expression` of `@full.expression def full`.
    parts: Vec<&'a ast::Identifier>,
    /// The module has a `property` of its own.
    shadowed: bool,
}

impl<'a> Visitor<'a> for Places<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => {
                self.shadowed |= f.name.id == "property";
                let plain = |e: &Expr| match e {
                    Expr::Call(c) => {
                        let mut args = c.arguments.args.iter();
                        let mut given = c.arguments.keywords.iter().map(|k| &k.value);
                        let simple = |e: &Expr| {
                            e.is_literal_expr() || e.is_name_expr() || e.is_attribute_expr()
                        };
                        args.all(simple) && given.all(simple)
                    }
                    _ => true,
                };
                self.parts
                    .extend(f.decorator_list.iter().filter_map(|d| match &d.expression {
                        Expr::Attribute(a)
                            if a.value.as_name_expr().is_some_and(|n| n.id == f.name.id)
                                && matches!(
                                    a.attr.as_str(),
                                    "expression" | "comparator" | "update_expression"
                                ) =>
                        {
                            Some(&a.attr)
                        }
                        _ => None,
                    }));
                self.decorators.extend(
                    f.decorator_list
                        .iter()
                        .map(|d| &d.expression)
                        .filter(|e| plain(e)),
                );
            }
            Stmt::ClassDef(c) => self.shadowed |= c.name.id == "property",
            Stmt::Import(_) | Stmt::ImportFrom(_) => {
                let names = import_aliases("", false, stmt);
                self.shadowed |= names.iter().any(|(n, _)| n == "property");
            }
            Stmt::Assign(a) => {
                if let Expr::Call(c) = a.value.as_ref() {
                    self.calls.push(&c.func);
                }
            }
            _ => {}
        }
        walk_all(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Name(n) = expr {
            self.shadowed |= n.id == "property" && !n.ctx.is_load();
        }
        walk_expr(self, expr);
    }
}

/// The text of the modules that use such decorators with `property` in
/// their places. The lines stay, and so does the place of everything after
/// a decorator.
pub(super) fn as_property(modules: &BTreeMap<String, ParsedModule>) -> BTreeMap<String, String> {
    const HINTS: [&str; 6] = [
        "property",
        "Property",
        "reify",
        "cache_readonly",
        "computed_field",
        "Attribute",
    ];
    let mut resolve = Resolve {
        modules,
        names: HashMap::new(),
    };
    let mut out = BTreeMap::new();
    for (name, m) in modules {
        let word = |text: &str| {
            HINTS.iter().any(|h| {
                text.match_indices(h)
                    .any(|(at, _)| !builtin_at(text, at, h))
            })
        };
        if !word(&m.text) {
            continue;
        }
        let mut places = Places::default();
        places.visit_body(&m.ast.body);
        if places.shadowed {
            continue;
        }
        let mut found: Vec<(TextRange, String)> = Vec::new();
        for e in places.decorators {
            let head = match e {
                Expr::Call(c) => c.func.as_ref(),
                other => other,
            };
            if dotted(head).is_some_and(|p| resolve.makes_attribute(name, &p, 0)) {
                let lines = m.text[e.range()].matches('\n').count();
                found.push((e.range(), format!("property{}", "\n".repeat(lines))));
            }
        }
        // `@full.expression` after `@hybrid_property def full`: the
        // attribute stays the one it was.
        for a in places.parts {
            if !found.is_empty() {
                found.push((a.range(), "deleter".to_owned()));
            }
        }
        for func in places.calls {
            let text = &m.text[func.range()];
            if text.len() >= "property".len()
                && !text.contains('\n')
                && dotted(func).is_some_and(|p| resolve.makes_attribute(name, &p, 0))
            {
                found.push((func.range(), format!("{:1$}", "property", text.len())));
            }
        }
        if found.is_empty() {
            continue;
        }
        found.sort_by_key(|(r, _)| r.start());
        let mut text = String::with_capacity(m.text.len());
        let mut at = 0;
        for (range, to) in found {
            text.push_str(&m.text[at..usize::from(range.start())]);
            text.push_str(&to);
            at = usize::from(range.end());
        }
        text.push_str(&m.text[at..]);
        out.insert(name.clone(), text);
    }
    out
}

/// Whether the word at `at` is the builtin `@property`, which is no hint.
fn builtin_at(text: &str, at: usize, hint: &str) -> bool {
    hint == "property"
        && text[..at].ends_with('@')
        && text[at + hint.len()..].starts_with(['\n', '\r'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(files: &[(&str, &str)]) -> BTreeMap<String, String> {
        let modules = files.iter().map(|(name, text)| {
            let parsed = ruff_python_parser::parse_module(text).unwrap();
            let path = format!("{name}.py");
            let module = ParsedModule::new(path, (*text).to_owned(), parsed);
            ((*name).to_owned(), module)
        });
        as_property(&modules.collect())
    }

    #[test]
    fn decorators_from_outside_are_read_as_property() {
        let text = "import functools\nfrom pyramid.decorator import reify\n\n\n\
            class Box:\n    @functools.cached_property\n    def a(self): ...\n\n\
            \x20   @reify\n    def b(self): ...\n\n    c = functools.cached_property(len)\n";
        let out = changed(&[("m", text)]);
        assert_eq!(
            out["m"],
            "import functools\nfrom pyramid.decorator import reify\n\n\n\
            class Box:\n    @property\n    def a(self): ...\n\n\
            \x20   @property\n    def b(self): ...\n\n    c = property                 (len)\n"
        );
    }

    #[test]
    fn a_name_is_followed_through_the_analyzed_modules() {
        let used = "from compat import cached_property\n\n\nclass A:\n    @cached_property\n    def a(self): ...\n";
        let from = "try:\n    from functools import cached_property\nexcept ImportError:\n";
        let outside = format!("{from}    from backports import cached_property\n");
        assert!(changed(&[("compat", &outside), ("m", used)]).contains_key("m"));
        // The analyzed code says what its own class does.
        let own = format!("{from}    class cached_property: ...\n");
        assert!(changed(&[("compat", &own), ("m", used)]).is_empty());
    }

    #[test]
    fn other_decorators_and_own_names_stay() {
        let other = "import functools\n\n\nclass A:\n    @functools.cache\n    def a(self): ...\n\n\
            \x20   @property\n    def b(self): ...\n";
        assert!(changed(&[("m", other)]).is_empty());
        let shadowed = "from functools import cached_property\nfrom x import property\n\n\n\
            class A:\n    @cached_property\n    def a(self): ...\n";
        assert!(changed(&[("m", shadowed)]).is_empty());
    }
}
