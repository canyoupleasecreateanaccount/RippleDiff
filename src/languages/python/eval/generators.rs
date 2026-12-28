//! The protocol of generators beyond iteration: what one returns, and
//! `send()` and `throw()`.
//!
//! A generator runs when it is called, as if every `yield` gave `None`
//! (see `run_generator`). `send(x)` is thus `next()` for a generator that
//! does not look at what it is sent; for one that does, the run ahead of
//! time was not Python's, and the run of the caller stops.

use std::cell::RefCell;
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt};

use super::value::{self, Value};
use super::{Abort, Interp, R, Val};

/// The exception `twisted.internet.defer.returnValue()` raises.
pub(super) const RETURN_VALUE: &str = "_DefGen_Return";

/// Whether the body of a generator function uses the value of a `yield`
/// (`x = yield`), or hands what is sent on (`yield from`).
pub(super) fn reads_sent(body: &[Stmt]) -> bool {
    struct V(bool);
    impl Visitor<'_> for V {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            match stmt {
                Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
                Stmt::Expr(e) if let Expr::Yield(y) = e.value.as_ref() => {
                    if let Some(v) = &y.value {
                        self.visit_expr(v);
                    }
                }
                _ => walk_stmt(self, stmt),
            }
        }
        fn visit_expr(&mut self, e: &Expr) {
            match e {
                Expr::Yield(_) | Expr::YieldFrom(_) => self.0 = true,
                Expr::Lambda(_) => {}
                _ => walk_expr(self, e),
            }
        }
    }
    let mut v = V(false);
    v.visit_body(body);
    v.0
}

impl Interp<'_> {
    /// The `StopIteration` of a generator at its end, with what it returned.
    pub(super) fn generator_ended(&mut self, g: &Rc<RefCell<value::GenState>>) -> Abort {
        let returned = g.borrow_mut().take_returned();
        let exc = "StopIteration".to_owned();
        let args = match &returned {
            Some(Value::None) => {
                return Abort::Raise {
                    exc,
                    msg: String::new(),
                };
            }
            Some(v) => vec![v.clone()],
            None => Vec::new(),
        };
        let held = value::exception_with_args(&exc, args);
        let mut msg = String::new();
        match (&returned, &held) {
            (Some(v), _) => {
                if let Ok(Some(text)) = self.str_of(v, false) {
                    msg = text;
                }
            }
            (None, Value::Object(o)) => {
                for name in ["args", "value"] {
                    o.set_unknown(name, "what this generator returned is not known".into());
                }
            }
            (None, _) => {}
        }
        self.user_raise = Some((exc.clone(), msg.clone(), Some(held)));
        Abort::Raise { exc, msg }
    }

    /// `g.send(x)` and `g.throw(e)` of a generator of the analyzed code.
    pub(super) fn generator_method(
        &mut self,
        g: &Rc<RefCell<value::GenState>>,
        method: &str,
        args: &[Val],
    ) -> R<Option<Val>> {
        let (started, over, reads) = {
            let g = g.borrow();
            if g.kind.is_some() {
                return Ok(None);
            }
            (g.pos > 0, g.pos > g.items.len(), g.reads_sent)
        };
        let stopped = |why: &str| Err(Abort::Budget(why.to_owned()));
        let ("send", [sent]) = (method, args) else {
            return stopped("throw() into a generator is outside the simulation subset");
        };
        match sent {
            Some(Value::None) => {}
            Some(_) if !started => {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: "can't send non-None value to a just-started generator".into(),
                });
            }
            _ if reads && !over => {
                return stopped(
                    "send() to a generator that uses what it is sent is outside the simulation subset",
                );
            }
            None if !started => return Ok(Some(None)),
            _ => {}
        }
        let pulled = g.borrow_mut().pull();
        match pulled {
            Ok(Some(item)) => Ok(Some(Some(item))),
            Ok(None) => Err(self.generator_ended(g)),
            Err(flow) => self.flow(flow).map(Some),
        }
    }
}
