//! Imports a run was told not to work: `try: import a; from b import C;
//! except ImportError: pass` leaves all its names unbound, also the one the
//! index knows as `a`, so that a run does not use a module it has not.

use ruff_python_ast::{ExceptHandler, Stmt};

use super::{Frame, Interp, handles_import_error, imported_in_try};
use crate::languages::python::value::Value;

/// The modules `?import NAME works` is answered no for.
pub(super) fn refused_by<'a>(
    stubs: impl IntoIterator<Item = (&'a String, &'a Value)>,
) -> Vec<String> {
    (stubs.into_iter())
        .filter(|(_, answer)| !answer.truthy())
        .filter_map(|(key, _)| key.strip_prefix("?import ")?.strip_suffix(" works"))
        .map(str::to_owned)
        .collect()
}

/// Whether the statements import one of `modules`.
fn imports_one(body: &[Stmt], modules: &[String]) -> bool {
    let one = |name: &str| modules.iter().any(|m| m == name);
    body.iter().any(|st| match st {
        Stmt::Import(i) => i.names.iter().any(|a| one(a.name.as_str())),
        Stmt::ImportFrom(i) if i.level == 0 => i.module.as_ref().is_some_and(|m| one(m.as_str())),
        Stmt::If(s) => {
            imports_one(&s.body, modules)
                || (s.elif_else_clauses.iter()).any(|c| imports_one(&c.body, modules))
        }
        _ => false,
    })
}

/// Whether a `try:` in `body` that imports one of `modules`, and goes on
/// without it, is what binds `name`.
fn left_unbound(body: &[Stmt], name: &str, modules: &[String]) -> bool {
    body.iter().any(|st| match st {
        Stmt::Try(t) => {
            let caught = t.handlers.iter().any(|h| {
                let ExceptHandler::ExceptHandler(h) = h;
                handles_import_error(h.type_.as_deref())
            });
            caught
                && imports_one(&t.body, modules)
                && imported_in_try(std::slice::from_ref(st), name).is_some()
        }
        Stmt::If(s) => {
            left_unbound(&s.body, name, modules)
                || (s.elif_else_clauses.iter()).any(|c| left_unbound(&c.body, name, modules))
        }
        _ => false,
    })
}

impl<'s> Interp<'s> {
    /// Whether the module of `f` imports `name` in a `try:` that this run
    /// was told to fail.
    pub(super) fn import_refused(&self, f: &Frame<'s>, name: &str) -> bool {
        !self.missing_modules.is_empty()
            && left_unbound(&f.module.ast.body, name, &self.missing_modules)
    }
}
