//! The objects a run builds for its `{"new": ...}` inputs, also inside
//! other inputs (`[Order(...)]`, a constructor's argument).

use super::*;

/// Whether `v` describes an object to build, itself or inside.
pub(super) fn holds_new(v: &Value, depth: usize) -> bool {
    let inside = |x: &Value| holds_new(x, depth + 1);
    depth < 8
        && match v {
            Value::New(_) => true,
            Value::List(l) => l.quiet().iter().any(inside),
            Value::Tuple(items) => items.iter().any(inside),
            Value::Dict(d) => d.quiet().iter().any(|(_, x)| inside(x)),
            Value::Object(o) => o.attrs.quiet().iter().any(|(_, x)| inside(x)),
            _ => false,
        }
}

impl Interp<'_> {
    /// `v` with the objects it describes, made by calling their classes,
    /// the innermost first. `None`: one of them is not known.
    pub(super) fn built_input(&mut self, v: &Value) -> R<Val> {
        if !holds_new(v, 0) {
            return Ok(Some(v.clone()));
        }
        let mut all = |items: Vec<Value>| -> R<Option<Vec<Value>>> {
            items.iter().map(|x| self.built_input(x)).collect()
        };
        Ok(match v {
            Value::New(n) => {
                let Some(mut kwargs) = self.built_args(n)? else {
                    return Ok(None);
                };
                let positional = self.given_by_position(&n.class, &mut kwargs);
                let name = n.class.rsplit('.').next().unwrap_or(&n.class);
                let on = (n.unfinished)
                    .then(|| self.construct_on(&n.class, name, positional.clone(), kwargs.clone()))
                    .flatten();
                return on.unwrap_or_else(|| self.construct(&n.class, positional, kwargs, 0));
            }
            Value::List(l) => all(l.borrow().clone())?.map(Value::list),
            Value::Tuple(items) => all(items.to_vec())?.map(Value::tuple),
            Value::Dict(d) => {
                let (keys, values) = d.borrow().iter().cloned().unzip::<_, _, Vec<_>, _>();
                all(values)?.map(|values| Value::dict(keys.into_iter().zip(values).collect()))
            }
            Value::Object(o) => {
                let (names, values) = o.attrs.borrow().iter().cloned().unzip::<_, _, Vec<_>, _>();
                all(values)?.map(|values| {
                    Value::Object(std::rc::Rc::new(value::Object {
                        class: o.class.clone(),
                        kind: o.kind,
                        frozen: o.frozen,
                        eq: o.eq,
                        order: o.order,
                        fields: o.fields.clone(),
                        unshown: o.unshown.clone(),
                        uncompared: o.uncompared.clone(),
                        attrs: super::super::watch::Tracked::new(
                            names.into_iter().zip(values).collect(),
                        ),
                        unresolved: o.unresolved,
                        custom: o.custom,
                        unknown: o.unknown.clone(),
                    }))
                })
            }
            other => Some(other.clone()),
        })
    }

    /// What the stub `v` of `callee` gives a call.
    pub(super) fn given_by_stub(&mut self, callee: &str, v: &Value) -> R<Val> {
        match self.built_input(&v.deep_copy()) {
            Err(Abort::Raise { exc, msg }) => Ok(self.unknown(format!(
                "the stub value of {callee} cannot be built in this version ({exc}: {msg})"
            ))),
            other => other,
        }
    }

    /// The arguments of the call `n` describes, by name.
    pub(super) fn built_args(&mut self, n: &value::NewVal) -> R<Option<Vec<(String, Val)>>> {
        let mut args = Vec::new();
        for (name, x) in &n.args {
            let Some(x) = self.built_input(x)? else {
                return Ok(None);
            };
            args.push((name.clone(), Some(x)));
        }
        Ok(Some(args))
    }
}
