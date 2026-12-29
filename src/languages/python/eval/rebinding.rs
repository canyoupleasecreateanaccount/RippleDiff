//! The values of module-level names that the import binds to a function and
//! then again (`show = traced(show)`, a second `def show`).

use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::value::{FuncVal, Value};
use super::{AtImport, Frame, Interp, R, Val, assigned_value};
use crate::languages::python::rebinding::{To, used_names};
use crate::languages::python::{ParsedModule, effective_body};

/// The binding of a class name that holds what the decorators of the class
/// gave.
const DECORATED: usize = usize::MAX;

/// The function `symbol`, with what its decorators made of it or `raw`.
pub(super) fn function(symbol: &str, raw: bool) -> Value {
    Value::Func(std::rc::Rc::new(FuncVal {
        symbol: symbol.to_owned(),
        captured: Vec::new(),
        bound: None,
        raw,
        lambda: None,
        partial: Vec::new(),
        partial_kwargs: Vec::new(),
        attrs: Default::default(),
    }))
}

impl<'s> Interp<'s> {
    /// The name bound more than once that `parts` reads in `f`, and which
    /// of its bindings.
    pub(super) fn bound_again(&self, f: &Frame<'s>, parts: &[&str]) -> Option<(String, usize)> {
        let index = self.snap.enums();
        let rebound = &index.rebound;
        if rebound.is_empty() && index.dispatch.is_empty() && index.made_by_code.is_empty() {
            return None;
        }
        let (first, rest) = parts.split_first()?;
        let mut own = None;
        if rest.is_empty() {
            let own = own.insert(format!("{}.{first}", f.module_name));
            let given = f.imports.get(*first).map(String::as_str);
            let given = given.or_else(|| index.alias(&f.module_name, first));
            let mut names = [Some(own.as_str()), given].into_iter().flatten();
            if let Some(copy) = names.find_map(|n| rebound.copy(n)) {
                return Some(copy.clone());
            }
        }
        let full = self.resolve_in(f, parts).or(own)?;
        if index
            .record_def(&full)
            .is_some_and(|r| r.runs_decorators && !r.kept_by_decorators)
        {
            return Some((full, DECORATED));
        }
        let last = index.last_binding(&full)?;
        (!self.module_state.contains_key(&full)).then_some((full, last))
    }

    /// What the binding `i` of `full` gives it.
    pub(super) fn binding_value(&mut self, full: &str, i: usize, depth: usize) -> R<Val> {
        let snap = self.snap;
        if i == DECORATED {
            return Ok(self.decorated_class(full));
        }
        // `show = singledispatch(base)`.
        if let Some(base) = snap.enums().dispatch.value(full) {
            if let Some(v) = self.decorated_objects.get(full) {
                return Ok(Some(v.clone()));
            }
            let base = function(base, false);
            let made = self.dispatcher("functools.singledispatch", base, depth)?;
            if let Some(v) = &made {
                self.decorated_objects.insert(full.to_owned(), v.clone());
            }
            return Ok(made);
        }
        let all = snap.enums().rebound.bindings(full);
        let Some(binding) = all.get(i) else {
            return Ok(None);
        };
        // The function it starts from and the calls applied to it so far.
        let from = all[..=i]
            .iter()
            .rposition(|b| !matches!(b.to, To::Wrapped(_)))
            .unwrap_or(0);
        if let To::Def(symbol) = &all[from].to {
            let left = snap.enums().rebound.wraps(symbol).len() - (i - from);
            if left == 0 {
                return Ok(Some(function(symbol, false)));
            }
            return match self.decorated_without(symbol, left, depth)? {
                Ok(v) => Ok(Some(v)),
                Err(text) => Ok(self.unknown(format!(
                    "decorator @{text} of {symbol} is outside the simulation subset"
                ))),
            };
        }
        let key = match i + 1 == all.len() {
            true => full.to_owned(),
            false => format!("{full}@{i}"),
        };
        if let Some(v) = self.module_state.get(&key) {
            return Ok(v.clone());
        }
        if let Some(symbol) = self.import_bound.get(&key) {
            return Ok(Some(function(symbol, false)));
        }
        let Some((module_name, short)) = full.rsplit_once('.') else {
            return Ok(None);
        };
        let Some(module) = snap.parsed_module(module_name) else {
            return Ok(None);
        };
        let range = |at: [u32; 2]| TextRange::new(at[0].into(), at[1].into());
        let expr = match &binding.to {
            To::Value(at) | To::Wrapped(at) => assigned_value(&module.ast.body, range(*at)),
            To::Def(_) => None,
            To::Block(at) => {
                let body = effective_body(&module.ast.body);
                let Some(st) = body.into_iter().find(|s| s.range() == range(*at)) else {
                    return Ok(None);
                };
                match self.bound_by(&[st], module, module_name, short, depth)? {
                    None => None,
                    Some(None) => {
                        return match i {
                            0 => Ok(None),
                            i => self.binding_value(full, i - 1, depth),
                        };
                    }
                    Some(Some(AtImport::Value(e))) => Some(e),
                    Some(Some(AtImport::Import(path))) => {
                        let path = self.resolve_dotted(path);
                        if path == full {
                            return Ok(None);
                        }
                        return Ok(match self.symbol_value(&path, true, depth)? {
                            None if self.outside_code(&path) => self.external_name(&path),
                            v => v.flatten(),
                        });
                    }
                    Some(Some(AtImport::Def(d))) => {
                        if let Stmt::If(s) = st
                            && super::super::import_env_truth(&s.test).is_some()
                        {
                            self.notes.insert(super::by_environment(short));
                        }
                        let numbered = (2..).map(|n| format!("{full}#{n}"));
                        let symbols = std::iter::once(full.to_owned()).chain(numbered);
                        let found = symbols
                            .map_while(|s| Some((snap.function(&s)?.0, s)))
                            .find(|(def, _)| std::ptr::eq(*def, d));
                        return Ok(found.map(|(_, s)| {
                            let v = function(&s, false);
                            self.import_bound.insert(key, s);
                            v
                        }));
                    }
                }
            }
        };
        let Some(expr) = expr else {
            return Ok(None);
        };
        let around = self.bound_before(module_name, expr, binding.at, depth)?;
        let v = self.import_time_value(&key, module_name, short, module, expr, around, depth)?;
        if let Some(Some(v)) = v {
            return Ok(Some(v));
        }
        // No function of the analyzed code: as any other name.
        let last = i + 1 == all.len();
        if last && !all.iter().any(|b| matches!(b.to, To::Def(_))) {
            return Ok(self.module_value(full, depth)?.flatten());
        }
        Ok(self.unknown(format!(
            "what the import binds {full} to could not be followed"
        )))
    }

    /// The names `expr`, evaluated at `at` of its module, reads that a
    /// later statement binds again, with the values they have there.
    pub(super) fn bound_before(
        &mut self,
        module: &str,
        expr: &Expr,
        at: u32,
        depth: usize,
    ) -> R<Vec<(String, Val)>> {
        let rebound = &self.snap.enums().rebound;
        let mut out = Vec::new();
        if rebound.is_empty() || rebound.in_module(module).next().is_none() {
            return Ok(out);
        }
        for name in used_names(expr) {
            let full = format!("{module}.{name}");
            let Some(i) = rebound.before(&full, at) else {
                continue;
            };
            if i + 1 < rebound.bindings(&full).len() {
                let v = self.binding_value(&full, i, depth)?;
                out.push((name.to_owned(), v));
            }
        }
        Ok(out)
    }

    /// What is applied to the function `symbol`, the outermost first: its
    /// decorators and the calls of later statements (`f = traced(f)`).
    pub(super) fn decorators(&self, symbol: &str) -> Vec<&'s Expr> {
        let snap = self.snap;
        let Some((def, _, module)) = snap.function(symbol) else {
            return Vec::new();
        };
        let mut out: Vec<&'s Expr> = Vec::new();
        for at in snap.enums().rebound.wraps(symbol).iter().rev() {
            out.extend(wrapper_at(module, *at));
        }
        out.extend(def.decorator_list.iter().map(|d| &d.expression));
        out
    }
}

/// `traced` of `f = traced(f)`, whose call is at `at`.
fn wrapper_at(module: &ParsedModule, at: [u32; 2]) -> Option<&Expr> {
    let range = TextRange::new(at[0].into(), at[1].into());
    match assigned_value(&module.ast.body, range)? {
        Expr::Call(ast::ExprCall { func, .. }) => Some(func),
        _ => None,
    }
}
