//! Inputs that are objects of pydantic models: made by their constructors
//! from values for the fields, which the bounds of the fields let through
//! first.

use super::*;
use crate::languages::python::enums::models::Does;
use crate::languages::python::enums::{ModelDef, ModelField, Written};
use crate::languages::python::library;

/// The model `class`, when every version that has the class knows its fields
/// and leaves the constructor to pydantic.
pub(super) fn model_of<'e>(class: &str, envs: &[&'e dyn SimEnv]) -> Option<&'e ModelDef> {
    let mut found = None;
    for e in envs {
        let Some(record) = e.enums().module_record(class) else {
            continue;
        };
        let model = by_fields(*e, class, record)?;
        found = found.or(Some(model));
    }
    found
}

/// The model of `record` when an object is made by giving its fields.
pub(super) fn by_fields<'e>(
    env: &dyn SimEnv,
    class: &str,
    record: &'e RecordDef,
) -> Option<&'e ModelDef> {
    let model = record.model.as_deref()?;
    let (init, _) = env.enums().find_method(class, "__init__")?;
    let is_field = |name: &str| {
        model
            .fields
            .iter()
            .any(|f| given_as(model, f) == Some(name))
    };
    (record.opaque.is_none()
        && model.fields.iter().all(|f| given_as(model, f).is_some())
        && (init == library::MODEL_INIT || objects::hands_fields_on(env, class, &is_field)))
    .then_some(model)
}

/// The name the constructor takes `field` by, `None` when it is computed.
fn given_as<'m>(model: &'m ModelDef, field: &'m ModelField) -> Option<&'m str> {
    if model.by_name() {
        return Some(&field.name);
    }
    if model.config.contains_key("alias_generator") && field.aliases.is_empty() {
        return None;
    }
    Some(field.aliases.first().unwrap_or(&field.name))
}

/// Stands among the values of a field for a constructor called without it.
const LEFT_OUT: &str = "its default";

fn is_left_out(v: &Value) -> bool {
    v.same(&external_input(LEFT_OUT))
}

/// The arguments of the constructor for these values of the fields of `def`:
/// those that are the default of a field are left out, as code does, since a
/// default is not checked.
pub(super) fn arguments(
    model: &ModelDef,
    def: &RecordDef,
    values: Vec<Value>,
) -> Vec<(String, Value)> {
    let given = |(f, v): (&FieldDef, Value)| {
        let field = model.field(&f.name)?;
        let default = match &field.default {
            FieldDefault::Literal(l) => Value::from_json_lit(l).same(&v),
            FieldDefault::Factory(made) => match (made.as_str(), &v) {
                ("list", Value::List(l)) => l.borrow().is_empty(),
                ("dict", Value::Dict(d)) => d.borrow().is_empty(),
                _ => false,
            },
            _ => false,
        };
        (!default && !is_left_out(&v)).then(|| Some((given_as(model, field)?.to_owned(), v)))?
    };
    def.fields.iter().zip(values).filter_map(given).collect()
}

/// The module whose names the annotation of the field `name` uses.
pub(super) fn module_of_field<'m>(def: &'m RecordDef, name: &str) -> Option<&'m str> {
    let field = def.model.as_deref()?.field(name)?;
    Some(&field.kind.as_ref()?.module)
}

/// The candidates `values` of the field `name`, with one its bounds let
/// through first, then those at the bounds. `None` for a field that keeps
/// its default instead.
pub(super) fn values_of_field(
    env: &dyn SimEnv,
    def: &RecordDef,
    name: &str,
    values: Option<Vec<Value>>,
    read: bool,
    cap: usize,
) -> Option<Vec<Value>> {
    let field = def.model.as_deref()?.field(name)?;
    let required = matches!(field.default, FieldDefault::Required);
    // One that is not read keeps a default made by a call; for one that is
    // read it is one of the values.
    let made = match &field.default {
        FieldDefault::Required | FieldDefault::Literal(_) => false,
        FieldDefault::Factory(made) => !matches!(made.as_str(), "list" | "dict" | "set"),
        _ => true,
    };
    if !required && !read && !matches!(field.default, FieldDefault::Literal(_)) {
        return None;
    }
    let Some(mut values) = values.filter(|v| !v.is_empty()) else {
        return required.then(|| vec![external_input(name)]);
    };
    let bounds = Bounds::of(env, field);
    let mut out: Vec<Value> = Vec::new();
    if made {
        out.push(external_input(LEFT_OUT));
    }
    if !bounds.any() {
        out.extend(values);
        return Some(out);
    }
    for v in &mut values {
        if let Some(fitting) = bounds.fitted(v) {
            *v = fitting;
        }
    }
    for v in (values.first().cloned().into_iter())
        .chain(bounds.edges(values.first()))
        .chain(values.into_iter().skip(1))
    {
        if !out.iter().any(|o| o.same(&v)) {
            out.push(v);
        }
    }
    out.truncate(cap);
    Some(out)
}

/// The dotted names of a body that hold one of `words`.
struct Mentions<'a> {
    words: &'a BTreeSet<String>,
    found: Vec<Vec<&'a str>>,
}

impl<'a> Mentions<'a> {
    fn among(words: &'a BTreeSet<String>) -> Mentions<'a> {
        Mentions {
            words,
            found: Vec::new(),
        }
    }
}

impl<'a> Visitor<'a> for Mentions<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        let parts = match expr {
            Expr::Name(n) if !self.words.contains(n.id.as_str()) => return,
            Expr::Name(_) | Expr::Attribute(_) => dotted(expr),
            _ => None,
        };
        match parts {
            Some(parts) => {
                if parts.iter().any(|p| self.words.contains(*p)) && !self.found.contains(&parts) {
                    self.found.push(parts);
                }
            }
            None => walk_expr(self, expr),
        }
    }
}

/// The models `function` names, also in the types of its parameters, and
/// those that are fields of them.
pub(super) fn named_in<'e>(env: &'e dyn SimEnv, function: &str) -> Vec<&'e ModelDef> {
    /// Most models of one function.
    const MOST: usize = 32;
    let index = env.enums();
    if index.model_words.is_empty() {
        return Vec::new();
    }
    let Some((def, _, _)) = env.function(function) else {
        return Vec::new();
    };
    let mut names = Mentions::among(&index.model_words);
    names.visit_body(&def.body);
    names.visit_parameters(&def.parameters);
    let mut found: Vec<&ModelDef> = Vec::new();
    let mut todo = vec![(
        env.module_of(function).unwrap_or_default().to_owned(),
        names,
    )];
    while let Some((module, names)) = todo.pop() {
        for parts in names.found {
            // `Item`, `schemas.Item.model_validate`.
            let record = (1..=parts.len()).rev().find_map(|n| {
                let full = index.resolve(&module, &parts[..n])?;
                index.module_record(&full)
            });
            let Some(model) = record.and_then(|r| r.model.as_deref()) else {
                continue;
            };
            if found.len() >= MOST || found.iter().any(|f| std::ptr::eq(*f, model)) {
                continue;
            }
            found.push(model);
            for w in model.fields.iter().filter_map(|f| f.kind.as_ref()) {
                let mut names = Mentions::among(&index.model_words);
                if let Some(e) = written(env, w) {
                    names.visit_expr(e);
                }
                todo.push((w.module.clone(), names));
            }
        }
    }
    found
}

/// The methods that check the fields of `model`.
pub(super) fn validators(model: &ModelDef) -> Vec<String> {
    let fields = model.checks.iter().map(|c| &c.does);
    (fields.chain(model.whole.iter().map(|c| &c.does)))
        .filter_map(|does| match does {
            Does::Method(symbol, _) => Some(symbol.clone()),
            Does::Given(..) => None,
        })
        .collect()
}

/// Values at the bounds of the fields of `model`, and the texts of a
/// `Literal[...]`.
pub(super) fn checked_against(env: &dyn SimEnv, model: &ModelDef) -> Vec<Value> {
    const LONGEST: usize = 1_000;
    let mut out = Vec::new();
    for field in &model.fields {
        let bounds = Bounds::of(env, field);
        for x in [bounds.least, bounds.most].into_iter().flatten() {
            out.push(match x.fract() == 0.0 && x.abs() < 1e15 {
                true => Value::Int(x as i64),
                false => Value::Float(x),
            });
        }
        for n in [bounds.shortest, bounds.longest].into_iter().flatten() {
            if (1..=LONGEST).contains(&n) {
                out.push(Value::str(&"x".repeat(n)));
            }
        }
        if field.annotation.contains("Literal")
            && let Some(e) = field.kind.as_ref().and_then(|w| written(env, w))
        {
            let mut lits = Literals::default();
            lits.visit_expr(e);
            out.extend(lits.strs.iter().map(|s| Value::str(s)));
        }
    }
    out
}

/// The expression `w` in the code of `env`.
fn written<'e>(env: &'e dyn SimEnv, w: &Written) -> Option<&'e Expr> {
    let module = env.parsed_module(&w.module)?;
    let range = ruff_text_size::TextRange::new(w.start.into(), w.end.into());
    crate::languages::python::eval::find_expr((&module.ast).into(), range)
}

/// The bounds of a field that are written as numbers.
#[derive(Default)]
struct Bounds {
    least: Option<f64>,
    most: Option<f64>,
    /// Whether `least` and `most` themselves are let through.
    least_in: bool,
    most_in: bool,
    shortest: Option<usize>,
    longest: Option<usize>,
}

impl Bounds {
    /// Those of `Field(ge=1)`, after `=` or in `Annotated[int, Field(ge=1)]`,
    /// `Annotated[int, Ge(1)]` and `conint(ge=1)`.
    fn of(env: &dyn SimEnv, field: &ModelField) -> Bounds {
        let mut out = Bounds::default();
        for w in [&field.kind, &field.value].into_iter().flatten() {
            if let Some(e) = written(env, w) {
                let module = &w.module;
                (Calls {
                    out: &mut out,
                    env,
                    module,
                })
                .visit_expr(e);
            }
        }
        out
    }

    fn any(&self) -> bool {
        self.least.is_some()
            || self.most.is_some()
            || self.shortest.is_some()
            || self.longest.is_some()
    }

    fn set(&mut self, name: &str, number: f64) {
        let size = (number >= 0.0).then_some(number as usize);
        match name {
            "ge" | "Ge" => (self.least, self.least_in) = (Some(number), true),
            "gt" | "Gt" => (self.least, self.least_in) = (Some(number), false),
            "le" | "Le" => (self.most, self.most_in) = (Some(number), true),
            "lt" | "Lt" => (self.most, self.most_in) = (Some(number), false),
            "min_length" | "min_items" | "MinLen" => self.shortest = size,
            "max_length" | "max_items" | "MaxLen" => self.longest = size,
            _ => {}
        }
    }

    fn lets(&self, x: f64) -> bool {
        self.least.is_none_or(|l| x > l || self.least_in && x == l)
            && self.most.is_none_or(|m| x < m || self.most_in && x == m)
    }

    /// A value like `v` that the bounds let through, when they refuse `v`
    /// and one is easily made.
    fn fitted(&self, v: &Value) -> Option<Value> {
        match v {
            Value::Int(n) if !self.lets(*n as f64) => {
                let least = self.least.map(|l| match self.least_in {
                    true => l.ceil(),
                    false => l.floor() + 1.0,
                });
                let most = self.most.map(|m| match self.most_in {
                    true => m.floor(),
                    false => m.ceil() - 1.0,
                });
                let x = match (least, most) {
                    (Some(l), _) if (*n as f64) < l => l,
                    (_, Some(m)) => m,
                    (Some(l), None) => l,
                    (None, None) => return None,
                };
                (self.lets(x) && x.abs() < 1e15).then_some(Value::Int(x as i64))
            }
            Value::Float(x) if !self.lets(*x) => {
                let x = match (self.least, self.most) {
                    (Some(l), Some(m)) => (l + m) / 2.0,
                    (Some(l), None) => l + 1.0,
                    (None, Some(m)) => m - 1.0,
                    (None, None) => return None,
                };
                self.lets(x).then_some(Value::Float(x))
            }
            Value::Str(s) => {
                let size = s.chars().count();
                let last = s.chars().last().unwrap_or('a');
                if let Some(least) = self.shortest.filter(|l| size < *l && *l <= 200) {
                    let more = std::iter::repeat_n(last, least - size);
                    return Some(Value::str(&s.chars().chain(more).collect::<String>()));
                }
                let most = self.longest.filter(|m| size > *m)?;
                Some(Value::str(&s.chars().take(most).collect::<String>()))
            }
            _ => None,
        }
    }

    /// The values at the bounds, and the ones past them.
    fn edges(&self, like: Option<&Value>) -> Vec<Value> {
        let whole = |x: f64| (x.fract() == 0.0 && x.abs() < 1e15).then_some(x as i64);
        let ends = [(self.least, -1i64), (self.most, 1)];
        match like {
            Some(Value::Int(_)) => (ends.iter())
                .filter_map(|(x, out)| Some((whole((*x)?)?, *out)))
                .flat_map(|(x, out)| [Value::Int(x), Value::Int(x + out)])
                .collect(),
            Some(Value::Float(_)) => (ends.iter())
                .filter_map(|(x, _)| Some(Value::Float((*x)?)))
                .collect(),
            Some(Value::Str(s)) => {
                let last = s.chars().last().unwrap_or('a').to_string();
                let long = self.longest.filter(|m| *m <= 200);
                let short = self.shortest.filter(|l| *l > 0 && *l <= 200);
                (long.map(|m| m + 1).into_iter())
                    .chain(short.map(|l| l - 1))
                    .map(|n| Value::str(&last.repeat(n)))
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

/// Reads the options of the calls in an expression.
struct Calls<'b> {
    out: &'b mut Bounds,
    env: &'b dyn SimEnv,
    module: &'b str,
}

impl Calls<'_> {
    /// The number `value` is, also by the name of a constant.
    fn set(&mut self, name: &str, value: &Expr) {
        let index = self.env.enums();
        let lit = crate::languages::python::enums::literal(value).or_else(|| {
            let full = index.resolve(self.module, &dotted(value)?)?;
            index.constants.get(&full).cloned()
        });
        match lit {
            Some(Lit::Int(n)) => self.out.set(name, n as f64),
            Some(Lit::Float(x)) => self.out.set(name, x),
            _ => {}
        }
    }
}

impl Visitor<'_> for Calls<'_> {
    fn visit_expr(&mut self, e: &Expr) {
        if let Expr::Call(c) = e {
            for k in &c.arguments.keywords {
                if let Some(name) = &k.arg {
                    self.set(name.as_str(), &k.value);
                }
            }
            if let ([only], Some(name)) = (
                &*c.arguments.args,
                dotted(&c.func).and_then(|parts| parts.last().map(|p| p.to_string())),
            ) {
                self.set(&name, only);
            }
        }
        walk_expr(self, e);
    }
}
