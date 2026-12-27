//! The methods the analyzed code gives to all loggers.
//!
//! ```python
//! class Log(logging.Logger):
//!     def success(self, msg): ...
//!
//! logging.setLoggerClass(Log)
//! logging.getLogger(__name__).success("done")   # Log.success
//! ```
//!
//! What `logging.getLogger` gives is made by code outside the analyzed one,
//! so nothing says that its `success` is `Log.success`. A class given to
//! `logging.setLoggerClass` is read as if its methods were put on
//! `logging.Logger` itself, which other programs do (`logging.Logger.trace =
//! trace`): the statements are added at the end of the module's text, like
//! the imports of `lazy`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use serde::{Deserialize, Serialize};

use super::enums::{EnumIndex, dotted, import_aliases, is_package, not_imported_by_product};
use super::{ParsedModule, effective_body};

/// The class every logger is of, unless the program sets another.
pub const LOGGER: &str = "logging.Logger";

/// What `logging.Logger` has itself.
const OWN: &[&str] = &[
    "_cache",
    "_log",
    "addFilter",
    "addHandler",
    "callHandlers",
    "critical",
    "debug",
    "disabled",
    "error",
    "exception",
    "fatal",
    "filter",
    "filters",
    "findCaller",
    "getChild",
    "getChildren",
    "getEffectiveLevel",
    "handle",
    "handlers",
    "hasHandlers",
    "info",
    "isEnabledFor",
    "level",
    "log",
    "makeRecord",
    "manager",
    "name",
    "parent",
    "propagate",
    "removeFilter",
    "removeHandler",
    "root",
    "setLevel",
    "warn",
    "warning",
];

/// Whether `f` is `logging.setLoggerClass`, by its last name.
fn sets_class(f: &Expr) -> bool {
    dotted(f).is_some_and(|p| p.last() == Some(&"setLoggerClass"))
}

/// The classes given to `setLoggerClass` in statements of their own, with
/// whether that is code of a function.
#[derive(Default)]
struct Given<'m> {
    found: Vec<(&'m Expr, bool)>,
    in_function: bool,
}

impl<'m> StatementVisitor<'m> for Given<'m> {
    fn visit_stmt(&mut self, s: &'m Stmt) {
        if let Stmt::Expr(e) = s
            && let Expr::Call(c) = e.value.as_ref()
            && sets_class(&c.func)
            && let [class] = &*c.arguments.args
        {
            self.found.push((class, self.in_function));
        }
        let around = self.in_function;
        self.in_function |= matches!(s, Stmt::FunctionDef(_));
        walk_stmt(self, s);
        self.in_function = around;
    }
}

/// The statements that put the methods of such classes on `logging.Logger`,
/// by the module that sets the class.
pub(super) fn lines(modules: &BTreeMap<String, ParsedModule>) -> BTreeMap<String, String> {
    let mut given = Vec::new();
    for (name, m) in modules {
        if m.text.contains("setLoggerClass(") && !not_imported_by_product(name) {
            let mut all = Given::default();
            all.visit_body(&m.ast.body);
            given.extend(
                all.found
                    .into_iter()
                    .map(|(c, inside)| (name, m, c, inside)),
            );
        }
    }
    // Set once, when the module is imported: all loggers made after that are
    // of the class. A program that sets it back has loggers of both.
    let for_all = matches!(given.as_slice(), [(.., false)]);
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (name, m, class, _) in given {
        let Some(parts) = dotted(class) else { continue };
        let mut aliases = BTreeMap::new();
        for s in effective_body(&m.ast.body) {
            aliases.extend(import_aliases(name, is_package(m), s));
        }
        let own = format!("{name}.{}", parts.join("."));
        let full = match aliases.get(parts[0]) {
            Some(base) => std::iter::once(base.as_str())
                .chain(parts[1..].iter().copied())
                .collect::<Vec<_>>()
                .join("."),
            None => own,
        };
        let methods = methods_of(modules, &full);
        let wanted = methods
            .iter()
            .filter(|n| for_all || !OWN.contains(&n.as_str()))
            .collect::<Vec<_>>();
        if wanted.is_empty() {
            continue;
        }
        let text = out.entry(name.clone()).or_default();
        let logging = match aliases.iter().find(|(_, full)| *full == "logging") {
            Some((alias, _)) => alias.as_str(),
            None => {
                if !text.contains("import logging\n") {
                    text.push_str("import logging\n");
                }
                "logging"
            }
        };
        for n in wanted {
            let _ = writeln!(text, "{logging}.Logger.{n} = {}.{n}", parts.join("."));
        }
    }
    out
}

/// The methods the body of the class `full` defines, without those Python
/// calls itself.
fn methods_of(modules: &BTreeMap<String, ParsedModule>, full: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Some((module, class)) = full.rsplit_once('.') else {
        return out;
    };
    let Some(m) = modules.get(module) else {
        return out;
    };
    for s in effective_body(&m.ast.body) {
        let Stmt::ClassDef(c) = s else { continue };
        if c.name.id.as_str() != class {
            continue;
        }
        for s in &c.body {
            if let Stmt::FunctionDef(f) = s
                && f.decorator_list.is_empty()
                && !f.name.id.starts_with("__")
            {
                out.insert(f.name.id.to_string());
            }
        }
    }
    out
}

/// What module-level code makes a method of `logging.Logger`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LoggerMethod {
    /// The functions, by full name: several when modules set it to
    /// different ones, and nothing says which was the last.
    pub functions: Vec<String>,
    /// It is also set to a value without a name (`Logger.trace = lambda ...`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
}

impl LoggerMethod {
    /// The one function all loggers have under this name.
    pub fn only(&self) -> Option<&String> {
        match self.functions.as_slice() {
            [f] if !self.unnamed => Some(f),
            _ => None,
        }
    }
}

/// The functions module-level code puts on `logging.Logger`, by the name of
/// the method (`logging.Logger.trace = trace`, `setattr(logging.Logger,
/// "trace", trace)`).
pub(super) fn methods(
    modules: &BTreeMap<String, ParsedModule>,
    index: &EnumIndex,
) -> BTreeMap<String, LoggerMethod> {
    let mut out: BTreeMap<String, LoggerMethod> = BTreeMap::new();
    for (name, m) in modules {
        if !m.text.contains("logging") || not_imported_by_product(name) {
            continue;
        }
        let of_logger = |e: &Expr| match e {
            Expr::Call(c) => {
                c.arguments.is_empty()
                    && dotted(&c.func)
                        .and_then(|p| index.resolve(name, &p))
                        .is_some_and(|f| f == "logging.getLoggerClass")
            }
            e => dotted(e)
                .and_then(|p| index.resolve(name, &p))
                .is_some_and(|f| f == LOGGER),
        };
        for s in effective_body(&m.ast.body) {
            let (method, value) = match s {
                Stmt::Assign(a) => match a.targets.as_slice() {
                    [Expr::Attribute(t)] if of_logger(&t.value) => {
                        (t.attr.as_str(), a.value.as_ref())
                    }
                    _ => continue,
                },
                Stmt::Expr(e) => match e.value.as_ref() {
                    Expr::Call(c) if matches!(c.func.as_ref(), Expr::Name(n) if n.id.as_str() == "setattr") => {
                        match &*c.arguments.args {
                            [of, Expr::StringLiteral(n), value] if of_logger(of) => {
                                (n.value.to_str(), value)
                            }
                            _ => continue,
                        }
                    }
                    _ => continue,
                },
                _ => continue,
            };
            let Some(parts) = dotted(value) else {
                out.entry(method.to_owned()).or_default().unnamed = true;
                continue;
            };
            let full = index
                .resolve(name, &parts)
                .unwrap_or_else(|| format!("{name}.{}", parts.join(".")));
            let known = &mut out.entry(method.to_owned()).or_default().functions;
            if !known.contains(&full) {
                known.push(full);
            }
        }
    }
    out
}
