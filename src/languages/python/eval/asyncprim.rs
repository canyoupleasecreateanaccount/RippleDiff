//! `asyncio.Lock`, `asyncio.Semaphore` and `asyncio.Event` of a single task:
//! their state is kept as attributes of a plain object. An event that is not
//! set is set by another task, as something outside this one; acquiring a held
//! lock is not modeled.

use super::*;
use crate::languages::python::value::Object;
use std::rc::Rc;

const STATE: &str = "\u{0}state";
/// The class of the awaitable an `acquire()` or `wait()` call returns.
pub(super) const AWAITABLE: &str = "asyncio.<pending>";
const OP: &str = "\u{0}op";
const TARGET: &str = "\u{0}target";

pub(super) fn is_primitive(class: &str) -> bool {
    matches!(
        class,
        "asyncio.Lock" | "asyncio.Event" | "asyncio.Semaphore" | "asyncio.BoundedSemaphore"
    )
}

fn raise(exc: &str, msg: &str) -> Abort {
    Abort::Raise {
        exc: exc.into(),
        msg: msg.into(),
    }
}

/// A new primitive, or `None` when the arguments are not modeled.
pub(super) fn construct(class: &str, args: &[Val], kwargs: &[(String, Val)]) -> Option<R<Value>> {
    // `loop=` was removed in Python 3.10; before, it changed nothing here.
    let kwargs = match kwargs {
        [(k, _)] if k == "loop" => &[],
        other => other,
    };
    let state = match (class, args, kwargs) {
        ("asyncio.Lock", [], []) => 0,
        ("asyncio.Event", [], []) => 0,
        ("asyncio.Semaphore" | "asyncio.BoundedSemaphore", [], []) => 1,
        ("asyncio.Semaphore" | "asyncio.BoundedSemaphore", [Some(Value::Int(n))], [])
        | ("asyncio.Semaphore" | "asyncio.BoundedSemaphore", [], [(_, Some(Value::Int(n)))])
            if *n >= 0 && kwargs.first().is_none_or(|(k, _)| k == "value") =>
        {
            *n
        }
        (
            "asyncio.Semaphore" | "asyncio.BoundedSemaphore",
            [Some(v @ (Value::Int(_) | Value::None | Value::Str(_) | Value::List(_)))],
            [],
        ) => {
            return Some(Err(match v {
                Value::Int(_) => raise("ValueError", "Semaphore initial value must be >= 0"),
                v => raise(
                    "TypeError",
                    &format!(
                        "'<' not supported between instances of '{}' and 'int'",
                        v.type_name()
                    ),
                ),
            }));
        }
        _ => return None,
    };
    let obj = value::plain_object(class);
    if let Value::Object(o) = &obj {
        o.set(STATE, Value::Int(state));
        if class == "asyncio.BoundedSemaphore" {
            o.set("\u{0}bound", Value::Int(state));
        }
    }
    Some(Ok(obj))
}

fn state(o: &Object) -> Option<i64> {
    match o.get(STATE)? {
        Value::Int(n) => Some(n),
        _ => None,
    }
}

fn pending(op: &str, target: &Rc<Object>) -> Value {
    let obj = value::plain_object(AWAITABLE);
    if let Value::Object(a) = &obj {
        a.set(OP, Value::str(op));
        a.set(TARGET, Value::Object(target.clone()));
    }
    obj
}

const ARGS: &str = "\u{0}args";
const KWARGS: &str = "\u{0}kwargs";

/// What `asyncio.to_thread(func, *args)` and the like give: `func(*args)`
/// runs in a thread when it is awaited.
pub(super) fn deferred_call(func: Value, args: Vec<Value>, kwargs: Vec<(String, Value)>) -> Value {
    let obj = value::plain_object(AWAITABLE);
    if let Value::Object(a) = &obj {
        a.set(OP, Value::str("call"));
        a.set(TARGET, func);
        a.set(ARGS, Value::tuple(args));
        a.set(
            KWARGS,
            Value::tuple(
                kwargs
                    .into_iter()
                    .map(|(k, v)| Value::tuple(vec![Value::str(&k), v]))
                    .collect(),
            ),
        );
    }
    obj
}

/// Whether awaiting `v` runs a function that a context manager decorates.
pub(super) fn calls_managed(v: &Value) -> bool {
    matches!(v, Value::Object(o)
        if o.class == AWAITABLE
            && matches!(o.get(TARGET), Some(Value::Func(f)) if f.symbol == value::MANAGED))
}

/// A function with its positional and keyword arguments.
pub(super) type DeferredCall = (Value, Vec<Val>, Vec<(String, Val)>);

/// The call a deferred awaitable makes when awaited, once: `None` for
/// another awaitable.
pub(super) fn take_call(a: &Object) -> Option<Result<DeferredCall, Abort>> {
    let Some(Value::Str(op)) = a.get(OP) else {
        return None;
    };
    match &*op {
        "call" => {
            a.set(OP, Value::str("called"));
            let func = a.get(TARGET)?;
            let args = match a.get(ARGS) {
                Some(Value::Tuple(t)) => t.iter().cloned().map(Some).collect(),
                _ => Vec::new(),
            };
            let kwargs = match a.get(KWARGS) {
                Some(Value::Tuple(t)) => t
                    .iter()
                    .filter_map(|p| match p {
                        Value::Tuple(kv) => match &kv[..] {
                            [Value::Str(k), v] => Some((k.to_string(), Some(v.clone()))),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            Some(Ok((func, args, kwargs)))
        }
        "called" => Some(Err(raise(
            "RuntimeError",
            "cannot reuse already awaited coroutine",
        ))),
        _ => None,
    }
}

/// A method call on a primitive: `None` when the method is not modeled,
/// `Some(Ok(None))` when the outcome is not known.
pub(super) fn call(
    o: &Rc<Object>,
    method: &str,
    args: &[Val],
    kwargs: &[(String, Val)],
) -> Option<R<Val>> {
    if !args.is_empty() || !kwargs.is_empty() {
        return None;
    }
    let s = state(o)?;
    let ok = |v: Value| Some(Ok(Some(v)));
    match (o.class.as_str(), method) {
        ("asyncio.Lock", "locked") => ok(Value::Bool(s == 1)),
        ("asyncio.Lock", "release") => {
            if s == 0 {
                return Some(Err(raise("RuntimeError", "Lock is not acquired.")));
            }
            o.set(STATE, Value::Int(0));
            ok(Value::None)
        }
        ("asyncio.Semaphore" | "asyncio.BoundedSemaphore", "locked") => ok(Value::Bool(s == 0)),
        ("asyncio.Semaphore" | "asyncio.BoundedSemaphore", "release") => {
            if let Some(Value::Int(bound)) = o.get("\u{0}bound")
                && s >= bound
            {
                return Some(Err(raise(
                    "ValueError",
                    "BoundedSemaphore released too many times",
                )));
            }
            o.set(STATE, Value::Int(s + 1));
            ok(Value::None)
        }
        ("asyncio.Event", "is_set") => ok(Value::Bool(s == 1)),
        ("asyncio.Event", "set") => {
            o.set(STATE, Value::Int(1));
            ok(Value::None)
        }
        ("asyncio.Event", "clear") => {
            o.set(STATE, Value::Int(0));
            ok(Value::None)
        }
        (_, "acquire") if o.class != "asyncio.Event" => ok(pending("acquire", o)),
        ("asyncio.Event", "wait") => ok(pending("wait", o)),
        _ => None,
    }
}

/// Whether awaiting `a` waits for an event that is not set: only another
/// task sets it, so the wait is one for something outside this task. The
/// event is set from here on.
pub(super) fn woken(a: &Object) -> bool {
    let (Some(Value::Str(op)), Some(Value::Object(t))) = (a.get(OP), a.get(TARGET)) else {
        return false;
    };
    let waits = &*op == "wait" && t.class == "asyncio.Event" && state(&t) == Some(0);
    if waits {
        t.set(STATE, Value::Int(1));
    }
    waits
}

/// `await` of what `acquire()` or `wait()` returned: `Ok(None)` when the task
/// would wait for another one.
pub(super) fn await_pending(a: &Object) -> Result<Option<Value>, &'static str> {
    let (Some(Value::Str(op)), Some(Value::Object(t))) = (a.get(OP), a.get(TARGET)) else {
        return Err("awaiting this object is outside the simulation subset");
    };
    let s = state(&t).ok_or("awaiting this object is outside the simulation subset")?;
    match (&*op, t.class.as_str()) {
        ("acquire", "asyncio.Lock") if s == 0 => {
            t.set(STATE, Value::Int(1));
            Ok(Some(Value::Bool(true)))
        }
        ("acquire", _) if t.class != "asyncio.Lock" && s > 0 => {
            t.set(STATE, Value::Int(s - 1));
            Ok(Some(Value::Bool(true)))
        }
        ("wait", _) if s == 1 => Ok(Some(Value::Bool(true))),
        _ => Err("the task would wait for another task, which is outside the simulation subset"),
    }
}

/// `async with` on a primitive: acquires it, giving the `as` value.
pub(super) fn enter(o: &Object) -> Result<Value, &'static str> {
    let s = state(o).ok_or("async with on this object is outside the simulation subset")?;
    match o.class.as_str() {
        "asyncio.Lock" if s == 0 => o.set(STATE, Value::Int(1)),
        "asyncio.Semaphore" | "asyncio.BoundedSemaphore" if s > 0 => {
            o.set(STATE, Value::Int(s - 1))
        }
        "asyncio.Event" => {
            return Err("async with on an asyncio.Event is outside the simulation subset");
        }
        _ => {
            return Err(
                "the task would wait for another task, which is outside the simulation subset",
            );
        }
    }
    Ok(Value::None)
}

/// Leaving `async with`: releases the primitive.
pub(super) fn exit(o: &Object) {
    if let Some(s) = state(o) {
        let next = if o.class == "asyncio.Lock" { 0 } else { s + 1 };
        o.set(STATE, Value::Int(next));
    }
}
