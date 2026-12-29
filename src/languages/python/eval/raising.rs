//! Exceptions raised by code outside the analyzed one. A run does not know
//! what such a call raises, so it goes on with a value, and the `except`
//! clauses around it are not reached. A stub makes the call raise:
//! `"?requests.get()#1 raises requests.Timeout": true`. Explore gives such
//! stubs for the clauses the change is in (see `simulation::explore::reach`).
//!
//! A function of the analyzed code called in such a `try` may do so where the
//! tried inputs do not lead: `"?shop.load() raises shop.Missing": true` makes
//! the call raise before the function does anything.
//!
//! A `@contextmanager` function run as an entry gets the exceptions of the
//! body of a `with` the same way: `"?with m.guard() raises KeyError": true`.

use std::collections::BTreeMap;

use ruff_python_ast as ast;
use ruff_python_ast::Expr;
use ruff_text_size::Ranged;

use super::super::stdlib_exceptions::stdlib_exception;
use super::value::{self, Value};
use super::{Abort, Ctl, Frame, Interp, R, is_known_exception, is_os_error};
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

/// Whether `call` is known to raise `class`: such a call is tried before
/// the others in the same `try`.
pub fn is_likely(call: &str, class: &str) -> bool {
    let of_files = ["open()", "os.", "shutil.", "pathlib.", "socket."];
    match class.rsplit('.').next().unwrap_or(class) {
        "ValueError" | "JSONDecodeError" => call.contains("json"),
        "TypeError" => call.contains("json.dump"),
        "OSError" | "FileNotFoundError" | "PermissionError" | "FileExistsError"
        | "IsADirectoryError" | "NotADirectoryError" => {
            of_files.iter().any(|start| call.starts_with(start))
        }
        "CalledProcessError" | "TimeoutExpired" => call.starts_with("subprocess."),
        _ => false,
    }
}

/// What the changed `except` clauses of a `try` catch.
#[derive(Default)]
struct Catching {
    /// How deep the calls are at the `try`.
    depth: usize,
    /// The classes outside code can raise.
    outside: Vec<String>,
    /// Classes of the analyzed code.
    own: Vec<String>,
}

pub(super) struct Raising {
    /// Of each `try` that is being run and has changed `except` clauses.
    catching: Vec<Catching>,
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
    pub(super) fn enter_try(&mut self, f: &Frame<'s>, s: &ast::StmtTry, depth: usize) -> bool {
        let Some(code) = self.changed_code else {
            return false;
        };
        let mut classes = Catching {
            depth,
            ..Catching::default()
        };
        for h in s.handlers.iter().filter(|h| code.in_handler(h)) {
            let ast::ExceptHandler::ExceptHandler(h) = h;
            let types: Vec<&Expr> = match h.type_.as_deref() {
                None => {
                    classes.outside.push("Exception".to_owned());
                    continue;
                }
                Some(Expr::Tuple(t)) => t.elts.iter().collect(),
                Some(e) => vec![e],
            };
            for t in types {
                let text = &f.module.text[t.range()];
                let resolved = self.handler_class(f, text);
                let own = (resolved.as_deref())
                    .filter(|c| self.is_own_exception(c))
                    .map(str::to_owned);
                let (all, class) = match own {
                    Some(class) => (&mut classes.own, Some(class)),
                    None => (&mut classes.outside, self.raisable(resolved, text)),
                };
                if let Some(class) = class
                    && !all.contains(&class)
                {
                    all.push(class);
                }
            }
        }
        let catches = !(classes.outside.is_empty() && classes.own.is_empty());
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
        let catching = self.raising.catching.last();
        for class in catching.into_iter().flat_map(|c| &c.outside) {
            let room = match is_likely(&call, class) {
                true => 2 * LISTED,
                false => LISTED,
            };
            if fits(class) && self.raising.found.len() < room {
                let question = format!("?{call}{RAISES}{class}");
                if !self.raising.found.contains(&question) {
                    self.raising.found.push(question);
                }
            }
        }
        None
    }

    /// The function `symbol` of the analyzed code is called at `depth`: what
    /// a stub makes it raise. Else notes what it could raise in a `try`
    /// around the call.
    pub(super) fn raises_own(&mut self, symbol: &str, depth: usize) -> R<Option<Abort>> {
        let call = format!("{symbol}()");
        let given = self.raising.given.get(&call).and_then(|all| all.first());
        if let Some((class, key)) = given.cloned() {
            self.answered_about(std::slice::from_ref(&call), key);
            return match self.is_own_exception(&class) {
                true => self.own_exception(&class, &call, depth),
                false => Ok(Some(self.raised_outside(&class, &call))),
            };
        }
        let made = usize::from(symbol.ends_with(".__init__"));
        let near = |c: &&Catching| (c.depth + 1..=c.depth + 1 + made).contains(&depth);
        let catching = self.raising.catching.last().filter(near);
        let classes = catching.map(|c| c.own.iter().chain(&c.outside));
        let new: Vec<String> = (classes.into_iter().flatten())
            .map(|class| format!("?{call}{RAISES}{class}"))
            .filter(|q| !self.raising.found.contains(q))
            .collect();
        for question in new {
            if self.raising.found.len() < 2 * LISTED {
                self.raising.found.push(question);
            }
        }
        Ok(None)
    }

    /// A class of the analyzed code that is an exception.
    fn is_own_exception(&self, class: &str) -> bool {
        let of = self.snap.enums().record_def(class);
        of.is_some_and(|d| d.exception_base.is_some())
    }

    /// The body of the `with` that runs the `@contextmanager` function
    /// `symbol` as an entry: it does nothing, or raises what a stub says.
    /// Else notes what the changed `except` clauses around the `yield` catch.
    pub(super) fn empty_body(&mut self, symbol: &str, depth: usize) -> R<Ctl> {
        if self.raising.is_idle() || !self.is_contextmanager_fn(symbol) {
            return Ok(Ctl::Normal);
        }
        let body = format!("with {symbol}()");
        let given = self.raising.given.get(&body).and_then(|all| all.first());
        if let Some((class, key)) = given.cloned() {
            self.answered_about(std::slice::from_ref(&body), key);
            if !self.is_own_exception(&class) {
                return Err(self.raised_outside(&class, &body));
            }
            return match self.own_exception(&class, &body, depth)? {
                Some(raised) => Err(raised),
                None => Ok(Ctl::Blocked(format!("the {class} of {body} is not known"))),
            };
        }
        let catching = self.raising.catching.last();
        for class in catching
            .into_iter()
            .flat_map(|c| c.outside.iter().chain(&c.own))
        {
            let question = format!("?{body}{RAISES}{class}");
            if self.raising.found.len() < LISTED && !self.raising.found.contains(&question) {
                self.raising.found.push(question);
            }
        }
        Ok(Ctl::Normal)
    }

    /// The exception `class` of the analyzed code, made from what its
    /// constructor needs: values from outside.
    fn own_exception(&mut self, class: &str, call: &str, depth: usize) -> R<Option<Abort>> {
        let outside = |what: &str| Some(value::external_object(&format!("{call}.{what}")));
        let snap = self.snap;
        let init = snap.enums().find_method(class, "__init__");
        let args = match init.and_then(|(symbol, _)| snap.function(&symbol)) {
            None => vec![outside("error")],
            Some((def, _, _)) => {
                let p = &def.parameters;
                let named = p.posonlyargs.iter().chain(&p.args).skip(1);
                (named.filter(|x| x.default.is_none()))
                    .map(|x| outside(x.parameter.name.id.as_str()))
                    .collect()
            }
        };
        let Some(o) = self.construct_plain(class, args, Vec::new(), depth + 1)? else {
            return Ok(None);
        };
        // A text that comes from outside is nothing the run computes.
        let marks = (self.first_cause.clone(), self.reason.clone());
        let msg = self.str_of(&o, false)?.unwrap_or_default();
        (self.first_cause, self.reason) = marks;
        self.user_raise = Some((class.to_owned(), msg.clone(), Some(o)));
        Ok(Some(Abort::Raise {
            exc: class.to_owned(),
            msg,
        }))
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
        // What the runs did until then is compared.
        self.code_raise = Some((class.to_owned(), msg.clone()));
        Abort::Raise {
            exc: class.to_owned(),
            msg,
        }
    }
}
