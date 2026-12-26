//! `copy.copy` and `copy.deepcopy` of objects whose classes say how they
//! are copied (`__deepcopy__`, `__reduce__`, `__getstate__`, …), also where
//! a container holds them. Values without such classes are copied at the
//! level of values.

use super::super::library;
use super::super::value::{self, DictKind, DictObj, FuncVal, ListKind, Object, ObjectKind, Value};
use super::super::watch::Tracked;
use super::stdlib::type_error;
use super::{Abort, Binding, Interp, R, Val, as_str, object_dicts};
use crate::fast::{HashMap, HashSet};
use std::rc::Rc;

/// The methods `copy` asks a class for, whatever is copied.
const HOOKS: &[&str] = &[
    "__reduce__",
    "__reduce_ex__",
    "__getstate__",
    "__setstate__",
    "__getnewargs__",
    "__getnewargs_ex__",
    "__new__",
    "__getattr__",
    "__getattribute__",
];

/// The most values looked at for objects that say how they are copied.
const MAX_LOOKED_AT: usize = 100_000;
const MAX_LEVEL: usize = 60;

/// What stands for an object before it is copied, as `__reduce_ex__` gives
/// it.
struct Parts {
    made: Value,
    state: Option<Value>,
}

/// `d[id(x)] = copy of x`, as code sees it.
type Memo = Rc<DictObj>;

fn cannot_pickle(v: &Value) -> Abort {
    type_error(format!("cannot pickle '{}' object", v.type_name()))
}

/// Whether a copy is the value itself.
fn unchanged(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b),
        (Value::Dict(a), Value::Dict(b)) => Rc::ptr_eq(a, b),
        (Value::Set(a, _), Value::Set(b, _)) => Rc::ptr_eq(a, b),
        (Value::Tuple(a), Value::Tuple(b)) => Rc::ptr_eq(a, b),
        (Value::Object(a), Value::Object(b)) => Rc::ptr_eq(a, b),
        (Value::Func(a), Value::Func(b)) => Rc::ptr_eq(a, b),
        _ => true,
    }
}

/// An object like `o`, without its attributes.
fn blank(o: &Object) -> Rc<Object> {
    Rc::new(Object {
        class: o.class.clone(),
        kind: o.kind,
        frozen: o.frozen,
        eq: o.eq,
        order: o.order,
        fields: o.fields.clone(),
        unshown: o.unshown.clone(),
        uncompared: o.uncompared.clone(),
        attrs: Tracked::new(Vec::new()),
        unresolved: o.unresolved,
        unknown: Default::default(),
        custom: o.custom,
    })
}

impl Interp<'_> {
    /// `copy.copy(v)` or `copy.deepcopy(v, memo)`.
    pub(super) fn copy_value(&mut self, v: &Value, deep: bool, memo: Option<&Memo>) -> R<Val> {
        if let Value::Object(o) = v
            && o.unresolved
        {
            return Ok(self.unknown(format!(
                "copying {} is outside the simulation subset",
                o.class
            )));
        }
        let kept = memo.is_some_and(|m| !m.borrow().is_empty());
        if deep && (kept || self.says_how(v, true)) {
            let made = Value::dict(Vec::new());
            let memo = match (memo, &made) {
                (Some(memo), _) => memo.clone(),
                (None, Value::Dict(made)) => made.clone(),
                _ => return Ok(None),
            };
            return self.deep(v, &memo, 0);
        }
        if !deep && self.says_how(v, false) {
            return match v {
                Value::Object(o) => self.shallow(v, o),
                _ => Err(cannot_pickle(v)),
            };
        }
        if let Some(r) = self.copy_held(v, deep) {
            return r;
        }
        Ok(Some(if deep {
            v.deep_copy()
        } else {
            self.shallow_copy(v)
        }))
    }

    /// Whether the class of `o` has the method `name` that says how its
    /// objects are copied; that of a builtin container does not count.
    fn copies_by(&self, class: &str, name: &str) -> bool {
        self.class_has(class, name)
            && self
                .special_method(class, name)
                .is_none_or(|s| !s.starts_with(library::CONTAINER_PREFIX))
    }

    /// Whether copying `v` runs code or raises: at the level of values it
    /// is a copy of its items and attributes.
    fn says_how(&self, v: &Value, deep: bool) -> bool {
        let mut classes: HashMap<String, bool> = HashMap::default();
        let mut seen: HashSet<usize> = HashSet::default();
        let mut stack = vec![v.clone()];
        while let Some(v) = stack.pop() {
            let at = match &v {
                Value::List(l) => Rc::as_ptr(l) as usize,
                Value::Dict(d) => Rc::as_ptr(d) as usize,
                Value::Set(s, _) => Rc::as_ptr(s) as usize,
                Value::Object(o) => Rc::as_ptr(o) as usize,
                Value::Tuple(_) => 0,
                Value::Func(f) if f.bound.is_some() && !f.symbol.starts_with("<builtin>") => {
                    if deep && !matches!(f.bound, Some(Value::Class(_))) {
                        return true;
                    }
                    continue;
                }
                Value::Func(f)
                    if deep && !(f.partial.is_empty() && f.partial_kwargs.is_empty()) =>
                {
                    return true;
                }
                Value::Gen(_) | Value::Coro(_) | Value::Module(_) | Value::View(..) => return true,
                _ => continue,
            };
            if at != 0 && !seen.insert(at) {
                continue;
            }
            if let Value::Object(o) = &v
                && !value::is_placeholder(&o.class)
            {
                let says = match classes.get(&o.class) {
                    Some(says) => *says,
                    None => {
                        let own = if deep { "__deepcopy__" } else { "__copy__" };
                        let says = HOOKS
                            .iter()
                            .chain([&own])
                            .any(|h| self.copies_by(&o.class, h))
                            || self.exception_made(o).is_some();
                        classes.insert(o.class.clone(), says);
                        says
                    }
                };
                if says {
                    return true;
                }
            }
            if !deep || seen.len() > MAX_LOOKED_AT {
                return false;
            }
            match &v {
                Value::List(l) => stack.extend(l.quiet().iter().cloned()),
                Value::Dict(d) => {
                    for (k, x) in d.quiet().iter() {
                        stack.extend([k.clone(), x.clone()]);
                    }
                }
                Value::Set(s, _) => stack.extend(s.quiet().iter().cloned()),
                Value::Tuple(items) => stack.extend(items.iter().cloned()),
                Value::Object(o) if !value::is_placeholder(&o.class) => {
                    stack.extend(o.attrs.quiet().iter().map(|(_, x)| x.clone()));
                }
                _ => {}
            }
        }
        false
    }

    /// The class of an exception of the analyzed code, whose copy is made
    /// by calling it.
    fn exception_made(&self, o: &Object) -> Option<Value> {
        let def = self.snap.enums().record_def(&o.class)?;
        def.exception_base.as_ref()?;
        Some(Value::Class(o.class.as_str().into()))
    }

    /// `getattr(v, name, None)` of a method `copy` asks for.
    fn copy_hook(&mut self, v: &Value, o: &Object, name: &str) -> R<Option<Val>> {
        let computes = |i: &Self| {
            ["__getattr__", "__getattribute__"]
                .iter()
                .any(|h| i.copies_by(&o.class, h))
        };
        if !self.copies_by(&o.class, name) && o.get(name).is_none() && !computes(self) {
            return Ok(None);
        }
        match self.get_attribute(v, name, self.depth_now) {
            // Only `__setstate__` is called whatever it is.
            Ok(Some(Some(Value::None))) if name != "__setstate__" => Ok(None),
            Ok(None) => Ok(None),
            Ok(Some(f)) => Ok(Some(f)),
            Err(Abort::Raise { exc, .. })
                if self.exception_class_matches(&exc, "AttributeError") == Some(true) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn shallow(&mut self, v: &Value, o: &Rc<Object>) -> R<Val> {
        // Asked of the class.
        if self.copies_by(&o.class, "__copy__") {
            return self.call_dunder(v, "__copy__", Vec::new());
        }
        let Some(parts) = self.taken_apart(v, o, None, 0)? else {
            return Ok(None);
        };
        self.put_together(parts, None, 0)
    }

    /// `copy.deepcopy(v, memo)`.
    fn deep(&mut self, v: &Value, memo: &Memo, level: usize) -> R<Val> {
        self.step()?;
        if level > MAX_LEVEL {
            return Ok(
                self.unknown("copying values nested this deeply is outside the simulation subset")
            );
        }
        match v {
            Value::Gen(_) | Value::Coro(_) | Value::Module(_) | Value::View(..) => {
                return Err(cannot_pickle(v));
            }
            Value::Object(o) if value::is_placeholder(&o.class) => {
                return Ok(Some(v.deep_copy()));
            }
            Value::List(_)
            | Value::Dict(_)
            | Value::Set(..)
            | Value::Tuple(_)
            | Value::Object(_) => {}
            Value::Func(f) if !f.symbol.starts_with("<builtin>") => {
                return self.deep_function(f, memo, level);
            }
            _ => return Ok(Some(v.clone())),
        }
        // Whether two tuples are one object is not followed.
        if let Value::Tuple(items) = v {
            let Some(copies) = self.deep_all(items, memo, level)? else {
                return Ok(None);
            };
            let same = items.iter().zip(&copies).all(|(a, b)| unchanged(a, b));
            return Ok(Some(match same {
                true => v.clone(),
                false => Value::tuple(copies),
            }));
        }
        let Some(id) = self.identity(v) else {
            return Ok(None);
        };
        if let Some(at) = self.dict_at(memo, &id)? {
            return Ok(Some(memo.borrow()[at].1.clone()));
        }
        let made = match v {
            Value::List(l) => {
                let out = Value::list_of(l.kind, Vec::new());
                self.dict_store(memo, id.clone(), out.clone())?;
                let mut at = 0;
                loop {
                    let Some(item) = l.borrow().get(at).cloned() else {
                        break;
                    };
                    let item = match l.kind {
                        ListKind::Bytes => Some(item),
                        _ => self.deep(&item, memo, level + 1)?,
                    };
                    let (Some(item), Value::List(out)) = (item, &out) else {
                        return Ok(None);
                    };
                    out.borrow_mut().push(item);
                    at += 1;
                }
                return Ok(Some(out));
            }
            Value::Dict(d) => return self.deep_dict(d, &id, memo, level),
            Value::Set(_, frozen) => {
                let items = match self.iterate(v) {
                    Ok(items) => items,
                    Err(e) => return self.flow(e),
                };
                let Some(items) = self.deep_all(&items, memo, level)? else {
                    return Ok(None);
                };
                let made = self.make_set(items, *frozen);
                self.flow(made)?
            }
            Value::Object(o) => match self.copy_hook(v, o, "__deepcopy__")? {
                Some(None) => return Ok(None),
                Some(Some(hook)) => {
                    let args = vec![Some(Value::Dict(memo.clone()))];
                    self.call_value(&hook, args, Vec::new(), self.depth_now)?
                }
                None => {
                    let Some(parts) = self.taken_apart(v, o, Some(memo), level)? else {
                        return Ok(None);
                    };
                    self.dict_store(memo, id.clone(), parts.made.clone())?;
                    self.put_together(parts, Some(memo), level)?
                }
            },
            _ => return Ok(Some(v.clone())),
        };
        if let Some(made) = &made
            && !unchanged(made, v)
        {
            self.dict_store(memo, id, made.clone())?;
        }
        Ok(made)
    }

    fn dict_at(&mut self, d: &Memo, key: &Value) -> R<Option<usize>> {
        match value::dict_find(&d.borrow(), key) {
            Ok(at) => Ok(at),
            Err(e) => {
                self.must(e)?;
                Ok(None)
            }
        }
    }

    fn deep_all(&mut self, items: &[Value], memo: &Memo, level: usize) -> R<Option<Vec<Value>>> {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let Some(item) = self.deep(item, memo, level + 1)? else {
                return Ok(None);
            };
            out.push(item);
        }
        Ok(Some(out))
    }

    fn deep_dict(&mut self, d: &Memo, id: &Value, memo: &Memo, level: usize) -> R<Val> {
        let kind = match &d.kind {
            DictKind::Default(factory) => match self.deep(factory, memo, level + 1)? {
                Some(factory) => DictKind::Default(factory),
                None => return Ok(None),
            },
            kind => kind.clone(),
        };
        // `copy[deepcopy(key)] = deepcopy(value)` makes the value first;
        // the pairs of the others are copied in order.
        let value_first = matches!(kind, DictKind::Plain | DictKind::Counter);
        let out = Value::dict_of(kind, Vec::new());
        let Value::Dict(made) = &out else {
            return Ok(None);
        };
        self.dict_store(memo, id.clone(), out.clone())?;
        let pairs = d.borrow().clone();
        for (k, x) in &pairs {
            let of = if value_first { [x, k] } else { [k, x] };
            let mut copies = Vec::with_capacity(2);
            for v in of {
                let Some(copy) = self.deep(v, memo, level + 1)? else {
                    return Ok(None);
                };
                copies.push(copy);
            }
            let (Some(b), Some(a)) = (copies.pop(), copies.pop()) else {
                return Ok(None);
            };
            let (k, x) = if value_first { (b, a) } else { (a, b) };
            self.dict_store(made, k, x)?;
        }
        Ok(Some(out))
    }

    /// Functions are their own copies; a bound method gets a copy of its
    /// object, and `functools.partial` copies of its arguments.
    fn deep_function(&mut self, f: &Rc<FuncVal>, memo: &Memo, level: usize) -> R<Val> {
        let of_object = f.bound.as_ref().filter(|b| !matches!(b, Value::Class(_)));
        if of_object.is_none() && f.partial.is_empty() && f.partial_kwargs.is_empty() {
            return Ok(Some(Value::Func(f.clone())));
        }
        let bound = match of_object {
            Some(b) => match self.deep(b, memo, level + 1)? {
                Some(b) => Some(b),
                None => return Ok(None),
            },
            None => f.bound.clone(),
        };
        let (mut partial, mut partial_kwargs) = (Vec::new(), Vec::new());
        for x in f.partial.iter() {
            partial.push(match x {
                Some(x) => self.deep(x, memo, level + 1)?,
                None => None,
            });
        }
        for (k, x) in f.partial_kwargs.iter() {
            let copy = match x {
                Some(x) => self.deep(x, memo, level + 1)?,
                None => None,
            };
            partial_kwargs.push((k.clone(), copy));
        }
        Ok(Some(Value::Func(Rc::new(FuncVal {
            symbol: f.symbol.clone(),
            captured: f.captured.clone(),
            bound,
            raw: f.raw,
            lambda: f.lambda.clone(),
            partial,
            partial_kwargs,
            attrs: Tracked::new(f.attrs.borrow().clone()),
        }))))
    }

    fn not_followed(&mut self, o: &Object, what: &str) -> R<Option<Parts>> {
        self.unknown(format!(
            "copying {} ({what}) is outside the simulation subset",
            o.class
        ));
        Ok(None)
    }

    /// What `v.__reduce_ex__(4)` says about `v`, with the new object made
    /// from it; `memo` when its arguments are copied too.
    fn taken_apart(
        &mut self,
        v: &Value,
        o: &Rc<Object>,
        memo: Option<&Memo>,
        level: usize,
    ) -> R<Option<Parts>> {
        let own = ["__reduce_ex__", "__reduce__"]
            .into_iter()
            .find(|h| self.copies_by(&o.class, h));
        if let Some(name) = own {
            let args = match name {
                "__reduce_ex__" => vec![Some(Value::Int(4))],
                _ => Vec::new(),
            };
            let Some(said) = self.call_dunder(v, name, args)? else {
                return Ok(None);
            };
            // The name of a global: the object is its own copy.
            if matches!(said, Value::Str(_)) {
                return Ok(Some(Parts {
                    made: v.clone(),
                    state: None,
                }));
            }
            let Value::Tuple(said) = said else {
                return self.not_followed(o, "its __reduce__ gives no tuple");
            };
            let more = said.iter().skip(3).any(|x| !matches!(x, Value::None));
            let [function, Value::Tuple(args), ..] = &*said else {
                return self.not_followed(o, "its __reduce__ gives no function and arguments");
            };
            if more || said.len() > 5 {
                return self.not_followed(o, "its __reduce__ gives items");
            }
            let Some(args) = self.arguments(args, memo, level)? else {
                return Ok(None);
            };
            let depth = self.depth_now;
            let Some(made) = self.call_value(function, args, Vec::new(), depth)? else {
                return Ok(None);
            };
            return Ok(Some(Parts {
                made,
                state: said.get(2).filter(|s| !matches!(s, Value::None)).cloned(),
            }));
        }
        if self.held(v).is_some() {
            return self.not_followed(o, "a container that says how it is copied");
        }
        let hidden = o.attrs.borrow().iter().any(|(k, _)| value::is_hidden(k));
        let exception = self.exception_made(o);
        if o.has_unknown() || hidden && exception.is_none() {
            return self.not_followed(o, "some of its attributes are not known");
        }
        if self.copies_by(&o.class, "__getnewargs_ex__") {
            return self.not_followed(o, "its __getnewargs_ex__");
        }
        let fields = o.kind == ObjectKind::NamedTuple;
        let mut args = Vec::new();
        if self.copies_by(&o.class, "__getnewargs__") {
            let Some(given) = self.call_dunder(v, "__getnewargs__", Vec::new())? else {
                return Ok(None);
            };
            let Value::Tuple(given) = given else {
                return Err(type_error(format!(
                    "__getnewargs__ should return a tuple, not '{}'",
                    given.type_name()
                )));
            };
            args = given.to_vec();
        } else if fields {
            args.extend(o.fields.iter().filter_map(|f| o.get(f)));
        } else if exception.is_some() {
            match o.get("args") {
                Some(Value::Tuple(given)) => args = given.to_vec(),
                _ => return self.not_followed(o, "an exception without its arguments"),
            }
        }
        let state = match self.copies_by(&o.class, "__getstate__") {
            true => match self.call_dunder(v, "__getstate__", Vec::new())? {
                Some(state) => Some(state).filter(|s| !matches!(s, Value::None)),
                None => return Ok(None),
            },
            false => {
                let mut items = object_dicts::attribute_items(o);
                items.retain(|(k, _)| match as_str(k) {
                    Some("args") => exception.is_none(),
                    Some(k) => !fields || !o.fields.iter().any(|f| f == k),
                    None => true,
                });
                (!items.is_empty()).then(|| Value::dict(items))
            }
        };
        let Some(args) = self.arguments(&args, memo, level)? else {
            return Ok(None);
        };
        let depth = self.depth_now;
        let new = self.special_method(&o.class, "__new__");
        let made = if let Some(class) = exception {
            self.call_value(&class, args, Vec::new(), depth)?
        } else if let Some(new) = new.filter(|_| self.copies_by(&o.class, "__new__")) {
            let mut all = vec![Some(Value::Class(o.class.as_str().into()))];
            all.extend(args);
            let binding = Binding::Call {
                args: all,
                kwargs: Vec::new(),
            };
            self.invoke(&new, binding, depth + 1)?
        } else if fields {
            let made = blank(o);
            for (name, x) in o.fields.iter().zip(args) {
                if let Some(x) = x {
                    made.set(name, x);
                }
            }
            Some(Value::Object(made))
        } else if args.is_empty() {
            Some(Value::Object(blank(o)))
        } else {
            self.object_new(&o.class, args, Vec::new())?
        };
        Ok(made.map(|made| Parts { made, state }))
    }

    fn arguments(
        &mut self,
        args: &[Value],
        memo: Option<&Memo>,
        level: usize,
    ) -> R<Option<Vec<Val>>> {
        let args = match memo {
            Some(memo) => self.deep_all(args, memo, level)?,
            None => Some(args.to_vec()),
        };
        Ok(args.map(|a| a.into_iter().map(Some).collect()))
    }

    /// Gives the new object its state.
    fn put_together(&mut self, parts: Parts, memo: Option<&Memo>, level: usize) -> R<Val> {
        let Parts { made, state } = parts;
        let Some(state) = state else {
            return Ok(Some(made));
        };
        let state = match memo {
            Some(memo) => match self.deep(&state, memo, level + 1)? {
                Some(state) => state,
                None => return Ok(None),
            },
            None => state,
        };
        let Value::Object(o) = &made else {
            return Ok(self.unknown(format!(
                "giving a {} its state is outside the simulation subset",
                made.type_name()
            )));
        };
        let slots = self.snap.enums().class_binds(&o.class, "__slots__");
        match self.copy_hook(&made, o, "__setstate__")? {
            Some(Some(_)) if slots && !self.copies_by(&o.class, "__getstate__") => {
                self.not_followed(o, "__setstate__ of a class with __slots__")?;
                return Ok(None);
            }
            Some(Some(hook)) => {
                let r = self.call_value(&hook, vec![Some(state)], Vec::new(), self.depth_now)?;
                return Ok(r.map(|_| made.clone()));
            }
            Some(None) => return Ok(None),
            None => {}
        }
        let given = match &state {
            Value::Tuple(two) if two.len() == 2 => two.to_vec(),
            other => vec![other.clone()],
        };
        let mut items = Vec::new();
        for part in &given {
            match part {
                Value::None => {}
                Value::Dict(d) if d.borrow().iter().all(|(k, _)| as_str(k).is_some()) => {
                    items.extend(d.borrow().iter().cloned());
                }
                _ => {
                    self.not_followed(o, "its state is no dict")?;
                    return Ok(None);
                }
            }
        }
        if (slots || given.len() == 2) && self.copies_by(&o.class, "__setattr__") {
            self.not_followed(o, "a class with __slots__ and __setattr__")?;
            return Ok(None);
        }
        for (k, x) in items {
            if let Some(k) = as_str(&k) {
                o.set(k, x);
            }
        }
        Ok(Some(made))
    }
}
