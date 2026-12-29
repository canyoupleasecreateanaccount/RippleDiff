//! Texts for a parameter the code matches with a regular expression
//! (`NAME.match(text)`, `re.search(r"v(\d+)", line)`): most other texts only
//! show what it does with a text that does not match.

use super::*;
use crate::languages::python::regex;

/// Most texts made of one expression and for one parameter.
const OF_ONE: usize = 3;
const MOST: usize = 6;

/// A regular expression as it is written, with its flags.
#[derive(Clone)]
struct Written<'a> {
    pattern: &'a Expr,
    flags: Option<&'a Expr>,
}

struct Read<'a> {
    /// The parameter, and the names bound to it or to a part of it.
    names: HashSet<String>,
    /// The expressions it is matched with: written in the call, or the name
    /// of a compiled one.
    found: Vec<(Option<Written<'a>>, &'a Expr)>,
}

impl Read<'_> {
    /// `text`, `text.strip()`, `text[:19]`, `str(text)`
    fn is_it(&self, e: &Expr) -> bool {
        match e {
            Expr::Name(n) => self.names.contains(n.id.as_str()),
            Expr::Subscript(s) => self.is_it(&s.value),
            Expr::BoolOp(b) => b.values.first().is_some_and(|x| self.is_it(x)),
            Expr::Call(c) => match c.func.as_ref() {
                Expr::Attribute(a) => self.is_it(&a.value),
                Expr::Name(f) if matches!(f.id.as_str(), "str" | "enumerate" | "reversed") => {
                    c.arguments.args.first().is_some_and(|a| self.is_it(a))
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn bind(&mut self, target: &Expr) {
        match target {
            Expr::Name(n) => {
                self.names.insert(n.id.to_string());
            }
            // `for number, line in enumerate(lines)`
            Expr::Tuple(t) => {
                if let Some(last) = t.elts.last() {
                    self.bind(last);
                }
            }
            _ => {}
        }
    }
}

/// `re.compile(pattern, flags)`
fn compiled(e: &Expr) -> Option<Written<'_>> {
    let Expr::Call(c) = e else { return None };
    let is_compile = match c.func.as_ref() {
        Expr::Attribute(a) => {
            a.attr.as_str() == "compile"
                && matches!(a.value.as_ref(), Expr::Name(m) if m.id.as_str() == "re")
        }
        _ => false,
    };
    let pattern = c.arguments.args.first()?;
    is_compile.then(|| Written {
        pattern,
        flags: (c.arguments.args.get(1))
            .or_else(|| c.arguments.find_keyword("flags").map(|k| &k.value)),
    })
}

impl<'a> Visitor<'a> for Read<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(a) if self.is_it(&a.value) => a.targets.iter().for_each(|t| self.bind(t)),
            Stmt::For(s) if self.is_it(&s.iter) => self.bind(&s.target),
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(c) = expr
            && let Expr::Attribute(a) = c.func.as_ref()
        {
            let args = &c.arguments.args;
            let of_module = matches!(a.value.as_ref(), Expr::Name(m) if m.id.as_str() == "re");
            // Where the text stands after the expression.
            let at = match a.attr.as_str() {
                "match" | "search" | "fullmatch" | "findall" | "finditer" | "split" => Some(0),
                "sub" | "subn" => Some(1),
                _ => None,
            };
            if let Some(at) = at
                && let Some(text) = args.get(at + usize::from(of_module))
                && self.is_it(text)
            {
                if of_module && let Some(pattern) = args.first() {
                    let flags = c.arguments.find_keyword("flags").map(|k| &k.value);
                    let flags = flags.or_else(|| args.get(at + 2).filter(|_| at == 0));
                    let written = Written { pattern, flags };
                    // `re.match(NAME, text)` of a compiled one too.
                    self.found.push((Some(written), pattern));
                } else if !of_module {
                    self.found.push((compiled(&a.value), &a.value));
                }
            }
        }
        walk_expr(self, expr);
    }
}

/// `re.I | re.VERBOSE`
fn flags_of(e: Option<&Expr>) -> Option<u32> {
    let Some(e) = e else { return Some(0) };
    match e {
        Expr::BinOp(b) if b.op == Operator::BitOr => {
            Some(flags_of(Some(&b.left))? | flags_of(Some(&b.right))?)
        }
        Expr::Attribute(a) => match a.attr.as_str() {
            "I" | "IGNORECASE" => Some(regex::IGNORECASE),
            "M" | "MULTILINE" => Some(regex::MULTILINE),
            "S" | "DOTALL" => Some(regex::DOTALL),
            "U" | "UNICODE" => Some(regex::UNICODE),
            "X" | "VERBOSE" => Some(regex::VERBOSE),
            "A" | "ASCII" => Some(regex::ASCII),
            _ => None,
        },
        _ => None,
    }
}

/// The text of a pattern written as literals and names of texts.
fn text_of(e: &Expr, named: &dyn Fn(&Expr) -> Option<String>) -> Option<String> {
    match e {
        Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
        Expr::BinOp(b) if b.op == Operator::Add => {
            Some(text_of(&b.left, named)? + &text_of(&b.right, named)?)
        }
        Expr::Name(_) | Expr::Attribute(_) => named(e),
        _ => None,
    }
}

/// What the texts for a parameter are made of.
#[derive(Default)]
pub(super) struct Texts {
    /// Texts the expressions match.
    pub(super) made: Vec<Value>,
    /// The expressions themselves, which are no texts to try.
    pub(super) patterns: Vec<String>,
}

/// Texts for a parameter that `users` (functions with the name it has there)
/// match with regular expressions.
pub(super) fn texts(
    users: &[(&StmtFunctionDef, String)],
    module: &str,
    envs: &[&dyn SimEnv],
) -> Texts {
    let mut out = Texts::default();
    let mut all: Vec<Vec<String>> = Vec::new();
    for (def, param) in users {
        let mut read = Read {
            names: HashSet::from_iter([param.clone()]),
            found: Vec::new(),
        };
        read.visit_body(&def.body);
        let literal = |e: &Expr| match e {
            Expr::StringLiteral(s) => Some(s.value.to_str().to_owned()),
            _ => None,
        };
        let named = |e: &Expr| date_texts::bound(e, def, module, envs, &literal);
        let made = |w: Written<'_>| Some((text_of(w.pattern, &named)?, flags_of(w.flags)?));
        for (written, name) in read.found {
            let of_name = |e: &Expr| compiled(e).and_then(&made);
            let found = (written.and_then(&made))
                .or_else(|| date_texts::bound(name, def, module, envs, &of_name));
            let Some((pattern, flags)) = found else {
                continue;
            };
            if !out.patterns.contains(&pattern) {
                all.push(regex::samples(&pattern, flags));
                out.patterns.push(pattern);
            }
        }
    }
    // One text of each expression first.
    for at in 0..OF_ONE {
        for text in all.iter().filter_map(|of_one| of_one.get(at)) {
            push(&mut out.made, Value::str(text));
        }
    }
    out.made.truncate(MOST);
    out
}
