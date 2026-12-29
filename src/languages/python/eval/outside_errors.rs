//! Exceptions of classes outside the analyzed code that the code raises
//! itself (`raise HTTPException(404)`, `raise err`). The object is a value
//! from outside, named by its class and by what it was made with.

use std::fmt::Write;

use ruff_python_ast as ast;
use ruff_python_ast::Expr;

use super::super::stdlib_exceptions::{has_plain_text, stdlib_exception};
use super::value::{self, Value};
use super::{
    Frame, Interp, R, SPREAD, Val, arguments_text, as_str, dotted, exception_name, http_error_text,
    http_phrase, is_known_exception, is_placeholder_value, same_outside_class, shadowed,
};

/// Keywords that give the text of an exception.
const TEXTS: &[&str] = &["message", "msg", "detail", "description"];

/// The parameters exceptions of the standard library keep as attributes.
const KEPT: &[(&str, &str)] = &[
    (
        "subprocess.CalledProcessError",
        "returncode cmd output stderr",
    ),
    ("subprocess.TimeoutExpired", "cmd timeout output stderr"),
    ("json.JSONDecodeError", "msg doc pos"),
    ("json.decoder.JSONDecodeError", "msg doc pos"),
];

/// The class that made the outside value `label` (`lib.Failed('x')#1`), when
/// the value is the object itself and nothing taken from it.
fn made_by(label: &str) -> Option<&str> {
    let (class, given) = label.split_once('(')?;
    let last = class.rsplit('.').next()?;
    let name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    if !class.chars().all(name) || !last.starts_with(|c: char| c.is_uppercase()) {
        return None;
    }
    let (mut depth, mut quote, mut escaped) = (1, None, false);
    for (at, c) in given.char_indices() {
        match (c, quote) {
            _ if escaped => escaped = false,
            ('\\', Some(_)) => escaped = true,
            (c, Some(q)) if c == q => quote = None,
            (_, Some(_)) => {}
            ('\'' | '"', None) => quote = Some(c),
            ('(', None) => depth += 1,
            (')', None) => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            let rest = given[at + 1..].trim_start_matches('#');
            return rest.chars().all(|c| c.is_ascii_digit()).then_some(class);
        }
    }
    None
}

impl<'s> Interp<'s> {
    /// The full name of the class outside the analyzed code that `e` names;
    /// a class of the standard library counts too, one of `builtins` not.
    pub(super) fn outside_class(&self, f: &Frame<'s>, e: &Expr) -> Option<String> {
        let path = dotted(e)?;
        let held = shadowed(f, path[0]) && !f.imports.contains_key(path[0]);
        let full = if held {
            let Some(Value::Object(o)) = self.variable(f, path[0]) else {
                return None;
            };
            let label = value::placeholder_label(&o.class);
            let name = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
            if !value::is_external(&o.class) || !label.contains('.') || !label.chars().all(name) {
                return None;
            }
            let mut full = label.to_owned();
            for p in &path[1..] {
                let _ = write!(full, ".{p}");
            }
            full
        } else {
            self.resolve_in(f, &path)?
        };
        if stdlib_exception(&full).is_some() {
            return Some(full);
        }
        (self.outside_code(&full)
            && self.snap.enums().record_def(&full).is_none()
            && !is_known_exception(&full))
        .then_some(full)
    }

    /// Notes which class the exception named `exc` is of.
    pub(super) fn note_raised(&mut self, exc: &str, class: String) {
        self.raised_classes.insert(exc.to_owned(), class);
    }

    /// `raise C(...)` of a class outside the analyzed code: the text of the
    /// exception and the object. Every argument is evaluated once, as the
    /// call would.
    pub(super) fn outside_raise(
        &mut self,
        f: &mut Frame<'s>,
        c: &ast::ExprCall,
        class: &str,
        depth: usize,
    ) -> R<(String, Value)> {
        let saved = self.reason.clone();
        let mut args: Vec<Val> = Vec::new();
        for a in &c.arguments.args {
            let Expr::Starred(s) = a else {
                args.push(self.eval(f, a, depth)?);
                continue;
            };
            match self.eval(f, &s.value, depth)? {
                Some(v) if self.is_outside(&v) => {
                    args.push(self.external_text_as("*", "*", vec![v]));
                }
                Some(v) => match self.iterate(&v) {
                    Ok(items) => args.extend(items.into_iter().map(Some)),
                    Err(e) => args.push(self.flow(e)?),
                },
                None => args.push(None),
            }
        }
        let mut kwargs: Vec<(String, Val)> = Vec::new();
        for k in &c.arguments.keywords {
            let v = self.eval(f, &k.value, depth)?;
            match (&k.arg, v) {
                (Some(name), v) => kwargs.push((name.id.to_string(), v)),
                (None, Some(Value::Dict(d)))
                    if d.borrow().iter().all(|(k, _)| as_str(k).is_some()) =>
                {
                    for (k, v) in d.borrow().iter() {
                        let name = as_str(k).unwrap_or_default().to_owned();
                        kwargs.push((name, Some(v.clone())));
                    }
                }
                (None, v) => kwargs.push((SPREAD.to_owned(), v)),
            }
        }
        let http = class.ends_with("HTTPException");
        let text = if http {
            self.http_exception_text(f, c, &args, &kwargs)
        } else {
            let named = || {
                let of = |t: &str| {
                    let mut all = c.arguments.keywords.iter();
                    let k = all.find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == t))?;
                    let (_, v) = kwargs.iter().find(|(n, _)| n == t)?;
                    Some((&k.value, v))
                };
                TEXTS.iter().find_map(|t| of(t))
            };
            let first = c.arguments.args.first().zip(args.first());
            match first.or_else(named) {
                Some((e, v)) => self.text_shown(f, e, v),
                None => String::new(),
            }
        };
        let v = self.outside_error(class, &args, &kwargs);
        self.reason = saved;
        Ok((text, v))
    }

    /// The text of the argument `e` with the value `v`, for a reader.
    fn text_shown(&self, f: &Frame<'s>, e: &Expr, v: &Val) -> String {
        match (e, v) {
            (Expr::StringLiteral(s), _) => s.value.to_str().to_owned(),
            (_, Some(Value::Str(s))) => s.to_string(),
            (_, Some(v)) if !is_placeholder_value(v) => {
                value::to_str(v).unwrap_or_else(|| self.message_shown(f, e))
            }
            _ => self.message_shown(f, e),
        }
    }

    /// The object of an exception class outside the analyzed code.
    fn outside_error(&mut self, class: &str, args: &[Val], kwargs: &[(String, Val)]) -> Value {
        let given = format!("({})", arguments_text(args, kwargs));
        let origin = value::grown_label(class, &given).unwrap_or_else(|| format!("{class}(...)"));
        let v = value::external_named(&origin, &format!("{class}()"));
        let all = || args.iter().chain(kwargs.iter().map(|(_, v)| v));
        if all().any(Option::is_none) {
            let why = self.reason.clone().unwrap_or_default();
            self.given_unknown.entry(origin).or_insert(why);
        }
        // What is not known holds its place.
        let known = |v: &Val| {
            v.clone()
                .unwrap_or_else(|| Value::str(value::UNKNOWN_ARGUMENT))
        };
        let mut made: Vec<Value> = args.iter().map(known).collect();
        let pairs = kwargs.iter();
        made.extend(pairs.map(|(k, v)| Value::tuple(vec![Value::str(k), known(v)])));
        value::note_exception_args(&v, class, made);
        if all().flatten().any(|v| !value::described_by_text(v)) {
            value::set_opaque_args(&v, value::as_given(all().flatten().cloned().collect()));
        }
        v
    }

    /// The exception of a class of the standard library that has a text of
    /// its own (`subprocess.CalledProcessError(1, "ls")`), made with what
    /// `given` was: only the arguments are known.
    pub(super) fn stdlib_error(class: &str, given: &Value) -> Value {
        let v = value::exception_with_args(class, Vec::new());
        if let (Value::Object(o), Value::Object(given)) = (&v, given) {
            o.set_unknown("args", format!("what {class} keeps is not modeled"));
            let args = value::outside_init_args(given).unwrap_or_default();
            value::note_outside_init(o, class, args);
        }
        v
    }

    /// What such an exception keeps of its arguments (`e.returncode`).
    pub(super) fn stdlib_error_attr(o: &value::Object, name: &str) -> Option<Value> {
        let class = value::outside_init_class(o)?;
        let (_, parameters) = KEPT.iter().find(|(c, _)| *c == class)?;
        let name = if name == "stdout" { "output" } else { name };
        let at = parameters.split(' ').position(|p| p == name)?;
        let given = value::outside_init_args(o)?;
        let pair = |v: &Value| match v {
            Value::Tuple(kv) => match &kv[..] {
                [Value::Str(k), v] => Some((k.to_string(), v.clone())),
                _ => None,
            },
            _ => None,
        };
        // A tuple given by position is not told from a keyword.
        let by_position = given.iter().take_while(|v| pair(v).is_none()).count();
        let named = given[by_position..].iter().filter_map(pair);
        let v = if at < by_position {
            Some(given[at].clone())
        } else {
            let mut named = named.filter(|(k, _)| k == name).map(|(_, v)| v);
            named
                .next()
                .or_else(|| matches!(name, "output" | "stderr").then_some(Value::None))
        }?;
        (v != Value::str(value::UNKNOWN_ARGUMENT)).then_some(v)
    }

    /// The value `raise e` names, when `e` is no class.
    pub(super) fn raised_value(&mut self, f: &mut Frame<'s>, e: &Expr, depth: usize) -> R<Val> {
        if let Expr::Name(n) = e
            && shadowed(f, n.id.as_str())
        {
            return Ok(self.variable(f, n.id.as_str()));
        }
        if let Some(p) = dotted(e) {
            let own = |n: &String| self.snap.enums().record_def(n).is_some();
            let here = format!("{}.{}", f.module_name, p.join("."));
            let full = self.resolve_in(f, &p).filter(own);
            if let Some(class) = full.or(Some(here).filter(own)) {
                return Ok(Some(Value::Class(class.into())));
            }
            if let Some(class) = self.outside_class(f, e) {
                return Ok(match stdlib_exception(&class) {
                    Some(_) if has_plain_text(&class) => {
                        Some(value::exception_with_args(&class, Vec::new()))
                    }
                    Some(_) => None,
                    None => Some(self.outside_error(&class, &[], &[])),
                });
            }
            let name = exception_name(p[p.len() - 1]);
            if is_known_exception(name) {
                return Ok((p.len() == 1).then(|| Value::Class(name.into())));
            }
        }
        let saved = self.reason.clone();
        let v = self.eval(f, e, depth)?;
        self.reason = saved;
        Ok(v)
    }

    /// The exception `raise v` raises: of a class, a new object made
    /// without arguments.
    pub(super) fn raised_instance(&mut self, v: Val, depth: usize) -> R<Val> {
        let Some(Value::Class(c)) = &v else {
            return Ok(v);
        };
        let made = match self.snap.enums().record_def(c) {
            Some(r) => r.exception_base.is_some(),
            None => is_known_exception(exception_name(c)),
        };
        if !made {
            return Ok(v);
        }
        let saved = self.reason.clone();
        let object = self.call_value(&Value::Class(c.clone()), Vec::new(), Vec::new(), depth)?;
        self.reason = saved;
        Ok(object.or(v))
    }

    /// How an outside value that is raised is named: its class and its text.
    /// `None` when its class is not known.
    pub(super) fn raised_from_outside(
        &mut self,
        f: &Frame<'s>,
        o: &value::Object,
    ) -> Option<(String, String)> {
        // `raise e` in the clause that caught it.
        if let Some((exc, msg, Some(Value::Object(h)))) = &f.handling
            && h.class == o.class
        {
            return Some((exc.clone(), msg.clone()));
        }
        let class = value::outside_init_class(o)
            .or_else(|| made_by(value::placeholder_label(&o.class)).map(str::to_owned))?;
        let name = class.rsplit('.').next().unwrap_or(&class).to_owned();
        let text = value::outside_init_args(o)
            .and_then(|args| {
                http_error_text(o, &name).or_else(|| match args.first() {
                    None | Some(Value::Tuple(_)) => None,
                    Some(first) => value::to_str(first),
                })
            })
            .unwrap_or_default();
        self.note_raised(&name, class);
        Some((name, text))
    }

    /// The message of `HTTPException(status_code, detail)` as its str()
    /// gives it (`404: Not Found`): the status code (also read from a
    /// `status.HTTP_404_NOT_FOUND` name) and the detail, or the code's
    /// standard phrase without one.
    pub(super) fn http_exception_text(
        &self,
        f: &Frame<'s>,
        c: &ast::ExprCall,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> String {
        let arg = |i: usize, kw: &str| -> Option<(&Expr, &Val)> {
            let all = &c.arguments;
            if let Some(found) = all.args.get(i).zip(args.get(i)) {
                return Some(found);
            }
            let mut keywords = all.keywords.iter();
            let k = keywords.find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == kw))?;
            let (_, v) = kwargs.iter().find(|(n, _)| n == kw)?;
            Some((&k.value, v))
        };
        let Some((code, given)) = arg(0, "status_code") else {
            return String::new();
        };
        let named = match code {
            Expr::Attribute(a) => Some(a.attr.id.as_str()),
            Expr::Name(n) => Some(n.id.as_str()),
            _ => None,
        }
        .and_then(|n| n.strip_prefix("HTTP_"))
        .and_then(|rest| rest.get(..3))
        .and_then(|digits| digits.parse::<u16>().ok());
        let status = match (named, given) {
            (Some(n), _) => n.to_string(),
            (None, Some(v @ (Value::Int(_) | Value::Str(_)))) => {
                value::to_str(v).unwrap_or_default()
            }
            _ => self.message_shown(f, code),
        };
        let detail = match arg(1, "detail") {
            Some((_, Some(Value::Str(s)))) => s.to_string(),
            Some((e, Some(v))) if !is_placeholder_value(v) => {
                value::to_str(v).unwrap_or_else(|| self.message_shown(f, e))
            }
            Some((e, _)) => self.message_shown(f, e),
            None => (status.parse::<u16>().ok())
                .and_then(http_phrase)
                .unwrap_or_default()
                .to_owned(),
        };
        format!("{status}: {detail}")
    }

    /// Whether `o` is an exception the code raised, of one of these classes:
    /// `names` of builtins, `outside` full names of classes outside the code.
    pub(super) fn raised_one_of(o: &value::Object, names: &[String], outside: &[String]) -> bool {
        value::is_external(&o.class)
            && value::outside_init_class(o).is_some_and(|class| {
                let any = |n: &String| matches!(n.as_str(), "object" | "BaseException");
                names.iter().any(any) || outside.iter().any(|c| same_outside_class(&class, c))
            })
    }

    /// Whether `v` is no exception: `raise v` ends with a TypeError.
    pub(super) fn not_an_exception(v: &Value) -> bool {
        matches!(
            v,
            Value::None
                | Value::Bool(_)
                | Value::Int(_)
                | Value::Float(_)
                | Value::Str(_)
                | Value::Bytes(_)
                | Value::List(_)
                | Value::Dict(_)
                | Value::Tuple(_)
        )
    }
}
