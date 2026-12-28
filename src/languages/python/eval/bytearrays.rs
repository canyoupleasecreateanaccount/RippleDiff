//! `bytearray`: a list of ints that holds bytes, with the methods of
//! `bytes` and those that change it.

use super::value::{self, Flow, ListKind, ListObj, Value};
use super::{Abort, Interp, R, Val};
use crate::languages::python::bytes;

/// The bytes of a `bytearray`, as `bytes`; other values as they are.
pub(super) fn frozen(v: Value) -> Value {
    match value::byte_view(&v) {
        Some(b) => Value::Bytes(b),
        None => v,
    }
}

/// A result of a method of `bytes` as the one of `bytearray` gives it.
fn thawed(v: Value) -> Value {
    match v {
        Value::Bytes(b) => value::byte_array(&b),
        Value::List(l) => Value::list(l.borrow().iter().cloned().map(thawed).collect()),
        Value::Tuple(t) => Value::tuple(t.iter().cloned().map(thawed).collect()),
        other => other,
    }
}

/// An item a `bytearray` can hold.
pub(super) fn byte(v: &Value) -> Result<Value, Abort> {
    match value::as_index(v) {
        Value::Bool(b) => Ok(Value::Int((*b).into())),
        v @ Value::Int(n) if (0..256).contains(n) => Ok(v.clone()),
        Value::Int(_) | Value::BigInt(_) => Err(Abort::Raise {
            exc: "ValueError".into(),
            msg: "byte must be in range(0, 256)".into(),
        }),
        other => Err(Abort::Raise {
            exc: "TypeError".into(),
            msg: format!(
                "'{}' object cannot be interpreted as an integer",
                other.type_name()
            ),
        }),
    }
}

impl Interp<'_> {
    /// The bytes of what `bytearray.extend` or a slice assignment is given.
    pub(super) fn bytes_given(&mut self, v: &Value) -> R<Option<Vec<Value>>> {
        if self.is_outside(v) {
            return Ok(None);
        }
        if matches!(v, Value::Str(_)) {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: "expected iterable of integers; got: 'str'".into(),
            });
        }
        let items = match self.iterate(v) {
            Ok(items) => items,
            Err(e) => {
                self.flow(e)?;
                return Ok(None);
            }
        };
        items.iter().map(byte).collect::<R<Vec<_>>>().map(Some)
    }

    pub(super) fn byte_array_method(
        &mut self,
        l: &ListObj,
        method: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
    ) -> R<Val> {
        let raise = |exc: &str, msg: &str| {
            Err(Abort::Raise {
                exc: exc.into(),
                msg: msg.into(),
            })
        };
        let none = Ok(Some(Value::None));
        match (method, args.as_slice()) {
            ("append", [v]) => {
                l.borrow_mut().push(byte(v)?);
                none
            }
            ("extend", [v]) => match self.bytes_given(v)? {
                Some(more) if l.borrow().len() + more.len() <= value::MAX_ITEMS => {
                    l.borrow_mut().extend(more);
                    none
                }
                Some(_) => Ok(self.unknown("bytearray grew beyond the item limit")),
                None => Ok(self.unknown("the bytes given to bytearray.extend are not known")),
            },
            ("insert", [Value::Int(at), v]) => {
                let v = byte(v)?;
                let len = l.borrow().len() as i64;
                let at = if *at < 0 { at + len } else { *at }.clamp(0, len);
                l.borrow_mut().insert(at as usize, v);
                none
            }
            ("pop", [] | [Value::Int(_)]) => {
                let len = l.borrow().len() as i64;
                let at = match args.first() {
                    Some(Value::Int(at)) => *at,
                    _ => -1,
                };
                if len == 0 {
                    return raise("IndexError", "pop from empty bytearray");
                }
                let at = if at < 0 { at + len } else { at };
                if !(0..len).contains(&at) {
                    return raise("IndexError", "pop index out of range");
                }
                Ok(Some(l.borrow_mut().remove(at as usize)))
            }
            ("remove", [v]) => {
                let v = byte(v)?;
                let at = l
                    .borrow()
                    .iter()
                    .position(|x| matches!((x, &v), (Value::Int(a), Value::Int(b)) if a == b));
                match at {
                    Some(at) => {
                        l.borrow_mut().remove(at);
                        none
                    }
                    None => raise("ValueError", "value not found in bytearray"),
                }
            }
            ("reverse", []) => {
                l.borrow_mut().reverse();
                none
            }
            ("clear", []) => {
                l.borrow_mut().clear();
                none
            }
            ("copy", []) => {
                let items = l.borrow().clone();
                Ok(Some(Value::list_of(ListKind::Bytes, items)))
            }
            _ => {
                let Some(held) = value::byte_items(&l.borrow()) else {
                    return Ok(self.unknown("a byte of this bytearray is not known"));
                };
                let args: Vec<Value> = args.into_iter().map(frozen).collect();
                match bytes::method(&held, method, &args, &kwargs) {
                    Some(Flow::Value(v)) => Ok(Some(thawed(v))),
                    Some(flow) => self.flow(flow),
                    None => Ok(self.unknown(format!(
                        "bytearray.{method}() is outside the simulation subset"
                    ))),
                }
            }
        }
    }
}
