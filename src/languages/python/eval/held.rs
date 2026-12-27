//! Objects of classes derived from `dict`, `list` and `set`
//! (`library/_builtins.py`): what they keep as one, and where CPython reads
//! that past the methods of their class.

use super::super::library::{self, HELD};
use super::*;

impl<'s> Interp<'s> {
    /// The plain container an object of such a class keeps, and the class of
    /// the library its class derives from.
    pub(super) fn held(&self, v: &Value) -> Option<(Value, String)> {
        let Value::Object(o) = v else { return None };
        if value::is_placeholder(&o.class) {
            return None;
        }
        let held = o.get(HELD)?;
        let r = self.snap.enums().record_def(&o.class)?;
        let of = |c: &&String| {
            c.starts_with(library::CONTAINER_PREFIX) && library::builtin_of(c).is_some()
        };
        Some((held, r.bases.iter().find(of)?.clone()))
    }

    /// The method `name` of the container `class` of the library when `v` is
    /// an object of a class derived from it.
    pub(super) fn held_method(&self, v: &Value, class: &str, name: &str) -> Option<String> {
        self.held(v)?;
        let Value::Object(o) = v else { return None };
        let e = self.snap.enums();
        let own = library::base(class)?;
        let derives = e.record_def(&o.class)?.bases.contains(&own);
        let (symbol, kind) = e.find_method(&own, name)?;
        (derives && kind.is_empty()).then_some(symbol)
    }

    /// Whether the class of `v` has a method `name` of its own in place of
    /// the container's.
    pub(super) fn overrides(&self, v: &Value, name: &str) -> bool {
        let Value::Object(o) = v else { return false };
        let e = self.snap.enums();
        match e.find_method(&o.class, name) {
            Some((symbol, _)) => !symbol.starts_with(library::CONTAINER_PREFIX),
            None => e.class_binds(&o.class, name),
        }
    }

    /// `v`, or the container it keeps, where CPython reads its storage
    /// whatever methods its class has (`[1] + v`).
    pub(super) fn storage(&self, v: Value) -> Value {
        match self.held(&v) {
            Some((held, _)) => held,
            None => v,
        }
    }

    /// The dict whose items `dict(v)`, `{**v}` and `f(**v)` take. `None`:
    /// they ask `v` itself, by `keys()` and `v[key]`.
    pub(super) fn dict_storage(&self, v: &Value) -> Option<Value> {
        let (held, class) = self.held(v)?;
        (matches!(held, Value::Dict(_))
            && class != "_builtins.OrderedDict"
            && !self.overrides(v, "__iter__"))
        .then_some(held)
    }

    /// The items of `v` for `set(v)` and the methods of sets: those of a
    /// set as it keeps them, others as `v` gives them.
    pub(super) fn set_source(&mut self, v: &Value) -> Result<Vec<Value>, Flow> {
        match self.held(v) {
            Some((held @ Value::Set(..), _)) => value::iterate_unordered(&held),
            _ if self.has_items(v) => self.iterate(v),
            _ => value::iterate_unordered(v),
        }
    }

    /// `v` with the objects of such classes in it as the containers `json`
    /// writes for them; others as they are.
    pub(super) fn json_plain(&mut self, v: &Value, depth: usize) -> R<Val> {
        if depth > value::MAX_DEPTH || !value::visit(1) {
            return Ok(Some(v.clone()));
        }
        let (container, items) = match (v, self.held(v)) {
            (_, Some((held @ Value::Dict(_), _))) => {
                let items = match self.overrides(v, "items") {
                    false => held.clone(),
                    true => {
                        let Some(items) = self.call_dunder(v, "items", Vec::new())? else {
                            return Ok(None);
                        };
                        let made = Value::dict(Vec::new());
                        if let Value::Dict(d) = &made
                            && self.dict_merge(d, &items)?.is_none()
                        {
                            return Ok(None);
                        }
                        made
                    }
                };
                (true, items)
            }
            (_, Some((Value::List(_), _))) => match self.iterate(v) {
                Ok(items) => (true, Value::list(items)),
                Err(e) => return self.flow(e),
            },
            (Value::List(_) | Value::Tuple(_) | Value::Dict(_), _) => (false, v.clone()),
            _ => return Ok(Some(v.clone())),
        };
        // Containers without such objects stay the ones they are.
        let mut changed = container;
        let mut each = |me: &mut Self, x: &Value| -> R<Val> {
            let y = me.json_plain(x, depth + 1)?;
            if let (Value::Object(_) | Value::List(_) | Value::Tuple(_) | Value::Dict(_), Some(y)) =
                (x, &y)
            {
                changed |= !matches!(value::identical(x, y), Flow::Value(Value::Bool(true)));
            }
            Ok(y)
        };
        let made = match &items {
            Value::List(l) if l.kind == value::ListKind::Plain => {
                let mut out = Vec::new();
                for x in l.borrow().clone() {
                    let Some(y) = each(self, &x)? else {
                        return Ok(None);
                    };
                    out.push(y);
                }
                Value::list(out)
            }
            Value::Tuple(t) => {
                let mut out = Vec::new();
                for x in t.iter() {
                    let Some(y) = each(self, x)? else {
                        return Ok(None);
                    };
                    out.push(y);
                }
                Value::tuple(out)
            }
            Value::Dict(d) => {
                let mut out = Vec::new();
                for (k, x) in d.borrow().clone() {
                    let Some(y) = each(self, &x)? else {
                        return Ok(None);
                    };
                    out.push((k, y));
                }
                Value::dict(out)
            }
            _ => return Ok(Some(v.clone())),
        };
        Ok(Some(if changed { made } else { v.clone() }))
    }

    /// `copy.copy(v)` and `copy.deepcopy(v)` of such an object: a new one
    /// with the same attributes, filled through the methods of its class
    /// that store items. `None`: `v` is no such object.
    pub(super) fn copy_held(&mut self, v: &Value, deep: bool) -> Option<R<Val>> {
        let (held, class) = self.held(v)?;
        let Value::Object(o) = v else { return None };
        // Only its factory and its items are taken.
        if class == "_builtins.defaultdict" {
            if !deep {
                return Some(self.call_dunder(v, "__copy__", Vec::new()));
            }
            let own = |k: &str| k != HELD && k != "default_factory";
            if o.attrs.borrow().iter().any(|(k, _)| own(k)) {
                return Some(Ok(self.unknown(
                    "copy.deepcopy() of this defaultdict is outside the subset",
                )));
            }
        }
        let mut stores = vec!["__iter__"];
        stores.extend(match class.as_str() {
            "_builtins.dict_" => &["items", "__setitem__"][..],
            "_builtins.list_" => &["append", "extend"],
            "_builtins.set_" => &["__init__", "__new__"],
            _ => &["items", "__setitem__", "__init__", "__new__"],
        });
        // The copy has attributes and items of its own.
        if o.attrs_are_items() || stores.iter().any(|m| self.overrides(v, m)) {
            return Some(Ok(self.unknown(format!(
                "copying {} (whose class stores its items itself) is outside the simulation subset",
                o.class
            ))));
        }
        if deep {
            return Some(Ok(Some(v.deep_copy())));
        }
        let made = match self.shallow_copy(v) {
            Value::Object(made) => made,
            other => return Some(Ok(Some(other))),
        };
        made.set(HELD, self.shallow_copy(&held));
        Some(Ok(Some(Value::Object(made))))
    }
}
