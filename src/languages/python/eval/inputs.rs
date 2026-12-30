//! The objects a run builds for its `{"new": ...}` inputs, also inside
//! other inputs (`[Order(...)]`, a constructor's argument).

use super::*;

/// Whether `v` describes an object to build, itself or inside.
pub(crate) fn holds_new(v: &Value, depth: usize) -> bool {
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

/// Most nested items of one module-level value copied as the entry starts.
const STATE_ITEMS: usize = 1_000;

impl Interp<'_> {
    /// A copy of the module-level names and class attributes the run read or
    /// set so far.
    pub(super) fn state_now(&self) -> Vec<(String, Option<Value>)> {
        let copy = |v: &Val| v.as_ref().and_then(|v| v.snapshot(STATE_ITEMS));
        (self.module_state.iter())
            .map(|(n, v)| (n.clone(), copy(v)))
            .collect()
    }

    /// An input just built, with the fields its dataclass leaves to code
    /// that runs later (`tick: int = field(init=False)`, set by a method
    /// that is called first): each is a value from outside.
    pub(super) fn with_late_fields(&mut self, made: Val) -> Val {
        if let Some(Value::Object(o)) = &made
            && o.kind == value::ObjectKind::Dataclass
            && let Some(def) = self.snap.enums().record_def(&o.class)
        {
            let late = |f: &&super::super::enums::FieldDef| {
                f.no_init && o.get(&f.name).is_none() && o.unknown_reason(&f.name).is_none()
            };
            for f in def.fields.iter().filter(late) {
                let label = format!("{}.{}", o.class_name(), f.name);
                if let Some(v) = self.external(&label) {
                    o.attrs.quiet_mut().push((f.name.clone(), v));
                }
            }
        }
        made
    }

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
                let made = on.unwrap_or_else(|| self.construct(&n.class, positional, kwargs, 0))?;
                return Ok(self.with_late_fields(made));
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
                        hashed: o.hashed,
                        eq: o.eq,
                        order: o.order,
                        fields: o.fields.clone(),
                        unshown: o.unshown.clone(),
                        uncompared: o.uncompared.clone(),
                        attrs: super::super::watch::Tracked::new(
                            names.into_iter().zip(values).collect(),
                        ),
                        unresolved: o.unresolved,
                        left: o.left.clone(),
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
