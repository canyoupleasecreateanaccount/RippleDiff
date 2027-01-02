//! Texts for a parameter the code reads as a date or a time
//! (`datetime.fromisoformat(text)`, `datetime.strptime(text, "%d.%m.%Y")`):
//! any other text only shows the error of the parser.

use super::*;
use crate::languages::python::dates::{Date, DateTime, strftime};

/// The times texts are made of: a leap day, and the last second of a year.
const TIMES: [(i64, i64, i64, i64, i64, i64, i64); 2] = [
    (2024, 2, 29, 9, 5, 30, 250_000),
    (2023, 12, 31, 23, 59, 59, 0),
];

/// Most other texts tried for such a parameter.
const OTHERS: usize = 2;

/// How a function reads the text.
#[derive(PartialEq)]
enum Form {
    Date,
    DateTime,
    Time,
    /// The format given to `strptime`, as written.
    As(Expr),
}

struct Read<'a> {
    param: &'a str,
    /// The attribute of it that is read so (`file.start_date`).
    attr: Option<&'a str>,
    forms: Vec<Form>,
}

impl Read<'_> {
    /// `text`, `text.strip()`, `text[:19]`
    fn is_it(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(n) => self.attr.is_none() && n.id.as_str() == self.param,
            Expr::Attribute(a) if self.attr.is_some() => {
                self.attr == Some(a.attr.as_str())
                    && matches!(&*a.value, Expr::Name(n) if n.id.as_str() == self.param)
            }
            Expr::Subscript(s) => s.slice.is_slice_expr() && self.is_it(&s.value),
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Attribute(a) => self.is_it(&a.value),
                Expr::Name(f) if f.id.as_str() == "str" => {
                    c.arguments.args.first().is_some_and(|a| self.is_it(a))
                }
                _ => false,
            },
            _ => false,
        }
    }
}

/// How `date.fromisoformat(x)` or `datetime.strptime(x, format)` reads `x`.
fn form_of(method: &ast::ExprAttribute, c: &ast::ExprCall) -> Option<Form> {
    let of = match method.value.as_ref() {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.id.as_str(),
        _ => "",
    };
    match (method.attr.id.as_str(), c.arguments.args.get(1)) {
        ("fromisoformat", None) if of == "time" => Some(Form::Time),
        ("fromisoformat", None) if of == "date" => Some(Form::Date),
        ("fromisoformat", None) => Some(Form::DateTime),
        ("strptime", Some(format)) => Some(Form::As(format.clone())),
        _ => None,
    }
}

/// The texts of [`TIMES`] in a form, the format as `named` gives it.
fn written(form: &Form, named: impl FnOnce(&Expr) -> Option<String>) -> Vec<Value> {
    let format = match form {
        Form::Date => Some("%Y-%m-%d".to_owned()),
        Form::DateTime => Some("%Y-%m-%dT%H:%M:%S".to_owned()),
        Form::Time => Some("%H:%M:%S".to_owned()),
        Form::As(e) => named(e),
    };
    // With a zone the text gives a value this program does not compute
    // with, but it is one the code takes.
    let Some(format) = format.map(|f| f.replace("%z", "+0000").replace("%Z", "UTC")) else {
        return Vec::new();
    };
    let text = |(year, month, day, hour, minute, second, micro)| {
        let day = Date::new(year, month, day).ok()?;
        let time = DateTime::new(day, hour, minute, second, micro).ok()?;
        strftime(time, &format).map(|t| Value::str(&t))
    };
    TIMES.into_iter().filter_map(text).collect()
}

/// The texts the call reads as dates (`date.fromisoformat(row["day"])`),
/// where the format is written in it, and what it reads.
pub(super) fn of_call(c: &ast::ExprCall) -> Option<(&Expr, Vec<Value>)> {
    let Expr::Attribute(method) = c.func.as_ref() else {
        return None;
    };
    let form = form_of(method, c)?;
    let texts = written(&form, |e| match e {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        _ => None,
    });
    let mut read = c.arguments.args.first()?;
    // `row["day"].strip()`
    while let Expr::Call(inner) = read
        && let Expr::Attribute(a) = inner.func.as_ref()
        && a.attr.id.as_str() != "get"
    {
        read = &a.value;
    }
    (!texts.is_empty()).then_some((read, texts))
}

impl Visitor<'_> for Read<'_> {
    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Call(c) = expr
            && let Expr::Attribute(a) = c.func.as_ref()
            && c.arguments.args.first().is_some_and(|x| self.is_it(x))
        {
            let known = |f: &Form| self.forms.contains(f);
            let form = form_of(a, c).filter(|f| !known(f));
            self.forms.extend(form);
        }
        walk_expr(self, expr);
    }
}

/// What `pick` takes of the values the name `e` (`DATE_FORMAT`,
/// `self.FORMAT`) is bound to: in the function, in its module, or in the
/// module it is imported from.
pub(super) fn bound<T>(
    e: &Expr,
    def: &StmtFunctionDef,
    module: &str,
    envs: &[&dyn SimEnv],
    pick: &dyn Fn(&Expr) -> Option<T>,
) -> Option<T> {
    struct Bound<'n, T> {
        name: &'n str,
        pick: &'n dyn Fn(&Expr) -> Option<T>,
        found: Option<T>,
    }
    impl<T> Visitor<'_> for Bound<'_, T> {
        fn visit_stmt(&mut self, stmt: &Stmt) {
            let (targets, value) = match stmt {
                Stmt::Assign(a) => (a.targets.as_slice(), Some(a.value.as_ref())),
                Stmt::AnnAssign(a) => (std::slice::from_ref(a.target.as_ref()), a.value.as_deref()),
                _ => (&[][..], None),
            };
            let named = |t: &Expr| match t {
                Expr::Name(n) => n.id.as_str() == self.name,
                Expr::Attribute(a) => a.attr.as_str() == self.name,
                _ => false,
            };
            if self.found.is_none()
                && let Some(value) = value
                && targets.iter().any(named)
            {
                self.found = (self.pick)(value);
            }
            walk_stmt(self, stmt);
        }
    }
    let name = match e {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) => a.attr.id.as_str(),
        _ => return None,
    };
    let within = |body: &[Stmt], name: &str| {
        let mut bound = Bound {
            name,
            pick,
            found: None,
        };
        bound.visit_body(body);
        bound.found
    };
    within(&def.body, name).or_else(|| {
        envs.iter().find_map(|env| {
            let here = env.parsed_module(module)?;
            within(&here.ast.body, name).or_else(|| {
                // Imported from another module.
                let full = env.enums().resolve(module, &[name])?;
                let (of, name) = full.rsplit_once('.')?;
                within(&env.parsed_module(of)?.ast.body, name)
            })
        })
    })
}

/// The text a format is: written in the call, or what the name it is given
/// by is bound to.
fn format_text(
    e: &Expr,
    def: &StmtFunctionDef,
    module: &str,
    envs: &[&dyn SimEnv],
) -> Option<String> {
    let literal = |e: &Expr| match e {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        _ => None,
    };
    literal(e).or_else(|| bound(e, def, module, envs, &literal))
}

/// Texts of dates for a parameter, or for the attribute `attr` of one, that
/// one of `users` (functions with the name it has there) reads as one; empty
/// when none does.
pub(super) fn texts(
    users: &[(&StmtFunctionDef, String)],
    attr: Option<&str>,
    module: &str,
    envs: &[&dyn SimEnv],
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for (def, param) in users {
        let mut read = Read {
            param,
            attr,
            forms: Vec::new(),
        };
        read.visit_body(&def.body);
        for form in read.forms {
            for text in written(&form, |e| format_text(e, def, module, envs)) {
                push(&mut out, text);
            }
        }
    }
    out
}

/// Leaves a few texts in `values` for what the code reads as a date: any
/// other text is refused.
pub(super) fn few_others(values: &mut Vec<Value>) {
    let mut others = 0;
    values.retain(|v| {
        others += usize::from(matches!(v, Value::Str(_)));
        !matches!(v, Value::Str(_)) || others <= OTHERS
    });
}

/// `values` with `dates` before them.
pub(super) fn in_front(mut values: Vec<Value>, dates: Vec<Value>) -> Vec<Value> {
    if dates.is_empty() {
        return values;
    }
    few_others(&mut values);
    values.retain(|v| !dates.iter().any(|d| d.same(v)));
    [dates, values].concat()
}
