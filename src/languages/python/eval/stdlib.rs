//! Pure standard-library functions computed by the evaluator:
//! `functools.reduce`, `itertools`, `copy`, `json` and the `dataclasses`
//! helpers. Iterators from `itertools` are generators over the items
//! (consumed once, as in Python); inputs are materialized when the call is
//! made, and an input that raises after its items raises when the result
//! reaches that point.

use crate::languages::python::bytes;
use std::rc::Rc;

use super::*;
use crate::languages::python::value::{
    ComboKind, DictKind, GenEnd, Lazy, ListKind, Object, ObjectKind,
};
use crate::languages::python::watch::Tracked;

/// Pure stdlib functions (full names) the evaluator computes.
pub const PURE_STDLIB_CALLS: &[&str] = &[
    "os.path.join",
    "os.path.basename",
    "os.path.dirname",
    "os.path.split",
    "os.path.splitext",
    "os.path.normpath",
    "os.path.normcase",
    "os.path.expanduser",
    "posixpath.expanduser",
    "os.path.isabs",
    "os.path.abspath",
    "posixpath.abspath",
    "os.fspath",
    "urllib.parse.urlsplit",
    "urllib.parse.urlparse",
    "urllib.parse.urlunsplit",
    "urllib.parse.urlunparse",
    "urllib.parse.quote",
    "urllib.parse.quote_plus",
    "urllib.parse.unquote",
    "urllib.parse.unquote_plus",
    "inspect.getmembers",
    "inspect.getmro",
    "inspect.isabstract",
    "inspect.isclass",
    "inspect.signature",
    "inspect.getfullargspec",
    "typing.get_type_hints",
    "inspect.isfunction",
    "inspect.ismethod",
    "inspect.isroutine",
    "inspect.isdatadescriptor",
    "inspect.ismethoddescriptor",
    "functools.update_wrapper",
    "inspect.iscoroutinefunction",
    "inspect.isgeneratorfunction",
    "inspect.isasyncgenfunction",
    "re.escape",
    "shlex.join",
    "shlex.quote",
    "shlex.split",
    "posixpath.join",
    "posixpath.basename",
    "posixpath.dirname",
    "posixpath.split",
    "posixpath.splitext",
    "posixpath.normpath",
    "posixpath.isabs",
    "functools.reduce",
    "itertools.chain",
    "itertools.chain.from_iterable",
    "itertools.islice",
    "itertools.product",
    "itertools.permutations",
    "itertools.combinations",
    "itertools.combinations_with_replacement",
    "itertools.accumulate",
    "itertools.groupby",
    "itertools.zip_longest",
    "itertools.repeat",
    "itertools.count",
    "itertools.cycle",
    "itertools.pairwise",
    "itertools.starmap",
    "itertools.takewhile",
    "itertools.dropwhile",
    "itertools.filterfalse",
    "itertools.compress",
    "copy.copy",
    "copy.deepcopy",
    "json.dumps",
    "json.loads",
    "ast.literal_eval",
    "dataclasses.replace",
    "dataclasses.asdict",
    "dataclasses.astuple",
    "dataclasses.fields",
    "dataclasses.is_dataclass",
    "attr.asdict",
    "attr.astuple",
    "attr.evolve",
    "attr.has",
    "attrs.asdict",
    "attrs.astuple",
    "attrs.evolve",
    "attrs.has",
];

/// What `asdict` and `astuple` make of objects.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Plain {
    Dict,
    Tuple,
    /// Those of `attrs`; `keeps`: tuples stay tuples (`attrs.asdict`, not
    /// `attr.asdict`).
    AttrsDict {
        keeps: bool,
    },
    AttrsTuple {
        keeps: bool,
    },
}

impl Plain {
    fn of_attrs(self) -> bool {
        matches!(self, Plain::AttrsDict { .. } | Plain::AttrsTuple { .. })
    }
}

/// Combinatoric results larger than this are unknown.
const MAX_COMBINATIONS: usize = 10_000;

pub(super) fn type_error(msg: impl Into<String>) -> Abort {
    Abort::Raise {
        exc: "TypeError".into(),
        msg: msg.into(),
    }
}

fn value_error(msg: impl Into<String>) -> Abort {
    Abort::Raise {
        exc: "ValueError".into(),
        msg: msg.into(),
    }
}

/// How a generator ends after a pull that returned no item.
fn flow_end(flow: Flow) -> GenEnd {
    match flow {
        Flow::Raise { exc, msg } => GenEnd::Raise(exc, msg),
        Flow::Unknown(r) => GenEnd::Unknown(r),
        Flow::Value(_) => GenEnd::Done,
    }
}

fn int_arg(v: &Value, what: &str) -> R<i64> {
    match v {
        Value::Int(i) => Ok(*i),
        Value::Bool(b) => Ok(*b as i64),
        other => Err(type_error(format!(
            "{what} must be an integer, not {}",
            other.type_name()
        ))),
    }
}

impl Interp<'_> {
    /// An object of a class derived from no type `json` writes is one more
    /// value it cannot write.
    fn json_object(&self, done: Result<(), JsonErr>) -> Result<(), JsonErr> {
        match done {
            Err(JsonErr::Object(v))
                if self.bases_known(&v)
                    && !matches!(self.held(&v), Some((Value::Dict(_) | Value::List(_), _))) =>
            {
                Err(JsonErr::Raise(
                    "TypeError".into(),
                    format!("Object of type {} is not JSON serializable", v.type_name()),
                ))
            }
            done => done,
        }
    }

    /// Items of an iterable and how it ends: a generator that raises (or is
    /// unknown) after its items reports that instead of raising now.
    fn items_and_end(&mut self, v: &Value) -> R<Option<(Vec<Value>, GenEnd)>> {
        if let Value::Gen(g) = v {
            let mut g = g.borrow_mut();
            let items = g.take_rest();
            return Ok(Some((items, g.end.clone())));
        }
        match self.iterate(v) {
            Ok(items) => Ok(Some((items, GenEnd::Done))),
            Err(flow) => {
                self.flow(flow)?;
                Ok(None)
            }
        }
    }

    /// All items of an iterable, raising what it raises.
    fn all_items(&mut self, v: &Value) -> R<Option<Vec<Value>>> {
        match self.items_and_end(v)? {
            None => Ok(None),
            Some((items, GenEnd::Done)) => Ok(Some(items)),
            Some((_, GenEnd::Raise(exc, msg))) => Err(Abort::Raise { exc, msg }),
            Some((_, GenEnd::Unknown(r))) => Ok(self.unknown(r).map(|_| Vec::new())),
        }
    }

    fn call1(&mut self, f: &Value, args: Vec<Value>, depth: usize) -> R<Val> {
        self.call_value(f, args.into_iter().map(Some).collect(), Vec::new(), depth)
    }

    pub(super) fn pure_stdlib_call(
        &mut self,
        name: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        if (name.starts_with("json.") || name.starts_with("dataclasses."))
            && args
                .iter()
                .chain(kwargs.iter().map(|(_, v)| v))
                .any(value::holds_unknown_attr)
        {
            return Ok(self.unknown(format!("{name}() of an object with an unknown attribute")));
        }
        let Some(args) = self.path_arguments(name, args)? else {
            return Ok(None);
        };
        if matches!(name, "os.path.abspath" | "posixpath.abspath") && kwargs.is_empty() {
            return self.absolute_path(name, &args, name);
        }
        // These take a `bytearray` as they take `bytes`.
        let args: Vec<Value> = if [
            "struct.",
            "base64.",
            "binascii.",
            "hashlib.",
            "hmac.",
            "zlib.",
        ]
        .iter()
        .any(|m| name.starts_with(m))
            || name == "json.loads"
        {
            args.into_iter().map(super::bytearrays::frozen).collect()
        } else {
            args
        };
        let kw = |k: &str| kwargs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let allowed: &[&str] = match name {
            "itertools.product" => &["repeat"],
            "itertools.accumulate" => &["initial", "func"],
            "itertools.groupby" => &["key"],
            "itertools.zip_longest" => &["fillvalue"],
            "itertools.permutations" | "itertools.combinations" => &["r"],
            "itertools.repeat" => &["times"],
            "itertools.count" => &["start", "step"],
            "json.dumps" => &[
                "indent",
                "sort_keys",
                "separators",
                "ensure_ascii",
                "allow_nan",
                "default",
                "cls",
                "skipkeys",
                "check_circular",
            ],
            "json.loads" => &JSON_HOOKS,
            "dataclasses.replace" => &["*"],
            // Options that are not followed leave the call outside.
            name if name.starts_with("attr") => &["*"],
            "urllib.parse.urlsplit" | "urllib.parse.urlparse" => &["scheme", "allow_fragments"],
            "urllib.parse.quote" | "urllib.parse.quote_plus" => &["safe", "encoding", "errors"],
            "urllib.parse.unquote" | "urllib.parse.unquote_plus" => &["encoding", "errors"],
            "copy.deepcopy" => &["memo"],
            // Other arguments than known text leave the call outside.
            "shlex.split" | "shlex.quote" | "shlex.join" => &["*"],
            // `eval_str` makes text annotations into values; the values of
            // annotations are not known in either case.
            "inspect.signature" => &["eval_str", "follow_wrapped"],
            "inspect.getmembers" | "typing.get_type_hints" => &["*"],
            _ => &[],
        };
        if !allowed.contains(&"*")
            && let Some((k, _)) = kwargs.iter().find(|(k, _)| !allowed.contains(&k.as_str()))
        {
            return Ok(self.unknown(format!(
                "{name}() with keyword argument {k} is outside the simulation subset"
            )));
        }
        let gen_of = |items: Vec<Value>, end: GenEnd| -> R<Val> {
            Ok(Some(Value::generator(
                name.rsplit('.').next().unwrap_or(name),
                items,
                end,
            )))
        };
        // Without a leading `~` the path comes back as it is; with one it
        // reads the home directory: a value from outside, the same for the
        // same path.
        if matches!(name, "os.path.expanduser" | "posixpath.expanduser") {
            return Ok(match args.as_slice() {
                [Value::Str(p)] if !p.starts_with('~') => Some(Value::Str(p.clone())),
                [p @ Value::Str(_)] => self.external_call(name, &[Some(p.clone())], &[]),
                [Value::None | Value::Int(_) | Value::Float(_) | Value::Bool(_)] => {
                    return posix_path("fspath", &args).map(Some);
                }
                _ => self.unknown(format!(
                    "{name}() with these arguments is outside the simulation subset"
                )),
            });
        }
        if let Some(func) = name
            .strip_prefix("os.path.")
            .or_else(|| name.strip_prefix("posixpath."))
            .or_else(|| (name == "os.fspath").then_some("fspath"))
        {
            return posix_path(func, &args).map(Some);
        }
        if let Some(func) = name.strip_prefix("urllib.parse.") {
            return Ok(match url_call(func, &args, &kwargs)? {
                Ok(v) => Some(v),
                Err(why) => self.unknown(why),
            });
        }
        if let Some(function) = name.strip_prefix("shlex.") {
            let known = if kwargs.is_empty() {
                super::shell::call(function, &args)
            } else {
                None
            };
            return match known {
                Some(Ok(v)) => Ok(Some(v)),
                Some(Err(message)) => Err(value_error(message)),
                None => {
                    let args: Vec<Val> = args.into_iter().map(Some).collect();
                    let named: Vec<(String, Val)> =
                        kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
                    Ok(self.external_call(name, &args, &named))
                }
            };
        }
        // `re.escape`: CPython 3.7+ escapes these characters only.
        if name == "re.escape" {
            return match args.as_slice() {
                [v @ (Value::Str(_) | Value::Bytes(_))] => {
                    let escaped = |text: &str| {
                        let mut out = String::with_capacity(text.len());
                        for c in text.chars() {
                            if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) {
                                out.push('\\');
                            }
                            out.push(c);
                        }
                        out
                    };
                    Ok(Some(match v {
                        Value::Bytes(b) => bytes::of_latin(escaped(&bytes::latin(b)).chars()),
                        v => Value::str(&escaped(value::as_str(v).unwrap_or_default())),
                    }))
                }
                // The same text for the same value.
                [v] if self.is_outside(v) => Ok(self.external_text("re.escape", vec![v.clone()])),
                _ => {
                    Ok(self
                        .unknown("re.escape() of a non-str value is outside the simulation subset"))
                }
            };
        }
        if matches!(name, "inspect.signature" | "inspect.getfullargspec") {
            return self.signature_call(name, &args, &kwargs, depth);
        }
        if name == "typing.get_type_hints" {
            return self.type_hints_call(args, kwargs, depth);
        }
        if name == "inspect.getmembers" {
            return self.members_call(args, kwargs, depth);
        }
        if let Some(pred) = name
            .strip_prefix("inspect.is")
            .and(name.strip_prefix("inspect."))
            .filter(|pred| *pred != "isabstract")
        {
            let [v] = args.as_slice() else {
                return Ok(self.unknown(format!(
                    "{name}() with these arguments is outside the simulation subset"
                )));
            };
            if let Value::Object(o) = v
                && value::is_placeholder(&o.class)
            {
                let about = [value::placeholder_label(&o.class).to_owned()];
                let question = format!("{name}({})", value::question_label(o));
                return Ok(self.decide(&about, &question).map(Value::Bool));
            }
            let plain_func = |f: &value::FuncVal| {
                (f.symbol == value::MANAGED || !f.symbol.starts_with("<builtin>."))
                    && !f.is_partial()
            };
            // What kind of def a function value runs (`async def`, with
            // `yield`); `None` when it is not a def of the snapshot.
            let def_kind = |f: &value::FuncVal| -> Option<(bool, bool)> {
                if f.lambda.is_some() {
                    return Some((false, false));
                }
                let (def, _, _) = self.snap.function(&f.symbol)?;
                // `@asyncio.coroutine`: `asyncio` and `inspect` answer
                // differently.
                if self.made_coroutine(&f.symbol, def) {
                    return None;
                }
                Some((def.is_async, super::is_generator(&def.body)))
            };
            let code_flag = |want: (bool, bool)| -> Option<bool> {
                match v {
                    Value::Func(f) if f.symbol == value::MANAGED => {
                        Some(want == (true, false) && self.managed_is_async(f))
                    }
                    Value::Func(f) if f.symbol.starts_with("<builtin>.") => Some(false),
                    Value::Func(f) if f.is_partial() => None,
                    Value::Func(f) => def_kind(f).map(|k| k == want),
                    Value::Coro(_) | Value::Gen(_) => Some(false),
                    _ => Some(false),
                }
            };
            let flag = match pred {
                "iscoroutinefunction" => Some(code_flag((true, false))),
                "isgeneratorfunction" => Some(code_flag((false, true))),
                "isasyncgenfunction" => Some(code_flag((true, true))),
                _ => None,
            };
            if let Some(flag) = flag {
                return Ok(match flag {
                    Some(b) => Some(Value::Bool(b)),
                    None => self.unknown(format!(
                        "{name}() of this value is outside the simulation subset"
                    )),
                });
            }
            let has = |method: &str| self.has_method(v, method);
            let r = match (pred, v) {
                ("isdatadescriptor", Value::Object(_)) => has("__set__") || has("__delete__"),
                // Of `staticmethod` and `classmethod` too.
                ("ismethoddescriptor" | "isroutine", Value::Object(_)) => {
                    has("__get__") && !has("__set__") && !has("__delete__")
                }
                // Slots and methods of builtin types are.
                ("ismethoddescriptor", Value::Func(f))
                    if f.symbol.starts_with("<builtin>.") && f.symbol.matches('.').count() > 1 =>
                {
                    return Ok(self.unknown(format!(
                        "{name}() of this value is outside the simulation subset"
                    )));
                }
                // `functools.partial` objects are not routines.
                ("isroutine", Value::Func(f)) => !f.is_partial(),
                ("isclass", v) => matches!(v, Value::Class(_)),
                ("isfunction", Value::Func(f)) => f.bound.is_none() && plain_func(f),
                ("ismethod", Value::Func(f)) => f.bound.is_some() && plain_func(f),
                _ => false,
            };
            return Ok(Some(Value::Bool(r)));
        }
        match name {
            "inspect.isabstract" => {
                let ([v], true) = (args.as_slice(), kwargs.is_empty()) else {
                    return Ok(self.unknown(
                        "inspect.isabstract() with these arguments is outside the simulation subset",
                    ));
                };
                let Value::Class(class) = v else {
                    return Ok(match self.is_outside(v) {
                        true => self.external_call(name, &[Some(v.clone())], &[]),
                        false => Some(Value::Bool(false)),
                    });
                };
                if let Some(why) = self.ready_class(class) {
                    return Ok(self.unknown(why));
                }
                let left = self.abstract_names(class);
                let known = left.filter(|_| self.class_line(class).is_some());
                Ok(match known {
                    Some(names) => Some(Value::Bool(!names.is_empty())),
                    None => self.unknown(format!("inspect.isabstract({class}) is not known")),
                })
            }
            "inspect.getmro" => {
                let ([class], true) = (args.as_slice(), kwargs.is_empty()) else {
                    return Ok(self.unknown(
                        "inspect.getmro() with these arguments is outside the simulation subset",
                    ));
                };
                match self.get_attribute(class, "__mro__", depth)? {
                    Some(line) => Ok(line),
                    None => Err(Abort::Raise {
                        exc: "AttributeError".into(),
                        msg: format!(
                            "'{}' object has no attribute '__mro__'",
                            func_attrs::looked_in(class)
                        ),
                    }),
                }
            }
            "functools.update_wrapper" => {
                let ([wrapper, wrapped], true) = (args.as_slice(), kwargs.is_empty()) else {
                    return Ok(self.unknown(
                        "functools.update_wrapper() with these arguments is outside the simulation subset",
                    ));
                };
                let plain_object = matches!(wrapper, Value::Object(o)
                    if o.kind == value::ObjectKind::Plain
                        && !value::is_placeholder(&o.class)
                        && !o.unresolved);
                if !matches!(wrapper, Value::Func(_)) && !plain_object {
                    return Ok(self.unknown(format!(
                        "functools.update_wrapper() of a {} is outside the simulation subset",
                        wrapper.type_name()
                    )));
                }
                if plain_object && matches!(wrapped, Value::Func(f) if f.attrs_unknown()) {
                    return Ok(self.unknown(super::FUNC_ATTRS_WHY));
                }
                let (qualname, doc) = (self.qualname_of(wrapped), self.doc_of(wrapped));
                super::update_wrapper(wrapper, wrapped, qualname, doc);
                Ok(Some(wrapper.clone()))
            }
            "functools.reduce" => {
                let (f, it, init) = match args.as_slice() {
                    [f, it] => (f, it, None),
                    [f, it, init] => (f, it, Some(init.clone())),
                    _ => {
                        return Err(type_error(format!(
                            "reduce expected 2 or 3 arguments, got {}",
                            args.len()
                        )));
                    }
                };
                let Some(items) = self.all_items(it)? else {
                    return Ok(None);
                };
                let mut items = items.into_iter();
                let mut acc = match init.or_else(|| items.next()) {
                    Some(v) => v,
                    None => {
                        return Err(type_error(
                            "reduce() of empty iterable with no initial value",
                        ));
                    }
                };
                for x in items {
                    self.step()?;
                    let Some(v) = self.call1(f, vec![acc, x], depth)? else {
                        return Ok(None);
                    };
                    acc = v;
                }
                Ok(Some(acc))
            }
            "itertools.chain" | "itertools.chain.from_iterable" => {
                let sources = if name == "itertools.chain" {
                    args.clone()
                } else {
                    let [one] = args.as_slice() else {
                        return Err(type_error("from_iterable() takes exactly one argument"));
                    };
                    let Some(s) = self.all_items(one)? else {
                        return Ok(None);
                    };
                    s
                };
                let mut out = Vec::new();
                for s in &sources {
                    let Some((items, end)) = self.items_and_end(s)? else {
                        return Ok(None);
                    };
                    out.extend(items);
                    if out.len() > value::MAX_ITEMS {
                        return Ok(self.unknown("too many items for the simulation subset"));
                    }
                    if end != GenEnd::Done {
                        return gen_of(out, end);
                    }
                }
                gen_of(out, GenEnd::Done)
            }
            "itertools.islice" => {
                let (it, rest) = args
                    .split_first()
                    .ok_or_else(|| type_error("islice expected at least 1 argument"))?;
                let opt = |v: &Value, what: &str| -> R<Option<i64>> {
                    match v {
                        Value::None => Ok(None),
                        Value::Int(i) if *i >= 0 => Ok(Some(*i)),
                        Value::Bool(b) => Ok(Some(*b as i64)),
                        // A value from outside may be an int: not known.
                        _ if v.type_name() == value::EXTERNAL_TYPE => Err(type_error(format!(
                            "'{}' object cannot be interpreted as an integer",
                            v.type_name()
                        ))),
                        _ => Err(value_error(format!(
                            "{what} argument for islice() must be None or an integer: 0 <= x <= sys.maxsize."
                        ))),
                    }
                };
                let (start, stop, step) = match rest {
                    [stop] => (0, opt(stop, "Stop")?, 1),
                    [a, b] => (opt(a, "Indices")?.unwrap_or(0), opt(b, "Stop")?, 1),
                    [a, b, c] => {
                        let step = opt(c, "Step")?.unwrap_or(1);
                        if step == 0 {
                            return Err(value_error(
                                "Step for islice() must be a positive integer or None.",
                            ));
                        }
                        (opt(a, "Indices")?.unwrap_or(0), opt(b, "Stop")?, step)
                    }
                    _ => return Err(type_error("islice expected 2 to 4 arguments")),
                };
                // A generator is read item by item, as CPython's islice
                // does: it stays where islice stopped reading.
                if let Value::Gen(g) = it {
                    if stop.is_none() && g.borrow().lazy.is_some() {
                        return Ok(self.unknown(
                            "islice() of an infinite iterator without a stop is outside the simulation subset",
                        ));
                    }
                    let (mut cnt, mut next, mut out) = (0i64, start, Vec::new());
                    let end = 'read: loop {
                        while cnt < next {
                            self.step()?;
                            match g.borrow_mut().pull() {
                                Ok(Some(_)) => cnt += 1,
                                Ok(None) => break 'read GenEnd::Done,
                                Err(flow) => break 'read flow_end(flow),
                            }
                        }
                        if stop.is_some_and(|s| cnt >= s) {
                            break GenEnd::Done;
                        }
                        self.step()?;
                        match g.borrow_mut().pull() {
                            Ok(Some(v)) => out.push(v),
                            Ok(None) => break GenEnd::Done,
                            Err(flow) => break flow_end(flow),
                        }
                        cnt += 1;
                        if out.len() > value::MAX_ITEMS {
                            return Ok(self.unknown("too many items for the simulation subset"));
                        }
                        next = next.saturating_add(step);
                        if let Some(s) = stop
                            && next > s
                        {
                            next = s;
                        }
                    };
                    return gen_of(out, end);
                }
                let Some((items, end)) = self.items_and_end(it)? else {
                    return Ok(None);
                };
                let n = items.len() as i64;
                let stop_at = stop.unwrap_or(i64::MAX);
                let out: Vec<Value> = (start..stop_at.min(n))
                    .step_by(step as usize)
                    .map(|i| items[i as usize].clone())
                    .collect();
                // The input's end is reached only when islice reads past
                // its items.
                let end = if stop_at > n { end } else { GenEnd::Done };
                gen_of(out, end)
            }
            "itertools.product" => {
                let repeat = match kw("repeat") {
                    Some(v) => int_arg(&v, "repeat")?.max(0) as usize,
                    None => 1,
                };
                let mut pools = Vec::new();
                for a in &args {
                    let Some(items) = self.all_items(a)? else {
                        return Ok(None);
                    };
                    pools.push(Rc::<[Value]>::from(items));
                }
                // Each result has an item for every pool.
                if repeat.saturating_mul(pools.len().max(1)) > value::MAX_ITEMS {
                    return Ok(self.unknown(format!(
                        "containers with more than {} items are outside the subset",
                        value::MAX_ITEMS
                    )));
                }
                let pools: Vec<Rc<[Value]>> = (0..repeat).flat_map(|_| pools.clone()).collect();
                let total = pools
                    .iter()
                    .try_fold(1usize, |acc, p| acc.checked_mul(p.len()));
                // Larger results are made one tuple at a time.
                if total.is_none_or(|t| t > MAX_COMBINATIONS) {
                    let idx = Some(vec![0; pools.len()]);
                    return Ok(Some(Value::lazy_generator(
                        "product",
                        Lazy::Combo {
                            kind: ComboKind::Product,
                            pools,
                            idx,
                        },
                    )));
                }
                let mut out: Vec<Vec<Value>> = vec![Vec::new()];
                for pool in &pools {
                    out = out
                        .into_iter()
                        .flat_map(|prefix| {
                            pool.iter().map(move |x| {
                                let mut t = prefix.clone();
                                t.push(x.clone());
                                t
                            })
                        })
                        .collect();
                }
                gen_of(out.into_iter().map(Value::tuple).collect(), GenEnd::Done)
            }
            "itertools.permutations"
            | "itertools.combinations"
            | "itertools.combinations_with_replacement" => {
                let (it, r) = match (args.as_slice(), kw("r")) {
                    ([it], Some(r)) => (it, Some(r)),
                    ([it, r], None) => (it, Some(r.clone())),
                    ([it], None) => (it, None),
                    _ => return Err(type_error(format!("{name}() takes 1 or 2 arguments"))),
                };
                let Some(pool) = self.all_items(it)? else {
                    return Ok(None);
                };
                let n = pool.len();
                let r = match r {
                    None | Some(Value::None) if name == "itertools.permutations" => n as i64,
                    None | Some(Value::None) => {
                        return Err(type_error(format!(
                            "{}() missing required argument 'r' (pos 2)",
                            &name[10..]
                        )));
                    }
                    Some(v) => int_arg(&v, "r")?,
                };
                if r < 0 {
                    return Err(value_error("r must be non-negative"));
                }
                let r = r as usize;
                // Each result is a tuple of `r` items (and the search below
                // recurses once per item).
                if r > MAX_COMBINATIONS
                    && n > 0
                    && name == "itertools.combinations_with_replacement"
                {
                    return Ok(self.unknown(format!(
                        "containers with more than {} items are outside the subset",
                        value::MAX_ITEMS
                    )));
                }
                let mut out: Vec<Vec<usize>> = Vec::new();
                let mut idx: Vec<usize> = Vec::new();
                // Index tuples in Python's (lexicographic) order.
                fn walk(
                    name: &str,
                    n: usize,
                    r: usize,
                    idx: &mut Vec<usize>,
                    out: &mut Vec<Vec<usize>>,
                ) -> bool {
                    if out.len() > MAX_COMBINATIONS {
                        return false;
                    }
                    if idx.len() == r {
                        out.push(idx.clone());
                        return true;
                    }
                    let from = match (name, idx.last()) {
                        ("itertools.combinations", Some(&l)) => l + 1,
                        ("itertools.combinations_with_replacement", Some(&l)) => l,
                        _ => 0,
                    };
                    // No start that leaves too few items for the rest: with
                    // `r` near `n` nearly all of them do.
                    let to = match name {
                        "itertools.combinations" => (n + idx.len() + 1).saturating_sub(r),
                        _ => n,
                    };
                    for i in from..to {
                        if name == "itertools.permutations" && idx.contains(&i) {
                            continue;
                        }
                        idx.push(i);
                        let ok = walk(name, n, r, idx, out);
                        idx.pop();
                        if !ok {
                            return false;
                        }
                    }
                    true
                }
                if (r > n && name != "itertools.combinations_with_replacement") || (n == 0 && r > 0)
                {
                    return gen_of(Vec::new(), GenEnd::Done);
                }
                if !walk(name, n, r, &mut idx, &mut out) {
                    let (kind, first) = match name {
                        "itertools.permutations" => (ComboKind::Permutations, (0..r).collect()),
                        "itertools.combinations" => (ComboKind::Combinations, (0..r).collect()),
                        _ => (ComboKind::WithReplacement, vec![0; r]),
                    };
                    return Ok(Some(Value::lazy_generator(
                        &name[10..],
                        Lazy::Combo {
                            kind,
                            pools: vec![pool.into()],
                            idx: Some(first),
                        },
                    )));
                }
                let items = out
                    .into_iter()
                    .map(|ix| Value::tuple(ix.into_iter().map(|i| pool[i].clone()).collect()))
                    .collect();
                gen_of(items, GenEnd::Done)
            }
            "itertools.accumulate" => {
                let (it, func) = match (args.as_slice(), kw("func")) {
                    ([it], f) => (it, f),
                    ([it, f], None) => (it, Some(f.clone())),
                    _ => return Err(type_error("accumulate() takes at most 2 arguments")),
                };
                let func = func.filter(|f| !matches!(f, Value::None));
                let Some((items, end)) = self.items_and_end(it)? else {
                    return Ok(None);
                };
                let mut out = Vec::new();
                let mut acc = kw("initial").filter(|v| !matches!(v, Value::None));
                if let Some(a) = &acc {
                    out.push(a.clone());
                }
                for x in items {
                    self.step()?;
                    let next = match acc.take() {
                        None => x,
                        Some(a) => {
                            let r = match &func {
                                Some(f) => self.call1(f, vec![a, x], depth)?,
                                None => self.binop(ast::Operator::Add, Some(a), Some(x))?,
                            };
                            let Some(r) = r else { return Ok(None) };
                            r
                        }
                    };
                    out.push(next.clone());
                    acc = Some(next);
                }
                gen_of(out, end)
            }
            "itertools.groupby" => {
                let (it, key) = match (args.as_slice(), kw("key")) {
                    ([it], k) => (it, k),
                    ([it, k], None) => (it, Some(k.clone())),
                    _ => return Err(type_error("groupby() takes at most 2 arguments")),
                };
                let key = key.filter(|k| !matches!(k, Value::None));
                let Some((items, end)) = self.items_and_end(it)? else {
                    return Ok(None);
                };
                let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
                for x in items {
                    self.step()?;
                    let k = match &key {
                        Some(f) => match self.call1(f, vec![x.clone()], depth)? {
                            Some(k) => k,
                            None => return Ok(None),
                        },
                        None => x.clone(),
                    };
                    let same = match groups.last() {
                        Some((last, _)) => {
                            match self.flow(value::compare(value::CmpOp::Eq, last, &k))? {
                                Some(v) => v.truthy(),
                                None => return Ok(None),
                            }
                        }
                        None => false,
                    };
                    if same {
                        groups.last_mut().expect("a group").1.push(x);
                    } else {
                        groups.push((k, vec![x]));
                    }
                }
                let n = groups.len();
                let Some(Value::Gen(outer)) = gen_of(Vec::new(), end)? else {
                    unreachable!()
                };
                let items = groups
                    .into_iter()
                    .enumerate()
                    .map(|(i, (k, g))| {
                        let group = Value::generator("_grouper", g, GenEnd::Done);
                        if let Value::Gen(s) = &group {
                            s.borrow_mut().owner =
                                Some(value::GroupOwner(std::rc::Rc::downgrade(&outer), i));
                        }
                        Value::tuple(vec![k, group])
                    })
                    .collect::<Vec<_>>();
                debug_assert_eq!(items.len(), n);
                outer.borrow_mut().items = items;
                Ok(Some(Value::Gen(outer)))
            }
            "itertools.zip_longest" => {
                let fill = kw("fillvalue").unwrap_or(Value::None);
                let mut cols = Vec::new();
                for a in &args {
                    let Some(items) = self.all_items(a)? else {
                        return Ok(None);
                    };
                    cols.push(items);
                }
                let n = cols.iter().map(Vec::len).max().unwrap_or(0);
                let out = (0..n)
                    .map(|i| {
                        Value::tuple(
                            cols.iter()
                                .map(|c| c.get(i).cloned().unwrap_or_else(|| fill.clone()))
                                .collect(),
                        )
                    })
                    .collect();
                gen_of(out, GenEnd::Done)
            }
            "itertools.repeat" => {
                let times = match (args.as_slice(), kw("times")) {
                    ([_, t], None) => int_arg(t, "times")?.max(0) as usize,
                    ([_], Some(t)) => int_arg(&t, "times")?.max(0) as usize,
                    ([x], None) => {
                        return Ok(Some(Value::lazy_generator(
                            "repeat",
                            Lazy::Repeat(x.clone()),
                        )));
                    }
                    _ => return Err(type_error("repeat() takes 1 or 2 arguments")),
                };
                if times > value::MAX_ITEMS {
                    return Ok(self.unknown("too many items for the simulation subset"));
                }
                gen_of(vec![args[0].clone(); times], GenEnd::Done)
            }
            "itertools.count" => {
                let mut start = args.first().cloned().or_else(|| kw("start"));
                let mut step = args.get(1).cloned().or_else(|| kw("step"));
                if args.len() > 2 {
                    return Err(type_error(format!(
                        "count expected at most 2 arguments, got {}",
                        args.len()
                    )));
                }
                let start = start.take().unwrap_or(Value::Int(0));
                let step = step.take().unwrap_or(Value::Int(1));
                let numeric =
                    |v: &Value| matches!(v, Value::Int(_) | Value::Float(_) | Value::BigInt(_));
                if !numeric(&start) || !numeric(&step) {
                    return match (&start, &step) {
                        (
                            Value::Str(_)
                            | Value::None
                            | Value::List(_)
                            | Value::Tuple(_)
                            | Value::Dict(_),
                            _,
                        )
                        | (
                            _,
                            Value::Str(_)
                            | Value::None
                            | Value::List(_)
                            | Value::Tuple(_)
                            | Value::Dict(_),
                        ) => Err(type_error("a number is required")),
                        _ => Ok(self
                            .unknown("count() of these values is outside the simulation subset")),
                    };
                }
                Ok(Some(Value::lazy_generator(
                    "count",
                    Lazy::Count { next: start, step },
                )))
            }
            "itertools.cycle" => {
                let [it] = args.as_slice() else {
                    return Err(type_error(format!(
                        "cycle expected 1 argument, got {}",
                        args.len()
                    )));
                };
                let Some(saved) = self.all_items(it)? else {
                    return Ok(None);
                };
                if saved.is_empty() {
                    return gen_of(Vec::new(), GenEnd::Done);
                }
                if saved.len() > value::MAX_ITEMS {
                    return Ok(self.unknown("too many items for the simulation subset"));
                }
                Ok(Some(Value::lazy_generator(
                    "cycle",
                    Lazy::Cycle { saved, idx: 0 },
                )))
            }
            "itertools.pairwise" => {
                let [it] = args.as_slice() else {
                    return Err(type_error("pairwise() takes exactly one argument"));
                };
                let Some((items, end)) = self.items_and_end(it)? else {
                    return Ok(None);
                };
                let out = items.windows(2).map(|w| Value::tuple(w.to_vec())).collect();
                gen_of(out, end)
            }
            "itertools.starmap" => {
                let [f, it] = args.as_slice() else {
                    return Err(type_error("starmap() takes exactly 2 arguments"));
                };
                let Some((items, end)) = self.items_and_end(it)? else {
                    return Ok(None);
                };
                let mut out = Vec::new();
                for x in items {
                    let Some(a) = self.all_items(&x)? else {
                        return Ok(None);
                    };
                    let Some(v) = self.call1(f, a, depth)? else {
                        return Ok(None);
                    };
                    out.push(v);
                }
                gen_of(out, end)
            }
            "itertools.takewhile" | "itertools.dropwhile" | "itertools.filterfalse" => {
                let [f, it] = args.as_slice() else {
                    return Err(type_error(format!(
                        "{}() takes exactly 2 arguments",
                        &name[10..]
                    )));
                };
                // takewhile reads a generator only up to the first item
                // that fails (that item is consumed).
                if name == "itertools.takewhile"
                    && let Value::Gen(g) = it
                {
                    let mut out = Vec::new();
                    let end = loop {
                        self.step()?;
                        let pulled = g.borrow_mut().pull();
                        let x = match pulled {
                            Ok(Some(x)) => x,
                            Ok(None) => break GenEnd::Done,
                            Err(flow) => break flow_end(flow),
                        };
                        let t = self.call1(f, vec![x.clone()], depth)?;
                        let Some(t) = self.truth_value(t)? else {
                            return Ok(None);
                        };
                        if !t.truthy() {
                            break GenEnd::Done;
                        }
                        out.push(x);
                        if out.len() > value::MAX_ITEMS {
                            return Ok(self.unknown("too many items for the simulation subset"));
                        }
                    };
                    return gen_of(out, end);
                }
                let Some((items, end)) = self.items_and_end(it)? else {
                    return Ok(None);
                };
                let mut out = Vec::new();
                let mut dropping = true;
                for x in items {
                    self.step()?;
                    let t = if name == "itertools.filterfalse" && matches!(f, Value::None) {
                        Some(x.clone())
                    } else {
                        self.call1(f, vec![x.clone()], depth)?
                    };
                    let Some(t) = self.truth_value(t)? else {
                        return Ok(None);
                    };
                    let t = t.truthy();
                    match name {
                        "itertools.takewhile" => {
                            if !t {
                                return gen_of(out, GenEnd::Done);
                            }
                            out.push(x);
                        }
                        "itertools.dropwhile" => {
                            if dropping && t {
                                continue;
                            }
                            dropping = false;
                            out.push(x);
                        }
                        _ => {
                            if !t {
                                out.push(x);
                            }
                        }
                    }
                }
                gen_of(out, end)
            }
            "itertools.compress" => {
                let [data, sel] = args.as_slice() else {
                    return Err(type_error("compress() takes exactly 2 arguments"));
                };
                // Generators are read in step: a datum, then its selector.
                if matches!(data, Value::Gen(_)) || matches!(sel, Value::Gen(_)) {
                    let mut srcs = Vec::new();
                    for v in [data, sel] {
                        srcs.push(match v {
                            Value::Gen(g) => (Some(g.clone()), Vec::new()),
                            other => match self.all_items(other)? {
                                Some(items) => (None, items),
                                None => return Ok(None),
                            },
                        });
                    }
                    let mut i = 0;
                    let mut out = Vec::new();
                    let end = 'read: loop {
                        self.step()?;
                        let mut pair = Vec::new();
                        for (g, items) in &srcs {
                            let next = match g {
                                Some(g) => {
                                    let pulled = g.borrow_mut().pull();
                                    match pulled {
                                        Ok(v) => v,
                                        Err(flow) => break 'read flow_end(flow),
                                    }
                                }
                                None => items.get(i).cloned(),
                            };
                            match next {
                                Some(v) => pair.push(v),
                                None => break 'read GenEnd::Done,
                            }
                        }
                        i += 1;
                        let Some(t) = self.truth_value(Some(pair[1].clone()))? else {
                            return Ok(None);
                        };
                        if t.truthy() {
                            out.push(pair[0].clone());
                        }
                        if out.len() > value::MAX_ITEMS {
                            return Ok(self.unknown("too many items for the simulation subset"));
                        }
                    };
                    return gen_of(out, end);
                }
                let Some(data) = self.all_items(data)? else {
                    return Ok(None);
                };
                let Some(sel) = self.all_items(sel)? else {
                    return Ok(None);
                };
                let mut out = Vec::new();
                for (d, s) in data.into_iter().zip(sel) {
                    let Some(t) = self.truth_value(Some(s))? else {
                        return Ok(None);
                    };
                    if t.truthy() {
                        out.push(d);
                    }
                }
                gen_of(out, GenEnd::Done)
            }
            "copy.copy" | "copy.deepcopy" => {
                let deep = name == "copy.deepcopy";
                let by_name = kwargs.iter().find(|(k, _)| k == "memo").map(|(_, v)| v);
                match (args.as_slice(), by_name) {
                    ([v], None) | ([v], Some(Value::None)) => self.copy_value(v, deep, None),
                    ([v, Value::None], None) if deep => self.copy_value(v, deep, None),
                    ([v, Value::Dict(memo)], None) | ([v], Some(Value::Dict(memo))) if deep => {
                        self.copy_value(v, deep, Some(memo))
                    }
                    ([_, _], None) | ([_], Some(_)) if deep => {
                        Ok(self.unknown("copy.deepcopy() with this memo is outside the subset"))
                    }
                    _ => Err(type_error(format!("{}() takes 1 argument", &name[5..]))),
                }
            }
            "json.dumps" => {
                let [v] = args.as_slice() else {
                    return Ok(self.unknown(
                        "json.dumps() with positional options is outside the simulation subset",
                    ));
                };
                if let Some(cls) = kw("cls").filter(|c| !matches!(c, Value::None)) {
                    return self.json_encoder(v, cls, kwargs, depth);
                }
                if kw("skipkeys").is_some_and(|v| v.truthy()) {
                    return Ok(
                        self.unknown("json.dumps() with skipkeys is outside the simulation subset")
                    );
                }
                let indent = match kw("indent") {
                    None | Some(Value::None) => None,
                    Some(Value::Int(n)) if n > value::MAX_STR_LEN as i64 => {
                        return self.flow(value::str_too_long());
                    }
                    Some(Value::Int(n)) => Some(" ".repeat(n.max(0) as usize)),
                    Some(Value::Str(s)) => Some(s.to_string()),
                    Some(_) => {
                        return Ok(self.unknown(
                            "json.dumps() with this indent is outside the simulation subset",
                        ));
                    }
                };
                let (item_sep, key_sep) =
                    match kw("separators") {
                        None | Some(Value::None) => (
                            if indent.is_some() { "," } else { ", " }.to_owned(),
                            ": ".to_owned(),
                        ),
                        Some(Value::Tuple(t)) if t.len() == 2 => match (&t[0], &t[1]) {
                            (Value::Str(a), Value::Str(b)) => (a.to_string(), b.to_string()),
                            _ => return Ok(self.unknown("json.dumps() separators must be strs")),
                        },
                        Some(_) => return Ok(self.unknown(
                            "json.dumps() with these separators is outside the simulation subset",
                        )),
                    };
                let opts = JsonOpts {
                    indent,
                    item_sep,
                    key_sep,
                    sort_keys: kw("sort_keys").is_some_and(|v| v.truthy()),
                    ensure_ascii: kw("ensure_ascii").is_none_or(|v| v.truthy()),
                    allow_nan: kw("allow_nan").is_none_or(|v| v.truthy()),
                };
                let mut out = String::new();
                let Some(v) = &self.json_plain(v, 0)? else {
                    return Ok(None);
                };
                let mut done = self.json_object(json_encode(v, &opts, 0, &mut out));
                // `default=f` is called only for what the encoder cannot
                // write, so it matters only when encoding without it fails.
                let failed = match &done {
                    Err(JsonErr::Raise(exc, msg)) => {
                        exc == "TypeError" && msg.ends_with("is not JSON serializable")
                    }
                    Err(_) => true,
                    Ok(()) => false,
                };
                if let Some(f) = kw("default").filter(|f| failed && !matches!(f, Value::None)) {
                    // With sorted keys CPython calls `f` in key order; a
                    // function of the analyzed code may notice the order.
                    let builtin = match &f {
                        Value::Func(func) => func.symbol.starts_with("<builtin>."),
                        Value::Class(c) => !c.contains('.'),
                        _ => false,
                    };
                    let sorted = opts.sort_keys && !builtin;
                    let Some(w) = self.json_default(v, &f, sorted, depth, 0)? else {
                        return Ok(None);
                    };
                    out.clear();
                    done = self.json_object(json_encode(&w, &opts, 0, &mut out));
                }
                // An object of a class with a base from outside is written
                // the way that base says.
                let by_outside = match &done {
                    Err(JsonErr::Unknown(_)) => value::holds(v, &|v| self.is_outside(v)),
                    Err(JsonErr::Object(Value::Object(o))) => self.outside_base(&o.class).is_some(),
                    _ => false,
                };
                match done {
                    Ok(()) => Ok(Some(Value::str(&out))),
                    Err(JsonErr::Raise(exc, msg)) => Err(Abort::Raise { exc, msg }),
                    // Text of a value that holds one from outside: not
                    // known, but the same for the same value.
                    Err(JsonErr::Unknown(_) | JsonErr::Object(_)) if by_outside => {
                        let mut pieces = vec![v.clone()];
                        pieces.extend(
                            kwargs
                                .iter()
                                .map(|(k, v)| Value::tuple(vec![Value::str(k), v.clone()])),
                        );
                        self.external_called();
                        Ok(self.external_text("json.dumps", pieces))
                    }
                    Err(JsonErr::Unknown(r)) => Ok(self.unknown(r)),
                    Err(JsonErr::Object(v)) => Ok(self.unknown(format!(
                        "json.dumps() of {} objects is outside the simulation subset",
                        v.type_name()
                    ))),
                }
            }
            // Of a text that is no plain data the error's text is not known.
            "ast.literal_eval" => {
                let made = match args.as_slice() {
                    [Value::Str(text)] => super::literal_text(text),
                    _ => None,
                };
                match made {
                    Some(v) => Ok(Some(v)),
                    None => {
                        let args: Vec<Val> = args.into_iter().map(Some).collect();
                        let named: Vec<(String, Val)> =
                            kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
                        Ok(self.external_call("ast.literal_eval", &args, &named))
                    }
                }
            }
            "json.loads" => {
                let text = match args.as_slice() {
                    [Value::Str(s)] => s.to_string(),
                    // `json.loads(resp.content)`: UTF-8 bytes without a BOM
                    // or NULs (which select UTF-16 or UTF-32) parse as text.
                    [Value::Bytes(b)]
                        if !b.starts_with(&[0xEF, 0xBB, 0xBF])
                            && !b.starts_with(&[0xFF, 0xFE])
                            && !b.starts_with(&[0xFE, 0xFF])
                            && !b.iter().take(4).any(|&c| c == 0)
                            && std::str::from_utf8(b).is_ok() =>
                    {
                        String::from_utf8_lossy(b).into_owned()
                    }
                    // `json.loads(resp.text)` on a value from outside the
                    // analyzed code: what it holds comes from outside too.
                    [v @ Value::Object(o)] if value::is_placeholder(&o.class) => {
                        let named: Vec<(String, Val)> =
                            (kwargs.iter().map(|(k, v)| (k.clone(), Some(v.clone())))).collect();
                        return Ok(self.external_call("json.loads", &[Some(v.clone())], &named));
                    }
                    [
                        v @ (Value::None
                        | Value::Bool(_)
                        | Value::Int(_)
                        | Value::Float(_)
                        | Value::List(_)
                        | Value::Tuple(_)
                        | Value::Dict(_)
                        | Value::Set(..)),
                    ] => {
                        return Err(type_error(format!(
                            "the JSON object must be str, bytes or bytearray, not {}",
                            v.type_name()
                        )));
                    }
                    _ => {
                        return Ok(self.unknown(
                            "json.loads() of a non-str is outside the simulation subset",
                        ));
                    }
                };
                let hooks = JSON_HOOKS.map(|k| kw(k).filter(|v| *v != Value::None));
                let mut stopped = None;
                let mut run = |hook: &Value, v: Value| match self.call_value(
                    hook,
                    vec![Some(v)],
                    Vec::new(),
                    depth + 1,
                ) {
                    Ok(Some(v)) => Some(v),
                    r => {
                        stopped = Some(r);
                        None
                    }
                };
                let read = JsonParser {
                    s: &text,
                    pos: 0,
                    hooks: &hooks,
                    run: &mut run,
                }
                .document();
                match read {
                    Ok(v) => Ok(Some(v)),
                    Err(_) if let Some(r) = stopped => r,
                    Err(msg) if msg.starts_with("a lone surrogate") => Ok(self.unknown(msg)),
                    Err(msg) => Err(Abort::Raise {
                        exc: "json.decoder.JSONDecodeError".into(),
                        msg,
                    }),
                }
            }
            "dataclasses.is_dataclass" => {
                let [v] = args.as_slice() else {
                    return Err(type_error("is_dataclass() takes 1 argument"));
                };
                let class = match v {
                    Value::Object(o) => Some(o.class.as_str()),
                    Value::Class(c) => Some(&**c),
                    _ => None,
                };
                Ok(Some(Value::Bool(class.is_some_and(|c| {
                    self.snap.enums().record_def(c).is_some_and(|d| {
                        d.kind == super::super::enums::RecordKind::Dataclass && !d.attrs
                    })
                }))))
            }
            "dataclasses.fields" => {
                let [v] = args.as_slice() else {
                    return Err(type_error("fields() takes 1 argument"));
                };
                let class = match v {
                    Value::Object(o) if !value::is_placeholder(&o.class) => o.class.as_str(),
                    Value::Class(c) => c,
                    _ => {
                        return Ok(self.unknown(
                            "dataclasses.fields() with these arguments is outside the simulation subset",
                        ));
                    }
                };
                match self.fields_of(class) {
                    Some(fields) => Ok(Some(Value::tuple(fields))),
                    None => {
                        let v = Some(v.clone());
                        Ok(self.external_call("dataclasses.fields", &[v], &[]))
                    }
                }
            }
            name if name.starts_with("attr") => self.attrs_function(name, args, kwargs, depth),
            "dataclasses.asdict" | "dataclasses.astuple" => {
                let [v] = args.as_slice() else {
                    return Err(type_error(format!("{}() takes 1 argument", &name[12..])));
                };
                if self.dataclass_fields(v).is_none() {
                    return Err(type_error(format!(
                        "{}() should be called on dataclass instances",
                        &name[12..]
                    )));
                }
                let into = match name {
                    "dataclasses.asdict" => Plain::Dict,
                    _ => Plain::Tuple,
                };
                self.as_plain(v, into, 0)
            }
            "dataclasses.replace" => {
                let [obj] = args.as_slice() else {
                    return Err(type_error("replace() takes 1 positional argument"));
                };
                let Value::Object(o) = obj else {
                    return Err(type_error(
                        "replace() should be called on dataclass instances",
                    ));
                };
                // A record from outside: another one, with these fields as
                // given.
                if value::is_placeholder(&o.class) {
                    let given: Vec<(String, Val)> = (kwargs.iter())
                        .map(|(k, v)| (k.clone(), Some(v.clone())))
                        .collect();
                    let made = self.external_call(name, &[Some(obj.clone())], &given);
                    if let Some(Value::Object(m)) = &made {
                        for (k, v) in kwargs {
                            m.attrs.quiet_mut().push((k, v));
                        }
                    }
                    return Ok(made);
                }
                let Some(def) = self.snap.enums().record_def(&o.class).cloned() else {
                    return Ok(self.unknown(format!("class {} is not defined", o.class)));
                };
                if def.kind == super::super::enums::RecordKind::Plain {
                    return Err(type_error(
                        "replace() should be called on dataclass instances",
                    ));
                }
                if def
                    .taken()
                    .iter()
                    .any(|f| matches!(f.default, super::super::enums::FieldDefault::Opaque))
                {
                    return Ok(self.unknown("replace() on a dataclass with field() options is outside the simulation subset"));
                }
                let mut new_kwargs: Vec<(String, Val)> = Vec::new();
                for field in def.taken() {
                    if field.no_init && !def.attrs {
                        if kwargs.iter().any(|(k, _)| *k == field.name) {
                            return Err(type_error(format!(
                                "field {} is declared with init=False, it cannot be specified with replace()",
                                field.name
                            )));
                        }
                        continue;
                    }
                    let v = match kwargs.iter().find(|(k, _)| *k == field.name) {
                        Some((_, v)) => v.clone(),
                        None => {
                            let required = super::super::enums::FieldDefault::Required;
                            if field.init_only && field.default == required {
                                return Err(type_error(format!(
                                    "InitVar '{}' must be specified with replace()",
                                    field.name
                                )));
                            }
                            let held = o
                                .attrs
                                .borrow()
                                .iter()
                                .find(|(k, _)| *k == field.name)
                                .map(|(_, v)| v.clone());
                            match held {
                                Some(v) => v,
                                // The default, an attribute of the class.
                                None if field.init_only
                                    && let Some(Some(v)) =
                                        self.get_attribute(&args[0], &field.name, depth)? =>
                                {
                                    v
                                }
                                None => {
                                    return Ok(
                                        self.unknown(format!("field {} is not set", field.name))
                                    );
                                }
                            }
                        }
                    };
                    new_kwargs.push((field.name.clone(), Some(v)));
                }
                if let Some((k, _)) = kwargs
                    .iter()
                    .find(|(k, _)| !def.taken().iter().any(|f| f.name == *k))
                {
                    return Err(type_error(format!(
                        "{}.__init__() got an unexpected keyword argument '{k}'",
                        o.class.rsplit('.').next().unwrap_or(&o.class)
                    )));
                }
                if def.kind == super::super::enums::RecordKind::NamedTuple {
                    return Ok(self.unknown(
                        "dataclasses.replace() of a NamedTuple is outside the simulation subset",
                    ));
                }
                self.construct(&o.class, Vec::new(), new_kwargs, depth)
            }
            _ => Ok(self.unknown(format!("{name}() is outside the simulation subset"))),
        }
    }

    /// The `Field` objects of a dataclass of the analyzed code: each knows
    /// its name and what `field()` says of it; the rest is a value from
    /// outside named by how the class body writes the field.
    fn fields_of(&mut self, class: &str) -> Option<Vec<Value>> {
        let snap = self.snap;
        let def = snap.enums().record_def(class)?;
        if def.kind != super::super::enums::RecordKind::Dataclass
            || def.attrs
            || def.opaque.is_some()
        {
            return None;
        }
        let line = snap.enums().line_of(class)?;
        let mut out = Vec::with_capacity(def.fields.len());
        for field in &def.fields {
            let written = line.iter().find_map(|c| {
                let (_, body) = self.class_body(c)?;
                let module = snap.parsed_module(snap.module_of(c)?)?;
                body.into_iter().find_map(|s| match s {
                    Stmt::AnnAssign(a)
                        if a.target
                            .as_name_expr()
                            .is_some_and(|n| *n.id == *field.name) =>
                    {
                        module.text.get(a.range().to_std_range())
                    }
                    _ => None,
                })
            })?;
            let made = self.external(&format!("dataclasses.fields({class})[{written}]"))?;
            if let Value::Object(o) = &made {
                o.set("name", Value::str(&field.name));
                o.set("init", Value::Bool(!field.no_init));
                o.set("repr", Value::Bool(!field.no_repr));
                o.set("compare", Value::Bool(!field.no_compare));
                o.set("kw_only", Value::Bool(field.kw_only));
            }
            out.push(made);
        }
        Some(out)
    }

    /// The fields of `v` when it is an object the function turns into a
    /// plain one.
    fn fields_made_plain(&self, v: &Value, into: Plain) -> Option<Vec<String>> {
        if !into.of_attrs() {
            return self.dataclass_fields(v);
        }
        let Value::Object(o) = v else { return None };
        let def = self.snap.enums().record_def(&o.class)?;
        def.attrs
            .then(|| def.fields.iter().map(|f| f.name.clone()).collect())
    }

    /// Field names of a dataclass instance.
    fn dataclass_fields(&self, v: &Value) -> Option<Vec<String>> {
        let Value::Object(o) = v else { return None };
        if o.kind != ObjectKind::Dataclass {
            return None;
        }
        let def = self.snap.enums().record_def(&o.class)?;
        if def.attrs {
            return None;
        }
        Some(def.fields.iter().map(|f| f.name.clone()).collect())
    }

    /// `json.dumps(v, cls=C, ...)`: what `C(...).encode(v)` gives.
    fn json_encoder(
        &mut self,
        v: &Value,
        cls: Value,
        mut kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        if !matches!(&cls, Value::Class(c) if self.snap.enums().record_def(c).is_some()) {
            // An encoder from outside the analyzed code decides the text.
            let mut pieces = vec![v.clone()];
            let named = |(k, v): (String, Value)| Value::tuple(vec![Value::str(&k), v]);
            pieces.extend(kwargs.into_iter().map(named));
            self.external_called();
            return Ok(self.external_text("json.dumps", pieces));
        }
        kwargs.retain(|(k, _)| k != "cls");
        for (name, usual) in [
            ("skipkeys", Value::Bool(false)),
            ("ensure_ascii", Value::Bool(true)),
            ("check_circular", Value::Bool(true)),
            ("allow_nan", Value::Bool(true)),
            ("indent", Value::None),
            ("separators", Value::None),
            ("default", Value::None),
            ("sort_keys", Value::Bool(false)),
        ] {
            if !kwargs.iter().any(|(k, _)| k == name) {
                kwargs.push((name.to_owned(), usual));
            }
        }
        let given = kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
        let Some(encoder) = self.call_value(&cls, Vec::new(), given, depth)? else {
            return Ok(None);
        };
        match self.get_attribute(&encoder, "encode", depth)? {
            Some(Some(f)) => self.call1(&f, vec![v.clone()], depth),
            Some(None) => Ok(None),
            None => Ok(self.unknown("json.dumps() with this encoder is outside the subset")),
        }
    }

    /// `json.dumps(v, default=f)`: `v` with each value the encoder cannot
    /// write replaced by what `f` gives for it, in the order the encoder
    /// meets them (dict keys are never given to `f`). An `Enum` member, an
    /// object whose class is not known or has a base outside the analyzed
    /// code may be a `str`, `int` or `dict` the encoder writes; they are
    /// left for the encoder, which does not know them.
    /// With `sorted` the values of a dict are met in the order of its keys.
    fn json_default(
        &mut self,
        v: &Value,
        f: &Value,
        sorted: bool,
        depth: usize,
        level: usize,
    ) -> R<Val> {
        if level > 50 {
            return Ok(self.unknown(value::TOO_DEEP));
        }
        if !value::visit(1) {
            return Ok(self.unknown(value::Stop::Items.reason()));
        }
        let Some(v) = &self.json_plain(v, 0)? else {
            return Ok(None);
        };
        let each = |me: &mut Self, items: Vec<Value>| -> R<Option<Vec<Value>>> {
            let mut out = Vec::with_capacity(items.len());
            for x in &items {
                let Some(y) = me.json_default(x, f, sorted, depth, level + 1)? else {
                    return Ok(None);
                };
                out.push(y);
            }
            Ok(Some(out))
        };
        match v {
            Value::None
            | Value::Bool(_)
            | Value::Int(_)
            | Value::BigInt(_)
            | Value::Float(_)
            | Value::Str(_)
            | Value::Enum(_) => Ok(Some(v.clone())),
            Value::Object(o)
                if value::is_placeholder(&o.class)
                    || (o.kind != ObjectKind::NamedTuple
                        && self.outside_base(&o.class).is_some()) =>
            {
                Ok(Some(v.clone()))
            }
            Value::List(l) if l.kind == ListKind::Plain => {
                let Ok(items) = value::iterate(v) else {
                    return Ok(self.unknown("unreadable list"));
                };
                Ok(each(self, items)?.map(Value::list))
            }
            Value::Tuple(t) => Ok(each(self, t.to_vec())?.map(Value::tuple)),
            Value::Object(o) if o.kind == ObjectKind::NamedTuple => {
                let Ok(items) = value::iterate(v) else {
                    return Ok(self.unknown("unreadable tuple"));
                };
                Ok(each(self, items)?.map(Value::tuple))
            }
            Value::Dict(d) => {
                let mut entries: Vec<(Value, Value)> = d.borrow().clone();
                if sorted && entries.len() > 1 {
                    if !entries.iter().all(|(k, _)| matches!(k, Value::Str(_))) {
                        return Ok(self.unknown(
                            "json.dumps() with sort_keys, a default function and such keys is outside the simulation subset",
                        ));
                    }
                    let text = |v: &Value| match v {
                        Value::Str(s) => s.to_string(),
                        _ => String::new(),
                    };
                    entries.sort_by_cached_key(|(k, _)| text(k));
                }
                let (keys, vals): (Vec<Value>, Vec<Value>) = entries.into_iter().unzip();
                Ok(each(self, vals)?.map(|vals| {
                    Value::dict_of(d.kind.clone(), keys.into_iter().zip(vals).collect())
                }))
            }
            _ => {
                // `default=str`: the text `str()` gives, with the object's
                // own `__str__`.
                let text = match f {
                    Value::Class(c) if &**c == "str" => Some(false),
                    Value::Func(func) if func.symbol == "<builtin>.repr" => Some(true),
                    _ => None,
                };
                let r = match text {
                    Some(repr) => self.str_of(v, repr)?.map(|s| Value::str(&s)),
                    None => self.call1(f, vec![v.clone()], depth)?,
                };
                let Some(r) = r else {
                    return Ok(None);
                };
                self.json_default(&r, f, sorted, depth, level + 1)
            }
        }
    }

    /// `asdict`/`astuple`: dataclasses become dicts (tuples), recursively
    /// through lists, tuples and dicts; other values are deep-copied. The
    /// functions of `attrs` do that for its classes, and keep the others.
    pub(super) fn as_plain(&mut self, v: &Value, into: Plain, level: usize) -> R<Val> {
        if level > 50 {
            return Ok(self.unknown(value::TOO_DEEP));
        }
        if !value::visit(1) {
            return Ok(self.unknown(value::Stop::Items.reason()));
        }
        if let Some(fields) = self.fields_made_plain(v, into) {
            let Value::Object(o) = v else { unreachable!() };
            let mut items = Vec::new();
            for f in fields {
                let mut held = o.get(&f);
                if self.left_to_class(o, &f) {
                    held = self.field_default_of(&o.class, &f, 0)?.flatten().flatten();
                }
                let Some(x) = held else {
                    return match o.unknown_reason(&f) {
                        Some(why) => Ok(self.unknown(why)),
                        None => Err(Abort::Raise {
                            exc: "AttributeError".into(),
                            msg: self.no_attribute(o, &f),
                        }),
                    };
                };
                let Some(x) = self.as_plain(&x, into, level + 1)? else {
                    return Ok(None);
                };
                items.push((Value::str(&f), x));
            }
            return Ok(Some(
                if !matches!(into, Plain::Tuple | Plain::AttrsTuple { .. }) {
                    Value::dict(items)
                } else {
                    Value::tuple(items.into_iter().map(|(_, x)| x).collect())
                },
            ));
        }
        match v {
            Value::List(l) if l.kind == ListKind::Plain => {
                let items = l.borrow().clone();
                let mut out = Vec::new();
                for x in &items {
                    let Some(x) = self.plain_item(x, into, level + 1)? else {
                        return Ok(None);
                    };
                    out.push(x);
                }
                Ok(Some(Value::list(out)))
            }
            Value::Tuple(items) => {
                let mut out = Vec::new();
                for x in items.iter() {
                    let Some(x) = self.plain_item(x, into, level + 1)? else {
                        return Ok(None);
                    };
                    out.push(x);
                }
                Ok(Some(match into {
                    Plain::AttrsDict { keeps: false } | Plain::AttrsTuple { keeps: false } => {
                        Value::list(out)
                    }
                    _ => Value::tuple(out),
                }))
            }
            Value::Object(o) if o.kind == ObjectKind::NamedTuple => {
                Ok(self.unknown("asdict() of a NamedTuple field is outside the simulation subset"))
            }
            Value::Dict(d) => {
                let pairs = d.borrow().clone();
                let mut out = Vec::new();
                for (k, x) in &pairs {
                    let key = match into {
                        // A key stays what can be one.
                        Plain::AttrsDict { .. } => Plain::AttrsDict { keeps: true },
                        _ => into,
                    };
                    let Some(k) = self.plain_item(k, key, level + 1)? else {
                        return Ok(None);
                    };
                    let Some(x) = self.plain_item(x, into, level + 1)? else {
                        return Ok(None);
                    };
                    out.push((k, x));
                }
                Ok(Some(Value::dict(out)))
            }
            Value::Set(..) if into.of_attrs() => {
                Ok(self.unknown("a set in a field that attrs makes plain is outside the subset"))
            }
            other if into.of_attrs() => Ok(Some(other.clone())),
            other => self.copy_value(other, true, None),
        }
    }

    /// [`Self::as_plain`] for an item of a container: `astuple` of `attrs`
    /// looks at the items of a field, not into them.
    fn plain_item(&mut self, v: &Value, into: Plain, level: usize) -> R<Val> {
        if matches!(into, Plain::AttrsTuple { .. }) && self.fields_made_plain(v, into).is_none() {
            return Ok(Some(v.clone()));
        }
        self.as_plain(v, into, level)
    }

    /// A new container or object with the same items or attributes.
    pub(super) fn shallow_copy(&self, v: &Value) -> Value {
        match v {
            Value::List(l) => Value::list_of(l.kind, l.borrow().clone()),
            Value::Dict(d) => Value::dict_of(d.kind.clone(), d.borrow().clone()),
            Value::Set(s, false) => Value::Set(
                std::rc::Rc::new(crate::languages::python::watch::Tracked::new(
                    s.borrow().clone(),
                )),
                false,
            ),
            Value::Object(o) => Value::Object(std::rc::Rc::new(value::Object {
                class: o.class.clone(),
                kind: o.kind,
                frozen: o.frozen,
                hashed: o.hashed,
                eq: o.eq,
                order: o.order,
                fields: o.fields.clone(),
                unshown: o.unshown.clone(),
                uncompared: o.uncompared.clone(),
                attrs: Tracked::new(o.attrs.borrow().clone()),
                unresolved: o.unresolved,
                left: o.left.clone(),
                unknown: std::cell::RefCell::new(o.unknown_list()),
                custom: o.custom,
            })),
            other => other.clone(),
        }
    }
}

struct JsonOpts {
    indent: Option<String>,
    item_sep: String,
    key_sep: String,
    sort_keys: bool,
    ensure_ascii: bool,
    allow_nan: bool,
}

enum JsonErr {
    Raise(String, String),
    /// An object whose class has methods a rule on values does not see.
    Object(Value),
    Unknown(String),
}

fn json_str(s: &str, ascii: bool, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (ascii && (c as u32) == 0x7f) => {
                out.push_str(&format!("\\u{:04x}", c as u32))
            }
            c if ascii && !c.is_ascii() => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_float(f: f64, opts: &JsonOpts) -> Result<String, JsonErr> {
    if f.is_finite() {
        return Ok(Value::Float(f).to_string());
    }
    if !opts.allow_nan {
        return Err(JsonErr::Raise(
            "ValueError".into(),
            format!(
                "Out of range float values are not JSON compliant: {}",
                Value::Float(f)
            ),
        ));
    }
    Ok(if f.is_nan() {
        "NaN"
    } else if f > 0.0 {
        "Infinity"
    } else {
        "-Infinity"
    }
    .into())
}

fn json_encode(v: &Value, opts: &JsonOpts, level: usize, out: &mut String) -> Result<(), JsonErr> {
    json_encode_at(v, opts, level, out, &mut Vec::new())
}

/// `path`: the lists and dicts around `v` (CPython's `markers`).
fn json_encode_at(
    v: &Value,
    opts: &JsonOpts,
    level: usize,
    out: &mut String,
    path: &mut Vec<usize>,
) -> Result<(), JsonErr> {
    let mut enter = |key: usize| {
        if path.contains(&key) {
            return Err(JsonErr::Raise(
                "ValueError".into(),
                "Circular reference detected".into(),
            ));
        }
        path.push(key);
        Ok(())
    };
    if level > 100 {
        return Err(JsonErr::Unknown(value::TOO_DEEP.into()));
    }
    if !value::visit(1) {
        return Err(JsonErr::Unknown(value::Stop::Items.reason()));
    }
    let newline = |out: &mut String, level: usize| {
        if let Some(ind) = &opts.indent {
            out.push('\n');
            for _ in 0..level {
                out.push_str(ind);
            }
        }
    };
    match v {
        Value::None => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(_) | Value::BigInt(_) => out.push_str(&v.to_string()),
        Value::Float(f) => out.push_str(&json_float(*f, opts)?),
        Value::Str(s) => json_str(s, opts.ensure_ascii, out),
        Value::List(l) if l.kind != ListKind::Plain => {
            return Err(JsonErr::Raise(
                "TypeError".into(),
                format!("Object of type {} is not JSON serializable", v.type_name()),
            ));
        }
        Value::List(_) | Value::Tuple(_) => {
            let items =
                value::iterate(v).map_err(|_| JsonErr::Unknown("unreadable list".into()))?;
            if items.is_empty() {
                out.push_str("[]");
                return Ok(());
            }
            match v {
                Value::List(l) => enter(value::address(l))?,
                Value::Tuple(t) => enter(value::address(t))?,
                _ => {}
            }
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(&opts.item_sep);
                }
                newline(out, level + 1);
                json_encode_at(x, opts, level + 1, out, path)?;
            }
            path.pop();
            newline(out, level);
            out.push(']');
        }
        Value::Dict(d) => {
            let mut entries: Vec<(Value, Value)> = d.borrow().clone();
            if opts.sort_keys && entries.len() > 1 {
                // CPython sorts the original keys (`sorted(d.items())`)
                // before converting them. Strs and numbers sort; other
                // mixes raise a TypeError whose wording depends on the
                // order the sort compares in, so they stay unknown.
                let numeric = |k: &Value| {
                    matches!(
                        k,
                        Value::Bool(_) | Value::Int(_) | Value::BigInt(_) | Value::Float(_)
                    )
                };
                let all_str = entries.iter().all(|(k, _)| matches!(k, Value::Str(_)));
                if !all_str && !entries.iter().all(|(k, _)| numeric(k)) {
                    return Err(JsonErr::Unknown(
                        "sort_keys with keys of different kinds is outside the simulation subset"
                            .into(),
                    ));
                }
                if entries
                    .iter()
                    .any(|(k, _)| matches!(k, Value::Float(f) if f.is_nan()))
                {
                    return Err(JsonErr::Unknown(
                        "sort_keys with a NaN key is outside the simulation subset".into(),
                    ));
                }
                // Keys are distinct, so a stable insertion sort gives
                // CPython's order.
                for i in 1..entries.len() {
                    let mut j = i;
                    while j > 0 {
                        let lt = match value::compare(
                            value::CmpOp::Lt,
                            &entries[j].0,
                            &entries[j - 1].0,
                        ) {
                            value::Flow::Value(v) => v.truthy(),
                            _ => return Err(JsonErr::Unknown("unorderable dict keys".into())),
                        };
                        if !lt {
                            break;
                        }
                        entries.swap(j, j - 1);
                        j -= 1;
                    }
                }
            }
            let mut pairs: Vec<(String, Value)> = Vec::new();
            for (k, x) in &entries {
                let key = match k {
                    Value::Str(s) => s.to_string(),
                    Value::None => "null".into(),
                    Value::Bool(b) => (if *b { "true" } else { "false" }).into(),
                    Value::Int(_) | Value::BigInt(_) => k.to_string(),
                    Value::Float(f) => json_float(*f, opts)?,
                    other => {
                        return Err(JsonErr::Raise(
                            "TypeError".into(),
                            format!(
                                "keys must be str, int, float, bool or None, not {}",
                                other.type_name()
                            ),
                        ));
                    }
                };
                pairs.push((key, x.clone()));
            }
            if pairs.is_empty() {
                out.push_str("{}");
                return Ok(());
            }
            enter(value::address(d))?;
            out.push('{');
            for (i, (k, x)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push_str(&opts.item_sep);
                }
                newline(out, level + 1);
                json_str(k, opts.ensure_ascii, out);
                out.push_str(&opts.key_sep);
                json_encode_at(x, opts, level + 1, out, path)?;
            }
            path.pop();
            newline(out, level);
            out.push('}');
        }
        Value::Object(o) if o.kind == ObjectKind::NamedTuple => {
            let items =
                value::iterate(v).map_err(|_| JsonErr::Unknown("unreadable tuple".into()))?;
            json_encode_at(&Value::tuple(items), opts, level, out, path)?;
        }
        Value::Enum(m)
            if m.kind != value::EnumKind::Plain
                && let Some(v) = &m.value =>
        {
            json_encode_at(v, opts, level, out, path)?;
        }
        Value::Object(o) if !value::is_placeholder(&o.class) && !o.custom => {
            return Err(JsonErr::Raise(
                "TypeError".into(),
                format!("Object of type {} is not JSON serializable", v.type_name()),
            ));
        }
        Value::Object(o) if !value::is_placeholder(&o.class) => {
            return Err(JsonErr::Object(v.clone()));
        }
        Value::Object(_) | Value::Enum(_) => {
            return Err(JsonErr::Unknown(format!(
                "json.dumps() of {} objects is outside the simulation subset",
                v.type_name()
            )));
        }
        other => {
            return Err(JsonErr::Raise(
                "TypeError".into(),
                format!(
                    "Object of type {} is not JSON serializable",
                    other.type_name()
                ),
            ));
        }
    }
    Ok(())
}

/// A JSON parser with `json.loads` results (errors carry a message like
/// CPython's, without its position details guaranteed).
/// The functions `json.loads` calls for what it reads.
const JSON_HOOKS: [&str; 5] = [
    "object_pairs_hook",
    "object_hook",
    "parse_float",
    "parse_int",
    "parse_constant",
];

struct JsonParser<'a> {
    s: &'a str,
    pos: usize,
    /// In the order of [`JSON_HOOKS`].
    hooks: &'a [Option<Value>; 5],
    /// Calls one of them; `None` when it did not return a value.
    run: &'a mut dyn FnMut(&Value, Value) -> Option<Value>,
}

impl JsonParser<'_> {
    /// `v`, or what the hook `n` gives for `given`.
    fn hooked(&mut self, n: usize, given: Value, v: Value) -> Result<Value, String> {
        match &self.hooks[n] {
            Some(hook) => (self.run)(hook, given).ok_or_else(String::new),
            None => Ok(v),
        }
    }

    fn object(&mut self, pairs: Vec<(Value, Value)>) -> Result<Value, String> {
        if self.hooks[0].is_some() {
            let given = pairs.into_iter().map(|(k, v)| Value::tuple(vec![k, v]));
            return self.hooked(0, Value::list(given.collect()), Value::None);
        }
        let mut items: Vec<(Value, Value)> = Vec::new();
        for (k, v) in pairs {
            match items.iter_mut().find(|(x, _)| x.same(&k)) {
                Some(slot) => slot.1 = v,
                None => items.push((k, v)),
            }
        }
        let read = Value::dict(items);
        self.hooked(1, read.clone(), read)
    }

    fn constant(&mut self, name: &str, v: f64) -> Result<Value, String> {
        self.hooked(4, Value::str(name), Value::Float(v))
    }

    fn err(&self, what: &str) -> String {
        let before = &self.s[..self.pos];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        format!(
            "{what}: line {line} column {col} (char {})",
            before.chars().count()
        )
    }

    fn ws(&mut self) {
        while let Some(c) = self.s[self.pos..].chars().next() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn document(mut self) -> Result<Value, String> {
        self.ws();
        let v = self.value(0)?;
        self.ws();
        if self.pos < self.s.len() {
            return Err(self.err("Extra data"));
        }
        Ok(v)
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.s[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }

    /// After a comma: an error at it when `end` follows.
    fn no_end(&mut self, end: &str, what: &str) -> Result<(), String> {
        let comma = self.pos - 1;
        self.ws();
        if self.s[self.pos..].starts_with(end) {
            self.pos = comma;
            return Err(self.err(&format!("Illegal trailing comma before end of {what}")));
        }
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > 200 {
            return Err(self.err("Nesting too deep"));
        }
        let Some(c) = self.s[self.pos..].chars().next() else {
            return Err(self.err("Expecting value"));
        };
        match c {
            '{' => {
                self.pos += 1;
                let mut pairs: Vec<(Value, Value)> = Vec::new();
                self.ws();
                if self.eat("}") {
                    return self.object(pairs);
                }
                loop {
                    self.ws();
                    if !self.s[self.pos..].starts_with('"') {
                        return Err(self.err("Expecting property name enclosed in double quotes"));
                    }
                    let k = Value::str(&self.string()?);
                    self.ws();
                    if !self.eat(":") {
                        return Err(self.err("Expecting ':' delimiter"));
                    }
                    self.ws();
                    let v = self.value(depth + 1)?;
                    pairs.push((k, v));
                    self.ws();
                    if self.eat("}") {
                        return self.object(pairs);
                    }
                    if !self.eat(",") {
                        return Err(self.err("Expecting ',' delimiter"));
                    }
                    self.no_end("}", "object")?;
                }
            }
            '[' => {
                self.pos += 1;
                let mut items = Vec::new();
                self.ws();
                if self.eat("]") {
                    return Ok(Value::list(items));
                }
                loop {
                    self.ws();
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat("]") {
                        return Ok(Value::list(items));
                    }
                    if !self.eat(",") {
                        return Err(self.err("Expecting ',' delimiter"));
                    }
                    self.no_end("]", "array")?;
                }
            }
            '"' => Ok(Value::str(&self.string()?)),
            _ if self.eat("true") => Ok(Value::Bool(true)),
            _ if self.eat("false") => Ok(Value::Bool(false)),
            _ if self.eat("null") => Ok(Value::None),
            _ if self.eat("NaN") => self.constant("NaN", f64::NAN),
            _ if self.eat("Infinity") => self.constant("Infinity", f64::INFINITY),
            _ if self.eat("-Infinity") => self.constant("-Infinity", f64::NEG_INFINITY),
            '-' | '0'..='9' => self.number(),
            _ => Err(self.err("Expecting value")),
        }
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.pos;
        let b = self.s.as_bytes();
        let mut i = self.pos;
        if b.get(i) == Some(&b'-') {
            i += 1;
        }
        match b.get(i) {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => {
                while b.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
            }
            _ => return Err(self.err("Expecting value")),
        }
        let mut float = false;
        if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            float = true;
            i += 1;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(b.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if b.get(j).is_some_and(u8::is_ascii_digit) {
                float = true;
                i = j;
                while b.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
            }
        }
        self.pos = i;
        let text = &self.s[start..i];
        let read = if float {
            text.parse::<f64>().ok().map(Value::Float)
        } else {
            match text.parse::<i64>() {
                Ok(n) => Some(Value::Int(n)),
                Err(_) => text
                    .parse::<num_bigint::BigInt>()
                    .ok()
                    .map(value::int_value),
            }
        };
        let text = Value::str(text);
        let v = read.ok_or_else(|| self.err("Expecting value"))?;
        self.hooked(if float { 2 } else { 3 }, text, v)
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self
            .s
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.err("Invalid \\uXXXX escape"))?;
        let n = u32::from_str_radix(h, 16).map_err(|_| self.err("Invalid \\uXXXX escape"))?;
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(self.err("Invalid \\uXXXX escape"));
        }
        self.pos += 4;
        Ok(n)
    }

    fn string(&mut self) -> Result<String, String> {
        let open = self.pos;
        self.pos += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.s[self.pos..].chars().next() else {
                self.pos = open;
                return Err(self.err("Unterminated string starting at"));
            };
            match c {
                '"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                '\\' => {
                    self.pos += 1;
                    let Some(e) = self.s[self.pos..].chars().next() else {
                        self.pos = open;
                        return Err(self.err("Unterminated string starting at"));
                    };
                    self.pos += e.len_utf8();
                    match e {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let n = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&n)
                                && self.s[self.pos..].starts_with("\\u")
                            {
                                let save = self.pos;
                                self.pos += 2;
                                let m = self.hex4()?;
                                if (0xDC00..0xE000).contains(&m) {
                                    0x10000 + ((n - 0xD800) << 10) + (m - 0xDC00)
                                } else {
                                    self.pos = save;
                                    n
                                }
                            } else {
                                n
                            };
                            match char::from_u32(code) {
                                Some(c) => out.push(c),
                                // A lone surrogate: CPython keeps it, a Rust
                                // string cannot.
                                None => {
                                    return Err(
                                        "a lone surrogate is outside the simulation subset".into(),
                                    );
                                }
                            }
                        }
                        _ => {
                            self.pos -= e.len_utf8() + 1;
                            return Err(self.err("Invalid \\escape"));
                        }
                    }
                }
                c if (c as u32) < 0x20 => return Err(self.err("Invalid control character at")),
                c => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
    }
}

/// `collections` classes the evaluator models.
pub const COLLECTION_CALLS: &[&str] = &[
    "collections.defaultdict",
    "collections.Counter",
    "collections.OrderedDict",
    "collections.deque",
];

pub(super) fn op_symbol(op: ast::Operator) -> &'static str {
    match op {
        ast::Operator::Add => "+",
        ast::Operator::Sub => "-",
        ast::Operator::Mult => "*",
        ast::Operator::MatMult => "@",
        ast::Operator::Div => "/",
        ast::Operator::Mod => "%",
        ast::Operator::Pow => "** or pow()",
        ast::Operator::LShift => "<<",
        ast::Operator::RShift => ">>",
        ast::Operator::BitOr => "|",
        ast::Operator::BitXor => "^",
        ast::Operator::BitAnd => "&",
        ast::Operator::FloorDiv => "//",
    }
}

/// The type name CPython prints in operator errors (C types of
/// `collections` are qualified).
fn op_type_name(v: &Value) -> String {
    match v {
        Value::Dict(d) if matches!(d.kind, DictKind::Ordered | DictKind::Default(_)) => {
            format!("collections.{}", v.type_name())
        }
        Value::List(l) if matches!(l.kind, ListKind::Deque(_)) => "collections.deque".into(),
        other => other.type_name().to_owned(),
    }
}

fn dict_kind(v: &Value) -> Option<&DictKind> {
    match v {
        Value::Dict(d) => Some(&d.kind),
        _ => None,
    }
}

fn deque_maxlen(v: &Value) -> Option<Option<usize>> {
    match v {
        Value::List(l) => match l.kind {
            ListKind::Deque(m) => Some(m),
            ListKind::Plain | ListKind::Bytes => None,
        },
        _ => None,
    }
}

impl Interp<'_> {
    /// The key and the value `dict()` takes from a pair that is a value
    /// from outside the analyzed code.
    pub(super) fn pair_outside(&mut self, item: &Value) -> Option<[Value; 2]> {
        let Value::Object(o) = item else { return None };
        if !value::is_external(&o.class) {
            return None;
        }
        Some([self.external_item(o, "0")?, self.external_item(o, "1")?])
    }

    /// Pairs of a mapping or an iterable of pairs (`dict(x)` rules).
    fn pairs_of(&mut self, v: &Value, what: &str) -> R<Option<Vec<(Value, Value)>>> {
        if let Value::Dict(d) = v {
            return Ok(Some(d.borrow().clone()));
        }
        if matches!(v, Value::Object(_)) && self.has_method(v, "keys") {
            let made = Value::dict(Vec::new());
            let Value::Dict(d) = &made else {
                unreachable!()
            };
            // An OrderedDict asks every object but a plain dict.
            let merged = match what {
                "OrderedDict" => self.dict_asked(d, v)?,
                _ => self.dict_merge(d, v)?,
            };
            return Ok(merged.map(|()| d.borrow().clone()));
        }
        let Some(items) = self.all_items(v)? else {
            return Ok(None);
        };
        let mut out = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            match item.seq_items().as_deref() {
                Some([k, x]) => out.push((k.clone(), x.clone())),
                Some(other) => {
                    return Err(value_error(format!(
                        "dictionary update sequence element #{i} has length {}; 2 is required",
                        other.len()
                    )));
                }
                None if let Some([k, x]) = self.pair_outside(&item) => out.push((k, x)),
                None => {
                    return Err(type_error(format!(
                        "cannot convert dictionary update sequence element #{i} to a sequence"
                    )));
                }
            }
        }
        Ok(Some(out))
    }

    /// What a Counter holds for `k`; a `KeyError` when nothing.
    fn count_of(&mut self, d: &std::rc::Rc<value::DictObj>, k: &Value) -> R<Val> {
        match self.dict_find(d, k) {
            Ok(Some(at)) => Ok(Some(d.borrow()[at].1.clone())),
            Ok(None) => Err(Abort::Raise {
                exc: "KeyError".into(),
                msg: k.to_string(),
            }),
            Err(e) => self.flow(e),
        }
    }

    /// Adds (or subtracts) counts into a Counter: `update`/`subtract`.
    fn count_into(
        &mut self,
        d: &std::rc::Rc<value::DictObj>,
        source: Option<&Value>,
        kwargs: &[(String, Value)],
        sign: ast::Operator,
    ) -> R<Val> {
        let mut pairs: Vec<(Value, Value)> = Vec::new();
        match source {
            None | Some(Value::None) => {}
            Some(Value::Dict(m)) => pairs.extend(m.borrow().iter().cloned()),
            Some(it)
                if self
                    .held(it)
                    .is_some_and(|(h, _)| matches!(h, Value::Dict(_))) =>
            {
                match self.pairs_of(it, "Counter")? {
                    Some(held) => pairs.extend(held),
                    None => return Ok(None),
                }
            }
            Some(it) => {
                let Some(items) = self.all_items(it)? else {
                    return Ok(None);
                };
                pairs.extend(items.into_iter().map(|x| (x, Value::Int(1))));
            }
        }
        pairs.extend(kwargs.iter().map(|(k, v)| (Value::str(k), v.clone())));
        for (k, n) in pairs {
            self.step()?;
            let old = match self.count_of(d, &k) {
                Ok(v) => v,
                Err(Abort::Raise { exc, .. }) if exc == "KeyError" => Some(Value::Int(0)),
                Err(e) => return Err(e),
            };
            let Some(old) = old else { return Ok(None) };
            let Some(new) = self.binop(sign, Some(old), Some(n))? else {
                return Ok(None);
            };
            self.dict_store(d, k, new)?;
        }
        Ok(Some(Value::None))
    }

    pub(super) fn collection_construct(
        &mut self,
        name: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        _depth: usize,
    ) -> R<Val> {
        let kw_pairs = |kwargs: &[(String, Value)]| -> Vec<(Value, Value)> {
            kwargs
                .iter()
                .map(|(k, v)| (Value::str(k), v.clone()))
                .collect()
        };
        match name {
            "collections.deque" => {
                let mut it = args.first().cloned();
                let mut maxlen = args.get(1).cloned();
                for (k, v) in &kwargs {
                    match k.as_str() {
                        "iterable" => it = Some(v.clone()),
                        "maxlen" => maxlen = Some(v.clone()),
                        _ => {
                            return Err(type_error(format!(
                                "deque() got an unexpected keyword argument '{k}'"
                            )));
                        }
                    }
                }
                let maxlen = match maxlen {
                    None | Some(Value::None) => None,
                    Some(Value::Int(n)) if n >= 0 => Some(n as usize),
                    Some(Value::Int(_)) => return Err(value_error("maxlen must be non-negative")),
                    Some(other) => {
                        return Err(type_error(format!(
                            "an integer is required, got {}",
                            other.type_name()
                        )));
                    }
                };
                let mut items = match &it {
                    None => Vec::new(),
                    Some(v) => match self.all_items(v)? {
                        Some(items) => items,
                        None => return Ok(None),
                    },
                };
                if let Some(m) = maxlen
                    && items.len() > m
                {
                    items.drain(..items.len() - m);
                }
                Ok(Some(Value::list_of(ListKind::Deque(maxlen), items)))
            }
            "collections.OrderedDict" => {
                let mut pairs = match args.as_slice() {
                    [] => Vec::new(),
                    [one] => match self.pairs_of(one, "OrderedDict")? {
                        Some(p) => p,
                        None => return Ok(None),
                    },
                    _ => {
                        return Err(type_error(format!(
                            "expected at most 1 arguments, got {}",
                            args.len()
                        )));
                    }
                };
                pairs.extend(kw_pairs(&kwargs));
                let d = Value::dict_of(DictKind::Ordered, Vec::new());
                if let Value::Dict(cell) = &d {
                    for (k, v) in pairs {
                        self.dict_store(cell, k, v)?;
                    }
                }
                Ok(Some(d))
            }
            "collections.defaultdict" => {
                let (factory, rest) = match args.split_first() {
                    Some((f, rest)) => (f.clone(), rest),
                    None => (Value::None, &[][..]),
                };
                if !matches!(factory, Value::None | Value::Func(_) | Value::Class(_)) {
                    return Err(type_error("first argument must be callable or None"));
                }
                let mut pairs = match rest {
                    [] => Vec::new(),
                    [one] => match self.pairs_of(one, "defaultdict")? {
                        Some(p) => p,
                        None => return Ok(None),
                    },
                    _ => {
                        return Err(type_error(format!(
                            "dict expected at most 1 argument, got {}",
                            rest.len()
                        )));
                    }
                };
                pairs.extend(kw_pairs(&kwargs));
                let d = Value::dict_of(DictKind::Default(factory), Vec::new());
                if let Value::Dict(cell) = &d {
                    for (k, v) in pairs {
                        self.dict_store(cell, k, v)?;
                    }
                }
                Ok(Some(d))
            }
            "collections.Counter" => {
                if args.len() > 1 {
                    return Err(type_error(format!(
                        "expected at most 1 argument, got {}",
                        args.len()
                    )));
                }
                let d = Value::dict_of(DictKind::Counter, Vec::new());
                let Value::Dict(cell) = &d else {
                    unreachable!()
                };
                // A mapping argument is copied as it is; an iterable counts.
                if let Some(Value::Dict(m)) = args.first()
                    && m.kind != DictKind::Counter
                {
                    for (k, v) in m.borrow().iter() {
                        self.dict_store(cell, k.clone(), v.clone())?;
                    }
                    let Some(_) = self.count_into(cell, None, &kwargs, ast::Operator::Add)? else {
                        return Ok(None);
                    };
                    return Ok(Some(d));
                }
                let Some(_) = self.count_into(cell, args.first(), &kwargs, ast::Operator::Add)?
                else {
                    return Ok(None);
                };
                Ok(Some(d))
            }
            _ => Ok(self.unknown(format!("{name}() is outside the simulation subset"))),
        }
    }

    /// `d[k]` on a defaultdict or Counter whose key is missing, and
    /// integer indexes of a deque (other cases: `None`).
    pub(super) fn collection_index(
        &mut self,
        obj: &Value,
        key: &Value,
        depth: usize,
    ) -> Option<R<Val>> {
        if deque_maxlen(obj).is_some() {
            let Value::List(l) = obj else { return None };
            let i = match key {
                Value::Int(i) => *i,
                Value::Bool(b) => *b as i64,
                other => {
                    return Some(Err(type_error(format!(
                        "sequence index must be integer, not '{}'",
                        other.type_name()
                    ))));
                }
            };
            let len = l.borrow().len() as i64;
            let j = if i < 0 { i + len } else { i };
            return Some(if (0..len).contains(&j) {
                Ok(Some(l.borrow()[j as usize].clone()))
            } else {
                Err(Abort::Raise {
                    exc: "IndexError".into(),
                    msg: "deque index out of range".into(),
                })
            });
        }
        let Value::Dict(d) = obj else { return None };
        if !matches!(d.kind, DictKind::Default(_) | DictKind::Counter) {
            return None;
        }
        match self.dict_find(d, key) {
            Ok(Some(_)) => return None,
            Ok(None) => {}
            Err(_) => return None,
        }
        Some(match &d.kind {
            DictKind::Counter => Ok(Some(Value::Int(0))),
            DictKind::Default(Value::None) => Err(Abort::Raise {
                exc: "KeyError".into(),
                msg: key.to_string(),
            }),
            DictKind::Default(f) => {
                let f = f.clone();
                (|| {
                    let v = match &f {
                        Value::Class(c)
                            if matches!(
                                &**c,
                                "int"
                                    | "float"
                                    | "str"
                                    | "bool"
                                    | "list"
                                    | "dict"
                                    | "set"
                                    | "tuple"
                            ) =>
                        {
                            Some(match &**c {
                                "int" => Value::Int(0),
                                "float" => Value::Float(0.0),
                                "str" => Value::str(""),
                                "bool" => Value::Bool(false),
                                "list" => Value::list(Vec::new()),
                                "dict" => Value::dict(Vec::new()),
                                "set" => Value::Set(Default::default(), false),
                                _ => Value::tuple(Vec::new()),
                            })
                        }
                        Value::Class(c) if self.snap.enums().record_def(c).is_some() => {
                            self.construct(c, Vec::new(), Vec::new(), depth)?
                        }
                        Value::Class(c) => self.builtin_known(c, Vec::new(), depth)?,
                        other => self.call_value(other, Vec::new(), Vec::new(), depth)?,
                    };
                    let Some(v) = v else { return Ok(None) };
                    self.dict_store(d, key.clone(), v.clone())?;
                    Ok(Some(v))
                })()
            }
            _ => unreachable!(),
        })
    }

    /// Methods of deques, Counters, OrderedDicts and defaultdicts that
    /// differ from list and dict methods (other cases: `None`).
    pub(super) fn collection_method(
        &mut self,
        obj: &Value,
        method: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
        depth: usize,
    ) -> Option<R<Val>> {
        let plain = match obj {
            Value::List(l) => l.kind == ListKind::Plain,
            Value::Dict(d) => d.kind == DictKind::Plain,
            _ => true,
        };
        // dict.update() of a non-Counter is the dict method.
        if plain
            || (method == "update" && !matches!(obj, Value::Dict(d) if d.kind == DictKind::Counter))
        {
            return None;
        }
        if args.iter().any(Option::is_none) || kwargs.iter().any(|(_, v)| v.is_none()) {
            return Some(Ok(None));
        }
        let args: Vec<Value> = args.iter().flatten().cloned().collect();
        let kwargs: Vec<(String, Value)> = kwargs
            .iter()
            .map(|(k, v)| (k.clone(), v.clone().unwrap_or(Value::None)))
            .collect();
        Some(self.collection_method_known(obj, method, args, kwargs, depth))
    }

    fn collection_method_known(
        &mut self,
        obj: &Value,
        method: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        _depth: usize,
    ) -> R<Val> {
        let no_attr = |obj: &Value| {
            Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("'{}' object has no attribute '{method}'", obj.type_name()),
            })
        };
        if let Value::List(l) = obj {
            let ListKind::Deque(maxlen) = l.kind else {
                return self.byte_array_method(l, method, args, kwargs);
            };
            // Trims from the other end to keep at most `maxlen` items.
            let trim = |items: &mut Vec<Value>, left: bool| {
                if let Some(m) = maxlen {
                    while items.len() > m {
                        if left {
                            items.pop();
                        } else {
                            items.remove(0);
                        }
                    }
                }
            };
            if !kwargs.is_empty() {
                return Ok(self.unknown(format!(
                    "deque.{method}() with keyword arguments is outside the simulation subset"
                )));
            }
            return match (method, args.as_slice()) {
                ("append", [x]) => {
                    let mut items = l.borrow_mut();
                    items.push(x.clone());
                    trim(&mut items, false);
                    Ok(Some(Value::None))
                }
                ("appendleft", [x]) => {
                    let mut items = l.borrow_mut();
                    items.insert(0, x.clone());
                    trim(&mut items, true);
                    Ok(Some(Value::None))
                }
                ("extend" | "extendleft", [x]) => {
                    let Some(more) = self.all_items(x)? else {
                        return Ok(None);
                    };
                    let mut items = l.borrow_mut();
                    for v in more {
                        if method == "extend" {
                            items.push(v);
                            trim(&mut items, false);
                        } else {
                            items.insert(0, v);
                            trim(&mut items, true);
                        }
                    }
                    Ok(Some(Value::None))
                }
                ("pop" | "popleft", []) => {
                    let mut items = l.borrow_mut();
                    if items.is_empty() {
                        return Err(Abort::Raise {
                            exc: "IndexError".into(),
                            msg: "pop from an empty deque".into(),
                        });
                    }
                    Ok(Some(if method == "pop" {
                        items.pop().expect("an item")
                    } else {
                        items.remove(0)
                    }))
                }
                ("pop", _) => Err(type_error(format!(
                    "deque.pop() takes no arguments ({} given)",
                    args.len()
                ))),
                ("rotate", []) | ("rotate", [_]) => {
                    let n = match args.first() {
                        Some(v) => int_arg(v, "rotate")?,
                        None => 1,
                    };
                    let mut items = l.borrow_mut();
                    let len = items.len() as i64;
                    if len > 0 {
                        let k = n.rem_euclid(len) as usize;
                        items.rotate_right(k);
                    }
                    Ok(Some(Value::None))
                }
                ("insert", [i, x]) => {
                    if maxlen.is_some_and(|m| l.borrow().len() >= m) {
                        return Err(Abort::Raise {
                            exc: "IndexError".into(),
                            msg: "deque already at its maximum size".into(),
                        });
                    }
                    let i = int_arg(i, "index")?;
                    let mut items = l.borrow_mut();
                    let len = items.len() as i64;
                    let j = if i < 0 { (i + len).max(0) } else { i.min(len) };
                    items.insert(j as usize, x.clone());
                    Ok(Some(Value::None))
                }
                ("copy", []) => Ok(Some(Value::list_of(l.kind, l.borrow().clone()))),
                ("sort", _) => no_attr(obj),
                ("index" | "count" | "remove" | "reverse" | "clear", _) => {
                    match self.container_method(obj, method, &args) {
                        Some(r) => r,
                        None => Ok(self
                            .unknown(format!("deque.{method}() is outside the simulation subset"))),
                    }
                }
                _ => Ok(self.unknown(format!("deque.{method}() is outside the simulation subset"))),
            };
        }
        let Value::Dict(d) = obj else { unreachable!() };
        match (&d.kind, method) {
            (DictKind::Counter, "update" | "subtract") => {
                if args.len() > 1 {
                    return Err(type_error(format!(
                        "expected at most 1 argument, got {}",
                        args.len()
                    )));
                }
                let op = if method == "update" {
                    ast::Operator::Add
                } else {
                    ast::Operator::Sub
                };
                self.count_into(d, args.first(), &kwargs, op)
            }
            (DictKind::Counter, "most_common") => {
                let n = match (args.as_slice(), kwargs.as_slice()) {
                    ([], []) | ([Value::None], []) => None,
                    ([n], []) => Some(int_arg(n, "n")?),
                    ([], [(k, n)]) if k == "n" => Some(int_arg(n, "n")?),
                    _ => return Err(type_error("most_common() takes at most 1 argument")),
                };
                let items = d.borrow().clone();
                let numeric = items.iter().all(|(_, v)| {
                    matches!(
                        v,
                        Value::Int(_) | Value::Bool(_) | Value::Float(_) | Value::BigInt(_)
                    )
                });
                if !numeric {
                    return Ok(self.unknown(
                        "most_common() of non-numeric counts is outside the simulation subset",
                    ));
                }
                let mut out = value::counts_order(&items);
                if let Some(n) = n {
                    out.truncate(n.max(0) as usize);
                }
                Ok(Some(Value::list(
                    out.into_iter()
                        .map(|(k, v)| Value::tuple(vec![k, v]))
                        .collect(),
                )))
            }
            (DictKind::Counter, "elements") => {
                let mut out = Vec::new();
                for (k, v) in d.borrow().iter() {
                    let n = match v {
                        Value::Int(n) => *n,
                        Value::Bool(b) => *b as i64,
                        _ => {
                            return Err(type_error(format!(
                                "'{}' object cannot be interpreted as an integer",
                                v.type_name()
                            )));
                        }
                    };
                    for _ in 0..n.max(0) {
                        out.push(k.clone());
                        if out.len() > value::MAX_ITEMS {
                            return Ok(self.unknown("too many items for the simulation subset"));
                        }
                    }
                }
                Ok(Some(Value::generator("chain", out, GenEnd::Done)))
            }
            (DictKind::Counter, "total") => {
                let mut acc = Some(Value::Int(0));
                for (_, v) in d.borrow().clone() {
                    acc = self.binop(ast::Operator::Add, acc, Some(v))?;
                }
                Ok(acc)
            }
            (DictKind::Counter, "fromkeys") => Err(Abort::Raise {
                exc: "NotImplementedError".into(),
                msg: "Counter.fromkeys() is undefined.  Use Counter(iterable) instead.".into(),
            }),
            (DictKind::Ordered, "move_to_end") => {
                let (key, last) = match (args.as_slice(), kwargs.as_slice()) {
                    ([k], []) => (k, true),
                    ([k, l], []) => (k, l.truthy()),
                    ([k], [(n, l)]) if n == "last" => (k, l.truthy()),
                    _ => return Err(type_error("move_to_end() takes 1 or 2 arguments")),
                };
                let found = match self.dict_find(d, key) {
                    Ok(f) => f,
                    Err(e) => return self.flow(e),
                };
                let Some(i) = found else {
                    return Err(Abort::Raise {
                        exc: "KeyError".into(),
                        msg: key.to_string(),
                    });
                };
                let mut items = d.borrow_mut();
                let pair = items.remove(i);
                if last {
                    items.push(pair);
                } else {
                    items.insert(0, pair);
                }
                Ok(Some(Value::None))
            }
            (DictKind::Ordered, "popitem") => {
                let last = match (args.as_slice(), kwargs.as_slice()) {
                    ([], []) => true,
                    ([l], []) => l.truthy(),
                    ([], [(n, l)]) if n == "last" => l.truthy(),
                    _ => return Err(type_error("popitem() takes at most 1 argument")),
                };
                let mut items = d.borrow_mut();
                if items.is_empty() {
                    return Err(Abort::Raise {
                        exc: "KeyError".into(),
                        msg: "'dictionary is empty'".into(),
                    });
                }
                let (k, v) = if last {
                    items.pop().expect("an item")
                } else {
                    items.remove(0)
                };
                Ok(Some(Value::tuple(vec![k, v])))
            }
            (_, "copy") if args.is_empty() && kwargs.is_empty() => {
                Ok(Some(Value::dict_of(d.kind.clone(), d.borrow().clone())))
            }
            (DictKind::Default(f), "__missing__") => {
                let _ = f;
                Ok(self.unknown("__missing__() is outside the simulation subset"))
            }
            (DictKind::Default(f), "default_factory") => Ok(Some(f.clone())),
            _ => {
                // The rest behave as dict methods.
                if !kwargs.is_empty() {
                    return Ok(self.unknown(format!(
                        "{}.{method}() with keyword arguments is outside the simulation subset",
                        obj.type_name()
                    )));
                }
                match self.container_method(obj, method, &args) {
                    Some(r) => r,
                    None => Ok(self.unknown(format!(
                        "{}.{method}() is outside the simulation subset",
                        obj.type_name()
                    ))),
                }
            }
        }
    }

    /// Augmented assignment that changes a dict in place: `Counter`'s
    /// `__iadd__`, `__isub__`, `__ior__` and `__iand__` take any mapping,
    /// and `d |= x` updates any dict like `d.update(x)`. `None` leaves the
    /// operation to the ordinary rules.
    pub(super) fn collection_inplace(
        &mut self,
        op: ast::Operator,
        target: &Value,
        r: &Value,
    ) -> Option<R<Val>> {
        let Value::Dict(d) = target else { return None };
        if d.kind != DictKind::Counter {
            if !matches!(op, ast::Operator::BitOr) {
                return None;
            }
            let pairs: Vec<(Value, Value)> = match r {
                Value::Dict(o) => o.borrow().clone(),
                Value::List(_) | Value::Tuple(_) => {
                    let mut pairs = Vec::new();
                    for item in value::iterate(r).ok()? {
                        match item {
                            Value::Tuple(t) if t.len() == 2 => {
                                pairs.push((t[0].clone(), t[1].clone()))
                            }
                            _ => return None,
                        }
                    }
                    pairs
                }
                _ => return None,
            };
            for (k, v) in pairs {
                if let Err(e) = self.dict_store(d, k, v) {
                    return Some(Err(e));
                }
            }
            return Some(Ok(Some(target.clone())));
        }
        if !matches!(
            op,
            ast::Operator::Add | ast::Operator::Sub | ast::Operator::BitOr | ast::Operator::BitAnd
        ) {
            return None;
        }
        let other = match r {
            Value::Dict(o) => o,
            // `other.items()` on a value without it.
            Value::List(_)
            | Value::Tuple(_)
            | Value::Str(_)
            | Value::Int(_)
            | Value::Float(_)
            | Value::Bool(_)
            | Value::None
            | Value::Set(..)
                if !matches!(op, ast::Operator::BitAnd) =>
            {
                return Some(Err(Abort::Raise {
                    exc: "AttributeError".into(),
                    msg: format!("'{}' object has no attribute 'items'", r.type_name()),
                }));
            }
            _ => return None,
        };
        let count = |v: &Value| match v {
            Value::Int(n) => Some(*n),
            Value::Bool(b) => Some(*b as i64),
            _ => None,
        };
        let mine = d.borrow().clone();
        let theirs = other.borrow().clone();
        if mine.iter().chain(&theirs).any(|(_, v)| count(v).is_none()) {
            return Some(Ok(self.unknown(
                "Counter arithmetic on non-int counts is outside the simulation subset",
            )));
        }
        let get = |m: &[(Value, Value)], k: &Value| -> Option<i64> {
            match value::dict_find(m, k) {
                Ok(Some(i)) => count(&m[i].1),
                _ => None,
            }
        };
        let set = |this: &mut Self, k: Value, n: i64| -> Result<(), Abort> {
            this.dict_store(d, k, Value::Int(n))
        };
        match op {
            ast::Operator::BitAnd => {
                // `other[elem]`: a plain dict raises KeyError for a missing
                // key, a defaultdict would insert one.
                let missing_zero = other.kind == DictKind::Counter;
                if matches!(other.kind, DictKind::Default(_)) {
                    return Some(Ok(
                        self.unknown("Counter &= defaultdict is outside the simulation subset")
                    ));
                }
                for (k, v) in &mine {
                    let n = count(v).unwrap_or(0);
                    let o = match get(&theirs, k) {
                        Some(o) => o,
                        None if missing_zero => 0,
                        None => {
                            return Some(Err(Abort::Raise {
                                exc: "KeyError".into(),
                                msg: k.to_string(),
                            }));
                        }
                    };
                    if o < n
                        && let Err(e) = set(self, k.clone(), o)
                    {
                        return Some(Err(e));
                    }
                }
            }
            _ => {
                for (k, v) in &theirs {
                    let o = count(v).unwrap_or(0);
                    let n = get(&d.borrow(), k).unwrap_or(0);
                    let new = match op {
                        ast::Operator::Add => n.checked_add(o),
                        ast::Operator::Sub => n.checked_sub(o),
                        _ if o > n => Some(o),
                        _ => continue,
                    };
                    let Some(new) = new else {
                        return Some(Ok(self.unknown("Counter count overflow")));
                    };
                    if let Err(e) = set(self, k.clone(), new) {
                        return Some(Err(e));
                    }
                }
            }
        }
        // `_keep_positive`: drop counts that are not above zero.
        d.borrow_mut()
            .retain(|(_, v)| count(v).is_some_and(|n| n > 0));
        Some(Ok(Some(target.clone())))
    }

    /// `+`, `-`, `|`, `&` of two Counters and `+` of two deques; other
    /// operators on collections are unknown unless they act as on plain
    /// lists and dicts (`None`: the generic rules apply).
    pub(super) fn collection_binop(
        &mut self,
        op: ast::Operator,
        l: &Value,
        r: &Value,
    ) -> Option<R<Val>> {
        let (lk, rk) = (dict_kind(l), dict_kind(r));
        if let (Some(DictKind::Counter), Some(DictKind::Counter)) = (lk, rk) {
            let (Value::Dict(a), Value::Dict(b)) = (l, r) else {
                unreachable!()
            };
            let (a, b) = (a.borrow().clone(), b.borrow().clone());
            let numeric = a
                .iter()
                .chain(&b)
                .all(|(_, v)| matches!(v, Value::Int(_) | Value::Bool(_)));
            if !numeric {
                return Some(Ok(self.unknown(
                    "Counter arithmetic on non-int counts is outside the simulation subset",
                )));
            }
            if a.iter().chain(&b).any(|(k, _)| super::holds_custom(k)) {
                return Some(Ok(self.unknown(
                    "Counter arithmetic on keys with their own `__eq__` is outside the simulation subset",
                )));
            }
            let get = |m: &[(Value, Value)], k: &Value| -> i64 {
                match value::dict_find(m, k) {
                    Ok(Some(i)) => match &m[i].1 {
                        Value::Int(n) => *n,
                        Value::Bool(x) => *x as i64,
                        _ => 0,
                    },
                    _ => 0,
                }
            };
            let num = |v: &Value| match v {
                Value::Int(n) => *n,
                Value::Bool(x) => *x as i64,
                _ => 0,
            };
            let f: fn(i64, i64) -> Option<i64> = match op {
                ast::Operator::Add => i64::checked_add,
                ast::Operator::Sub => i64::checked_sub,
                ast::Operator::BitOr => |x, y| Some(x.max(y)),
                ast::Operator::BitAnd => |x, y| Some(x.min(y)),
                _ => return None,
            };
            // A count past the 64-bit ints is a big int in Python.
            let fits = a.iter().all(|(k, v)| f(num(v), get(&b, k)).is_some())
                && b.iter().all(|(_, v)| f(0, num(v)).is_some());
            if !fits {
                return Some(Ok(self.unknown(
                    "integer overflow beyond i64 (CPython has arbitrary precision)",
                )));
            }
            let f = |x, y| f(x, y).unwrap_or(0);
            let mut out = Vec::new();
            for (k, v) in &a {
                let n = f(num(v), get(&b, k));
                if n > 0 {
                    out.push((k.clone(), Value::Int(n)));
                }
            }
            if !matches!(op, ast::Operator::BitAnd) {
                for (k, v) in &b {
                    if matches!(value::dict_find(&a, k), Ok(Some(_))) {
                        continue;
                    }
                    let n = f(0, num(v));
                    if n > 0 {
                        out.push((k.clone(), Value::Int(n)));
                    }
                }
            }
            return Some(Ok(Some(Value::dict_of(DictKind::Counter, out))));
        }
        let special = |k: Option<&DictKind>| k.is_some_and(|k| *k != DictKind::Plain);
        let unsupported = |op: ast::Operator, l: &Value, r: &Value| {
            Err(type_error(format!(
                "unsupported operand type(s) for {}: '{}' and '{}'",
                op_symbol(op),
                op_type_name(l),
                op_type_name(r)
            )))
        };
        // `|` of dicts (Python 3.9): the left items updated with the right
        // ones, of the class whose `__or__`/`__ror__` answers (OrderedDict
        // and defaultdict have both, Counter only `__or__` with a Counter).
        if special(lk) || special(rk) || (lk.is_some() && rk.is_some()) {
            return match (lk, rk) {
                (Some(a), Some(b)) if matches!(op, ast::Operator::BitOr) => {
                    let (Value::Dict(x), Value::Dict(y)) = (l, r) else {
                        unreachable!()
                    };
                    let own = |k: &DictKind| matches!(k, DictKind::Ordered | DictKind::Default(_));
                    let kind = if own(b) && matches!(a, DictKind::Plain | DictKind::Counter) {
                        b.clone()
                    } else if own(a) {
                        a.clone()
                    } else {
                        DictKind::Plain
                    };
                    let out = Value::dict_of(kind, x.borrow().clone());
                    let Value::Dict(cell) = &out else {
                        unreachable!()
                    };
                    for (k, v) in y.borrow().clone() {
                        if let Err(e) = self.dict_store(cell, k, v) {
                            return Some(Err(e));
                        }
                    }
                    Some(Ok(Some(out)))
                }
                (Some(_), _) => Some(unsupported(op, l, r)),
                (None, Some(_)) => None,
                (None, None) => None,
            };
        }
        let (ld, rd) = (deque_maxlen(l), deque_maxlen(r));
        if ld.is_some() || rd.is_some() {
            return Some(match (op, ld, rd) {
                (ast::Operator::Add, Some(m), Some(_)) => {
                    let (Value::List(a), Value::List(b)) = (l, r) else {
                        unreachable!()
                    };
                    let mut items = a.borrow().clone();
                    items.extend(b.borrow().iter().cloned());
                    if let Some(m) = m
                        && items.len() > m
                    {
                        items.drain(..items.len() - m);
                    }
                    Ok(Some(Value::list_of(ListKind::Deque(m), items)))
                }
                (ast::Operator::Mult, Some(m), None) | (ast::Operator::Mult, None, Some(m))
                    if matches!(if ld.is_some() { r } else { l }, Value::Int(_)) =>
                {
                    let (Value::List(a), Value::Int(n)) =
                        (if ld.is_some() { (l, r) } else { (r, l) })
                    else {
                        unreachable!()
                    };
                    let base = a.borrow().clone();
                    // Nothing times anything is nothing: no loop over a huge
                    // count.
                    let n = if base.is_empty() {
                        0
                    } else {
                        (*n).max(0) as usize
                    };
                    if base.len().saturating_mul(n) > value::MAX_ITEMS {
                        return Some(Ok(self.unknown("too many items for the simulation subset")));
                    }
                    let mut items: Vec<Value> = (0..n).flat_map(|_| base.iter().cloned()).collect();
                    if let Some(m) = m
                        && items.len() > m
                    {
                        items.drain(..items.len() - m);
                    }
                    Ok(Some(Value::list_of(ListKind::Deque(m), items)))
                }
                (ast::Operator::Add, Some(_), None) => Err(type_error(format!(
                    "can only concatenate deque (not \"{}\") to deque",
                    op_type_name(r)
                ))),
                (ast::Operator::Add, None, Some(_)) if matches!(l, Value::List(_)) => Err(
                    type_error("can only concatenate list (not \"collections.deque\") to list"),
                ),
                // `"%s" % dq` formats the deque.
                (ast::Operator::Mod, None, Some(_)) if matches!(l, Value::Str(_)) => return None,
                _ => unsupported(op, l, r),
            });
        }
        None
    }
}

/// `os.path` functions with POSIX semantics (`posixpath`), for str paths.
pub(super) fn posix_path(func: &str, args: &[Value]) -> R<Value> {
    let check = |v: &Value| -> R<std::rc::Rc<str>> {
        match v {
            Value::Str(s) => Ok(s.clone()),
            other if func == "normpath" => Err(type_error(format!(
                "_path_normpath: path should be string, bytes or os.PathLike, not {}",
                other.type_name()
            ))),
            other => Err(type_error(format!(
                "expected str, bytes or os.PathLike object, not {}",
                other.type_name()
            ))),
        }
    };
    let one = || -> R<std::rc::Rc<str>> {
        match args {
            [a] => check(a),
            _ => Err(type_error(format!(
                "{func}() takes exactly one argument ({} given)",
                args.len()
            ))),
        }
    };
    // head and tail as `posixpath.split`.
    fn split(p: &str) -> (String, String) {
        let i = p.rfind('/').map_or(0, |i| i + 1);
        let (mut head, tail) = (p[..i].to_owned(), p[i..].to_owned());
        if !head.is_empty() && head.chars().any(|c| c != '/') {
            head = head.trim_end_matches('/').to_owned();
        }
        (head, tail)
    }
    Ok(match func {
        "join" => {
            let Some((first, rest)) = args.split_first() else {
                return Err(type_error(
                    "join() missing 1 required positional argument: 'a'",
                ));
            };
            let mut path = check(first)?.to_string();
            for b in rest {
                let Value::Str(b) = b else {
                    return Err(type_error(format!(
                        "join() argument must be str, bytes, or os.PathLike object, not '{}'",
                        b.type_name()
                    )));
                };
                if b.starts_with('/') {
                    path = b.to_string();
                } else if path.is_empty() || path.ends_with('/') {
                    path.push_str(b);
                } else {
                    path.push('/');
                    path.push_str(b);
                }
            }
            Value::str(&path)
        }
        "split" => {
            let (h, t) = split(&one()?);
            Value::tuple(vec![Value::str(&h), Value::str(&t)])
        }
        "basename" => Value::str(&split(&one()?).1),
        "dirname" => Value::str(&split(&one()?).0),
        "isabs" => Value::Bool(one()?.starts_with('/')),
        // Of a system like the one the paths are for: as they are.
        "normcase" => Value::Str(one()?),
        "fspath" => match args {
            [Value::Str(s)] => Value::Str(s.clone()),
            [other] => {
                return Err(type_error(format!(
                    "expected str, bytes or os.PathLike object, not {}",
                    other.type_name()
                )));
            }
            _ => return Err(type_error("fspath() takes exactly one argument")),
        },
        "splitext" => {
            let p = one()?;
            let sep = p.rfind('/').map_or(-1, |i| i as i64);
            if let Some(dot) = p.rfind('.')
                && dot as i64 > sep
            {
                let start = (sep + 1) as usize;
                if p[start..dot].chars().any(|c| c != '.') {
                    return Ok(Value::tuple(vec![
                        Value::str(&p[..dot]),
                        Value::str(&p[dot..]),
                    ]));
                }
            }
            Value::tuple(vec![Value::Str(p.clone()), Value::str("")])
        }
        "normpath" => {
            let p = one()?;
            if p.is_empty() {
                return Ok(Value::str("."));
            }
            let mut initial = usize::from(p.starts_with('/'));
            if p.starts_with("//") && !p.starts_with("///") {
                initial = 2;
            }
            let mut comps: Vec<&str> = Vec::new();
            for c in p.split('/') {
                if c.is_empty() || c == "." {
                    continue;
                }
                if c != ".." || (initial == 0 && comps.is_empty()) || comps.last() == Some(&"..") {
                    comps.push(c);
                } else if !comps.is_empty() {
                    comps.pop();
                }
            }
            let out = format!("{}{}", "/".repeat(initial), comps.join("/"));
            Value::str(if out.is_empty() { "." } else { &out })
        }
        _ => unreachable!("posix_path: {func}"),
    })
}

/// `urllib.parse` functions the evaluator computes (CPython 3.13).
pub const URL_CALLS: &[&str] = &[
    "urllib.parse.urlsplit",
    "urllib.parse.urlparse",
    "urllib.parse.urlunsplit",
    "urllib.parse.urlunparse",
    "urllib.parse.quote",
    "urllib.parse.quote_plus",
    "urllib.parse.unquote",
    "urllib.parse.unquote_plus",
];

const SPLIT_RESULT: &str = "urllib.parse.SplitResult";
const PARSE_RESULT: &str = "urllib.parse.ParseResult";
const SPLIT_RESULT_BYTES: &str = "urllib.parse.SplitResultBytes";
const PARSE_RESULT_BYTES: &str = "urllib.parse.ParseResultBytes";

/// Schemes whose path keeps `;params` apart (`urllib.parse.uses_params`).
const USES_PARAMS: &[&str] = &[
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu",
    "sip", "sips", "mms", "sftp", "tel",
];

/// Schemes written with `//` before an empty netloc (`urllib.parse.uses_netloc`).
const USES_NETLOC: &[&str] = &[
    "",
    "ftp",
    "http",
    "gopher",
    "nntp",
    "telnet",
    "imap",
    "wais",
    "file",
    "mms",
    "https",
    "shttp",
    "snews",
    "prospero",
    "rtsp",
    "rtsps",
    "rtspu",
    "rsync",
    "svn",
    "svn+ssh",
    "sftp",
    "nfs",
    "git",
    "git+ssh",
    "ws",
    "wss",
    "itms-services",
];

/// Whether `class` is a result of `urlsplit` or `urlparse`.
pub(crate) fn is_url_result(class: &str) -> bool {
    [
        SPLIT_RESULT,
        PARSE_RESULT,
        SPLIT_RESULT_BYTES,
        PARSE_RESULT_BYTES,
    ]
    .contains(&class)
}

/// Whether a value passed to a `urllib.parse` function, or an item of a
/// tuple of URL parts, is a value from outside the analyzed code or a
/// made-up input: the call is then a value from outside too.
pub(crate) fn url_arg_outside(v: &Value) -> bool {
    let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_placeholder(&o.class));
    outside(v)
        || match v {
            Value::Tuple(t) => t.iter().any(outside),
            Value::List(l) => l.borrow().iter().any(outside),
            Value::Object(o) if o.kind == ObjectKind::NamedTuple => {
                o.field_values().is_some_and(|f| f.iter().any(outside))
            }
            _ => false,
        }
}

fn url_object(class: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Object(std::rc::Rc::new(Object {
        class: class.into(),
        kind: ObjectKind::NamedTuple,
        frozen: true,
        hashed: false,
        eq: true,
        order: true,
        fields: fields.iter().map(|(k, _)| (*k).to_owned()).collect(),
        unshown: Vec::new(),
        uncompared: Vec::new(),
        attrs: Tracked::new(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
        unresolved: false,
        left: Default::default(),
        unknown: Default::default(),
        custom: false,
    }))
}

/// `quote`, `quote_plus`, `unquote` and `unquote_plus` of a str, with the
/// default encoding (UTF-8; `unquote` replaces what does not decode), as
/// CPython computes them. `Err(why)` for a call the evaluator does not
/// compute.
fn percent_call(func: &str, args: &[Value], kwargs: &[(String, Value)]) -> Result<Value, String> {
    let outside = |what: &str| {
        Err(format!(
            "urllib.parse.{func}() {what} is outside the simulation subset"
        ))
    };
    let quoting = func.starts_with("quote");
    // quote(string, safe='/', encoding=None, errors=None)
    // unquote(string, encoding='utf-8', errors='replace')
    let names: &[&str] = if quoting {
        &["string", "safe", "encoding", "errors"]
    } else {
        &["string", "encoding", "errors"]
    };
    let mut slots: Vec<Option<&Value>> = vec![None; names.len()];
    if args.len() > names.len() {
        return outside("with these arguments");
    }
    for (i, a) in args.iter().enumerate() {
        slots[i] = Some(a);
    }
    for (k, v) in kwargs {
        match names.iter().position(|n| n == k) {
            Some(i) if slots[i].is_none() => slots[i] = Some(v),
            _ => return outside("with these arguments"),
        }
    }
    // `quote(b"..")` quotes the bytes and `unquote(b"..")` decodes them
    // (Python 3.9 and later); `unquote_plus` takes only text.
    let (text, raw): (String, Vec<u8>) = match slots[0] {
        Some(Value::Str(t)) => (t.to_string(), t.as_bytes().to_vec()),
        Some(Value::Bytes(b)) if func != "unquote_plus" => {
            if quoting && !matches!(slots[2], None | Some(Value::None)) {
                return outside("of bytes with an encoding");
            }
            (String::from_utf8_lossy(b).into_owned(), b.to_vec())
        }
        _ => return outside("of a value that is not a str"),
    };
    let is_bytes = matches!(slots[0], Some(Value::Bytes(_)));
    let at = |name: &str| names.iter().position(|n| *n == name).and_then(|i| slots[i]);
    let utf8 = |v: Option<&Value>| match v {
        None | Some(Value::None) => true,
        Some(Value::Str(e)) => {
            matches!(
                e.to_ascii_lowercase().replace('_', "-").as_str(),
                "utf-8" | "utf8"
            )
        }
        _ => false,
    };
    if !utf8(at("encoding")) {
        return outside("with another encoding");
    }
    if quoting {
        if !matches!(at("errors"), None | Some(Value::None)) {
            return outside("with an errors argument");
        }
        let plus = func == "quote_plus";
        let mut safe = match at("safe") {
            None if plus => String::new(),
            None => "/".to_owned(),
            Some(Value::Str(s)) => s.to_string(),
            Some(_) => return outside("with a safe argument that is not a str"),
        };
        if plus && raw.contains(&b' ') {
            safe.push(' ');
        }
        let mut out = String::with_capacity(raw.len());
        for &b in &raw {
            if b.is_ascii_alphanumeric()
                || matches!(b, b'_' | b'.' | b'-' | b'~')
                || (b.is_ascii() && safe.as_bytes().contains(&b))
            {
                out.push(if plus && b == b' ' { '+' } else { b as char });
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        return Ok(Value::str(&out));
    }
    if !matches!(at("errors"), None | Some(Value::None))
        && !matches!(at("errors"), Some(Value::Str(e)) if &**e == "replace")
    {
        return outside("with an errors argument");
    }
    let text = if func == "unquote_plus" {
        text.replace('+', " ")
    } else {
        text.to_string()
    };
    // Runs of ASCII are percent-decoded and decoded as UTF-8; other
    // characters stay as they are.
    let mut out = String::with_capacity(text.len());
    let mut run: Vec<u8> = Vec::new();
    let flush = |run: &mut Vec<u8>, out: &mut String| {
        let mut bytes = Vec::with_capacity(run.len());
        let mut i = 0;
        while i < run.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if run[i] == b'%'
                && i + 2 < run.len()
                && let (Some(h), Some(l)) = (hex(run[i + 1]), hex(run[i + 2]))
            {
                bytes.push((h * 16 + l) as u8);
                i += 3;
            } else {
                bytes.push(run[i]);
                i += 1;
            }
        }
        out.push_str(&String::from_utf8_lossy(&bytes));
        run.clear();
    };
    if is_bytes {
        // Bytes are percent-decoded whole, then decoded.
        let mut run = raw;
        flush(&mut run, &mut out);
        return Ok(Value::str(&out));
    }
    for c in text.chars() {
        if c.is_ascii() {
            run.push(c as u8);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    Ok(Value::str(&out))
}

/// `urlsplit`, `urlparse`, `urlunsplit` and `urlunparse` of str values, as
/// CPython 3.13 computes them. `Ok(Err(why))` for a call the evaluator does
/// not compute.
fn url_call(func: &str, args: &[Value], kwargs: &[(String, Value)]) -> R<Result<Value, String>> {
    let outside = |what: &str| {
        Ok(Err(format!(
            "urllib.parse.{func}() {what} is outside the simulation subset"
        )))
    };
    if matches!(func, "quote" | "quote_plus" | "unquote" | "unquote_plus") {
        return Ok(percent_call(func, args, kwargs));
    }
    if matches!(func, "urlunsplit" | "urlunparse") {
        let n = if func == "urlunsplit" { 5 } else { 6 };
        let [parts] = args else {
            return outside("with these arguments");
        };
        let items: Vec<Value> = match parts {
            Value::Tuple(t) => t.to_vec(),
            Value::List(l) => l.borrow().clone(),
            Value::Object(o) if o.kind == ObjectKind::NamedTuple => match o.field_values() {
                Some(f) => f,
                None => return outside("of these parts"),
            },
            _ => return outside("of these parts"),
        };
        let strs: Option<Vec<&str>> = items
            .iter()
            .map(|v| match v {
                Value::Str(s) => Some(&**s),
                _ => None,
            })
            .collect();
        let (Some(p), true) = (strs, items.len() == n) else {
            return outside("of parts that are not str values");
        };
        return Ok(Ok(Value::str(&if n == 5 {
            unsplit(p[0], p[1], p[2], p[3], p[4])
        } else {
            unparse(p[0], p[1], p[2], p[3], p[4], p[5])
        })));
    }
    // urlsplit(url, scheme='', allow_fragments=True)
    let names = ["url", "scheme", "allow_fragments"];
    let mut slots: [Option<&Value>; 3] = [None; 3];
    if args.len() > 3 {
        return outside("with these arguments");
    }
    for (i, a) in args.iter().enumerate() {
        slots[i] = Some(a);
    }
    for (k, v) in kwargs {
        match names.iter().position(|n| n == k) {
            Some(i) if slots[i].is_none() => slots[i] = Some(v),
            _ => return outside("with these arguments"),
        }
    }
    let scheme = match slots[1] {
        None => String::new(),
        Some(Value::Str(s)) => s.to_string(),
        Some(_) => return outside("with a scheme that is not a str"),
    };
    let url = match slots[0] {
        Some(Value::Str(s)) => s.to_string(),
        // The call is cached (`functools.lru_cache`): its arguments are
        // hashed first.
        Some(v @ (Value::List(_) | Value::Dict(_) | Value::Set(_, false))) => {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!("unhashable type: '{}'", v.type_name()),
            });
        }
        // `_coerce_args`: a url that is not a str takes no str scheme, and
        // is decoded as bytes; a false one decodes to ''.
        Some(Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Bytes(_))
            if !scheme.is_empty() =>
        {
            return Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: "Cannot mix str and non-str arguments".into(),
            });
        }
        Some(v @ (Value::Int(_) | Value::Bool(_) | Value::Float(_))) if v.truthy() => {
            return Err(Abort::Raise {
                exc: "AttributeError".into(),
                msg: format!("'{}' object has no attribute 'decode'", v.type_name()),
            });
        }
        Some(
            v @ (Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Bytes(_)),
        ) if !v.truthy() => {
            let (class, names): (&str, &[&str]) = if func == "urlsplit" {
                (
                    SPLIT_RESULT_BYTES,
                    &["scheme", "netloc", "path", "query", "fragment"],
                )
            } else {
                (
                    PARSE_RESULT_BYTES,
                    &["scheme", "netloc", "path", "params", "query", "fragment"],
                )
            };
            return Ok(Ok(url_object(
                class,
                names
                    .iter()
                    .map(|n| (*n, Value::Bytes(std::rc::Rc::from(&[][..]))))
                    .collect(),
            )));
        }
        Some(_) => return outside("of a value that is not a str"),
        None => return outside("without a url"),
    };
    let fragments = match slots[2] {
        None => true,
        Some(v @ (Value::Bool(_) | Value::Int(_) | Value::None | Value::Str(_))) => v.truthy(),
        Some(_) => return outside("with this allow_fragments"),
    };
    let c0 = |c: char| c <= ' ';
    let url: String = url
        .trim_start_matches(c0)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut scheme: String = scheme
        .trim_matches(c0)
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut rest = url.as_str();
    if let Some(i) = rest.find(':')
        && i > 0
        && rest.starts_with(|c: char| c.is_ascii_alphabetic())
        && rest[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        scheme = rest[..i].to_ascii_lowercase();
        rest = &rest[i + 1..];
    }
    let mut netloc = "";
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        netloc = &after[..end];
        rest = &after[end..];
        let (open, close) = (netloc.contains('['), netloc.contains(']'));
        if open != close {
            return Err(Abort::Raise {
                exc: "ValueError".into(),
                msg: "Invalid IPv6 URL".into(),
            });
        }
        if open {
            return outside("of a bracketed host");
        }
    }
    let mut fragment = "";
    if fragments && let Some((u, f)) = rest.split_once('#') {
        rest = u;
        fragment = f;
    }
    let mut query = "";
    if let Some((u, q)) = rest.split_once('?') {
        rest = u;
        query = q;
    }
    if !netloc.is_ascii() {
        // `_checknetloc` normalizes it with NFKC.
        return outside("of a host that is not ASCII");
    }
    if func == "urlsplit" {
        return Ok(Ok(url_object(
            SPLIT_RESULT,
            vec![
                ("scheme", Value::str(&scheme)),
                ("netloc", Value::str(netloc)),
                ("path", Value::str(rest)),
                ("query", Value::str(query)),
                ("fragment", Value::str(fragment)),
            ],
        )));
    }
    let mut params = "";
    if USES_PARAMS.contains(&scheme.as_str()) && rest.contains(';') {
        let from = rest.rfind('/').unwrap_or(0);
        if let Some(i) = rest[from..].find(';').map(|i| i + from) {
            params = &rest[i + 1..];
            rest = &rest[..i];
        }
    }
    Ok(Ok(url_object(
        PARSE_RESULT,
        vec![
            ("scheme", Value::str(&scheme)),
            ("netloc", Value::str(netloc)),
            ("path", Value::str(rest)),
            ("params", Value::str(params)),
            ("query", Value::str(query)),
            ("fragment", Value::str(fragment)),
        ],
    )))
}

fn unsplit(scheme: &str, netloc: &str, path: &str, query: &str, fragment: &str) -> String {
    let mut url = path.to_owned();
    if !netloc.is_empty() {
        if !url.is_empty() && !url.starts_with('/') {
            url.insert(0, '/');
        }
        url = format!("//{netloc}{url}");
    } else if url.starts_with("//")
        || (!scheme.is_empty()
            && USES_NETLOC.contains(&scheme)
            && (url.is_empty() || url.starts_with('/')))
    {
        url = format!("//{url}");
    }
    if !scheme.is_empty() {
        url = format!("{scheme}:{url}");
    }
    if !query.is_empty() {
        url = format!("{url}?{query}");
    }
    if !fragment.is_empty() {
        url = format!("{url}#{fragment}");
    }
    url
}

fn unparse(
    scheme: &str,
    netloc: &str,
    path: &str,
    params: &str,
    query: &str,
    fragment: &str,
) -> String {
    let path = if params.is_empty() {
        path.to_owned()
    } else {
        format!("{path};{params}")
    };
    unsplit(scheme, netloc, &path, query, fragment)
}

/// `hostname`, `port`, `username` and `password` of a `urlsplit` or
/// `urlparse` result, computed from its netloc as CPython does; `None` for
/// another attribute or object.
pub(crate) fn url_result_attr(o: &Object, name: &str) -> Option<R<Result<Value, String>>> {
    if !is_url_result(&o.class) || !matches!(name, "hostname" | "port" | "username" | "password") {
        return None;
    }
    // An empty bytes result (`urlsplit(None)`) has no netloc parts.
    if matches!(o.get("netloc"), Some(Value::Bytes(b)) if b.is_empty()) {
        return Some(Ok(Ok(Value::None)));
    }
    let Some(Value::Str(netloc)) = o.get("netloc") else {
        return Some(Ok(Err(format!(
            ".{name} of a URL whose netloc is not a str is outside the simulation subset"
        ))));
    };
    if !netloc.is_ascii() || netloc.contains('[') {
        return Some(Ok(Err(format!(
            ".{name} of a URL with this host is outside the simulation subset"
        ))));
    }
    let (userinfo, hostinfo) = match netloc.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, &*netloc),
    };
    let (host, port) = match hostinfo.split_once(':') {
        Some((h, p)) => (h, (!p.is_empty()).then_some(p)),
        None => (hostinfo, None),
    };
    Some(Ok(Ok(match name {
        "username" => userinfo.map_or(Value::None, |u| {
            Value::str(u.split_once(':').map_or(u, |(n, _)| n))
        }),
        "password" => userinfo
            .and_then(|u| u.split_once(':'))
            .map_or(Value::None, |(_, p)| Value::str(p)),
        "hostname" if host.is_empty() => Value::None,
        "hostname" => Value::str(&host.to_ascii_lowercase()),
        _ => match port {
            None => Value::None,
            Some(p) if !p.bytes().all(|b| b.is_ascii_digit()) => {
                return Some(Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: format!(
                        "Port could not be cast to integer value as {}",
                        value::str_repr(p)
                    ),
                }));
            }
            Some(p) => match p.trim_start_matches('0').len() <= 5
                && p.parse::<i64>().is_ok_and(|n| n <= 65535)
            {
                true => Value::Int(p.parse::<i64>().unwrap_or(0)),
                false => {
                    return Some(Err(Abort::Raise {
                        exc: "ValueError".into(),
                        msg: "Port out of range 0-65535".into(),
                    }));
                }
            },
        },
    })))
}

/// `geturl()` of a `urlsplit` or `urlparse` result.
pub(crate) fn url_result_geturl(o: &Object) -> Option<Value> {
    let f = o.field_values()?;
    if f.iter()
        .all(|v| matches!(v, Value::Bytes(b) if b.is_empty()))
    {
        return Some(Value::Bytes(std::rc::Rc::from(&[][..])));
    }
    let s: Option<Vec<&str>> = f
        .iter()
        .map(|v| match v {
            Value::Str(s) => Some(&**s),
            _ => None,
        })
        .collect();
    match (o.class.as_str(), s?.as_slice()) {
        (SPLIT_RESULT, [a, b, c, d, e]) => Some(Value::str(&unsplit(a, b, c, d, e))),
        (PARSE_RESULT, [a, b, c, d, e, g]) => Some(Value::str(&unparse(a, b, c, d, e, g))),
        _ => None,
    }
}
