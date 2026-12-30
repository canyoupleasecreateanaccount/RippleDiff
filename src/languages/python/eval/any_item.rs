//! Containers filled from an iterable of outside code
//! (`dict(zip((c.name for c in cursor.description), row))`,
//! `names = [c.name for c in columns]`).
//!
//! A loop over such an iterable runs once: its one item stands for any of
//! them. Asked for a plain key, a container that holds that item has it or
//! not, whatever was asked for before: `row["id"]` and `row["name"]` are
//! both there, although one name is not equal to two texts.

use super::*;

/// Whether `v` stands for any of the items an iterable of outside code
/// gives, or is read from such an item.
fn any_of_many(v: &Value) -> bool {
    matches!(v, Value::Object(o)
        if value::is_external(&o.class) && value::question_label(o).contains("[*]"))
}

fn plain_key(k: &Value) -> bool {
    matches!(k, Value::Str(_) | Value::Int(_))
}

/// The value under one of many keys can be told for each key.
fn told_by_key(v: &Value) -> bool {
    any_of_many(v)
        || !value::holds_outside(v)
        || matches!(v, Value::Object(o) if value::is_external(&o.class))
}

impl Interp<'_> {
    /// Where `k` is among `keys`, at least one of which stands for many.
    /// `None` where it is found as in any other container: by a question
    /// about each key.
    pub(super) fn among_many(
        &mut self,
        keys: &[Value],
        k: &Value,
    ) -> Option<Result<Option<usize>, Flow>> {
        if !plain_key(k) || !keys.iter().any(any_of_many) {
            return None;
        }
        if let Some(i) = keys.iter().position(|x| x == k) {
            return Some(Ok(Some(i)));
        }
        let many: Vec<usize> = (0..keys.len()).filter(|&i| any_of_many(&keys[i])).collect();
        let others = |(i, x): (usize, &Value)| many.contains(&i) || plain_key(x);
        // The run knows already which item it is.
        let known = |i: &usize| match &keys[*i] {
            Value::Object(o) => {
                let asked = format!("?{} == {k}", value::question_label(o));
                self.answer_to(&asked).is_some()
                    || self.known_equal.contains_key(&value::about_label(o))
            }
            _ => false,
        };
        if !keys.iter().enumerate().all(others) || many.iter().any(known) {
            return None;
        }
        for i in many {
            match self.external_compare(ast::CmpOp::In, k, &keys[i]) {
                Flow::Value(v) if v.truthy() => return Some(Ok(Some(i))),
                Flow::Value(_) => {}
                other => return Some(Err(other)),
            }
        }
        Some(Ok(None))
    }

    /// The value `d` has under `k`, where one of its keys stands for many:
    /// `Some(None)` when `k` is not there.
    pub(super) fn entry_of_many(
        &mut self,
        d: &value::DictObj,
        k: &Value,
    ) -> Option<Result<Option<Val>, Flow>> {
        let items = d.borrow().clone();
        if !entries_told(&items) {
            return None;
        }
        let keys: Vec<Value> = items.iter().map(|(key, _)| key.clone()).collect();
        let at = match self.among_many(&keys, k)? {
            Ok(Some(at)) => at,
            Ok(None) => return Some(Ok(None)),
            Err(e) => return Some(Err(e)),
        };
        let (key, v) = &items[at];
        Some(Ok(Some(match v {
            Value::Object(o) if any_of_many(key) && any_of_many(v) => self.external_subscript(o, k),
            v => Some(v.clone()),
        })))
    }

    /// Whether `d` has `k`, where one of its keys stands for many.
    pub(super) fn key_of_many(&mut self, d: &value::DictObj, k: &Value) -> Option<Flow> {
        Some(match self.entry_of_many(d, k)? {
            Ok(found) => Flow::Value(Value::Bool(found.is_some())),
            Err(e) => e,
        })
    }

    /// Whether `d[k] = v` puts an item next to one that stands for many.
    pub(super) fn put_beside_many(&self, d: &value::DictObj, k: &Value) -> bool {
        let items = d.borrow();
        plain_key(k)
            && items.iter().any(|(key, _)| any_of_many(key))
            && entries_told(&items)
            && !items.iter().any(|(key, _)| key == k)
    }
}

fn entries_told(items: &[(Value, Value)]) -> bool {
    (items.iter()).all(|(key, v)| !any_of_many(key) || told_by_key(v))
}
