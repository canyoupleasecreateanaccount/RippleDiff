//! Values for `*args` that a function reads by position (`args[0]`,
//! `first, second = args`, `len(args) == 2`). Without any it fails for
//! every other input.

use std::collections::BTreeSet;

use ruff_python_ast::{CmpOp, UnaryOp};

use super::*;

/// Most values `*args` gets.
const MOST: usize = 8;
/// Most different numbers of them.
const SIZES: usize = 3;

/// The name of the parameter that gathers further positional arguments in
/// both versions of `entry`, with the tuples to try for it. `None` when the
/// code asks for none of them in particular.
pub(super) fn values(
    envs: [&dyn SimEnv; 2],
    entry: &str,
    lits: &Literals,
    any: bool,
) -> Option<(String, Vec<Value>)> {
    let gathers = |env: &dyn SimEnv| {
        let (def, ..) = env.function(entry)?;
        Some(def.parameters.vararg.as_ref()?.name.id.to_string())
    };
    let name = gathers(envs[0]).filter(|n| gathers(envs[1]).as_ref() == Some(n))?;
    let mut asked = Asked {
        name: &name,
        sizes: BTreeSet::new(),
    };
    for (def, ..) in envs.iter().filter_map(|e| e.function(entry)) {
        asked.visit_body(&def.body);
    }
    let sizes = asked.sizes.into_iter().rev().filter(|n| *n <= MOST);
    // The largest number first: enough for whatever the code reads.
    let sizes: Vec<usize> = sizes.take(SIZES).collect();
    let most = *sizes.first()?;
    let declared = envs.iter().find_map(|env| {
        let (def, ..) = env.function(entry)?;
        let annotation = def.parameters.vararg.as_ref()?.annotation.as_deref();
        telling(annotation_type(*env, env.module_of(entry)?, annotation))
    });
    let typed = declared
        .filter(|ty| !any || reach::finite(Some(ty), || true))
        .and_then(|ty| candidates(Some(&ty), lits, most, &envs))
        .filter(|values| !values.is_empty());
    let item = |i: usize| match &typed {
        Some(values) => values[i % values.len()].clone(),
        None => external_input(&format!("{name}[{i}]")),
    };
    let mut out: Vec<Value> = (sizes.iter())
        .map(|&n| Value::tuple((0..n).map(item).collect()))
        .collect();
    out.push(Value::tuple(Vec::new()));
    out.dedup_by(|a, b| a.same(b));
    Some((name, out))
}

/// How many further arguments the code reads or asks for.
struct Asked<'n> {
    name: &'n str,
    sizes: BTreeSet<usize>,
}

impl Asked<'_> {
    fn is_it(&self, e: &Expr) -> bool {
        matches!(e, Expr::Name(n) if n.id.as_str() == self.name)
    }
}

fn number(e: &Expr) -> Option<usize> {
    let Expr::NumberLiteral(n) = e else {
        return None;
    };
    usize::try_from(n.value.as_int()?.as_u64()?).ok()
}

impl<'e> Visitor<'e> for Asked<'_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        if let Stmt::Assign(a) = stmt
            && self.is_it(&a.value)
        {
            for target in &a.targets {
                let parts = match target {
                    Expr::Tuple(t) => &t.elts,
                    Expr::List(l) => &l.elts,
                    _ => continue,
                };
                let starred = parts.iter().any(Expr::is_starred_expr);
                self.sizes.insert(parts.len() - usize::from(starred));
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'e Expr) {
        match expr {
            Expr::Subscript(s) if self.is_it(&s.value) => {
                let last = match s.slice.as_ref() {
                    Expr::UnaryOp(u) if u.op == UnaryOp::USub => number(&u.operand),
                    slice => number(slice).map(|n| n + 1),
                };
                self.sizes.extend(last);
            }
            Expr::Compare(c) => {
                let is_len = |e: &Expr| {
                    matches!(e, Expr::Call(call)
                        if matches!(call.func.as_ref(), Expr::Name(f) if f.id.as_str() == "len")
                            && matches!(&*call.arguments.args, [one] if self.is_it(one)))
                };
                if let ([op], [left, right]) = (&*c.ops, &*c.operands) {
                    let (len_left, n) = match (is_len(left), is_len(right)) {
                        (true, _) => (true, number(right)),
                        (_, true) => (false, number(left)),
                        _ => (true, None),
                    };
                    // One number for which it holds.
                    self.sizes.extend(n.map(|n| match (op, len_left) {
                        (CmpOp::Gt, true) | (CmpOp::Lt, false) | (CmpOp::NotEq, _) => n + 1,
                        (CmpOp::Lt, true) | (CmpOp::Gt, false) => n.saturating_sub(1),
                        _ => n,
                    }));
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}
