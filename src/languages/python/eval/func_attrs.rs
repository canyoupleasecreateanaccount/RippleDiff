//! Attributes of functions. A function of a module or a class is one object
//! for the whole run: what code sets on it (`f.calls = 0`) is kept by its
//! symbol, as the attributes of classes are, and what the import set is
//! computed when it is read. A function made in a run, and the one a
//! decorator gets, keep their attributes themselves.

use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::Ranged;

use super::names::{names_of, no_annotations, parameters};
use super::value::{self, FuncVal, Object, Value};
use super::{Abort, Interp, R, Val, dotted, is_identity_decorator, is_method_kind_decorator};

/// `f.cache_clear` of a function whose results are kept, as a value.
pub(super) const CACHE_CLEAR: &str = "functools.cache_clear";

/// What every function has besides the names answered here.
const FUNCTION_DUNDERS: &[&str] = &[
    "__annotations__",
    "__builtins__",
    "__call__",
    "__class__",
    "__closure__",
    "__code__",
    "__defaults__",
    "__delattr__",
    "__dict__",
    "__dir__",
    "__doc__",
    "__eq__",
    "__format__",
    "__ge__",
    "__get__",
    "__getattribute__",
    "__getstate__",
    "__globals__",
    "__gt__",
    "__hash__",
    "__init__",
    "__init_subclass__",
    "__kwdefaults__",
    "__le__",
    "__lt__",
    "__module__",
    "__name__",
    "__ne__",
    "__new__",
    "__qualname__",
    "__reduce__",
    "__reduce_ex__",
    "__repr__",
    "__setattr__",
    "__sizeof__",
    "__str__",
    "__subclasshook__",
    "__type_params__",
];

/// Those of them that builtin functions do not have.
const PYTHON_ONLY: &[&str] = &[
    "__annotations__",
    "__builtins__",
    "__closure__",
    "__code__",
    "__defaults__",
    "__dict__",
    "__globals__",
    "__kwdefaults__",
    "__type_params__",
];

/// The class of `f.__code__`.
const CODE: &str = "types.CodeType";

/// Whether `d` is `@abstractmethod`.
pub(super) fn marks_abstract(d: &ruff_python_ast::Decorator) -> bool {
    dotted(&d.expression).is_some_and(|p| p.last() == Some(&"abstractmethod"))
}

impl<'s> Interp<'s> {
    /// Whether `fv` is a function of a module or a method of a class of one:
    /// one object for the whole run.
    pub(super) fn one_function(&self, fv: &FuncVal) -> bool {
        !fv.raw
            && fv.lambda.is_none()
            && fv.captured.is_empty()
            && !fv.is_partial()
            && self.of_module_or_class(&fv.symbol)
    }

    fn of_module_or_class(&self, symbol: &str) -> bool {
        let Some((owner, _)) = symbol.rsplit_once('.') else {
            return false;
        };
        self.snap.function(symbol).is_some()
            && (self.snap.module_of(symbol) == Some(owner)
                || self.snap.enums().records.contains_key(owner)
                || self.snap.enums().classes.contains_key(owner))
    }

    /// `func.name = v`; `false` when the function is not one it can be set
    /// on (`self.reason` says why).
    pub(super) fn set_func_attr(
        &mut self,
        fv: &FuncVal,
        name: &str,
        v: Val,
        depth: usize,
    ) -> R<bool> {
        if fv.symbol == value::MANAGED {
            let Some(v) = v else {
                return Ok(false);
            };
            fv.set_attr(name, v);
            return Ok(true);
        }
        if fv.bound.is_some() || fv.symbol.starts_with("<builtin>.") {
            return Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!(
                    "'{}' object has no attribute '{name}' and no __dict__ for setting new attributes",
                    if fv.symbol.starts_with("<builtin>.") {
                        "builtin_function_or_method"
                    } else {
                        "method"
                    }
                ),
            });
        }
        if self.one_function(fv) {
            if self.decorators_replace(fv)
                && let Ok(Value::Object(o)) = self.decorated(&fv.symbol, depth)?
            {
                return self.set_attr(&o, name, v, depth);
            }
            self.store_class_attr(&fv.symbol, name, v);
            return Ok(true);
        }
        let Some(v) = v else {
            return Ok(false);
        };
        fv.set_attr(name, v);
        Ok(true)
    }

    /// What code set as `name` on the function `fv` itself, not through its
    /// decorators; `Some(None)` when that is not known.
    pub(super) fn stored_on(&self, fv: &FuncVal, name: &str) -> Option<Val> {
        if let Some(v) = fv.attr(name) {
            return Some(Some(v));
        }
        if !self.one_function(fv) {
            return None;
        }
        let full = format!("{}.{name}", fv.symbol);
        if let Some(v) = self.module_state.get(&full) {
            return Some(v.clone());
        }
        (self.snap.enums().class_changed.contains_key(&full)).then_some(None)
    }

    /// The attribute `name` of the function `f` (`obj` is `f` as a value).
    /// `None` when it has none, `Some(None)` when that is not known.
    pub(super) fn func_attribute(
        &mut self,
        obj: &Value,
        f: &FuncVal,
        name: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        if f.attrs_unknown() {
            return Ok(Some(self.unknown(super::FUNC_ATTRS_WHY)));
        }
        if let Some(v) = f.attr(name) {
            return Ok(Some(Some(v)));
        }
        let builtin = f.symbol.starts_with("<builtin>.");
        let partial = f.is_partial();
        if partial {
            return Ok(match name {
                "func" if let Some(f) = f.attr(value::PARTIAL_OF) => Some(Some(f)),
                "func" => Some(Some(Value::Func(std::rc::Rc::new(FuncVal {
                    symbol: f.symbol.clone(),
                    captured: f.captured.clone(),
                    bound: f.bound.clone(),
                    raw: f.raw,
                    lambda: f.lambda.clone(),
                    partial: Vec::new(),
                    partial_kwargs: Vec::new(),
                    attrs: Default::default(),
                })))),
                "args" => {
                    let held: Option<Vec<Value>> = f.partial.iter().cloned().collect();
                    Some(held.map(Value::tuple))
                }
                "keywords" => {
                    let held = f.partial_kwargs.iter();
                    let held = held.map(|(k, v)| Some((Value::str(k), v.clone()?)));
                    Some(held.collect::<Option<Vec<_>>>().map(Value::dict))
                }
                "__class__" => Some(self.type_value(obj)),
                "__module__" => Some(Some(Value::str("functools"))),
                "__call__" | "__dict__" | "__doc__" | "__reduce__" | "__setstate__" => {
                    let why = "of a partial is outside the simulation subset";
                    Some(self.unknown(format!("attribute .{name} {why}")))
                }
                _ => None,
            });
        }
        if name == "cache_clear" && self.keeps_results(f) {
            let clear = super::builtin_func_of(CACHE_CLEAR, Some(obj.clone()));
            return Ok(Some(Some(clear)));
        }
        let mut kept = true;
        if self.one_function(f) {
            if let Some(v) = self.stored_in(&f.symbol, name, None) {
                return Ok(Some(v));
            }
            if self.made_by_others(f) {
                let reason = self.reason.clone();
                match self.decorated(&f.symbol, depth)? {
                    Ok(made @ Value::Func(_)) => {
                        let Value::Func(d) = &made else {
                            unreachable!()
                        };
                        self.reason = reason;
                        return self.func_attribute(&made, d, name, depth);
                    }
                    Ok(made @ Value::Object(_)) => {
                        self.reason = reason;
                        if let Some(v) = self.get_attribute(&made, name, depth)? {
                            return Ok(Some(v));
                        }
                    }
                    Ok(_) => self.reason = reason,
                    // What it gives back has these of the function, as
                    // `functools.wraps` makes them.
                    Err(_) if matches!(name, "__name__" | "__qualname__" | "__doc__") => {
                        self.reason = reason;
                    }
                    // `send.delay` of a task (`@shared_task`), `poll.start` of a
                    // loop: an attribute of what the outside code made.
                    Err(text)
                        if !name.starts_with("__") && self.outside_decorator(&f.symbol, &text) =>
                    {
                        self.reason = reason;
                        let got = match self.made_outside(f) {
                            Some(Value::Object(o)) => o.grow(name),
                            _ => return Ok(Some(None)),
                        };
                        return Ok(Some(match got {
                            Some(v) => {
                                self.external_seen(&v);
                                Some(v)
                            }
                            None => self.unknown(format!(
                                "attribute .{name} of the function {} is not known",
                                f.symbol
                            )),
                        }));
                    }
                    Err(_) => kept = false,
                }
            }
        }
        let reason_before = self.reason.clone();
        let known = match name {
            "__class__" => return Ok(Some(self.type_value(obj))),
            "__name__" => Some(Value::str(f.symbol.rsplit('.').next().unwrap_or(&f.symbol))),
            "__qualname__" => self.qualname_of(obj),
            "__doc__" => self.doc_of(obj),
            "__self__" if f.bound.is_some() => f.bound.clone(),
            "__call__" => Some(super::builtin_func_of(
                "function.__call__",
                Some(obj.clone()),
            )),
            _ if builtin || !kept => None,
            "__func__" if f.bound.is_some() => Some(unbound(f)),
            "__module__" => self.snap.module_of(&f.symbol).map(Value::str),
            "__code__" => self.code_object(f),
            "__defaults__" | "__kwdefaults__" => self.defaults_of(f, name, depth),
            "__annotations__" if !self.annotated(f) => Some(Value::dict(Vec::new())),
            "__annotations__" if self.of_module_or_class(&f.symbol) => {
                let made = self.annotations_dict(&f.symbol, depth);
                self.reason = reason_before;
                made
            }
            "__isabstractmethod__" if self.is_abstract(f) => Some(Value::Bool(true)),
            _ => None,
        };
        if known.is_some() {
            return Ok(Some(known));
        }
        // `getattr(int, "__lt__").__doc__`, `len.__doc__`.
        if name == "__doc__" && builtin && kept && f.partial.is_empty() {
            let of = f.symbol.trim_start_matches("<builtin>.");
            return Ok(Some(match comparison_doc(of) {
                Some(doc) => Some(Value::str(&doc)),
                None => self.external_name(&format!("{of}.__doc__")),
            }));
        }
        let every = FUNCTION_DUNDERS.binary_search(&name).is_ok();
        let lacks = if builtin {
            // `len.calls`, not `os.path.join.calls`, which is no builtin.
            let own = matches!(name, "__objclass__" | "__self__" | "__text_signature__");
            let known = own || every && !PYTHON_ONLY.contains(&name);
            // `"".join`.
            let method = || {
                f.bound.is_some()
                    && (f.symbol.strip_prefix("<builtin>."))
                        .and_then(|s| s.split_once('.'))
                        .and_then(|(class, _)| super::super::builtin_attrs::instance_attrs(class))
                        .is_some()
            };
            !known
                && (builtin_function(&f.symbol)
                    || f.symbol.starts_with("<builtin>.object.")
                    || method())
        } else {
            !every && kept && self.surely_lacks(f, name)
        };
        if lacks {
            return Ok(None);
        }
        Ok(Some(self.unknown(match name {
            "__qualname__" | "__doc__" => {
                format!("{name} of this function is outside the simulation subset")
            }
            _ => format!(
                "attribute .{name} of the function {} is outside the simulation subset",
                f.symbol
            ),
        })))
    }

    /// `f.__dict__` looked up by `name`: `Some(None)` when it is not there,
    /// `None` when that is not known.
    pub(super) fn func_own(&self, f: &FuncVal, name: &str) -> Option<Option<Value>> {
        let index = self.snap.enums();
        if !self.one_function(f)
            || self.made_by_others(f)
            || f.attrs_unknown()
            || f.bound.is_some()
            || FUNCTION_DUNDERS.contains(&name)
            || index.open_functions.contains(&f.symbol)
            || index.loose_attributes.contains("*")
            || index.loose_attributes.contains(name)
        {
            return None;
        }
        match self.stored_on(f, name) {
            Some(v) => Some(Some(v?)),
            None => Some(None),
        }
    }

    /// `f.__dict__` as a dict of its own; `None` when not all of it, or its
    /// order, is known.
    pub(super) fn func_dict(&mut self, f: &FuncVal, depth: usize) -> R<Option<Value>> {
        let index = self.snap.enums();
        let one = self.one_function(f);
        let of = format!("{}.", f.symbol);
        if f.attrs_unknown()
            || f.bound.is_some()
            || f.symbol.starts_with("<builtin>.")
            || f.is_partial()
            || f.lambda.is_none()
                && (f.raw || one)
                && (index.open_functions.contains(&f.symbol) || !index.loose_attributes.is_empty())
            || !self.surely_lacks(f, "")
        {
            return Ok(None);
        }
        let mut out: Vec<(String, Value)> = f.attrs.borrow().clone();
        if one {
            if self.made_by_others(f) {
                match self.decorated(&f.symbol, depth)? {
                    Ok(Value::Func(d)) if !d.attrs_unknown() => out = d.attrs.borrow().clone(),
                    _ => return Ok(None),
                }
            }
            // In the order of the first statement that sets each.
            let changed = self.snap.enums().class_changed.range(of.clone()..);
            let mut set: Vec<(Option<[u32; 2]>, String)> = changed
                .take_while(|(k, _)| k.starts_with(&of))
                .map(|(k, c)| (c.statements.first().copied(), k.clone()))
                .collect();
            set.sort();
            if set.len() > 1 && set.iter().any(|(at, _)| at.is_none()) {
                return Ok(None);
            }
            let mut later: Vec<String> = Vec::new();
            for full in self.module_state.keys().filter(|k| k.starts_with(&of)) {
                if !set.iter().any(|(_, k)| k == full) {
                    later.push(full.clone());
                }
            }
            if later.len() > 1 {
                return Ok(None);
            }
            for full in set.into_iter().map(|(_, k)| k).chain(later) {
                let name = &full[of.len()..];
                if name.contains('.') || FUNCTION_DUNDERS.contains(&name) {
                    continue;
                }
                let Some(Some(v)) = self.stored_in(&f.symbol, name, None) else {
                    return Ok(None);
                };
                match out.iter_mut().find(|(k, _)| k == name) {
                    Some(slot) => slot.1 = v,
                    None => out.push((name.to_owned(), v)),
                }
            }
        }
        Ok(Some(Value::dict(
            out.into_iter()
                .filter(|(k, _)| !FUNCTION_DUNDERS.contains(&k.as_str()))
                .map(|(k, v)| (Value::str(&k), v))
                .collect(),
        )))
    }

    /// [`Interp::made_outside`] of a function such decorators replace, when
    /// no code sets `name` on it.
    pub(super) fn asked_outside(&mut self, f: &FuncVal, name: &str, depth: usize) -> R<Val> {
        if name.starts_with("__")
            || f.attrs_unknown()
            || f.attr(name).is_some()
            || !self.one_function(f)
            || !self.made_by_others(f)
            || self.stored_in(&f.symbol, name, None).is_some()
        {
            return Ok(None);
        }
        let reason = self.reason.clone();
        let made = self.decorated(&f.symbol, depth)?;
        self.reason = reason;
        Ok(match made {
            Err(text) if self.outside_decorator(&f.symbol, &text) => self.made_outside(f),
            _ => None,
        })
    }

    /// What decorators from outside the analyzed code made of the function
    /// `f`: an outside value named as the function, which keeps the
    /// function and the text of its decorators for comparison.
    fn made_outside(&mut self, f: &FuncVal) -> Val {
        if let Some(v) = self.external_names.get(&f.symbol) {
            return Some(v.clone());
        }
        let v = self.external(&f.symbol)?;
        let mut kept = vec![Value::Func(std::rc::Rc::new(FuncVal {
            symbol: f.symbol.clone(),
            captured: Vec::new(),
            bound: None,
            raw: true,
            lambda: None,
            partial: Vec::new(),
            partial_kwargs: Vec::new(),
            attrs: Default::default(),
        }))];
        if let Some((def, _, module)) = self.snap.function(&f.symbol) {
            let texts = def.decorator_list.iter().map(|d| &module.text[d.range()]);
            kept.push(Value::str(&texts.collect::<Vec<_>>().join(" ")));
        }
        value::set_opaque_args(&v, kept);
        self.external_names.insert(f.symbol.clone(), v.clone());
        self.notes.insert(format!(
            "what decorators from outside the analyzed code made of {} was taken as a value from outside",
            f.symbol
        ));
        Some(v)
    }

    /// Whether decorators make something of the function (or of the method
    /// `f` is bound from).
    fn made_by_others(&self, f: &FuncVal) -> bool {
        self.has_decorators(&f.symbol)
    }

    /// Whether `f` is what `@functools.cache` or `@functools.lru_cache`,
    /// written last above the `def`, makes of it.
    fn keeps_results(&self, f: &FuncVal) -> bool {
        let of = || {
            let (def, _, _) = self.snap.function(&f.symbol)?;
            let module = self.snap.module_of(&f.symbol).unwrap_or_default();
            // A class method and a static method have the attributes of
            // the function they wrap.
            let made = def.decorator_list.iter().map(|d| match &d.expression {
                Expr::Call(c) => c.func.as_ref(),
                e => e,
            });
            let kind = |e: &&Expr| {
                matches!(e, Expr::Name(n)
                    if matches!(n.id.as_str(), "classmethod" | "staticmethod"))
            };
            let mut made = made;
            let head = made.find(|e| !kind(e))?;
            self.snap.enums().resolve(module, &dotted(head)?)
        };
        !f.raw
            && f.lambda.is_none()
            && of().is_some_and(|d| matches!(d.as_str(), "functools.cache" | "functools.lru_cache"))
    }

    /// Whether no code sets `name` on the function `f`, which the run has
    /// not set either.
    fn surely_lacks(&self, f: &FuncVal, name: &str) -> bool {
        // Nothing decorates a lambda.
        if f.lambda.is_some() {
            return true;
        }
        let index = self.snap.enums();
        // One a decorator just got, or one of a class body that just ran:
        // what the others set is on it.
        let owner = f.symbol.rsplit_once('.').map(|(class, _)| class);
        let new = self.decorating.contains(&f.symbol)
            || (self.making.iter()).any(|m| Some(m.class.as_str()) == owner);
        let set_later = || {
            self.of_module_or_class(&f.symbol)
                && f.lambda.is_none()
                && (index.open_functions.contains(&f.symbol)
                    || index.loose_attributes.contains(name)
                    // A computed name is taken for a special one nowhere.
                    || index.loose_attributes.contains("*") && !name.starts_with("__")
                    || index
                        .class_changed
                        .contains_key(&format!("{}.{name}", f.symbol)))
        };
        // Outside decorators the run takes for the function itself may put
        // attributes on it (`functools.cache` does).
        let marked = || {
            let Some((def, _, _)) = self.snap.function(&f.symbol) else {
                return true;
            };
            let module = self.snap.module_of(&f.symbol).unwrap_or_default();
            f.lambda.is_none()
                && def.decorator_list.iter().any(|d| {
                    if is_method_kind_decorator(&d.expression) {
                        return false;
                    }
                    let head = match &d.expression {
                        Expr::Call(c) => c.func.as_ref(),
                        e => e,
                    };
                    let full = dotted(head).and_then(|p| index.resolve(module, &p));
                    full.is_none_or(|full| {
                        // These add a few of their own to those of the
                        // function.
                        if matches!(full.as_str(), "functools.cache" | "functools.lru_cache") {
                            return matches!(
                                name,
                                "cache_info" | "cache_clear" | "cache_parameters"
                            ) || name.starts_with("__");
                        }
                        let only_dunders = full.starts_with("typing.") || full.starts_with("abc.");
                        (is_identity_decorator(&full) && !(only_dunders && !name.starts_with("__")))
                            || self.registers_and_returns(&full)
                    })
                })
        };
        (new || !set_later()) && !marked()
    }

    /// `locals()`, `vars()` or `dir()` at `at`: a new dict of the variables
    /// that have a value there, or their names sorted.
    pub(super) fn names_here(
        &mut self,
        f: &super::Frame<'s>,
        what: &str,
        at: ruff_text_size::TextRange,
    ) -> R<Val> {
        let outside = |me: &mut Self, why: &str| Ok(me.unknown(format!("{what}() {why}")));
        let snap = self.snap;
        let Some((def, _, module)) = snap.function(&f.symbol) else {
            return outside(self, "outside a function is outside the simulation subset");
        };
        if in_other_function(&def.body, at) {
            return outside(
                self,
                "in a lambda or a generator expression is outside the simulation subset",
            );
        }
        let Some(names) = names_of(def, no_annotations(module)) else {
            return outside(self, "of this function is outside the simulation subset");
        };
        let own = |n: &String| names.variables.contains(n) || names.cells.contains(n);
        let mut free: Vec<&String> = f.cells.keys().filter(|n| !own(n)).collect();
        free.sort();
        let cells = names.cells.iter().filter(|n| !names.variables.contains(n));
        let mut out: Vec<(Value, Value)> = Vec::new();
        for name in names.variables.iter().chain(cells).chain(free) {
            let v = match f.cells.get(name) {
                Some(&id) => match self.cell_bound.get(id) {
                    Some(true) => {
                        let serial = self.cell_serials.get(id).copied().unwrap_or(0);
                        if let Some(why) = crate::languages::python::watch::read_variable(serial) {
                            return outside(self, &format!("with '{name}': {why}"));
                        }
                        self.cell_store.get(id).cloned().flatten()
                    }
                    _ => continue,
                },
                None => match f.env.get(name) {
                    Some(v) => v.clone(),
                    None if f.imports.contains_key(name) || f.supers.contains(name) => {
                        return outside(
                            self,
                            &format!("with the name '{name}' is outside the simulation subset"),
                        );
                    }
                    None => continue,
                },
            };
            let Some(v) = v else {
                return outside(self, &format!("with '{name}', whose value is not known"));
            };
            out.push((Value::str(name), v));
        }
        if what == "dir" {
            out.sort_by_key(|(k, _)| k.to_string());
            return Ok(Some(Value::list(out.into_iter().map(|(k, _)| k).collect())));
        }
        Ok(Some(Value::dict(out)))
    }

    /// `f.__code__.co_varnames[:n]` and `[i]` where only the parameters of
    /// the function, which come first, are known.
    pub(super) fn parameters_read(
        &mut self,
        f: &mut super::Frame<'s>,
        s: &Expr,
        depth: usize,
    ) -> R<Option<Value>> {
        let Expr::Subscript(s) = s else {
            return Ok(None);
        };
        let of = match &*s.value {
            Expr::Attribute(a) if a.attr.as_str() == "co_varnames" => &a.value,
            _ => return Ok(None),
        };
        let Some(Value::Object(code)) = self.eval(f, of, depth)? else {
            return Ok(None);
        };
        let Some(Value::Tuple(names)) = code.get(PARAMETERS).filter(|_| code.class == CODE) else {
            return Ok(None);
        };
        let mut at = |me: &mut Self, e: Option<&Expr>, or: usize| -> R<Option<usize>> {
            Ok(match e {
                None => Some(or),
                Some(e) => match me.eval(f, e, depth)? {
                    Some(Value::Int(n)) => usize::try_from(n).ok(),
                    _ => None,
                },
            })
        };
        Ok(match &*s.slice {
            Expr::Slice(l) if l.step.is_none() && l.upper.is_some() => {
                let from = at(self, l.lower.as_deref(), 0)?;
                let to = at(self, l.upper.as_deref(), 0)?;
                from.zip(to)
                    .filter(|(_, to)| *to <= names.len())
                    .map(|(from, to)| {
                        Value::tuple(names.get(from..to).unwrap_or_default().to_vec())
                    })
            }
            Expr::Slice(_) => None,
            i => at(self, Some(i), 0)?.and_then(|i| names.get(i).cloned()),
        })
    }

    pub(super) fn is_abstract(&self, f: &FuncVal) -> bool {
        self.snap.function(&f.symbol).is_some_and(|(def, _, _)| {
            f.lambda.is_none() && def.decorator_list.iter().any(marks_abstract)
        })
    }

    /// Whether the outside value `o` surely lacks `name`, a mark the analyzed
    /// code puts on functions: outside code made it of functions without the
    /// mark, or a class body that is being read holds it.
    pub(super) fn lacks_mark(
        &mut self,
        o: &super::value::Object,
        name: &str,
        depth: usize,
    ) -> R<bool> {
        let marks = &self.snap.enums().marks;
        if name != "__isabstractmethod__" && !marks.contains(name)
            || o.get(name).is_some()
            || o.unknown_reason(name).is_some()
        {
            return Ok(false);
        }
        let given = match super::value::opaque_args(o) {
            Some(Value::Tuple(args)) => args.to_vec(),
            _ => Vec::new(),
        };
        let functions: Vec<&Value> = given
            .iter()
            .filter(|v| matches!(v, Value::Func(_)))
            .collect();
        if functions.is_empty() && self.making.is_empty() {
            return Ok(false);
        }
        for f in functions {
            match self.get_attribute(f, name, depth) {
                Ok(None) => {}
                Err(super::Abort::Raise { exc, .. }) if exc == "AttributeError" => {}
                Err(stop @ super::Abort::Budget(_)) => return Err(stop),
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn annotated(&self, f: &FuncVal) -> bool {
        self.snap.function(&f.symbol).is_none_or(|(def, _, _)| {
            f.lambda.is_none()
                && (def.returns.is_some()
                    || def.parameters.iter().any(|p| p.annotation().is_some()))
        })
    }

    /// `f.__defaults__` or `f.__kwdefaults__`.
    fn defaults_of(&mut self, f: &FuncVal, name: &str, depth: usize) -> Val {
        let params = self.def_params(f, depth).ok()?;
        let mut out = Vec::new();
        for (p, kind, default, _) in params {
            let Some(d) = default else { continue };
            if (kind == 3) == (name == "__kwdefaults__") {
                out.push((Value::str(&p), d?));
            }
        }
        Some(if out.is_empty() {
            Value::None
        } else if name == "__kwdefaults__" {
            Value::dict(out)
        } else {
            Value::tuple(out.into_iter().map(|(_, v)| v).collect())
        })
    }

    /// `f.__code__`: what code reads of it to learn about the parameters.
    fn code_object(&mut self, f: &FuncVal) -> Val {
        if f.lambda.is_some() {
            return None;
        }
        // One for all functions a `def` makes: two of them are equal only
        // when they are the same.
        let full = format!("{}.__code__", f.symbol);
        if let Some(made) = self.class_parts.get(&full) {
            return Some(made.clone());
        }
        let (def, _, module) = self.snap.function(&f.symbol)?;
        let p = &def.parameters;
        let texts = |names: &[&str]| Value::tuple(names.iter().map(|n| Value::str(n)).collect());
        let int = |n: usize| Value::Int(n as i64);
        let obj = value::plain_object(CODE);
        let Value::Object(o) = &obj else {
            unreachable!()
        };
        o.set("co_name", Value::str(def.name.as_str()));
        if let Some(q) = self.qualname(&f.symbol) {
            o.set("co_qualname", Value::str(&q));
        }
        o.set("co_argcount", int(p.posonlyargs.len() + p.args.len()));
        o.set("co_posonlyargcount", int(p.posonlyargs.len()));
        o.set("co_kwonlyargcount", int(p.kwonlyargs.len()));
        match names_of(def, no_annotations(module)) {
            Some(names) => {
                let of =
                    |names: &[String]| texts(&names.iter().map(String::as_str).collect::<Vec<_>>());
                o.set("co_nlocals", int(names.variables.len()));
                o.set("co_varnames", of(&names.variables));
                o.set("co_cellvars", of(&names.cells));
            }
            None => {
                o.set_unknown(
                    "co_varnames",
                    "the order of the local names of this function is outside the simulation subset"
                        .into(),
                );
                o.set(PARAMETERS, texts(&parameters(&def.parameters)));
            }
        }
        if let Some(flags) = flags(def, self.of_module_or_class(&f.symbol), module) {
            o.set("co_flags", int(flags));
        }
        // Two functions with the same parameters have different code.
        let text = &module.text[def.range()];
        let code = self.environment_name(&format!("{}.__code__.co_code", f.symbol), text)?;
        o.set("co_code", code);
        self.class_parts.insert(full, obj.clone());
        Some(obj)
    }

    /// What a code object has as `name` besides what `code_object` sets:
    /// where the function is written comes from outside, the rest is what
    /// the compiler makes.
    pub(super) fn code_attribute(&mut self, o: &Object, name: &str) -> Option<Val> {
        if o.class != CODE {
            return None;
        }
        if matches!(name, "co_filename" | "co_firstlineno")
            && let Some(Value::Object(code)) = o.get("co_code")
            && let Some(of) = value::placeholder_label(&code.class).strip_suffix("co_code")
        {
            let full = format!("{of}{name}");
            return Some(self.external_name(&full));
        }
        CODE_ATTRIBUTES.binary_search(&name).is_ok().then(|| {
            self.unknown(format!(
                "attribute .{name} of a code object is outside the simulation subset"
            ))
        })
    }
}

/// What code objects have, sorted.
const CODE_ATTRIBUTES: [&str; 24] = [
    "_co_code_adaptive",
    "_varname_from_oparg",
    "co_argcount",
    "co_cellvars",
    "co_code",
    "co_consts",
    "co_exceptiontable",
    "co_filename",
    "co_firstlineno",
    "co_flags",
    "co_freevars",
    "co_kwonlyargcount",
    "co_lines",
    "co_linetable",
    "co_lnotab",
    "co_name",
    "co_names",
    "co_nlocals",
    "co_positions",
    "co_posonlyargcount",
    "co_qualname",
    "co_stacksize",
    "co_varnames",
    "replace",
];

/// Whether `at` is in a lambda or a generator expression of `body`.
fn in_other_function(body: &[Stmt], at: ruff_text_size::TextRange) -> bool {
    use ruff_python_ast::visitor::{Visitor, walk_expr};
    struct V(ruff_text_size::TextRange, bool);
    impl Visitor<'_> for V {
        fn visit_expr(&mut self, e: &Expr) {
            self.1 |= matches!(e, Expr::Lambda(_) | Expr::Generator(_))
                && e.range().contains_range(self.0);
            walk_expr(self, e);
        }
    }
    let mut v = V(at, false);
    v.visit_body(body);
    v.1
}

/// Hidden attribute of a code object whose `co_varnames` is not known: the
/// parameters, which come first in it.
const PARAMETERS: &str = "(parameters)";

/// Whether `symbol` is a function of `builtins` (not a class).
fn builtin_function(symbol: &str) -> bool {
    symbol
        .strip_prefix("<builtin>.")
        .is_some_and(|n| !n.contains('.') && !super::is_builtin_class(n))
}

/// The type CPython names when `v.x` is not there: a bound method looks in
/// its function.
pub(super) fn looked_in(v: &Value) -> &str {
    match v.type_name() {
        "method" => "function",
        "defaultdict" => "collections.defaultdict",
        "OrderedDict" => "collections.OrderedDict",
        "deque" => "collections.deque",
        "Decimal" => "decimal.Decimal",
        "date" => "datetime.date",
        "datetime" => "datetime.datetime",
        "timedelta" => "datetime.timedelta",
        "Pattern" => "re.Pattern",
        "Match" => "re.Match",
        t => t,
    }
}

/// The function of the bound method `f`.
fn unbound(f: &FuncVal) -> Value {
    Value::Func(std::rc::Rc::new(FuncVal {
        symbol: f.symbol.clone(),
        captured: f.captured.clone(),
        bound: None,
        raw: f.raw,
        lambda: f.lambda.clone(),
        partial: Vec::new(),
        partial_kwargs: Vec::new(),
        attrs: f.attrs.clone(),
    }))
}

/// `co_flags` of a function of a module or a class (Python 3.13).
fn flags(
    def: &ast::StmtFunctionDef,
    outer: bool,
    module: &crate::languages::python::ParsedModule,
) -> Option<usize> {
    if !outer {
        return None;
    }
    let future = module.ast.body.iter().any(|s| {
        matches!(s, Stmt::ImportFrom(i)
            if i.module.as_ref().is_some_and(|m| m.as_str() == "__future__"))
    });
    if future {
        return None;
    }
    let yields = super::is_generator(&def.body);
    let kind = match (def.is_async, yields) {
        (false, false) => 0,
        (false, true) => 0x20,
        (true, false) => 0x80,
        (true, true) => 0x200,
    };
    Some(
        3 + kind
            + if def.parameters.vararg.is_some() {
                4
            } else {
                0
            }
            + if def.parameters.kwarg.is_some() { 8 } else { 0 },
    )
}

/// The docstring of a comparison method of a builtin class (`int.__lt__`).
fn comparison_doc(method: &str) -> Option<String> {
    let sign = match method.rsplit_once('.')?.1 {
        "__lt__" => "<",
        "__le__" => "<=",
        "__eq__" => "==",
        "__ne__" => "!=",
        "__gt__" => ">",
        "__ge__" => ">=",
        _ => return None,
    };
    Some(format!("Return self{sign}value."))
}
