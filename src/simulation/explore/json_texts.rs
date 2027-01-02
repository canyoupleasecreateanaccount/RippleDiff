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

/// What a function parses of some text, and where it keeps what comes out.
#[derive(Default)]
struct Parsed {
    /// The names that hold the text, or a line of it.
    texts: Vec<String>,
    /// What a file holds (`path.read_text()`) is such a text.
    files: bool,
    /// Functions that return what they parsed.
    parsers: Vec<String>,
    /// A text is parsed.
    any: bool,
    /// What comes out is returned.
    returned: bool,
    /// The names its value is bound to.
    names: Vec<String>,
    /// The keys read from it right away (`json.loads(text)["id"]`).
    keys: Vec<String>,
}

impl Parsed {
    /// The text, also cut (`text.strip()`) or in lines (`splitlines()`).
    fn is_text(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(n) => self.texts.iter().any(|t| t == n.id.as_str()),
            Expr::Call(c) => matches!(c.func.as_ref(), Expr::Attribute(a) if {
                match a.attr.as_str() {
                    "read_text" | "read_bytes" => self.files,
                    _ => self.is_text(&a.value),
                }
            }),
            _ => false,
        }
    }

    /// `json.loads(text)`, `load_config()`
    fn parses_it(&self, e: &Expr) -> bool {
        let Expr::Call(c) = e else { return false };
        let name = match c.func.as_ref() {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return false,
        };
        parses(c, &|e| self.is_text(e)) || self.parsers.iter().any(|p| p == name)
    }

    fn holds(&self, e: &Expr) -> bool {
        self.parses_it(e)
            || matches!(e, Expr::Name(n) if self.names.iter().any(|m| m == n.id.as_str()))
    }

    fn bind(&mut self, target: &Expr, value: &Expr, each: bool) {
        let Expr::Name(n) = target else { return };
        let to = match (self.is_text(value), !each && self.parses_it(value)) {
            (true, _) => &mut self.texts,
            (_, true) => &mut self.names,
            _ => return,
        };
        if !to.iter().any(|t| t == n.id.as_str()) {
            to.push(n.id.to_string());
        }
    }

    /// JSON of what `def` reads from what it parses.
    fn shapes(&self, def: &StmtFunctionDef, lits: &Literals, envs: &[&dyn SimEnv]) -> Vec<Value> {
        let mut out = Vec::new();
        for name in &self.names {
            let shape = nested::of_body(def, name);
            let made = nested::values(&shape, None, name, lits, envs, MOST_SHAPES);
            out.extend(made.iter().filter_map(as_json));
        }
        if !self.keys.is_empty() {
            let all = self.keys.iter().map(|k| (k.clone(), 1.into()));
            out.push(serde_json::Value::Object(all.collect()));
        }
        out.iter().map(|j| Value::str(&j.to_string())).collect()
    }
}

impl Visitor<'_> for Parsed {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Assign(a) => {
                for target in &a.targets {
                    self.bind(target, &a.value, false);
                }
            }
            Stmt::AnnAssign(a) => {
                if let Some(value) = &a.value {
                    self.bind(&a.target, value, false);
                }
            }
            Stmt::For(f) => self.bind(&f.target, &f.iter, true),
            Stmt::Return(r) => {
                self.returned |= r.value.as_ref().is_some_and(|v| self.holds(v));
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }
    fn visit_comprehension(&mut self, c: &ast::Comprehension) {
        self.bind(&c.target, &c.iter, true);
        ruff_python_ast::visitor::walk_comprehension(self, c);
    }
    fn visit_expr(&mut self, expr: &Expr) {
        // The loop of a comprehension is read before what it gives.
        let loops: &[ast::Comprehension] = match expr {
            Expr::ListComp(c) => &c.generators,
            Expr::SetComp(c) => &c.generators,
            Expr::DictComp(c) => &c.generators,
            Expr::Generator(c) => &c.generators,
            _ => &[],
        };
        for c in loops {
            self.bind(&c.target, &c.iter, true);
        }
        self.any |= self.parses_it(expr);
        if let Expr::Subscript(s) = expr
            && let Expr::StringLiteral(k) = s.slice.as_ref()
            && self.parses_it(&s.value)
        {
            let key = k.value.to_str().to_owned();
            if !self.keys.contains(&key) {
                self.keys.push(key);
            }
        }
        walk_expr(self, expr);
    }
}

/// The texts made from `shapes`, then an empty dict and an empty list.
fn with_empty(shapes: impl Iterator<Item = Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for v in shapes {
        if out.len() < MOST_SHAPES {
            push(&mut out, v);
        }
    }
    push(&mut out, Value::str("{}"));
    push(&mut out, Value::str("[]"));
    out
}

/// JSON texts for a parameter that one of `users` (functions with the name
/// it has there) parses; empty when none does.
pub(super) fn texts(
    users: &[(&StmtFunctionDef, String)],
    lits: &Literals,
    envs: &[&dyn SimEnv],
) -> Vec<Value> {
    let mut made: Vec<Value> = Vec::new();
    let mut any = false;
    for (def, param) in users {
        let mut parsed = Parsed {
            texts: vec![param.clone()],
            ..Parsed::default()
        };
        parsed.visit_body(&def.body);
        any |= parsed.any;
        made.extend(parsed.shapes(def, lits, envs));
    }
    match any {
        true => with_empty(made.into_iter()),
        false => Vec::new(),
    }
}

/// The text `v` as bytes.
pub(super) fn encoded(v: &Value) -> Value {
    match v {
        Value::Str(s) => Value::Bytes(s.to_string().into_bytes().into()),
        other => other.clone(),
    }
}

/// Whether a call of `callee` reads what a file holds.
pub(super) fn reads_file(callee: &str) -> bool {
    callee.starts_with("pathlib.")
        && (callee.ends_with(".read_text") || callee.ends_with(".read_bytes"))
}

/// JSON texts for what the functions `defs` read from files
/// (`json.loads(path.read_text())`), with the keys these functions read from
/// what comes out, also of one that only returns it; empty when none parses
/// it.
pub(super) fn of_files(
    defs: &[&StmtFunctionDef],
    lits: &Literals,
    envs: &[&dyn SimEnv],
) -> Vec<Value> {
    let read = |def: &StmtFunctionDef, parsers: Vec<String>| {
        let mut parsed = Parsed {
            files: true,
            parsers,
            ..Parsed::default()
        };
        parsed.visit_body(&def.body);
        parsed
    };
    let first: Vec<Parsed> = defs.iter().map(|d| read(d, Vec::new())).collect();
    if !first.iter().any(|p| p.any) {
        return Vec::new();
    }
    let parsers = defs.iter().zip(&first).filter(|(_, p)| p.returned);
    let parsers: Vec<String> = parsers.map(|(d, _)| d.name.id.to_string()).collect();
    let all = defs
        .iter()
        .map(|d| read(d, parsers.clone()).shapes(d, lits, envs));
    with_empty(all.flatten())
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
