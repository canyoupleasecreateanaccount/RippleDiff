//! Two runs that raise the same type of exception on purpose: a status or
//! an exit code it holds is part of what the function does, its text is not.

use crate::languages::python::eval::same_outside_class;
use crate::languages::python::value::{self, Object, Value};

/// A value of an exception that is compared: no text, nothing from outside.
fn plain(v: &Value) -> bool {
    matches!(
        v,
        Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::None | Value::Enum(_)
    )
}

fn differ(b: &Value, a: &Value) -> bool {
    plain(b) && plain(a) && !b.same(a)
}

fn shown(name: &str, b: &Value, a: &Value) -> String {
    format!("the exception holds another {name}: {b} before, {a} after")
}

/// The arguments an exception was made with.
fn arguments(o: &Object) -> Vec<Value> {
    match o.get("args") {
        Some(Value::Tuple(items)) => items.to_vec(),
        _ => Vec::new(),
    }
}

/// What a constructor outside the analyzed code got, with the keywords.
fn given(o: &Object) -> Vec<(Option<String>, Value)> {
    let all = value::outside_init_args(o).unwrap_or_default();
    let one = |v: Value| match &v {
        Value::Tuple(kv) if let [Value::Str(k), v] = &kv[..] => (Some(k.to_string()), v.clone()),
        _ => (None, v),
    };
    all.into_iter().map(one).collect()
}

/// Whether two exceptions are of one class: `shown` is how each reads,
/// `class` the full name where the class is one outside the code.
pub(super) fn same_class(
    (shown_b, class_b): (&str, Option<&str>),
    (shown_a, class_a): (&str, Option<&str>),
) -> bool {
    fn name(shown: &str) -> &str {
        shown.split(':').next().unwrap_or(shown)
    }
    if class_b.is_none() && class_a.is_none() {
        return name(shown_b) == name(shown_a);
    }
    let (b, a) = (
        class_b.unwrap_or(name(shown_b)),
        class_a.unwrap_or(name(shown_a)),
    );
    same_outside_class(b, a)
}

/// The code the text of an exception starts with: `404: Not found` of an
/// `HTTPException`, `2` of a `SystemExit`.
fn code_of(reason: &str) -> Option<i64> {
    let (name, text) = reason.split_once(':')?;
    let name = name.rsplit('.').next()?;
    let text = text.trim();
    let web = name.contains("HTTP") || name.contains("Http");
    let number = match text.split_once(':') {
        Some((n, _)) if web => n,
        _ => text,
    };
    number.trim().parse().ok()
}

/// How the exceptions of two runs that raise the same type differ in what
/// they hold beside texts. `before`, `after`: how each reads, and the
/// object where it is known.
pub(super) fn other_values(
    before: (&str, Option<&Value>),
    after: (&str, Option<&Value>),
) -> Option<String> {
    if let (Some(Value::Object(b)), Some(Value::Object(a))) = (before.1, after.1)
        && b.class == a.class
    {
        let held = |o: &Object| value::assigned_attrs(o);
        let (own_b, own_a) = (held(b), held(a));
        for (name, vb) in &own_b {
            if let Some((_, va)) = own_a.iter().find(|(n, _)| n == name)
                && differ(vb, va)
            {
                return Some(shown(name, vb, va));
            }
        }
        let (args_b, args_a) = (arguments(b), arguments(a));
        if args_b.len() == args_a.len()
            && let Some((vb, va)) = args_b.iter().zip(&args_a).find(|(b, a)| differ(b, a))
        {
            return Some(shown("value", vb, va));
        }
    }
    if let (Some(Value::Object(b)), Some(Value::Object(a))) = (before.1, after.1)
        && value::is_external(&b.class) == value::is_external(&a.class)
    {
        let (given_b, given_a) = (given(b), given(a));
        for (at, (name, vb)) in given_b.iter().enumerate() {
            let other = match name {
                Some(name) => given_a.iter().find(|(n, _)| n.as_ref() == Some(name)),
                None => given_a.get(at).filter(|(n, _)| n.is_none()),
            };
            if let Some((_, va)) = other
                && differ(vb, va)
            {
                let first = at == 0 && code_of(before.0).is_some();
                let name = name
                    .as_deref()
                    .unwrap_or(if first { "code" } else { "value" });
                return Some(shown(name, vb, va));
            }
        }
    }
    let (b, a) = (code_of(before.0)?, code_of(after.0)?);
    (b != a).then(|| shown("code", &Value::Int(b), &Value::Int(a)))
}
