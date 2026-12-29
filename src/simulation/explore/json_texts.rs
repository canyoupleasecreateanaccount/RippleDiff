//! Texts for a parameter the code reads as JSON (`json.loads(text)`): with
//! the keys it reads from what comes out. Any other text only shows the
//! error of the parser.

use super::*;

/// Most texts with keys tried for one parameter.
const MOST_SHAPES: usize = 4;

/// Whether `c` is `json.loads(x)`, for an `x` that `is_it` accepts.
pub(super) fn parses(c: &ast::ExprCall, is_it: &dyn Fn(&Expr) -> bool) -> bool {
    matches!(c.func.as_ref(), Expr::Attribute(a)
        if a.attr.as_str() == "loads"
            && matches!(a.value.as_ref(), Expr::Name(m) if m.id.as_str() == "json"))
        && c.arguments.args.first().is_some_and(is_it)
}

/// What `param` is read as in a function.
#[derive(Default)]
struct Parsed<'a> {
    param: &'a str,
    /// It is parsed.
    any: bool,
    /// The names its value is bound to.
    names: Vec<String>,
}

impl Parsed<'_> {
    /// `json.loads(text)`, also of `text.strip()`.
    fn parses_it(&self, e: &Expr) -> bool {
        let is_param = |e: &Expr| match e {
            Expr::Name(n) => n.id.as_str() == self.param,
            Expr::Call(c) => matches!(c.func.as_ref(), Expr::Attribute(a)
                if matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.param)),
            _ => false,
        };
        matches!(e, Expr::Call(c) if parses(c, &is_param))
    }
}

impl Visitor<'_> for Parsed<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        let bound = match stmt {
            Stmt::Assign(a) => match a.targets.as_slice() {
                [Expr::Name(n)] => Some((n, a.value.as_ref())),
                _ => None,
            },
            Stmt::AnnAssign(a) => match (a.target.as_ref(), a.value.as_deref()) {
                (Expr::Name(n), Some(v)) => Some((n, v)),
                _ => None,
            },
            _ => None,
        };
        if let Some((n, value)) = bound
            && self.parses_it(value)
        {
            self.names.push(n.id.to_string());
        }
        walk_stmt(self, stmt);
    }
    fn visit_expr(&mut self, expr: &Expr) {
        self.any |= self.parses_it(expr);
        walk_expr(self, expr);
    }
}

/// JSON texts for a parameter that one of `users` (functions with the name
/// it has there) parses; empty when none does.
pub(super) fn texts(
    users: &[(&StmtFunctionDef, String)],
    lits: &Literals,
    envs: &[&dyn SimEnv],
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut any = false;
    for (def, param) in users {
        let mut parsed = Parsed {
            param,
            ..Parsed::default()
        };
        parsed.visit_body(&def.body);
        any |= parsed.any;
        for name in &parsed.names {
            let shape = nested::of_body(def, name);
            for shape in nested::values(&shape, None, name, lits, envs, MOST_SHAPES) {
                if out.len() < MOST_SHAPES
                    && let Some(j) = as_json(&shape)
                {
                    push(&mut out, Value::str(&j.to_string()));
                }
            }
        }
    }
    if any {
        push(&mut out, Value::str("{}"));
        push(&mut out, Value::str("[]"));
    }
    out
}

/// The JSON of a value made of plain ones.
pub(super) fn as_json(v: &Value) -> Option<serde_json::Value> {
    use serde_json::Value as Json;
    Some(match v {
        Value::None => Json::Null,
        Value::Bool(b) => Json::from(*b),
        Value::Int(i) => Json::from(*i),
        Value::Float(f) => Json::from(*f),
        Value::Str(s) => Json::from(s.to_string()),
        Value::List(l) => Json::Array(l.borrow().iter().map(as_json).collect::<Option<_>>()?),
        Value::Tuple(l) => Json::Array(l.iter().map(as_json).collect::<Option<_>>()?),
        Value::Dict(d) => {
            let entry = |(k, v): &(Value, Value)| match k {
                Value::Str(k) => Some((k.to_string(), as_json(v)?)),
                _ => None,
            };
            Json::Object(d.borrow().iter().map(entry).collect::<Option<_>>()?)
        }
        _ => return None,
    })
}
