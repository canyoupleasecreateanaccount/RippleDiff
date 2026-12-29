//! Loops that end only when something outside stops them: `while True:`
//! around `time.sleep(5)`, `while self.running:`. A run would go round until
//! its steps are used up. A stub ends such a loop as an interrupt of the
//! program does: `"?while in app.monitor is interrupted": true` makes the
//! first outside call of the third pass raise `KeyboardInterrupt`, in an
//! `async def` `asyncio.CancelledError`. A loop that can also end itself
//! (`if job is None: break`) is interrupted only when it goes on for long.
//! Explore gives the stub where a run needs it.

use std::collections::BTreeSet;

use ruff_python_ast as ast;
use ruff_python_ast::visitor::{Visitor, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::Ranged;

use super::value::{self, Value};
use super::{Abort, Ctl, Frame, Interp, NodeKind, Provenance, R};
use crate::fast::HashMap;

/// The pass that is interrupted.
const PASS: u32 = 3;

/// The same, of a loop that may end itself.
const LATE: u32 = 60;

/// Passes of a loop that goes on after the interrupt.
const MOST: u32 = 12;

const START: &str = "?while in ";
const END: &str = " is interrupted";

/// The stub that interrupts the endless loops of the function `symbol`.
pub fn interrupts(symbol: &str) -> String {
    format!("{START}{symbol}{END}")
}

/// Whether `key` is such a stub.
pub fn is_interrupt(key: &str) -> bool {
    key.starts_with(START) && key.ends_with(END)
}

#[derive(Default)]
pub(super) struct Endless {
    /// Interrupt the loops of every function (see
    /// [`Interp::interrupt_loops`]).
    everywhere: bool,
    /// Functions whose loops the stubs interrupt.
    given: BTreeSet<String>,
    /// The function whose loop the next outside call interrupts, and whether
    /// that is an `async def`.
    armed: Option<(String, bool)>,
    /// Stubs of the loops that were interrupted.
    pub(super) interrupted: BTreeSet<String>,
}

/// The passes of a loop that may be interrupted.
pub(super) struct Passes {
    begun: u32,
    /// The one that is.
    last: u32,
    /// The loop can end itself, too.
    ends: bool,
}

impl Endless {
    pub(super) fn new(stubs: &HashMap<String, Value>) -> Endless {
        let of = |k: &String| Some(k.strip_prefix(START)?.strip_suffix(END)?.to_owned());
        let given = (stubs.iter()).filter(|(_, v)| v.truthy());
        Endless {
            given: given.filter_map(|(k, _)| of(k)).collect(),
            ..Endless::default()
        }
    }

    pub(super) fn is_armed(&self) -> bool {
        self.armed.is_some()
    }
}

impl<'s> Interp<'s> {
    /// Have every loop that ends only from outside be interrupted.
    pub fn interrupt_loops(&mut self) {
        self.endless.everywhere = true;
    }

    /// The passes of `s`, when it is a loop to interrupt.
    pub(super) fn passes_of(&self, f: &Frame<'s>, s: &ast::StmtWhile) -> Option<Passes> {
        let asked = self.endless.everywhere || self.endless.given.contains(&f.symbol);
        let ends = asked.then(|| end_of(s))??;
        Some(Passes {
            begun: 0,
            last: if ends { LATE } else { PASS },
            ends,
        })
    }

    /// Begins the next pass of such a loop: what ends it, if anything.
    pub(super) fn next_pass(&mut self, f: &Frame<'s>, passes: &mut Passes) -> R<Option<Ctl>> {
        passes.begun += 1;
        if passes.begun == passes.last {
            let def = self.snap.function(&f.symbol);
            let waits = def.is_some_and(|(def, ..)| def.is_async);
            self.endless.armed = Some((f.symbol.clone(), waits));
        }
        // It does nothing outside: interrupted all the same.
        if passes.begun == passes.last + 1
            && !passes.ends
            && let Some(raised) = self.interrupt()
        {
            return Err(raised);
        }
        let stub = interrupts(&f.symbol);
        let goes_on = passes.begun > passes.last + MOST && self.endless.interrupted.contains(&stub);
        Ok(goes_on.then(|| {
            Ctl::Blocked("a loop that goes on after an interrupt cannot be followed".into())
        }))
    }

    /// After such a loop.
    pub(super) fn loop_ended(&mut self) {
        self.endless.armed = None;
    }

    /// `v` is what an expression gave: what interrupts the loop around it,
    /// if it is the result of an outside call.
    pub(super) fn interrupted(&mut self, expr: &Expr, v: &Value) -> Option<Abort> {
        let Expr::Call(call) = expr else { return None };
        let outside = match v {
            Value::Object(o) => value::is_external(&o.class),
            // `time.sleep(5)`.
            Value::None => place(&call.func).is_some_and(|of| of.ends_with(&["sleep".into()])),
            _ => false,
        };
        outside.then(|| self.interrupt())?
    }

    fn interrupt(&mut self) -> Option<Abort> {
        let (symbol, waits) = self.endless.armed.take()?;
        let stub = interrupts(&symbol);
        self.answered_about(&[], stub.clone());
        self.endless.interrupted.insert(stub);
        let class = match waits {
            true => "asyncio.CancelledError",
            false => "KeyboardInterrupt",
        };
        let object = value::exception_with_args(class, Vec::new());
        self.user_raise = Some((class.to_owned(), String::new(), Some(object)));
        // What the runs did until then is compared.
        self.code_raise = Some((class.to_owned(), String::new()));
        Some(Abort::Raise {
            exc: class.to_owned(),
            msg: String::new(),
        })
    }

    /// Runs a `while` statement.
    pub(super) fn while_loop(
        &mut self,
        f: &mut Frame<'s>,
        s: &'s ast::StmtWhile,
        depth: usize,
    ) -> R<Ctl> {
        let mut passes = self.passes_of(f, s);
        let ran = self.passes(f, s, &mut passes, depth);
        if passes.is_some() {
            self.loop_ended();
        }
        ran
    }

    fn passes(
        &mut self,
        f: &mut Frame<'s>,
        s: &'s ast::StmtWhile,
        passes: &mut Option<Passes>,
        depth: usize,
    ) -> R<Ctl> {
        let mut broke = false;
        loop {
            if let Some(passes) = passes
                && let Some(end) = self.next_pass(f, passes)?
            {
                return Ok(end);
            }
            self.step()?;
            let id = self.id(f, "cond", s.test.range(), b'e');
            let v = self.eval(f, &s.test, depth);
            let v = match v {
                Ok(x) => self.truth_value(x),
                e => e,
            };
            let rec = match &v {
                Ok(x) => Ok(x.as_ref().map(|x| Value::Bool(x.truthy()))),
                Err(Abort::Raise { exc, msg }) => Err(Abort::Raise {
                    exc: exc.clone(),
                    msg: msg.clone(),
                }),
                Err(Abort::Budget(r)) => Err(Abort::Budget(r.clone())),
            };
            self.record(
                f,
                id,
                NodeKind::Condition,
                "while".into(),
                &rec,
                Provenance::Computed,
            );
            match v? {
                Some(x) if x.truthy() => {}
                Some(_) => break,
                None => {
                    return Ok(Ctl::Blocked(
                        "unknown loop condition: the loop cannot be followed".into(),
                    ));
                }
            }
            match self.block(f, &s.body, depth)? {
                Ctl::Normal | Ctl::Continue => {}
                Ctl::Break => {
                    broke = true;
                    break;
                }
                other => return Ok(other),
            }
        }
        if !broke {
            match self.block(f, &s.orelse, depth)? {
                Ctl::Normal => {}
                other => return Ok(other),
            }
        }
        Ok(Ctl::Normal)
    }
}

/// Of a loop with a test that stays as it is, whether a statement in it ends
/// it: a `break` or `return` outside `except` clauses.
fn end_of(s: &ast::StmtWhile) -> Option<bool> {
    let tested = match &*s.test {
        Expr::BooleanLiteral(b) => b.value.then_some(None),
        Expr::NumberLiteral(n) => {
            matches!(&n.value, ast::Number::Int(i) if *i != ast::Int::ZERO).then_some(None)
        }
        Expr::UnaryOp(u) if u.op == ast::UnaryOp::Not => place(&u.operand).map(Some),
        test => place(test).map(Some),
    }?;
    let mut ends = Ends {
        tested,
        found: false,
        set: false,
        inner: 0,
    };
    ends.visit_body(&s.body);
    (!ends.set).then_some(ends.found)
}

/// `running`, `self.running`.
fn place(e: &Expr) -> Option<Vec<String>> {
    match e {
        Expr::Name(n) => Some(vec![n.id.to_string()]),
        Expr::Attribute(a) => {
            let mut of = place(&a.value)?;
            of.push(a.attr.to_string());
            Some(of)
        }
        _ => None,
    }
}

/// Looks for what ends a loop.
struct Ends {
    tested: Option<Vec<String>>,
    found: bool,
    /// The loop sets what it tests, or gives items to who asks for them.
    set: bool,
    /// Loops around the statement, inside the loop.
    inner: u32,
}

impl<'a> Visitor<'a> for Ends {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::Break(_) => self.found |= self.inner == 0,
            Stmt::Return(_) => self.found = true,
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::While(ast::StmtWhile { body, orelse, .. })
            | Stmt::For(ast::StmtFor { body, orelse, .. }) => {
                self.inner += 1;
                self.visit_body(body);
                self.inner -= 1;
                self.visit_body(orelse);
            }
            // What an exception does ends the loop at the interrupt too.
            Stmt::Try(t) => {
                self.visit_body(&t.body);
                self.visit_body(&t.orelse);
                self.visit_body(&t.finalbody);
            }
            Stmt::Assign(a) => {
                self.set |= a.targets.iter().any(|t| self.sets(t));
                walk_stmt(self, s);
            }
            Stmt::AugAssign(a) => self.set |= self.sets(&a.target),
            _ => walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Yield(_) | Expr::YieldFrom(_) => self.set = true,
            Expr::Named(n) if self.sets(&n.target) => self.set = true,
            Expr::Lambda(_) => {}
            _ => ruff_python_ast::visitor::walk_expr(self, e),
        }
    }
}

impl Ends {
    /// Whether `target` is what the loop tests, or holds it.
    fn sets(&self, target: &Expr) -> bool {
        let Some(tested) = &self.tested else {
            return false;
        };
        match target {
            Expr::Tuple(t) => t.elts.iter().any(|t| self.sets(t)),
            Expr::List(l) => l.elts.iter().any(|t| self.sets(t)),
            Expr::Starred(s) => self.sets(&s.value),
            target => place(target).is_some_and(|p| tested.starts_with(&p)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(text: &str) -> Option<bool> {
        let parsed = ruff_python_parser::parse_module(text).unwrap();
        let Some(Stmt::While(s)) = parsed.syntax().body.first() else {
            unreachable!()
        };
        end_of(s)
    }

    #[test]
    fn loops_that_end_only_from_outside() {
        for text in [
            "while True:\n    a()\n    for x in b():\n        break\n",
            "while 1:\n    try:\n        a()\n    except E:\n        break\n",
            "while self.running:\n    a()\n",
            "while not stop:\n    f = lambda: 1\n    def g():\n        return 1\n",
        ] {
            assert_eq!(end(text), Some(false), "{text}");
        }
        for text in [
            "while True:\n    if a():\n        break\n",
            "while True:\n    for x in b():\n        return x\n",
        ] {
            assert_eq!(end(text), Some(true), "{text}");
        }
        for text in [
            "while self.running:\n    self.running = a()\n",
            "while x:\n    x, y = a()\n",
            "while n:\n    n -= 1\n",
            "while a():\n    b()\n",
            "while True:\n    yield a()\n",
            "while 0:\n    a()\n",
        ] {
            assert_eq!(end(text), None, "{text}");
        }
    }
}
