//! Exceptions raised by code outside the analyzed one. A run does not know
//! what such a call raises, so it goes on with a value, and the `except`
//! clauses around it are not reached. A stub makes the call raise:
//! `"?requests.get()#1 raises requests.Timeout": true`. Explore gives such
//! stubs for the clauses the change is in (see `simulation::explore::reach`).

use std::collections::BTreeMap;

use ruff_python_ast as ast;
use ruff_python_ast::Expr;
use ruff_text_size::Ranged;

use super::super::stdlib_exceptions::stdlib_exception;
use super::value::{self, Value};
use super::{Abort, Frame, Interp, is_known_exception, is_os_error};
use crate::fast::HashMap;

/// Questions one run lists.
const LISTED: usize = 24;

const RAISES: &str = " raises ";

/// The outside call and the exception of the question `key`, when it is
/// whether the call raises the exception.
pub fn raised_by(key: &str) -> Option<(&str, &str)> {
    let (call, class) = key.strip_prefix('?')?.rsplit_once(RAISES)?;
    let named = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    (class.chars().all(named) && class.starts_with(|c: char| c.is_alphabetic() || c == '_'))
        .then_some((call, class))
}

pub(super) struct Raising {
    /// What the changed `except` clauses catch of each `try` that is being
    /// run and has some.
    catching: Vec<Vec<String>>,
    /// The questions that would bring a run to these clauses.
    pub(super) found: Vec<String>,
    /// What the stubs make an outside call raise, with their names.
    given: BTreeMap<String, Vec<(String, String)>>,
}

impl Raising {
    pub(super) fn new(stubs: &HashMap<String, Value>) -> Raising {
        let mut given: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        let mut keys: Vec<&String> = (stubs.iter())
            .filter(|(k, v)| k.starts_with('?') && v.truthy())
            .map(|(k, _)| k)
            .collect();
        keys.sort();
        for key in keys {
            if let Some((call, class)) = raised_by(key) {
                let of_call = given.entry(call.to_owned()).or_default();
                of_call.push((class.to_owned(), key.clone()));
            }
        }
        Raising {
            catching: Vec::new(),
            found: Vec::new(),
            given,
        }
    }

    /// The stub that makes reading `name['key']` raise `KeyError`.
    pub(super) fn key_error(&self, name: &str, key: &str) -> Option<String> {
        if self.given.is_empty() {
            return None;
        }
        let given = (self.given).get(&format!("{name}[{}]", Value::str(key)))?;
        let missing = |class: &str| matches!(class, "KeyError" | "LookupError");
        let found = given.iter().find(|(class, _)| missing(class));
        found.map(|(_, stub)| stub.clone())
    }

    pub(super) fn is_idle(&self) -> bool {
        self.catching.is_empty() && self.given.is_empty()
    }
}

impl<'s> Interp<'s> {
    /// Enters the body of a `try`; whether [`Self::leave_try`] is to be
    /// called after it.
    pub(super) fn enter_try(&mut self, f: &Frame<'s>, s: &ast::StmtTry) -> bool {
        let Some(code) = self.changed_code else {
            return false;
        };
        let mut classes = Vec::new();
        for h in s.handlers.iter().filter(|h| code.in_handler(h)) {
            let ast::ExceptHandler::ExceptHandler(h) = h;
            let types: Vec<&Expr> = match h.type_.as_deref() {
                None => {
                    classes.push("Exception".to_owned());
                    continue;
                }
                Some(Expr::Tuple(t)) => t.elts.iter().collect(),
                Some(e) => vec![e],
            };
            for t in types {
                let text = &f.module.text[t.range()];
                if let Some(class) = self.raisable(self.handler_class(f, text), text)
                    && !classes.contains(&class)
                {
                    classes.push(class);
                }
            }
        }
        let catches = !classes.is_empty();
        if catches {
            self.raising.catching.push(classes);
        }
        catches
    }

    pub(super) fn leave_try(&mut self) {
        self.raising.catching.pop();
    }

    /// The exception written as `text` in an `except` clause, when code
    /// outside the analyzed one can raise it.
    fn raisable(&self, resolved: Option<String>, text: &str) -> Option<String> {
        let name = match resolved.as_deref().unwrap_or(text) {
            "IOError" | "EnvironmentError" | "socket.error" | "select.error" | "os.error" => {
                "OSError"
            }
            "BaseException" => "Exception",
            name => name.strip_prefix("<builtin>.").unwrap_or(name),
        };
        let own = self.snap.enums().record_def(name).is_some();
        let outside = is_known_exception(name)
            && !matches!(
                name,
                "StopIteration" | "StopAsyncIteration" | "GeneratorExit"
            )
            || stdlib_exception(name).is_some()
            || resolved.is_some() && self.outside_code(name);
        (outside && !own).then(|| name.to_owned())
    }

    /// `v` is what `expr` gave: what outside code made it raise instead, if
    /// a stub says so. Else notes what it could raise.
    pub(super) fn raises_outside(&mut self, expr: &Expr, v: &Value) -> Option<Abort> {
        let fits = |class: &str| match expr {
            Expr::Call(_) => true,
            Expr::Subscript(_) => matches!(
                class,
                "KeyError" | "IndexError" | "LookupError" | "TypeError" | "Exception"
            ),
            Expr::Attribute(_) => class == "AttributeError",
            _ => false,
        };
        let Value::Object(o) = v else { return None };
        if !value::is_external(&o.class) || !fits("Exception") && !fits("AttributeError") {
            return None;
        }
        let call = value::question_label(o);
        if let Some(of_call) = self.raising.given.get(&call)
            && let Some((class, key)) = of_call.iter().find(|(class, _)| fits(class)).cloned()
        {
            self.answered_about(std::slice::from_ref(&call), key);
            return Some(self.raised_outside(&class, &call));
        }
        for class in self.raising.catching.last().into_iter().flatten() {
            if fits(class) && self.raising.found.len() < LISTED {
                let question = format!("?{call}{RAISES}{class}");
                if !self.raising.found.contains(&question) {
                    self.raising.found.push(question);
                }
            }
        }
        None
    }

    /// The exception `class` that `call` raises: what it holds comes from
    /// outside.
    fn raised_outside(&mut self, class: &str, call: &str) -> Abort {
        let outside = |what: &str| value::external_object(&format!("{call}.{what}"));
        let object = if !is_known_exception(class) {
            let v = value::external_object(&format!("{class}({call})"));
            value::note_exception_args(&v, class, Vec::new());
            v
        } else if is_os_error(class) {
            value::exception_with_args(class, vec![outside("errno"), outside("strerror")])
        } else if class.starts_with("Unicode") {
            let v = value::exception_with_args(class, Vec::new());
            if let Value::Object(o) = &v {
                o.set_unknown("args", format!("what the {class} of {call} holds"));
            }
            v
        } else {
            value::exception_with_args(class, vec![outside("error")])
        };
        let msg = String::new();
        self.user_raise = Some((class.to_owned(), msg.clone(), Some(object)));
        Abort::Raise {
            exc: class.to_owned(),
            msg,
        }
    }
}
