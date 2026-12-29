//! What pydantic makes of the values given to a field: the value the
//! annotation, the constraints and the validators of the field let through,
//! or what is wrong with it.

use super::*;
use crate::languages::python::enums::models::{Does, FieldCheck, Mode, ModelDef, ModelField};
use crate::languages::python::library;

/// Where a problem read from a `ValidationError` keeps its type.
pub(super) const KIND: &str = "(type)";

/// One of the errors of a `ValidationError`.
#[derive(Clone, Debug)]
pub(super) struct Problem {
    pub kind: &'static str,
    pub loc: Vec<Value>,
    pub msg: Value,
    pub input: Value,
    pub ctx: Vec<(&'static str, Value)>,
    /// What else its `ctx` has, for one of a model inside.
    pub more: Vec<(Value, Value)>,
}

impl Problem {
    pub(super) fn new(kind: &'static str, msg: &str, input: &Value) -> Problem {
        Problem {
            kind,
            loc: Vec::new(),
            msg: Value::str(msg),
            input: input.clone(),
            ctx: Vec::new(),
            more: Vec::new(),
        }
    }

    pub(super) fn with(mut self, name: &'static str, v: Value) -> Problem {
        self.ctx.push((name, v));
        self
    }

    /// Its `type`.
    pub(super) fn kind_value(&self) -> Value {
        match self.ctx.iter().find(|(k, _)| *k == KIND) {
            Some((_, kind)) => kind.clone(),
            None => Value::str(self.kind),
        }
    }

    pub(super) fn context(&self) -> Vec<(Value, Value)> {
        let own = self.ctx.iter().filter(|(k, _)| *k != KIND);
        let own = own.map(|(k, v)| (Value::str(k), v.clone()));
        own.chain(self.more.iter().cloned()).collect()
    }

    /// The same one, found in the item or the field `at`.
    pub(super) fn below(mut self, at: Value) -> Problem {
        self.loc.insert(0, at);
        self
    }
}

/// The value a field gets, or the errors. `None` when it is not known which.
pub(super) type Made = R<Option<Result<Value, Vec<Problem>>>>;

/// The field whose value is checked.
#[derive(Clone, Copy)]
pub(super) struct Site<'f> {
    pub class: &'f str,
    /// The class whose body has the field.
    pub owner: &'f str,
    pub field: &'f str,
    pub model: &'f ModelDef,
}

/// The module names of an annotation are read in, and whether its
/// expressions are those of the module's text: a part of a string has no
/// place there.
#[derive(Clone, Copy)]
pub(super) struct In<'f> {
    module: &'f str,
    written: bool,
}

/// Bounds of numbers: the option, the function of `operator`, the error.
const BOUNDS: &[(&str, &str, &str)] = &[
    ("multiple_of", "multiple_of", "a multiple of"),
    ("le", "less_than_equal", "less than or equal to"),
    ("lt", "less_than", "less than"),
    ("ge", "greater_than_equal", "greater than or equal to"),
    ("gt", "greater_than", "greater than"),
];

/// The name of a constrained type, the builtin type it is and its bounds.
type Constrained = (&'static str, &'static str, &'static [(&'static str, i64)]);

/// What a constrained type of pydantic is made of.
const NAMED: &[Constrained] = &[
    ("PositiveInt", "int", &[("gt", 0)]),
    ("NonNegativeInt", "int", &[("ge", 0)]),
    ("NegativeInt", "int", &[("lt", 0)]),
    ("NonPositiveInt", "int", &[("le", 0)]),
    ("PositiveFloat", "float", &[("gt", 0)]),
    ("NonNegativeFloat", "float", &[("ge", 0)]),
    ("NegativeFloat", "float", &[("lt", 0)]),
    ("NonPositiveFloat", "float", &[("le", 0)]),
    ("FiniteFloat", "float", &[]),
];

fn good(v: Value) -> Made {
    Ok(Some(Ok(v)))
}

fn bad(kind: &'static str, msg: &str, input: &Value) -> Made {
    Ok(Some(Err(vec![Problem::new(kind, msg, input)])))
}

/// `'a', 'b' or 3`.
fn listed(all: &[String]) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} or {last}", first.join(", ")),
    }
}

/// How far `made` is from `given`: 0 for the same value of the same type, 1
/// for one a strict check takes too, 2 for one that was converted.
fn converted(given: &Value, made: &Value) -> usize {
    let all = |a: &[Value], b: &[Value]| {
        let each = a.iter().zip(b).map(|(a, b)| converted(a, b));
        each.max().unwrap_or(0)
    };
    match (given, made) {
        (Value::Int(_), Value::Float(_)) => 1,
        (Value::List(a), Value::List(b)) => all(&a.quiet(), &b.quiet()),
        (Value::Tuple(a), Value::Tuple(b)) => all(a, b),
        (Value::Dict(a), Value::Dict(b)) => {
            let (a, b) = (a.quiet(), b.quiet());
            let each = (a.iter().zip(b.iter()))
                .map(|((k, v), (l, w))| converted(k, l).max(converted(v, w)));
            each.max().unwrap_or(0)
        }
        (Value::Set(a, x), Value::Set(b, y)) if x == y => all(&a.quiet(), &b.quiet()),
        (Value::Object(a), Value::Object(b)) => usize::from(!std::rc::Rc::ptr_eq(a, b)),
        (Value::Dict(_), Value::Object(_)) => 1,
        (a, b) => match a.type_name() == b.type_name() {
            true => 0,
            false => 2,
        },
    }
}

/// The int the text `s` is for pydantic.
fn int_of_text(s: &str) -> Option<Value> {
    let s = s.trim();
    let whole = match s.split_once('.') {
        Some((whole, zeros)) if !zeros.is_empty() && zeros.bytes().all(|b| b == b'0') => whole,
        Some(_) => return None,
        None => s,
    };
    let digits = whole.strip_prefix(['+', '-']).unwrap_or(whole);
    let fine = digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.ends_with(|c: char| c.is_ascii_digit())
        && digits.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        && !digits.contains("__");
    if !fine {
        return None;
    }
    let plain: String = whole.chars().filter(|c| !matches!(c, '_' | '+')).collect();
    match value::to_int(&Value::str(&plain)) {
        Flow::Value(v) => Some(v),
        _ => None,
    }
}

impl<'a> Interp<'a> {
    fn taken_as_given(&mut self) {
        self.notes.insert(
            "values from outside the analyzed code given to the fields of pydantic models are taken as values of the type of the field"
                .into(),
        );
    }

    /// The value of the expression at `range` of the module, computed once
    /// as the class body is.
    fn in_class(&mut self, at: Site<'_>, scope: In<'_>, e: &Expr, depth: usize) -> R<Val> {
        if let Some(v) = literal(e) {
            return Ok(Some(v));
        }
        if !scope.written {
            return Ok(self.unknown(format!(
                "a value in the annotation of {}.{}, written as text, is not evaluated",
                at.class, at.field
            )));
        }
        let range = e.range();
        let name = format!("{}.{} option", at.owner, at.field);
        let (start, end) = (u32::from(range.start()), u32::from(range.end()));
        self.class_value(&name, scope.module, start, end, Some(at.owner), depth)
    }

    /// The name `e` has in pydantic or in `annotated_types`.
    fn option_name(&self, scope: In<'_>, e: &Expr) -> Option<String> {
        let enums = self.snap.enums();
        let full = enums.resolve(scope.module, &dotted(e)?)?;
        let rest = full
            .strip_prefix("pydantic.")
            .or_else(|| full.strip_prefix("annotated_types."))?;
        rest.rsplit('.').next().map(str::to_owned)
    }

    /// `v` as the field at `at` takes it: through its type, its options and
    /// its validators, those of `found` being the fields before it.
    pub(super) fn field_value(
        &mut self,
        at: Site<'_>,
        field: &ModelField,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let of = |c: &&FieldCheck| c.fields.iter().any(|f| f == "*" || *f == field.name);
        let checks: Vec<&FieldCheck> = at.model.checks.iter().filter(of).collect();
        if let Some(plain) = checks.iter().rfind(|c| c.mode == Mode::Plain) {
            return self.run_check(at, plain, v, found, depth);
        }
        let mut v = v;
        for c in checks.iter().rev().filter(|c| c.mode == Mode::Before) {
            v = match self.run_check(at, c, v, found, depth)? {
                Some(Ok(v)) => v,
                other => return Ok(other),
            };
        }
        v = match self.typed(at, field, v, found, depth)? {
            Some(Ok(v)) => v,
            other => return Ok(other),
        };
        for c in checks.iter().filter(|c| c.mode == Mode::After) {
            v = match self.run_check(at, c, v, found, depth)? {
                Some(Ok(v)) => v,
                other => return Ok(other),
            };
        }
        good(v)
    }

    /// The same without the validators of the class body.
    fn typed(
        &mut self,
        at: Site<'_>,
        field: &ModelField,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let Some(kind) = &field.kind else {
            return good(v);
        };
        let scope = In {
            module: &kind.module,
            written: true,
        };
        let Some(e) = self.written(kind) else {
            return Ok(self
                .unknown("the annotation of a field is not found")
                .map(Ok));
        };
        let options: Option<&'a ast::ExprCall> = match field.value.as_ref() {
            Some(w) => match self.written(w) {
                Some(Expr::Call(c))
                    if self.option_name(scope, &c.func).as_deref() == Some("Field") =>
                {
                    Some(c)
                }
                _ => None,
            },
            None => None,
        };
        match options {
            Some(c) => self.with_options(at, scope, e, &[], Some(c), v, found, depth),
            None => self.fits(at, scope, e, v, found, depth),
        }
    }

    /// `v` as `Annotated[e, *marks] = Field(...)` takes it.
    #[allow(clippy::too_many_arguments)]
    fn with_options(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        e: &Expr,
        marks: &[Expr],
        last: Option<&ast::ExprCall>,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let mut v = v;
        // The functions before the type is looked at, the last one first.
        for m in marks.iter().rev() {
            let Expr::Call(c) = m else { continue };
            match self.option_name(scope, &c.func).as_deref() {
                Some("BeforeValidator") => {
                    let Some(f) = c.arguments.args.first() else {
                        continue;
                    };
                    v = match self.marked(at, scope, f, v, found, depth)? {
                        Some(Ok(v)) => v,
                        other => return Ok(other),
                    };
                }
                Some("PlainValidator") => {
                    let Some(f) = c.arguments.args.first() else {
                        continue;
                    };
                    return self.marked(at, scope, f, v, found, depth);
                }
                Some("WrapValidator" | "InstanceOf" | "SkipValidation" | "Discriminator") => {
                    return self.checked_outside(at, scope, m, v);
                }
                _ => {}
            }
        }
        let optional = is_optional(e) && matches!(v, Value::None);
        // How long a text is, once it is stripped as its options say.
        let strips = marks.iter().filter_map(|m| match m {
            Expr::Call(c) => Some(c),
            _ => None,
        });
        for c in strips.chain(last) {
            for k in &c.arguments.keywords {
                let Some(name) = k.arg.as_ref().map(|a| a.as_str()) else {
                    continue;
                };
                if name == "strip_whitespace"
                    && let Value::Str(s) = &v
                    && matches!(literal(&k.value), Some(Value::Bool(true)))
                {
                    v = Value::str(s.trim());
                }
                if name == "strict" && !matches!(literal(&k.value), Some(Value::Bool(false))) {
                    return self.checked_outside(at, scope, e, v);
                }
            }
        }
        v = match self.fits(at, scope, e, v, found, depth)? {
            Some(Ok(v)) => v,
            other => return Ok(other),
        };
        if optional {
            return good(v);
        }
        for m in marks {
            let Expr::Call(c) = m else { continue };
            match self.option_name(scope, &c.func).as_deref() {
                Some("AfterValidator") => {
                    let Some(f) = c.arguments.args.first() else {
                        continue;
                    };
                    v = match self.marked(at, scope, f, v, found, depth)? {
                        Some(Ok(v)) => v,
                        other => return Ok(other),
                    };
                }
                Some("Field" | "StringConstraints") => {
                    v = match self.limited(at, scope, c, v, depth)? {
                        Some(Ok(v)) => v,
                        other => return Ok(other),
                    };
                }
                Some(
                    name @ ("Ge" | "Gt" | "Le" | "Lt" | "MultipleOf" | "MinLen" | "MaxLen" | "Len"),
                ) => {
                    let names: &[&str] = match name {
                        "Ge" => &["ge"],
                        "Gt" => &["gt"],
                        "Le" => &["le"],
                        "Lt" => &["lt"],
                        "MultipleOf" => &["multiple_of"],
                        "MinLen" => &["min_length"],
                        "MaxLen" => &["max_length"],
                        _ => &["min_length", "max_length"],
                    };
                    for (name, e) in names.iter().zip(&c.arguments.args) {
                        v = match self.limit(at, scope, name, e, v, depth)? {
                            Some(Ok(v)) => v,
                            other => return Ok(other),
                        };
                    }
                }
                _ => {}
            }
        }
        match last {
            Some(c) => self.limited(at, scope, c, v, depth),
            None => good(v),
        }
    }

    /// `v` after the constraints among the options of `Field(...)`.
    fn limited(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        c: &ast::ExprCall,
        v: Value,
        depth: usize,
    ) -> Made {
        const ORDER: &[&str] = &[
            "multiple_of",
            "le",
            "lt",
            "ge",
            "gt",
            "min_length",
            "max_length",
            "min_items",
            "max_items",
            "pattern",
            "regex",
            "to_lower",
            "to_upper",
        ];
        let mut v = v;
        for name in ORDER {
            let mut all = c.arguments.keywords.iter();
            let given = all.find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == *name));
            if let Some(k) = given {
                v = match self.limit(at, scope, name, &k.value, v, depth)? {
                    Some(Ok(v)) => v,
                    other => return Ok(other),
                };
            }
        }
        good(v)
    }

    /// `v` when it meets the constraint `name` with the value of `e`.
    fn limit(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        name: &str,
        e: &Expr,
        v: Value,
        depth: usize,
    ) -> Made {
        let Some(limit) = self.in_class(at, scope, e, depth)? else {
            return Ok(None);
        };
        self.within(name, limit, v, depth)
    }

    fn within(&mut self, name: &str, limit: Value, v: Value, depth: usize) -> Made {
        if let Value::None = limit {
            return good(v);
        }
        if self.is_outside(&v) || self.is_outside(&limit) {
            // Which bound it is checked against shows in the log.
            let given = [Some(v.clone())];
            let limit = [(name.to_owned(), Some(limit))];
            let _ = self.external_call("pydantic.Field", &given, &limit);
            return good(v);
        }
        let shown = |v: &Value| value::to_str(v).unwrap_or_default();
        if let Some((option, kind, words)) = BOUNDS.iter().find(|b| b.0 == name) {
            let given = [v.clone(), limit.clone()];
            let held = match *option {
                "multiple_of" => {
                    let rest = self.operator_call("mod", &given, depth)?;
                    rest.map(|r| Value::Bool(!r.truthy()))
                }
                op => self.operator_call(op, &given, depth)?,
            };
            return match held {
                None => Ok(None),
                Some(held) if held.truthy() => good(v),
                Some(_) => {
                    let msg = format!("Input should be {words} {}", shown(&limit));
                    let p = Problem::new(kind, &msg, &v).with(option, limit);
                    Ok(Some(Err(vec![p])))
                }
            };
        }
        match (name, &v) {
            ("min_length" | "max_length" | "min_items" | "max_items", _) => {
                let least = name.starts_with("min");
                let held = match (&v, value::length(&v)) {
                    (_, Flow::Value(n)) => n,
                    _ => {
                        return Ok(self
                            .unknown("the length of a value given to a pydantic field is not known")
                            .map(Ok));
                    }
                };
                let op = if least { "ge" } else { "le" };
                let Some(fine) = self.operator_call(op, &[held.clone(), limit.clone()], depth)?
                else {
                    return Ok(None);
                };
                if fine.truthy() {
                    return good(v);
                }
                let n = shown(&limit);
                let s = if n == "1" { "" } else { "s" };
                let most = if least { "at least" } else { "at most" };
                let option = if least { "min_length" } else { "max_length" };
                let problem = match &v {
                    Value::Str(_) => {
                        let kind = if least {
                            "string_too_short"
                        } else {
                            "string_too_long"
                        };
                        let msg = format!("String should have {most} {n} character{s}");
                        Problem::new(kind, &msg, &v).with(option, limit)
                    }
                    Value::Bytes(_) => {
                        let kind = if least {
                            "bytes_too_short"
                        } else {
                            "bytes_too_long"
                        };
                        let msg = format!("Data should have {most} {n} byte{s}");
                        Problem::new(kind, &msg, &v).with(option, limit)
                    }
                    other => {
                        let of = match other {
                            Value::Dict(_) => "Dictionary",
                            Value::Tuple(_) => "Tuple",
                            Value::Set(_, false) => "Set",
                            Value::Set(_, true) => "Frozenset",
                            _ => "List",
                        };
                        let kind = if least { "too_short" } else { "too_long" };
                        let msg = format!(
                            "{of} should have {most} {n} item{s} after validation, not {}",
                            shown(&held)
                        );
                        Problem::new(kind, &msg, &v)
                            .with("field_type", Value::str(of))
                            .with(option, limit)
                            .with("actual_length", held)
                    }
                };
                Ok(Some(Err(vec![problem])))
            }
            ("pattern" | "regex", Value::Str(_)) => {
                let args = vec![limit.clone(), v.clone()];
                let Some(found) = self.re_call("search", args, Vec::new(), depth)? else {
                    return Ok(None);
                };
                if found.truthy() {
                    return good(v);
                }
                let pattern = match &limit {
                    Value::Pattern(p) => p.pattern.clone(),
                    v => shown(v),
                };
                let msg = format!("String should match pattern '{pattern}'");
                let p = Problem::new("string_pattern_mismatch", &msg, &v);
                Ok(Some(Err(vec![p.with("pattern", Value::str(&pattern))])))
            }
            ("to_lower", Value::Str(s)) if limit.truthy() => good(Value::str(&s.to_lowercase())),
            ("to_upper", Value::Str(s)) if limit.truthy() => good(Value::str(&s.to_uppercase())),
            _ => good(v),
        }
    }

    /// `v` as a type or an option outside what is modeled takes it.
    fn checked_outside(&mut self, at: Site<'_>, scope: In<'_>, e: &Expr, v: Value) -> Made {
        if self.is_outside(&v) {
            self.taken_as_given();
            return good(v);
        }
        let shown = match (scope.written, self.snap.parsed_module(scope.module)) {
            (true, Some(m)) => m.text[e.range()].to_owned(),
            _ => at.field.to_owned(),
        };
        self.outside_type(&shown, v)
    }

    fn outside_type(&mut self, shown: &str, v: Value) -> Made {
        let name = format!("pydantic.TypeAdapter({shown}).validate_python");
        Ok(self.external_call(&name, &[Some(v)], &[]).map(Ok))
    }

    /// Runs the function `e` of a validator among the marks of a type.
    fn marked(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        e: &Expr,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let Some(f) = self.in_class(at, scope, e, depth)? else {
            return Ok(None);
        };
        self.given_function(at, &f, v, found, depth)
    }

    /// Calls `f(v)` or `f(v, info)`, whichever it takes.
    fn given_function(
        &mut self,
        at: Site<'_>,
        f: &Value,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let mut args = vec![Some(v.clone())];
        if self.takes_positional(f) == Some(2) {
            args.push(self.validation_info(at, found, depth)?);
        }
        let r = self.call_value(f, args, Vec::new(), depth + 1);
        self.refusal(&v, r)
    }

    /// How many arguments without a default the function `f` takes by
    /// position.
    pub(super) fn takes_positional(&self, f: &Value) -> Option<usize> {
        let Value::Func(f) = f else { return None };
        let count = |p: &ast::Parameters| {
            let all = p.posonlyargs.iter().chain(p.args.iter());
            all.filter(|a| a.default.is_none()).count()
        };
        let n = match &f.lambda {
            Some((module, start, end)) => {
                let module = self.snap.module_of(module).unwrap_or(module);
                let module = self.snap.parsed_module(module)?;
                let range = TextRange::new((*start).into(), (*end).into());
                match find_expr(AnyNodeRef::from(&module.ast), range)? {
                    Expr::Lambda(l) => l.parameters.as_ref().map_or(0, |p| count(p)),
                    _ => return None,
                }
            }
            None => count(&self.snap.function(&f.symbol)?.0.parameters),
        };
        Some(n.saturating_sub(usize::from(f.bound.is_some()) + f.partial.len()))
    }

    pub(super) fn validation_info(
        &mut self,
        at: Site<'_>,
        found: &[(String, Value)],
        depth: usize,
    ) -> R<Val> {
        let args = vec![
            Some(named(found)),
            Some(Value::str(at.field)),
            Some(self.validation_context.clone().unwrap_or(Value::None)),
        ];
        self.construct(library::MODEL_INFO, args, Vec::new(), depth + 1)
    }

    /// Runs a validator of the class body on `v`.
    fn run_check(
        &mut self,
        at: Site<'_>,
        c: &FieldCheck,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        if c.each_item {
            let one = FieldCheck {
                each_item: false,
                ..c.clone()
            };
            return self.each_item(at, &one, v, found, depth);
        }
        let (symbol, takes_class) = match &c.does {
            Does::Given(w, _) => {
                let scope = In {
                    module: &w.module,
                    written: true,
                };
                let Some(e) = self.written(w) else {
                    return Ok(None);
                };
                return self.marked(at, scope, e, v, found, depth);
            }
            Does::Method(symbol, takes_class) => (symbol, *takes_class),
        };
        let Some((def, _, _)) = self.snap.function(symbol) else {
            return Ok(self.unknown(format!("{symbol} is not found")).map(Ok));
        };
        let mut args = Vec::new();
        if takes_class {
            args.push(Some(Value::Class(at.class.into())));
        }
        args.push(Some(v.clone()));
        let mut kwargs = Vec::new();
        let more: Vec<&str> = (def.parameters.iter_non_variadic_params())
            .skip(args.len())
            .filter(|p| p.default.is_none() || c.classic)
            .map(|p| p.parameter.name.as_str())
            .collect();
        if c.classic {
            let any = def.parameters.kwarg.is_some();
            if any || more.contains(&"values") {
                kwargs.push(("values".to_owned(), Some(named(found))));
            }
            for other in ["field", "config"] {
                if any || more.contains(&other) {
                    let of = format!("pydantic.validator.{other}");
                    kwargs.push((other.to_owned(), self.external(&of)));
                }
            }
            if any {
                kwargs.retain(|(k, _)| k != "config" || more.contains(&"config"));
            }
        } else if !more.is_empty() {
            args.push(self.validation_info(at, found, depth)?);
        }
        let r = self.undecorated(symbol, args, kwargs, depth);
        self.refusal(&v, r)
    }

    /// Calls the method `symbol` as written, without its decorators.
    pub(super) fn undecorated(
        &mut self,
        symbol: &str,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        self.raw_next = true;
        let r = self.invoke(symbol, Binding::Call { args, kwargs }, depth + 1);
        self.raw_next = false;
        r
    }

    /// `@validator("tags", each_item=True)`: runs it on every item.
    fn each_item(
        &mut self,
        at: Site<'_>,
        c: &FieldCheck,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let items = match &v {
            Value::List(l) => l.borrow().clone(),
            Value::Tuple(t) => t.to_vec(),
            Value::Set(s, _) => s.borrow().clone(),
            Value::Dict(d) => d.borrow().iter().map(|(_, v)| v.clone()).collect(),
            _ => return self.run_check(at, c, v, found, depth),
        };
        let keys: Vec<Value> = match &v {
            Value::Dict(d) => d.borrow().iter().map(|(k, _)| k.clone()).collect(),
            _ => (0..items.len() as i64).map(Value::Int).collect(),
        };
        let mut made = Vec::new();
        let mut problems = Vec::new();
        for (k, item) in keys.iter().zip(items) {
            match self.run_check(at, c, item, found, depth)? {
                Some(Ok(v)) => made.push(v),
                Some(Err(all)) => problems.extend(all.into_iter().map(|p| p.below(k.clone()))),
                None => return Ok(None),
            }
        }
        if !problems.is_empty() {
            return Ok(Some(Err(problems)));
        }
        let made = match &v {
            Value::List(l) => Flow::Value(Value::list_of(l.kind, made)),
            Value::Tuple(_) => Flow::Value(Value::tuple(made)),
            Value::Set(_, frozen) => self.make_set(made, *frozen),
            _ => Flow::Value(Value::dict(keys.into_iter().zip(made).collect())),
        };
        Ok(self.flow(made)?.map(Ok))
    }

    /// The result `r` of a validator that got `input`: a ValueError or an
    /// AssertionError it raised is an error of the field.
    pub(super) fn refusal(&mut self, input: &Value, r: R<Val>) -> Made {
        let (exc, msg) = match r {
            Ok(v) => return Ok(v.map(Ok)),
            Err(Abort::Raise { exc, msg }) => (exc, msg),
            Err(other) => return Err(other),
        };
        let raised = Abort::Raise {
            exc: exc.clone(),
            msg: msg.clone(),
        };
        let is = |me: &Self, class: &str| match me.raised_classes.get(&exc) {
            Some(full) if super::super::stdlib_exceptions::stdlib_exception(full).is_none() => None,
            _ => me.exception_class_matches(&exc, class),
        };
        let (value_error, assertion) = (is(self, "ValueError"), is(self, "AssertionError"));
        let (kind, name) = match (value_error, assertion) {
            (Some(true), _) => ("value_error", "Value error"),
            (_, Some(true)) => ("assertion_error", "Assertion failed"),
            (Some(false), Some(false)) => return Err(raised),
            _ => {
                return Ok(self
                    .unknown(format!(
                        "whether pydantic takes {exc}, which a validator raised, as an error of the field is not known"
                    ))
                    .map(Ok));
            }
        };
        let object = self.exception_value(&exc, &msg);
        // The errors of a model inside.
        if let Some(Value::Object(o)) = &object
            && o.class == library::MODEL_ERROR
            && let Some(problems) = self.problems_of(o)
        {
            self.user_raise = None;
            return Ok(Some(Err(problems)));
        }
        self.user_raise = None;
        self.own_raise = None;
        let text = match &object {
            Some(o) => match self.text_value(o, false)? {
                Some(t) => t,
                None => return Ok(None),
            },
            None => Value::str(&msg),
        };
        let Some(msg) = self.text_of(vec![Value::str(&format!("{name}, ")), text]) else {
            return Ok(None);
        };
        let error = object.unwrap_or_else(|| value::exception_object(exception_name(&exc), ""));
        let problem = Problem {
            msg,
            ..Problem::new(kind, "", input)
        };
        Ok(Some(Err(vec![problem.with("error", error)])))
    }

    /// The type `e` says, for `v`.
    pub(super) fn fits(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        e: &Expr,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        self.steps += 1;
        if depth > self.limits.max_depth {
            return Ok(self.unknown("pydantic types nested too deep").map(Ok));
        }
        let depth = depth + 1;
        match e {
            Expr::NoneLiteral(_) => match v {
                Value::None => good(v),
                v if self.is_outside(&v) => good(v),
                v => bad("none_required", "Input should be None", &v),
            },
            Expr::StringLiteral(s) => {
                let Some(inner) = super::super::nesting::parse_expression(s.value.to_str()) else {
                    return self.checked_outside(at, scope, e, v);
                };
                let scope = In {
                    written: false,
                    ..scope
                };
                self.fits(at, scope, inner.expr(), v, found, depth)
            }
            Expr::BinOp(b) if b.op == Operator::BitOr => {
                fn parts<'e>(e: &'e Expr, out: &mut Vec<&'e Expr>) {
                    match e {
                        Expr::BinOp(b) if b.op == Operator::BitOr => {
                            parts(&b.left, out);
                            parts(&b.right, out);
                        }
                        e => out.push(e),
                    }
                }
                let mut all = Vec::new();
                parts(e, &mut all);
                self.one_of(at, scope, &all, v, found, depth)
            }
            Expr::Subscript(s) => self.fits_items(at, scope, e, s, v, found, depth),
            Expr::Call(c) => {
                let mut v = v;
                // `constr(min_length=1)`, `conint(gt=0)`.
                let of = match self.option_name(scope, &c.func).as_deref() {
                    Some("constr") => "str",
                    Some("conint") => "int",
                    Some("confloat") => "float",
                    Some("conbytes") => "bytes",
                    Some("conlist") if c.arguments.args.len() == 1 => {
                        let item = &c.arguments.args[0];
                        v = match self.sequence(at, scope, "list", &[item], v, found, depth)? {
                            Some(Ok(v)) => v,
                            other => return Ok(other),
                        };
                        return self.limited(at, scope, c, v, depth);
                    }
                    _ => return self.checked_outside(at, scope, e, v),
                };
                for k in &c.arguments.keywords {
                    match k.arg.as_ref().map(|a| a.as_str()) {
                        Some("strip_whitespace")
                            if let Value::Str(s) = &v
                                && matches!(literal(&k.value), Some(Value::Bool(true))) =>
                        {
                            v = Value::str(s.trim());
                        }
                        Some("strict") => return self.checked_outside(at, scope, e, v),
                        _ => {}
                    }
                }
                let v = match self.plain(at, of, v, depth)? {
                    Some(Ok(v)) => v,
                    other => return Ok(other),
                };
                self.limited(at, scope, c, v, depth)
            }
            Expr::Name(_) | Expr::Attribute(_) => {
                let Some(parts) = dotted(e) else {
                    return self.checked_outside(at, scope, e, v);
                };
                match self.snap.enums().resolve(scope.module, &parts) {
                    Some(full) => self.fits_named(at, scope, e, &full, v, found, depth),
                    None if parts.len() == 1 => self.plain(at, parts[0], v, depth),
                    None => self.checked_outside(at, scope, e, v),
                }
            }
            _ => self.checked_outside(at, scope, e, v),
        }
    }

    /// One of the types of a union: the one that keeps the value as it is
    /// goes first.
    fn one_of(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        all: &[&Expr],
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let nothing = |e: &&&Expr| {
            matches!(e, Expr::NoneLiteral(_)) || matches!(dotted(e).as_deref(), Some(["None"]))
        };
        let optional = all.iter().any(|e| nothing(&e));
        if optional && matches!(v, Value::None) || self.is_outside(&v) {
            if self.is_outside(&v) {
                self.taken_as_given();
            }
            return good(v);
        }
        let rest: Vec<&Expr> = all.iter().filter(|e| !nothing(e)).copied().collect();
        if let [one] = rest.as_slice() {
            return self.fits(at, scope, one, v, found, depth);
        }
        let mut best: Option<(usize, usize, Value)> = None;
        let mut problems = Vec::new();
        for e in rest {
            match self.fits(at, scope, e, v.clone(), found, depth)? {
                Some(Ok(made)) => {
                    let far = converted(&v, &made);
                    if far == 0 {
                        return good(made);
                    }
                    // Of the models, the one that takes most of the keys.
                    let left = match &made {
                        Value::Object(o) => {
                            usize::MAX - self.fields_given(o).map_or(0, |n| n.len())
                        }
                        _ => usize::MAX,
                    };
                    if (best.as_ref()).is_none_or(|(f, l, _)| (far, left) < (*f, *l)) {
                        best = Some((far, left, made));
                    }
                }
                Some(Err(all)) => {
                    let label = Value::str(&type_label(e));
                    problems.extend(all.into_iter().map(|p| p.below(label.clone())));
                }
                None => return Ok(None),
            }
        }
        match best {
            Some((_, _, made)) => good(made),
            None => Ok(Some(Err(problems))),
        }
    }

    /// `v` for `list[T]`, `Optional[T]`, `Literal[...]` and the like.
    #[allow(clippy::too_many_arguments)]
    fn fits_items(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        whole: &Expr,
        s: &ast::ExprSubscript,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let Some(parts) = dotted(&s.value) else {
            return self.checked_outside(at, scope, whole, v);
        };
        let items: Vec<&Expr> = match s.slice.as_ref() {
            Expr::Tuple(t) => t.elts.iter().collect(),
            e => vec![e],
        };
        let full = self.snap.enums().resolve(scope.module, &parts);
        let name = match &full {
            None if parts.len() == 1 => parts[0],
            Some(f) => [
                "typing.",
                "typing_extensions.",
                "collections.abc.",
                "collections.",
            ]
            .iter()
            .find_map(|m| f.strip_prefix(m))
            .unwrap_or(""),
            None => "",
        };
        match name {
            "Optional" => match v {
                Value::None => good(v),
                v => self.fits(at, scope, items[0], v, found, depth),
            },
            "Union" => self.one_of(at, scope, &items, v, found, depth),
            "Annotated" => match s.slice.as_ref() {
                Expr::Tuple(t) if !t.elts.is_empty() => {
                    let (of, marks) = (&t.elts[0], &t.elts[1..]);
                    self.with_options(at, scope, of, marks, None, v, found, depth)
                }
                _ => self.checked_outside(at, scope, whole, v),
            },
            "Final" | "Required" | "NotRequired" | "ReadOnly" => {
                self.fits(at, scope, items[0], v, found, depth)
            }
            "Literal" => self.a_literal(scope, &items, v),
            "list" | "List" => self.sequence(at, scope, "list", &items, v, found, depth),
            "set" | "Set" => self.sequence(at, scope, "set", &items, v, found, depth),
            "frozenset" | "FrozenSet" => {
                self.sequence(at, scope, "frozenset", &items, v, found, depth)
            }
            "tuple" | "Tuple" => self.a_tuple(at, scope, &items, v, found, depth),
            "dict" | "Dict" | "Mapping" | "MutableMapping" if items.len() == 2 => {
                self.a_dict(at, scope, [items[0], items[1]], v, found, depth)
            }
            "Sequence" => match &v {
                Value::Str(_) | Value::Bytes(_) => {
                    let of = v.type_name();
                    let msg = format!("'{of}' instances are not allowed as a Sequence value");
                    let p = Problem::new("sequence_str", &msg, &v);
                    Ok(Some(Err(vec![p.with("type_name", Value::str(of))])))
                }
                Value::Tuple(_) => {
                    let made = self.sequence(at, scope, "list", &items, v, found, depth)?;
                    Ok(made.map(|r| {
                        r.map(|v| match v {
                            Value::List(l) => Value::tuple(l.borrow().clone()),
                            v => v,
                        })
                    }))
                }
                Value::List(_) => self.sequence(at, scope, "list", &items, v, found, depth),
                _ => self.checked_outside(at, scope, whole, v),
            },
            "type" | "Type" if matches!(v, Value::Class(_)) => good(v),
            "Callable" => self.fits_named(at, scope, whole, "typing.Callable", v, found, depth),
            // `Page[Item]` of a class of the analyzed code.
            _ if let Some(full) = &full
                && self.snap.enums().record_def(full).is_some() =>
            {
                self.fits_named(at, scope, whole, full, v, found, depth)
            }
            _ => self.checked_outside(at, scope, whole, v),
        }
    }

    fn a_literal(&mut self, scope: In<'_>, items: &[&Expr], v: Value) -> Made {
        if self.is_outside(&v) {
            return good(v);
        }
        let mut choices = Vec::new();
        for e in items {
            let held = literal(e).or_else(|| {
                let full = self.snap.enums().resolve(scope.module, &dotted(e)?)?;
                self.snap.enums().member_by_symbol(&full)
            });
            match held {
                Some(v) => choices.push(v),
                None => {
                    return Ok(self.unknown("a choice of a Literal is not known").map(Ok));
                }
            }
        }
        let given = v.underlying().unwrap_or(&v).clone();
        for c in &choices {
            let plain = c.underlying().unwrap_or(c);
            let same = matches!(
                (plain, &given),
                (Value::Str(_), Value::Str(_))
                    | (Value::Bytes(_), Value::Bytes(_))
                    | (Value::None, Value::None)
            ) || matches!(
                (plain, &given),
                (
                    Value::Int(_) | Value::Bool(_),
                    Value::Int(_) | Value::Bool(_) | Value::Float(_)
                )
            );
            let equal = value::compare(CmpOp::Eq, plain, &given);
            if same && matches!(equal, Flow::Value(Value::Bool(true))) {
                return good(c.clone());
            }
        }
        let shown: Vec<String> = choices.iter().map(|c| c.to_string()).collect();
        let expected = listed(&shown);
        let p = Problem::new("literal_error", &format!("Input should be {expected}"), &v);
        Ok(Some(Err(vec![p.with("expected", Value::str(&expected))])))
    }

    /// The items of `v`, when pydantic takes it for a list, a tuple or a set.
    fn listed_items(&mut self, v: &Value) -> R<Option<Vec<Value>>> {
        Ok(match v {
            Value::List(l) if l.kind != value::ListKind::Bytes => Some(l.borrow().clone()),
            Value::Tuple(t) => Some(t.to_vec()),
            Value::Set(s, _) => Some(s.borrow().clone()),
            Value::View(k, d) => Some(value::view_items(*k, d)),
            Value::Range(..) | Value::Gen(_) => match self.iterate(v) {
                Ok(items) => Some(items),
                Err(flow) => {
                    self.flow(flow)?;
                    None
                }
            },
            _ => None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn sequence(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        of: &str,
        item: &[&Expr],
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        if self.is_outside(&v) {
            self.taken_as_given();
            return good(v);
        }
        let Some(items) = self.listed_items(&v)? else {
            let (kind, name) = match of {
                "list" => ("list_type", "list"),
                "set" => ("set_type", "set"),
                "tuple" => ("tuple_type", "tuple"),
                _ => ("frozen_set_type", "frozenset"),
            };
            return bad(kind, &format!("Input should be a valid {name}"), &v);
        };
        let mut made = Vec::with_capacity(items.len());
        let mut problems = Vec::new();
        for (i, x) in items.into_iter().enumerate() {
            let r = match item.first() {
                Some(e) => self.fits(at, scope, e, x, found, depth)?,
                None => Some(Ok(x)),
            };
            match r {
                Some(Ok(v)) => made.push(v),
                Some(Err(all)) => {
                    let i = Value::Int(i as i64);
                    problems.extend(all.into_iter().map(|p| p.below(i.clone())));
                }
                None => return Ok(None),
            }
        }
        if !problems.is_empty() {
            return Ok(Some(Err(problems)));
        }
        let made = match of {
            "list" => Flow::Value(Value::list(made)),
            "tuple" => Flow::Value(Value::tuple(made)),
            of => self.make_set(made, of == "frozenset"),
        };
        Ok(self.flow(made)?.map(Ok))
    }

    fn a_tuple(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        items: &[&Expr],
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        if let [one, Expr::EllipsisLiteral(_)] = items {
            return self.sequence(at, scope, "tuple", &[one], v, found, depth);
        }
        if self.is_outside(&v) {
            self.taken_as_given();
            return good(v);
        }
        let Some(given) = self.listed_items(&v)? else {
            return bad("tuple_type", "Input should be a valid tuple", &v);
        };
        // `Tuple[()]`.
        let items: Vec<&Expr> = match items {
            [Expr::Tuple(t)] if t.elts.is_empty() => Vec::new(),
            all => all.to_vec(),
        };
        let mut made = Vec::new();
        let mut problems = Vec::new();
        for (i, e) in items.iter().enumerate() {
            let r = match given.get(i) {
                Some(x) => self.fits(at, scope, e, x.clone(), found, depth)?,
                None => Some(Err(vec![Problem::new("missing", "Field required", &v)])),
            };
            match r {
                Some(Ok(v)) => made.push(v),
                Some(Err(all)) => {
                    let i = Value::Int(i as i64);
                    problems.extend(all.into_iter().map(|p| p.below(i.clone())));
                }
                None => return Ok(None),
            }
        }
        if given.len() > items.len() {
            let (n, m) = (items.len() as i64, given.len() as i64);
            let s = if n == 1 { "" } else { "s" };
            let msg = format!("Tuple should have at most {n} item{s} after validation, not {m}");
            let p = Problem::new("too_long", &msg, &v)
                .with("field_type", Value::str("Tuple"))
                .with("max_length", Value::Int(n))
                .with("actual_length", Value::Int(m));
            return Ok(Some(Err(vec![p])));
        }
        match problems.is_empty() {
            true => good(Value::tuple(made)),
            false => Ok(Some(Err(problems))),
        }
    }

    fn a_dict(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        [key, held]: [&Expr; 2],
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let Value::Dict(d) = &v else {
            return match self.is_outside(&v) {
                true => {
                    self.taken_as_given();
                    good(v)
                }
                false => bad("dict_type", "Input should be a valid dictionary", &v),
            };
        };
        let pairs = d.borrow().clone();
        let mut made = Vec::with_capacity(pairs.len());
        let mut problems = Vec::new();
        for (k, x) in pairs {
            // A key in a place is itself, or its text.
            let shown = match &k {
                Value::Str(_) | Value::Int(_) => k.clone(),
                k => Value::str(&k.to_string()),
            };
            let new_key = self.fits(at, scope, key, k, found, depth)?;
            let new = self.fits(at, scope, held, x, found, depth)?;
            let (Some(new_key), Some(new)) = (new_key, new) else {
                return Ok(None);
            };
            match (new_key, new) {
                (Ok(k), Ok(v)) => made.push((k, v)),
                (k, v) => {
                    let of_key = Value::str("[key]");
                    let key = k.err().unwrap_or_default().into_iter();
                    problems.extend(key.map(|p| p.below(of_key.clone()).below(shown.clone())));
                    let held = v.err().unwrap_or_default().into_iter();
                    problems.extend(held.map(|p| p.below(shown.clone())));
                }
            }
        }
        if !problems.is_empty() {
            return Ok(Some(Err(problems)));
        }
        let out = Value::dict(Vec::new());
        if let Value::Dict(o) = &out {
            for (k, v) in made {
                if let flow @ Flow::Raise { .. } = value::dict_set(o, k, v) {
                    self.flow(flow)?;
                }
            }
        }
        good(out)
    }

    /// `v` for a builtin type.
    fn plain(&mut self, at: Site<'_>, name: &str, v: Value, depth: usize) -> Made {
        if self.is_outside(&v) {
            if name != "object" {
                self.taken_as_given();
            }
            return good(v);
        }
        if at.model.flag("strict") && name != "object" {
            let fine = v.type_name() == name || (name == "float" && v.type_name() == "int");
            if !fine {
                return self.outside_type(name, v);
            }
        }
        // A member of an Enum with a mixin, as the plain value.
        let given = match &v {
            Value::Enum(_) => v.underlying().unwrap_or(&v).clone(),
            v => v.clone(),
        };
        let of_bytes = |b: &[u8]| std::str::from_utf8(b).ok().map(Value::str);
        // pydantic 1 converts some values otherwise.
        if at.model.either
            && !matches!(
                (name, &given),
                ("str", Value::Str(_))
                    | ("int", Value::Int(_) | Value::BigInt(_))
                    | ("float", Value::Float(_) | Value::Int(_))
                    | ("bool", Value::Bool(_))
                    | ("bytes", Value::Bytes(_))
                    | ("list", Value::List(_))
                    | ("dict", Value::Dict(_))
                    | ("tuple", Value::Tuple(_))
                    | ("set" | "frozenset", Value::Set(..))
                    | ("object", _)
            )
            && !matches!(given, Value::None)
        {
            return self.outside_type(name, v);
        }
        match name {
            "str" => {
                let text = match &given {
                    Value::Str(_) => Some(given.clone()),
                    Value::Bytes(b) => of_bytes(b),
                    Value::Int(_) | Value::Float(_) | Value::BigInt(_) | Value::Decimal(_)
                        if at.model.flag("coerce_numbers_to_str") =>
                    {
                        value::to_str(&given).map(|s| Value::str(&s))
                    }
                    _ => None,
                };
                match text {
                    Some(v) => self.of_model(at, v, depth),
                    None => bad("string_type", "Input should be a valid string", &v),
                }
            }
            "int" => self.an_int(given, v),
            "float" => {
                let parsing = "Input should be a valid number, unable to parse string as a number";
                let text = match &given {
                    Value::Str(s) => Some(s.to_string()),
                    Value::Bytes(b) => std::str::from_utf8(b).ok().map(str::to_owned),
                    _ => None,
                };
                if let Some(s) = text {
                    let made = match s.contains('_') && s.trim() != s {
                        true => None,
                        false => match value::to_float(&Value::str(&s)) {
                            Flow::Value(f) => Some(f),
                            _ => None,
                        },
                    };
                    return match made {
                        Some(f) => good(f),
                        None => bad("float_parsing", parsing, &v),
                    };
                }
                match given {
                    Value::Float(_) => good(given),
                    Value::Int(_) | Value::BigInt(_) | Value::Bool(_) | Value::Decimal(_) => {
                        Ok(self.flow(value::to_float(&given))?.map(Ok))
                    }
                    _ => bad("float_type", "Input should be a valid number", &v),
                }
            }
            "bool" => {
                let parsing = "Input should be a valid boolean, unable to interpret input";
                let text = match &given {
                    Value::Bool(_) => return good(given),
                    Value::Int(n @ (0 | 1)) => return good(Value::Bool(*n == 1)),
                    Value::Float(f) if *f == 0.0 || *f == 1.0 => {
                        return good(Value::Bool(*f == 1.0));
                    }
                    Value::Int(_) => return bad("bool_parsing", parsing, &v),
                    Value::Str(s) => s.to_string(),
                    Value::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
                    _ => return bad("bool_type", "Input should be a valid boolean", &v),
                };
                match text.to_ascii_lowercase().as_str() {
                    "0" | "off" | "f" | "false" | "n" | "no" => good(Value::Bool(false)),
                    "1" | "on" | "t" | "true" | "y" | "yes" => good(Value::Bool(true)),
                    _ => bad("bool_parsing", parsing, &v),
                }
            }
            "bytes" => match &given {
                Value::Bytes(_) => good(given),
                Value::Str(s) => good(Value::Bytes(s.as_bytes().into())),
                _ => bad("bytes_type", "Input should be a valid bytes", &v),
            },
            "list" | "set" | "frozenset" | "tuple" => match (name, &v) {
                ("list", Value::List(l)) if l.kind == value::ListKind::Plain => {
                    good(Value::list(l.borrow().clone()))
                }
                ("tuple", Value::Tuple(_)) => good(v),
                _ => {
                    let scope = In {
                        module: "",
                        written: false,
                    };
                    self.sequence(at, scope, name, &[], v, &[], depth)
                }
            },
            "dict" => match &v {
                Value::Dict(d) => good(Value::dict(d.borrow().clone())),
                _ => bad("dict_type", "Input should be a valid dictionary", &v),
            },
            "object" => good(v),
            "type" => match &v {
                Value::Class(_) => good(v),
                _ => bad("is_type", "Input should be a type", &v),
            },
            name => self.outside_type(name, v),
        }
    }

    fn an_int(&mut self, given: Value, v: Value) -> Made {
        let text = match &given {
            Value::Str(s) => Some(s.to_string()),
            Value::Bytes(b) => std::str::from_utf8(b).ok().map(str::to_owned),
            _ => None,
        };
        if let Some(s) = text {
            return match int_of_text(&s) {
                Some(n) => good(n),
                None => bad(
                    "int_parsing",
                    "Input should be a valid integer, unable to parse string as an integer",
                    &v,
                ),
            };
        }
        match given {
            Value::Int(_) | Value::BigInt(_) => good(given),
            Value::Bool(b) => good(Value::Int(b.into())),
            Value::Float(f) if !f.is_finite() => {
                bad("finite_number", "Input should be a finite number", &v)
            }
            Value::Float(f) if f.fract() != 0.0 => bad(
                "int_from_float",
                "Input should be a valid integer, got a number with a fractional part",
                &v,
            ),
            Value::Float(f) if f.abs() >= 9.2e18 => bad(
                "int_parsing_size",
                "Unable to parse input string as an integer, exceeded maximum size",
                &v,
            ),
            Value::Float(_) => Ok(self.flow(value::to_int(&given))?.map(Ok)),
            Value::Decimal(_) => {
                let Some(n) = self.flow(value::to_int(&given))? else {
                    return Ok(None);
                };
                match value::compare(CmpOp::Eq, &n, &given) {
                    Flow::Value(Value::Bool(true)) => good(n),
                    _ => bad(
                        "int_from_float",
                        "Input should be a valid integer, got a number with a fractional part",
                        &v,
                    ),
                }
            }
            _ => bad("int_type", "Input should be a valid integer", &v),
        }
    }

    /// What the options of the model do with the text `v` of a field.
    fn of_model(&mut self, at: Site<'_>, v: Value, depth: usize) -> Made {
        let Value::Str(s) = &v else {
            return good(v);
        };
        let mut v = match at.model.strips() {
            true => Value::str(s.trim()),
            false => v,
        };
        for (names, option) in [
            (["str_min_length", "min_anystr_length"], "min_length"),
            (["str_max_length", "max_anystr_length"], "max_length"),
        ] {
            if let Some(n) = at.model.number(&names) {
                v = match self.within(option, Value::Int(n), v, depth)? {
                    Some(Ok(v)) => v,
                    other => return Ok(other),
                };
            }
        }
        if let Value::Str(s) = &v {
            if at.model.lowers() {
                return good(Value::str(&s.to_lowercase()));
            }
            if at.model.uppers() {
                return good(Value::str(&s.to_uppercase()));
            }
        }
        good(v)
    }

    /// `v` for the type named `full`.
    #[allow(clippy::too_many_arguments)]
    fn fits_named(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        whole: &Expr,
        full: &str,
        v: Value,
        found: &[(String, Value)],
        depth: usize,
    ) -> Made {
        let enums = self.snap.enums();
        let typing = [
            "typing.",
            "typing_extensions.",
            "collections.abc.",
            "collections.",
        ];
        if let Some(name) = typing.iter().find_map(|m| full.strip_prefix(m)) {
            return match name {
                "Any" => good(v),
                "List" => self.plain(at, "list", v, depth),
                "Dict" | "Mapping" | "MutableMapping" => self.plain(at, "dict", v, depth),
                "Set" => self.plain(at, "set", v, depth),
                "FrozenSet" => self.plain(at, "frozenset", v, depth),
                "Tuple" => self.plain(at, "tuple", v, depth),
                "Text" => self.plain(at, "str", v, depth),
                _ if self.is_outside(&v) => good(v),
                "Callable" => {
                    let object = match &v {
                        Value::Func(_) | Value::Class(_) => Some(true),
                        Value::Object(_) => Some(self.has_method(&v, "__call__")),
                        _ => Some(false),
                    };
                    match object {
                        Some(true) => good(v),
                        _ => bad("callable_type", "Input should be callable", &v),
                    }
                }
                "Sequence" if matches!(v, Value::List(_) | Value::Tuple(_)) => good(v),
                "Hashable" if value::described_by_text(&v) => good(v),
                "Type" if matches!(v, Value::Class(_)) => good(v),
                _ => self.checked_outside(at, scope, whole, v),
            };
        }
        if let Some((_, of, limits)) = full
            .strip_prefix("pydantic.")
            .and_then(|n| NAMED.iter().find(|(m, _, _)| *m == n))
        {
            let mut v = match self.plain(at, of, v, depth)? {
                Some(Ok(v)) => v,
                other => return Ok(other),
            };
            for (name, limit) in *limits {
                let limit = match *of {
                    "float" => Value::Float(*limit as f64),
                    _ => Value::Int(*limit),
                };
                v = match self.within(name, limit, v, depth)? {
                    Some(Ok(v)) => v,
                    other => return Ok(other),
                };
            }
            return good(v);
        }
        let alias = enums.type_aliases.get(full);
        if let Some(text) = alias.or_else(|| enums.annotation_aliases.get(full)) {
            let module = full
                .rsplit_once('.')
                .map_or(scope.module, |(m, _)| m)
                .to_owned();
            // The alias where it is written: its options have a place.
            let place = self.alias_place(&module, &full[module.len() + 1..]);
            if let Some(e) = place {
                let scope = In {
                    module: &module,
                    written: true,
                };
                return self.fits(at, scope, e, v, found, depth);
            }
            let Some(inner) = super::super::nesting::parse_expression(text) else {
                return self.checked_outside(at, scope, whole, v);
            };
            let scope = In {
                module: &module,
                written: false,
            };
            return self.fits(at, scope, inner.expr(), v, found, depth);
        }
        if enums.classes.contains_key(full) {
            return self.a_member(at, full, v, depth);
        }
        if let Some(def) = enums.record_def(full) {
            return self.an_object(at, scope, whole, full, def, v, depth);
        }
        // `UserId = NewType("UserId", int)`.
        if let Some(of) = self.new_type(full) {
            let module = full
                .rsplit_once('.')
                .map_or(scope.module, |(m, _)| m)
                .to_owned();
            let scope = In {
                module: &module,
                written: true,
            };
            return self.fits(at, scope, of, v, found, depth);
        }
        if self.is_outside(&v) {
            self.taken_as_given();
            return good(v);
        }
        self.outside_kind(at, scope, whole, full, v, depth)
    }

    /// The expression assigned to `name` at the top of `module`, when it is
    /// assigned there once.
    fn alias_place(&self, module: &str, name: &str) -> Option<&'a Expr> {
        let m = self.snap.parsed_module(module)?;
        let mut found = super::super::effective_body(&m.ast.body)
            .into_iter()
            .filter_map(|s| match s {
                Stmt::Assign(a) if matches!(a.targets.as_slice(), [Expr::Name(n)] if n.id.as_str() == name) => {
                    Some(a.value.as_ref())
                }
                Stmt::AnnAssign(a) if matches!(a.target.as_ref(), Expr::Name(n) if n.id.as_str() == name) => {
                    a.value.as_deref()
                }
                _ => None,
            });
        let one = found.next()?;
        found.next().is_none().then_some(one)
    }

    fn new_type(&self, full: &str) -> Option<&'a Expr> {
        let (module, name) = full.rsplit_once('.')?;
        let Expr::Call(c) = self.alias_place(module, name)? else {
            return None;
        };
        let of = self.snap.enums().resolve(module, &dotted(&c.func)?)?;
        match (of.as_str(), c.arguments.args.as_ref()) {
            ("typing.NewType" | "typing_extensions.NewType", [_, of]) => Some(of),
            _ => None,
        }
    }

    /// A member of an Enum: itself, or found by its value.
    fn a_member(&mut self, at: Site<'_>, full: &str, v: Value, depth: usize) -> Made {
        let plain = at.model.flag("use_enum_values");
        let shown = |v: Value| {
            let held = match &v {
                Value::Enum(m) if plain => m.value.clone(),
                _ => None,
            };
            held.unwrap_or(v)
        };
        if let Value::Enum(m) = &v
            && *m.class == *full
        {
            return good(shown(v));
        }
        if self.is_outside(&v) {
            self.taken_as_given();
            return good(v);
        }
        let of_int =
            (self.snap.enums().classes.get(full)).is_some_and(|c| c.kind == value::EnumKind::Int);
        // The members of an `IntEnum` are found by the text of a number.
        let given = match &v {
            Value::Str(s) if of_int => int_of_text(s).unwrap_or_else(|| v.clone()),
            v => v.clone(),
        };
        let class = Value::Class(full.into());
        self.handlers += 1;
        let made = self.call_value(&class, vec![Some(given)], Vec::new(), depth + 1);
        self.handlers -= 1;
        match made {
            Ok(Some(v)) => good(shown(v)),
            Ok(None) => Ok(None),
            Err(Abort::Raise { exc, .. }) if exc == "ValueError" => {
                self.user_raise = None;
                let members = self.iterate(&class).unwrap_or_default();
                let values: Vec<String> = (members.iter())
                    .filter_map(|m| match m {
                        Value::Enum(m) => Some(m.value.as_ref()?.to_string()),
                        _ => None,
                    })
                    .collect();
                let expected = listed(&values);
                let p = Problem::new("enum", &format!("Input should be {expected}"), &v);
                Ok(Some(Err(vec![p.with("expected", Value::str(&expected))])))
            }
            Err(e) => Err(e),
        }
    }

    /// An object of a class of the analyzed code: a model, a dataclass or
    /// any other.
    #[allow(clippy::too_many_arguments)]
    fn an_object(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        whole: &Expr,
        full: &str,
        def: &'a crate::languages::python::enums::RecordDef,
        v: Value,
        depth: usize,
    ) -> Made {
        use crate::languages::python::enums::RecordKind;
        if let Value::Object(o) = &v
            && !value::is_placeholder(&o.class)
        {
            let of = self.snap.enums().record_def(&o.class);
            if o.class == full || of.is_some_and(|r| r.bases.iter().any(|b| b == full)) {
                return good(v);
            }
        }
        if self.is_outside(&v) {
            self.taken_as_given();
            return good(v);
        }
        let short = full.rsplit('.').next().unwrap_or(full);
        if def.model.is_some() {
            return self.model_of(full, v, at.model.flag("from_attributes"), depth);
        }
        let of_pydantic = def.bases.iter().any(|b| b.starts_with("pydantic"));
        if def.kind == RecordKind::Plain && !of_pydantic && self.outside_bases(full).is_empty() {
            let own = |m: &str| self.snap.enums().find_method(full, m).is_some();
            if !own("__get_pydantic_core_schema__") && !own("__get_validators__") {
                let msg = format!("Input should be an instance of {short}");
                let p = Problem::new("is_instance_of", &msg, &v);
                return Ok(Some(Err(vec![p.with("class", Value::str(short))])));
            }
        }
        if def.kind == RecordKind::Dataclass && !matches!(v, Value::Dict(_)) {
            let msg = format!("Input should be a dictionary or an instance of {short}");
            let p = Problem::new("dataclass_type", &msg, &v);
            return Ok(Some(Err(vec![p.with("class_name", Value::str(short))])));
        }
        self.checked_outside(at, scope, whole, v)
    }

    /// A type of the standard library or of another package.
    fn outside_kind(
        &mut self,
        at: Site<'_>,
        scope: In<'_>,
        whole: &Expr,
        full: &str,
        v: Value,
        depth: usize,
    ) -> Made {
        let keeps = match (full, &v) {
            ("datetime.datetime", Value::DateTime(_))
            | ("datetime.date", Value::Date(_))
            | ("datetime.timedelta", Value::TimeDelta(_))
            | ("decimal.Decimal", Value::Decimal(_))
            | ("re.Pattern" | "typing.Pattern", Value::Pattern(_)) => true,
            ("pathlib.Path" | "pathlib.PurePath", v) => self.path_info(v).is_some(),
            _ => false,
        };
        if keeps {
            return good(v);
        }
        match (full, &v) {
            ("decimal.Decimal", Value::Int(_) | Value::Str(_) | Value::Float(_))
                if !at.model.either =>
            {
                let text = Value::str(&value::to_str(&v).unwrap_or_default());
                let class = Value::Class(full.into());
                self.handlers += 1;
                let made = self.call_value(&class, vec![Some(text)], Vec::new(), depth + 1);
                self.handlers -= 1;
                match made {
                    Err(Abort::Raise { .. }) => {
                        bad("decimal_parsing", "Input should be a valid decimal", &v)
                    }
                    made => Ok(made?.map(Ok)),
                }
            }
            ("pathlib.Path", Value::Str(_)) => {
                let args = [Some(v)];
                Ok(self.external_call("pathlib.Path", &args, &[]).map(Ok))
            }
            _ => self.checked_outside(at, scope, whole, v),
        }
    }
}

/// The values found so far, as `info.data` or `values`.
pub(super) fn named(found: &[(String, Value)]) -> Value {
    let pairs = found.iter().map(|(k, v)| (Value::str(k), v.clone()));
    Value::dict(pairs.collect())
}

/// Whether the annotation takes `None` beside other types.
fn is_optional(e: &Expr) -> bool {
    match e {
        Expr::NoneLiteral(_) => true,
        Expr::BinOp(b) if b.op == Operator::BitOr => is_optional(&b.left) || is_optional(&b.right),
        Expr::Subscript(s) => match dotted(&s.value).as_deref() {
            Some([.., "Optional"]) => true,
            Some([.., "Union"]) => match s.slice.as_ref() {
                Expr::Tuple(t) => t.elts.iter().any(is_optional),
                _ => false,
            },
            Some([.., "Annotated"]) => match s.slice.as_ref() {
                Expr::Tuple(t) => t.elts.first().is_some_and(is_optional),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

/// How the errors of a union name one of its types.
fn type_label(e: &Expr) -> String {
    match e {
        Expr::NoneLiteral(_) => "none".into(),
        Expr::Name(_) | Expr::Attribute(_) => {
            let parts = dotted(e).unwrap_or_default();
            let last = parts.last().copied().unwrap_or_default();
            match last {
                "List" => "list[any]".into(),
                "list" => "list[any]".into(),
                "dict" | "Dict" => "dict[any,any]".into(),
                "set" | "Set" => "set[any]".into(),
                "Any" => "any".into(),
                name => name.to_owned(),
            }
        }
        Expr::Subscript(s) => {
            let of = dotted(&s.value).unwrap_or_default();
            let of = of.last().copied().unwrap_or_default();
            let items: Vec<&Expr> = match s.slice.as_ref() {
                Expr::Tuple(t) => t.elts.iter().collect(),
                e => vec![e],
            };
            if of == "Literal" {
                let shown = items.iter().filter_map(|e| literal(e));
                let shown: Vec<String> = shown.map(|v| v.to_string()).collect();
                return format!("literal[{}]", shown.join(","));
            }
            if of == "Annotated" {
                return items.first().map_or_else(String::new, |e| type_label(e));
            }
            let inner: Vec<String> = items.iter().map(|e| type_label(e)).collect();
            match of {
                "Optional" => format!("nullable[{}]", inner.join(",")),
                of => format!("{}[{}]", of.to_lowercase(), inner.join(",")),
            }
        }
        _ => "function".into(),
    }
}
