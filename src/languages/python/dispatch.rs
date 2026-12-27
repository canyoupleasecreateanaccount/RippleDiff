//! Functions made of several by the type of their first argument:
//! `functools.singledispatch`, `singledispatchmethod` and what the code
//! registers with them (`@show.register(str)`).

use std::collections::BTreeMap;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{AnyNodeRef, Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

use super::enums::{EnumIndex, dotted};
use super::{ParsedModule, Scope, effective_body, scope_root};

/// One registration.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Registered {
    pub module: String,
    /// Where it is: the decorator, or the call `show.register(str, f)`.
    pub at: [u32; 2],
    /// The function it registers, by symbol, when it has one.
    pub function: Option<String>,
    /// Whether the import runs it (not code of a function).
    pub imported: bool,
}

/// The dispatchers of the analyzed code, by the function each is made of.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Dispatchers {
    registered: BTreeMap<String, Vec<Registered>>,
    /// The dispatchers a function is registered with.
    of: BTreeMap<String, Vec<String>>,
    /// The function a module-level name is a dispatcher of (`show =
    /// singledispatch(base)`).
    values: BTreeMap<String, String>,
}

/// Whether `full` makes a dispatcher of a function.
pub fn makes_dispatcher(full: &str) -> bool {
    matches!(
        full,
        "functools.singledispatch" | "functools.singledispatchmethod"
    )
}

/// `show.register` of `@show.register` and `show.register(str)`: `show`.
pub fn register_of(e: &Expr) -> Option<&Expr> {
    let head = match e {
        Expr::Call(c) => c.func.as_ref(),
        e => e,
    };
    match head {
        Expr::Attribute(a) if a.attr.as_str() == "register" => Some(&a.value),
        _ => None,
    }
}

/// The names modules and classes assign a dispatcher to (`show =
/// singledispatch(base)`).
pub(super) fn names(modules: &BTreeMap<String, ParsedModule>) -> Vec<&str> {
    struct Names<'m>(Vec<&'m str>);
    impl<'m> Visitor<'m> for Names<'m> {
        fn visit_stmt(&mut self, s: &'m Stmt) {
            if let Stmt::Assign(a) = s
                && let Expr::Call(c) = &*a.value
                && let Some(maker) = dotted(&c.func)
                && maker
                    .last()
                    .is_some_and(|n| n.starts_with("singledispatch"))
            {
                self.0.extend(a.targets.iter().filter_map(|t| match t {
                    Expr::Name(n) => Some(n.id.as_str()),
                    Expr::Attribute(a) => Some(a.attr.as_str()),
                    _ => None,
                }));
            }
            walk_stmt(self, s);
        }
        fn visit_expr(&mut self, _: &'m Expr) {}
    }
    let mut names = Names(Vec::new());
    for m in modules.values() {
        if m.text.contains("singledispatch") {
            names.visit_body(&m.ast.body);
        }
    }
    names.0
}

impl Dispatchers {
    pub(super) fn of(
        modules: &BTreeMap<String, ParsedModule>,
        scopes: &[Scope],
        enums: &EnumIndex,
    ) -> Dispatchers {
        let mut out = Dispatchers::default();
        let names = |m: &ParsedModule| m.text.contains("singledispatch");
        if !modules.values().any(names) {
            return out;
        }
        // Names bound to a dispatcher (`show = singledispatch(base)`).
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        let is_maker = |module: &str, e: &Expr| {
            let full = dotted(e).and_then(|p| enums.resolve(module, &p));
            full.is_some_and(|f| makes_dispatcher(&f))
        };
        for (name, m) in modules.iter().filter(|(_, m)| names(m)) {
            for s in effective_body(&m.ast.body) {
                let Stmt::Assign(a) = s else { continue };
                if let ([Expr::Name(to)], Expr::Call(c)) = (a.targets.as_slice(), &*a.value)
                    && is_maker(name, &c.func)
                    && let [Expr::Name(f)] = &*c.arguments.args
                {
                    let full = enums.resolve(name, &[f.id.as_str()]);
                    let full = full.unwrap_or_else(|| format!("{name}.{}", f.id));
                    out.registered.entry(full.clone()).or_default();
                    values.insert(format!("{name}.{}", to.id), full);
                }
            }
        }
        let defs = || {
            scopes.iter().filter_map(|s| {
                let m = modules.get(&s.module)?;
                match scope_root(&m.ast, s)? {
                    AnyNodeRef::StmtFunctionDef(d) if !d.decorator_list.is_empty() => {
                        Some((s, m, d))
                    }
                    _ => None,
                }
            })
        };
        for (s, m, d) in defs() {
            let mut all = d.decorator_list.iter();
            if names(m) && all.any(|d| is_maker(&s.module, &d.expression)) {
                out.registered.entry(s.symbol.clone()).or_default();
            }
        }
        if out.registered.is_empty() {
            return out;
        }
        let known: std::collections::BTreeSet<String> = out.registered.keys().cloned().collect();
        // The dispatcher `e` names in the class or function `around`.
        let named = |module: &str, around: &str, e: &Expr| -> Option<String> {
            let parts = dotted(e)?;
            let full = enums.resolve(module, &parts);
            let inner = [
                format!("{around}.{}", parts.join(".")),
                full.unwrap_or_default(),
            ];
            inner.into_iter().find_map(|f| {
                let f = values.get(&f).cloned().unwrap_or(f);
                known.contains(&f).then_some(f)
            })
        };
        let functions: std::collections::BTreeSet<&str> = scopes
            .iter()
            .filter(|s| {
                let root = modules.get(&s.module).and_then(|m| scope_root(&m.ast, s));
                matches!(root, Some(AnyNodeRef::StmtFunctionDef(_)))
            })
            .map(|s| s.symbol.as_str())
            .collect();
        let at = |r: ruff_text_size::TextRange| [r.start().to_u32(), r.end().to_u32()];
        for (s, _, d) in defs() {
            let around = s.symbol.rsplit_once('.').map_or("", |(o, _)| o);
            for d in d.decorator_list.iter().rev() {
                let Some(to) = register_of(&d.expression) else {
                    continue;
                };
                if let Some(to) = named(&s.module, around, to) {
                    out.add(
                        to,
                        Registered {
                            module: s.module.clone(),
                            at: at(d.expression.range()),
                            function: Some(s.symbol.clone()),
                            imported: !functions.contains(around),
                        },
                    );
                }
            }
        }
        // `show.register(str, f)` and `show.register(str)(f)`.
        struct Calls<'m> {
            found: Vec<(&'m ExprCall, bool)>,
            in_function: bool,
        }
        impl<'m> Visitor<'m> for Calls<'m> {
            fn visit_stmt(&mut self, s: &'m Stmt) {
                let around = self.in_function;
                self.in_function |= s.is_function_def_stmt();
                walk_stmt(self, s);
                self.in_function = around;
            }
            // What decorates a function is found with it.
            fn visit_decorator(&mut self, _: &'m ruff_python_ast::Decorator) {}
            fn visit_expr(&mut self, e: &'m Expr) {
                if let Expr::Call(c) = e
                    && (register_of(&c.func).is_some() && c.func.is_call_expr()
                        || register_of(e).is_some() && c.arguments.args.len() > 1)
                {
                    self.found.push((c, self.in_function));
                }
                walk_expr(self, e);
            }
        }
        for (name, m) in modules
            .iter()
            .filter(|(_, m)| m.text.contains(".register("))
        {
            let mut calls = Calls {
                found: Vec::new(),
                in_function: false,
            };
            calls.visit_body(&m.ast.body);
            for (c, in_function) in calls.found {
                let head = match &*c.func {
                    Expr::Call(inner) => &inner.func,
                    _ => &c.func,
                };
                let to = register_of(head).and_then(|to| named(name, "", to));
                let (Some(to), Some(f)) = (to, c.arguments.args.last()) else {
                    continue;
                };
                let given = dotted(f).map(|p| {
                    let full = enums.resolve(name, &p);
                    full.unwrap_or_else(|| format!("{name}.{}", p.join(".")))
                });
                out.add(
                    to,
                    Registered {
                        module: name.clone(),
                        at: at(c.range()),
                        function: given.filter(|f| functions.contains(f.as_str())),
                        imported: !in_function,
                    },
                );
            }
        }
        out.values = values.into_iter().filter(|(k, v)| k != v).collect();
        for (to, all) in &mut out.registered {
            // Its own module runs first.
            let own = to.as_str();
            all.sort_by_key(|r| {
                let first = own.strip_prefix(r.module.as_str());
                let own = first.is_some_and(|rest| rest.starts_with('.'));
                (!own, r.module.clone(), r.at)
            });
        }
        out
    }

    fn add(&mut self, to: String, r: Registered) {
        if let Some(f) = &r.function {
            let of = self.of.entry(f.clone()).or_default();
            if !of.contains(&to) {
                of.push(to.clone());
            }
        }
        self.registered.entry(to).or_default().push(r);
    }

    /// What is registered with the dispatcher made of the function
    /// `symbol`; `None` when it is not one.
    pub fn registered(&self, symbol: &str) -> Option<&[Registered]> {
        self.registered.get(symbol).map(Vec::as_slice)
    }

    /// The functions a call of `symbol` may run besides itself.
    pub fn functions(&self, symbol: &str) -> impl Iterator<Item = &str> {
        let all = self.registered(symbol).unwrap_or_default();
        all.iter().filter_map(|r| r.function.as_deref())
    }

    /// The dispatchers whose calls may run `symbol`.
    pub fn dispatchers(&self, symbol: &str) -> &[String] {
        self.of.get(symbol).map_or(&[], Vec::as_slice)
    }

    /// The function the name `full` is a dispatcher of.
    pub fn value(&self, full: &str) -> Option<&str> {
        self.values.get(full).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.registered.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.registered.keys().map(String::as_str)
    }
}
