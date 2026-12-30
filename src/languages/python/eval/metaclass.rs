//! What operators and builtins do with a class itself (`list(Port)`, `name
//! in Port`, `Port[1]`): Python runs the special methods of its metaclass.

use super::super::enums::{CLASS_DUNDERS, MADE_BY};
use super::*;

impl Interp<'_> {
    /// The method `name` of the metaclass of the class `class`, which
    /// Python runs when the class itself is iterated, measured or shown.
    pub(super) fn metaclass_method(&self, class: &str, name: &str) -> Option<String> {
        if !CLASS_DUNDERS.contains(&name) {
            return None;
        }
        let enums = self.snap.enums();
        let meta = enums.record_def(class)?.metaclass.as_deref()?;
        let (symbol, kind) = enums.find_method(meta, name)?;
        kind.is_empty().then_some(symbol)
    }

    /// The method `name` that Python runs for `v`, an object or a class.
    pub(super) fn method_run_for(&self, v: &Value, name: &str) -> Option<String> {
        match v {
            Value::Object(o) => Some(self.snap.enums().find_method(&o.class, name)?.0),
            Value::Class(c) => self.metaclass_method(c, name),
            _ => None,
        }
    }

    /// Whether `v` is a class whose metaclass says what is in it when it is
    /// iterated.
    pub(super) fn has_class_items(&self, v: &Value) -> bool {
        matches!(v, Value::Class(_)) && self.has_items(v)
    }

    /// The class `v` as a value from outside the analyzed code, when its
    /// metaclass may be from there: that one says what iterating the class
    /// gives, its length and what is in it.
    pub(super) fn class_from_outside(&mut self, v: &Value) -> Option<Value> {
        let Value::Class(c) = v else { return None };
        if self.snap.enums().record_def(c)?.metaclass.is_some() || !self.outside_metaclass(c) {
            return None;
        }
        self.external(c)
    }

    /// The name of the metaclass of `class`, when it is not `type`: what
    /// messages call the class (`'Meta' object is not iterable`).
    pub(super) fn metaclass_name(&self, class: &str) -> Option<String> {
        let enums = self.snap.enums();
        let rec = enums.record_def(class)?;
        match rec.metaclass.as_deref() {
            Some(meta) => Some(meta.rsplit('.').next().unwrap_or(meta).to_owned()),
            None => (rec.mro && enums.by_abc_meta(class)).then(|| "ABCMeta".to_owned()),
        }
    }

    /// Whether a base class of `class` from outside the analyzed code may
    /// have a metaclass (`class Song(models.Model)`).
    pub(super) fn outside_metaclass(&self, class: &str) -> bool {
        self.outside_bases(class).iter().any(|b| {
            b.starts_with(MADE_BY)
                || b.contains('.')
                    && !foreign_stdlib_class(b)
                    && !["typing.", "abc.", "enum."]
                        .iter()
                        .any(|m| b.starts_with(m))
        })
    }
}
