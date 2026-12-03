//! Pure standard-library functions computed by the evaluator:
//! `functools.reduce`, `itertools`, `copy`, `json` and the `dataclasses`
//! helpers. Iterators from `itertools` are generators over the items
//! (consumed once, as in Python); inputs are materialized when the call is
//! made, and an input that raises after its items raises when the result
//! reaches that point.

use super::*;
use crate::languages::python::value::{GenEnd, ObjectKind};

/// Pure stdlib functions (full names) the evaluator computes.
pub const PURE_STDLIB_CALLS: &[&str] = &[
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
    "dataclasses.replace",
    "dataclasses.asdict",
    "dataclasses.astuple",
    "dataclasses.is_dataclass",
];

/// Combinatoric results larger than this are unknown.
const MAX_COMBINATIONS: usize = 10_000;

fn type_error(msg: impl Into<String>) -> Abort {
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
        let kw = |k: &str| kwargs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let allowed: &[&str] = match name {
            "itertools.product" => &["repeat"],
            "itertools.accumulate" => &["initial", "func"],
            "itertools.groupby" => &["key"],
            "itertools.zip_longest" => &["fillvalue"],
            "itertools.permutations" | "itertools.combinations" => &["r"],
            "itertools.repeat" => &["times"],
            "json.dumps" => &[
                "indent",
                "sort_keys",
                "separators",
                "ensure_ascii",
                "allow_nan",
            ],
            "dataclasses.replace" => &["*"],
            "copy.deepcopy" => &[],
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
        match name {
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
                    pools.push(items);
                }
                let pools: Vec<Vec<Value>> = (0..repeat).flat_map(|_| pools.clone()).collect();
                let total = pools
                    .iter()
                    .try_fold(1usize, |acc, p| acc.checked_mul(p.len()));
                if total.is_none_or(|t| t > MAX_COMBINATIONS) {
                    return Ok(self.unknown(
                        "product() with this many items is outside the simulation subset",
                    ));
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
                    for i in from..n {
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
                    return Ok(self.unknown(format!(
                        "{name}() with this many items is outside the simulation subset"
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
                    _ => return Ok(self.unknown("itertools.repeat() without times is infinite")),
                };
                if times > value::MAX_ITEMS {
                    return Ok(self.unknown("too many items for the simulation subset"));
                }
                gen_of(vec![args[0].clone(); times], GenEnd::Done)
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
                let [v] = args.as_slice() else {
                    return Err(type_error(format!("{}() takes 1 argument", &name[5..])));
                };
                self.copy_value(v, name == "copy.deepcopy")
            }
            "json.dumps" => {
                let [v] = args.as_slice() else {
                    return Ok(self.unknown(
                        "json.dumps() with positional options is outside the simulation subset",
                    ));
                };
                let indent = match kw("indent") {
                    None | Some(Value::None) => None,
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
                match json_encode(v, &opts, 0, &mut out) {
                    Ok(()) => Ok(Some(Value::str(&out))),
                    Err(JsonErr::Raise(exc, msg)) => Err(Abort::Raise { exc, msg }),
                    Err(JsonErr::Unknown(r)) => Ok(self.unknown(r)),
                }
            }
            "json.loads" => {
                let [Value::Str(s)] = args.as_slice() else {
                    return Ok(
                        self.unknown("json.loads() of a non-str is outside the simulation subset")
                    );
                };
                match JsonParser::new(s).document() {
                    Ok(v) => Ok(Some(v)),
                    Err(msg) if msg.starts_with("a lone surrogate") => Ok(self.unknown(msg)),
                    Err(msg) => Err(Abort::Raise {
                        exc: "JSONDecodeError".into(),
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
                    self.snap
                        .enums()
                        .record_def(c)
                        .is_some_and(|d| d.kind == super::super::enums::RecordKind::Dataclass)
                }))))
            }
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
                self.as_plain(v, name == "dataclasses.asdict", 0)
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
                let Some(def) = self.snap.enums().record_def(&o.class).cloned() else {
                    return Ok(self.unknown(format!("class {} is not defined", o.class)));
                };
                if def.kind == super::super::enums::RecordKind::Plain {
                    return Err(type_error(
                        "replace() should be called on dataclass instances",
                    ));
                }
                if def
                    .fields
                    .iter()
                    .any(|f| matches!(f.default, super::super::enums::FieldDefault::Opaque))
                {
                    return Ok(self.unknown("replace() on a dataclass with field() options is outside the simulation subset"));
                }
                let mut new_kwargs: Vec<(String, Val)> = Vec::new();
                for field in &def.fields {
                    let v = match kwargs.iter().find(|(k, _)| *k == field.name) {
                        Some((_, v)) => v.clone(),
                        None => match o.attrs.borrow().iter().find(|(k, _)| *k == field.name) {
                            Some((_, v)) => v.clone(),
                            None => {
                                return Ok(self.unknown(format!("field {} is not set", field.name)));
                            }
                        },
                    };
                    new_kwargs.push((field.name.clone(), Some(v)));
                }
                if let Some((k, _)) = kwargs
                    .iter()
                    .find(|(k, _)| !def.fields.iter().any(|f| f.name == *k))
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

    /// Field names of a dataclass instance.
    fn dataclass_fields(&self, v: &Value) -> Option<Vec<String>> {
        let Value::Object(o) = v else { return None };
        if o.kind != ObjectKind::Dataclass {
            return None;
        }
        let def = self.snap.enums().record_def(&o.class)?;
        Some(def.fields.iter().map(|f| f.name.clone()).collect())
    }

    /// `asdict`/`astuple`: dataclasses become dicts (tuples), recursively
    /// through lists, tuples and dicts; other values are deep-copied.
    fn as_plain(&mut self, v: &Value, dict: bool, level: usize) -> R<Val> {
        if level > 50 {
            return Ok(self.unknown("nesting too deep for the simulation subset"));
        }
        if let Some(fields) = self.dataclass_fields(v) {
            let Value::Object(o) = v else { unreachable!() };
            let mut items = Vec::new();
            for f in fields {
                let Some(x) = o
                    .attrs
                    .borrow()
                    .iter()
                    .find(|(k, _)| *k == f)
                    .map(|(_, x)| x.clone())
                else {
                    return Ok(self.unknown(format!("field {f} is not set")));
                };
                let Some(x) = self.as_plain(&x, dict, level + 1)? else {
                    return Ok(None);
                };
                items.push((Value::str(&f), x));
            }
            return Ok(Some(if dict {
                Value::dict(items)
            } else {
                Value::tuple(items.into_iter().map(|(_, x)| x).collect())
            }));
        }
        match v {
            Value::List(l) => {
                let items = l.borrow().clone();
                let mut out = Vec::new();
                for x in &items {
                    let Some(x) = self.as_plain(x, dict, level + 1)? else {
                        return Ok(None);
                    };
                    out.push(x);
                }
                Ok(Some(Value::list(out)))
            }
            Value::Tuple(items) => {
                let mut out = Vec::new();
                for x in items.iter() {
                    let Some(x) = self.as_plain(x, dict, level + 1)? else {
                        return Ok(None);
                    };
                    out.push(x);
                }
                Ok(Some(Value::tuple(out)))
            }
            Value::Object(o) if o.kind == ObjectKind::NamedTuple => {
                Ok(self.unknown("asdict() of a NamedTuple field is outside the simulation subset"))
            }
            Value::Dict(d) => {
                let pairs = d.borrow().clone();
                let mut out = Vec::new();
                for (k, x) in &pairs {
                    let Some(k) = self.as_plain(k, dict, level + 1)? else {
                        return Ok(None);
                    };
                    let Some(x) = self.as_plain(x, dict, level + 1)? else {
                        return Ok(None);
                    };
                    out.push((k, x));
                }
                Ok(Some(Value::dict(out)))
            }
            other => self.copy_value(other, true),
        }
    }

    /// `copy.copy` / `copy.deepcopy` of values without copy hooks.
    fn copy_value(&mut self, v: &Value, deep: bool) -> R<Val> {
        if let Value::Object(o) = v {
            let hooks = [
                "__copy__",
                "__deepcopy__",
                "__reduce__",
                "__reduce_ex__",
                "__getstate__",
                "__setstate__",
            ];
            if hooks.iter().any(|h| has_method(self.snap, v, h)) || o.unresolved {
                return Ok(self.unknown(format!(
                    "copying {} (custom copy hooks) is outside the simulation subset",
                    o.class
                )));
            }
        }
        if matches!(v, Value::Gen(_) | Value::Coro(_)) {
            return Err(type_error(format!(
                "cannot pickle '{}' object",
                v.type_name()
            )));
        }
        if deep {
            return Ok(Some(v.deep_copy()));
        }
        Ok(Some(match v {
            Value::List(l) => Value::list(l.borrow().clone()),
            Value::Dict(d) => Value::dict(d.borrow().clone()),
            Value::Set(s, false) => Value::Set(
                std::rc::Rc::new(std::cell::RefCell::new(s.borrow().clone())),
                false,
            ),
            Value::Object(o) => Value::Object(std::rc::Rc::new(value::Object {
                class: o.class.clone(),
                kind: o.kind,
                frozen: o.frozen,
                eq: o.eq,
                order: o.order,
                fields: o.fields.clone(),
                attrs: std::cell::RefCell::new(o.attrs.borrow().clone()),
                unresolved: o.unresolved,
                custom: o.custom,
            })),
            other => other.clone(),
        }))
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
    if level > 100 {
        return Err(JsonErr::Unknown(
            "nesting too deep for the simulation subset".into(),
        ));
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
        Value::List(_) | Value::Tuple(_) => {
            let items =
                value::iterate(v).map_err(|_| JsonErr::Unknown("unreadable list".into()))?;
            if items.is_empty() {
                out.push_str("[]");
                return Ok(());
            }
            out.push('[');
            for (i, x) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(&opts.item_sep);
                }
                newline(out, level + 1);
                json_encode(x, opts, level + 1, out)?;
            }
            newline(out, level);
            out.push(']');
        }
        Value::Dict(d) => {
            let mut pairs: Vec<(String, Value)> = Vec::new();
            for (k, x) in d.borrow().iter() {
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
            if opts.sort_keys {
                // Keys are compared before conversion in CPython; mixed key
                // types raise there.
                let kinds: std::collections::BTreeSet<String> = d
                    .borrow()
                    .iter()
                    .map(|(k, _)| k.type_name().to_string())
                    .collect();
                if kinds.len() > 1 {
                    return Err(JsonErr::Unknown(
                        "sort_keys with mixed key types is outside the simulation subset".into(),
                    ));
                }
                if kinds.iter().any(|k| k != "str") {
                    return Err(JsonErr::Unknown(
                        "sort_keys with non-str keys is outside the simulation subset".into(),
                    ));
                }
                pairs.sort_by(|a, b| {
                    a.0.chars()
                        .map(|c| c as u32)
                        .cmp(b.0.chars().map(|c| c as u32))
                });
            }
            if pairs.is_empty() {
                out.push_str("{}");
                return Ok(());
            }
            out.push('{');
            for (i, (k, x)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push_str(&opts.item_sep);
                }
                newline(out, level + 1);
                json_str(k, opts.ensure_ascii, out);
                out.push_str(&opts.key_sep);
                json_encode(x, opts, level + 1, out)?;
            }
            newline(out, level);
            out.push('}');
        }
        Value::Object(o) if o.kind == ObjectKind::NamedTuple => {
            let items =
                value::iterate(v).map_err(|_| JsonErr::Unknown("unreadable tuple".into()))?;
            json_encode(&Value::tuple(items), opts, level, out)?;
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
struct JsonParser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(s: &'a str) -> Self {
        JsonParser { s, pos: 0 }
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
                    return Ok(Value::dict(pairs));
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
                    match pairs.iter_mut().find(|(x, _)| x.same(&k)) {
                        Some(slot) => slot.1 = v,
                        None => pairs.push((k, v)),
                    }
                    self.ws();
                    if self.eat("}") {
                        return Ok(Value::dict(pairs));
                    }
                    if !self.eat(",") {
                        return Err(self.err("Expecting ',' delimiter"));
                    }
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
                }
            }
            '"' => Ok(Value::str(&self.string()?)),
            _ if self.eat("true") => Ok(Value::Bool(true)),
            _ if self.eat("false") => Ok(Value::Bool(false)),
            _ if self.eat("null") => Ok(Value::None),
            _ if self.eat("NaN") => Ok(Value::Float(f64::NAN)),
            _ if self.eat("Infinity") => Ok(Value::Float(f64::INFINITY)),
            _ if self.eat("-Infinity") => Ok(Value::Float(f64::NEG_INFINITY)),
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
        if float {
            text.parse::<f64>()
                .map(Value::Float)
                .map_err(|_| self.err("Expecting value"))
        } else {
            match text.parse::<i64>() {
                Ok(n) => Ok(Value::Int(n)),
                Err(_) => text
                    .parse::<num_bigint::BigInt>()
                    .map(value::int_value)
                    .map_err(|_| self.err("Expecting value")),
            }
        }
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
