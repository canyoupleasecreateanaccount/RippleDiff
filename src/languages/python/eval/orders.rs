//! Orders the code gives to the items of a value from outside the analyzed
//! code. A loop over such a value has one item (`rows[*]`), which stands
//! for each of them, so `sorted(rows)`, `max(rows)` and `list(rows)[-1]`
//! give what `rows`, `min(rows)` and `list(rows)[0]` give. A run writes
//! them down, and two runs with the same result are compared by them
//! (`simulation::funcs::orders_differ`).

use super::Interp;
use super::value::{self, Value};

/// Orders one run writes down.
const LISTED: usize = 256;

/// One order: what was done, the item it was done to, the key the item was
/// ordered by, when it is not the item itself, and whether the order is the
/// opposite one.
#[derive(Debug, Clone)]
pub struct Order {
    /// `sorted`, `min`, `max` or an index (`[0]`).
    pub how: String,
    pub item: Value,
    pub key: Option<Value>,
    pub reverse: bool,
}

/// Whether the value holds an item that stands for all of its kind.
fn stands_for_all(v: &Value) -> bool {
    (value::held_externals(v).iter()).any(|v| match v {
        Value::Object(o) => value::placeholder_label(&o.class).contains("[*]"),
        _ => false,
    })
}

impl Interp<'_> {
    /// The only item of a value is put in an order with `how`.
    pub(super) fn note_order(&mut self, how: &str, keyed: &[(Value, Value)], reverse: bool) {
        if let [(key, item)] = keyed
            && self.orders_given.len() < LISTED
            && stands_for_all(item)
        {
            let own = value::same_object(key, item) || key.to_string() == item.to_string();
            self.orders_given.push(Order {
                how: how.to_owned(),
                item: item.clone(),
                key: (!own).then(|| key.clone()),
                reverse,
            });
        }
    }

    /// `items[key]` of a list or tuple with one item.
    pub(super) fn note_index(&mut self, obj: &Value, key: &Value) {
        let item = match (obj, key) {
            (Value::List(l), Value::Int(_)) if l.borrow().len() == 1 => l.borrow()[0].clone(),
            (Value::Tuple(t), Value::Int(_)) if t.len() == 1 => t[0].clone(),
            _ => return,
        };
        self.note_order(&format!("[{key}]"), &[(item.clone(), item)], false);
    }
}
