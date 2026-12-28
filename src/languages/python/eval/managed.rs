//! A manager made by a `@contextmanager` function used as a decorator
//! (`@timed("load")`): each call of the function runs in the `with` of a new
//! manager, as `contextlib.ContextDecorator` does.

use super::*;
use crate::languages::python::value::FuncVal;
use std::rc::Rc;

/// Hidden variables of such a function: the generator function with what it
/// was called with, and the function that was decorated.
const MANAGER: &str = "(manager)";
const DECORATED: &str = "(function)";

/// The two of the function `f` a manager made.
fn parts(f: &FuncVal) -> Option<(&Rc<FuncVal>, &Value)> {
    let held = |name: &str| {
        let found = f.captured.iter().find(|(n, _)| n == name);
        found.and_then(|(_, v)| v.as_ref())
    };
    match (held(MANAGER)?, held(DECORATED)?) {
        (Value::Func(m), of) => Some((m, of)),
        _ => None,
    }
}

impl<'s> Interp<'s> {
    /// `manager(func)`: the function that runs `func` in a `with` of the
    /// manager. `None` when `o` is no manager of a `@contextmanager`
    /// function.
    pub(super) fn decorate_with_manager(
        &mut self,
        o: &value::Object,
        args: &[Val],
        kwargs: &[(String, Val)],
    ) -> Option<R<Val>> {
        if !matches!(&*o.class, DEFERRED_CM | DEFERRED_ASYNC_CM) {
            return None;
        }
        let ([func], []) = (args, kwargs) else {
            return Some(Ok(self.unknown(
                "calling a context manager with these arguments is outside the simulation subset",
            )));
        };
        let func = func.clone()?;
        let held = match o.get("(cm)") {
            Some(Value::Int(i)) => usize::try_from(i)
                .ok()
                .and_then(|i| self.deferred_cms.get(i))
                .and_then(Option::as_ref),
            _ => None,
        };
        let Some(held) = held else {
            return Some(Ok(self.unknown(
                "a context manager used as a decorator after a `with` entered it is outside the simulation subset",
            )));
        };
        let manager = FuncVal {
            symbol: held.symbol.clone(),
            captured: held.captured.clone().unwrap_or_default(),
            bound: None,
            raw: true,
            lambda: None,
            partial: held.args.clone(),
            partial_kwargs: held.kwargs.clone(),
            attrs: Default::default(),
        };
        let (qualname, doc) = (self.qualname_of(&func), self.doc_of(&func));
        let made = Value::Func(Rc::new(FuncVal {
            symbol: value::MANAGED.into(),
            captured: vec![
                (MANAGER.into(), Some(Value::Func(Rc::new(manager)))),
                (DECORATED.into(), Some(func.clone())),
            ],
            bound: None,
            raw: false,
            lambda: None,
            partial: Vec::new(),
            partial_kwargs: Vec::new(),
            attrs: Default::default(),
        }));
        update_wrapper(&made, &func, qualname, doc);
        Some(Ok(Some(made)))
    }

    /// Whether calling `f`, a function a manager made, gives a coroutine:
    /// an `@asynccontextmanager` makes an `async def` of what it decorates.
    pub(super) fn managed_is_async(&self, f: &FuncVal) -> bool {
        let made_by = parts(f).and_then(|(m, _)| self.snap.function(&m.symbol));
        made_by.is_some_and(|(def, _, _)| def.is_async)
    }

    /// A call of the function `f` that a manager made.
    pub(super) fn call_managed(
        &mut self,
        f: &FuncVal,
        args: Vec<Val>,
        kwargs: Vec<(String, Val)>,
        depth: usize,
    ) -> R<Val> {
        let Some((manager, func)) = parts(f) else {
            return Ok(self.unknown("calling this function is outside the simulation subset"));
        };
        let is_async = self.managed_is_async(f);
        // Its body runs when the coroutine is awaited.
        if is_async && !f.raw {
            let args = args.into_iter().collect::<Option<Vec<Value>>>();
            let kwargs = kwargs.into_iter().map(|(k, v)| Some((k, v?)));
            let (Some(args), Some(kwargs)) = (args, kwargs.collect::<Option<Vec<_>>>()) else {
                return Ok(self.unknown("an unknown value given to a decorated coroutine"));
            };
            let now = FuncVal {
                symbol: f.symbol.clone(),
                captured: f.captured.clone(),
                bound: None,
                raw: true,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            };
            let now = Value::Func(Rc::new(now));
            return Ok(Some(asyncprim::deferred_call(now, args, kwargs)));
        }
        let Some((_, root, module)) = self.snap.function(&manager.symbol) else {
            return Ok(self.unknown(format!("no source for {}", manager.symbol)));
        };
        let within = format!("{}.<with>", manager.symbol);
        let name = self.snap.module_of(&manager.symbol).unwrap_or_default();
        let mut frame = Frame::blank(within, root, module, name.to_owned());
        let nested = enclosing_function(self.snap, &manager.symbol).is_some();
        self.pending_capture = nested.then(|| manager.captured.clone());
        let ran = self.run_contextmanager(
            &mut frame,
            None,
            &manager.symbol,
            manager.partial.clone(),
            manager.partial_kwargs.clone(),
            (&[], &[], Some((func.clone(), args, kwargs))),
            depth,
            is_async,
        )?;
        match ran {
            Ctl::Return(v) => Ok(v),
            Ctl::Blocked(why) => Ok(self.unknown(why)),
            // The manager held back what the function raised.
            Ctl::Normal | Ctl::Break | Ctl::Continue => Ok(Some(Value::None)),
        }
    }
}
