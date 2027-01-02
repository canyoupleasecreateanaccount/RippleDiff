//! `inspect.signature` and `inspect.getfullargspec` of functions and
//! classes of the analyzed code: parameter names, kinds and defaults come
//! from the source; annotations that are plain names are evaluated, the
//! others are values from outside, named by their text.

use super::names::no_annotations;
use super::*;
use crate::languages::python::library;
use crate::languages::python::value::{EnumKind, EnumMember, Object, ObjectKind};
use crate::languages::python::watch::Tracked;
use ruff_python_ast::visitor::Visitor;
use std::rc::Rc;

const KINDS: [&str; 5] = [
    "POSITIONAL_ONLY",
    "POSITIONAL_OR_KEYWORD",
    "VAR_POSITIONAL",
    "KEYWORD_ONLY",
    "VAR_KEYWORD",
];

/// `inspect.Parameter.KEYWORD_ONLY` and the other kinds.
pub(super) fn kind(i: usize) -> Value {
    Value::Enum(Rc::new(EnumMember {
        class: "inspect._ParameterKind".into(),
        name: KINDS[i].into(),
        kind: EnumKind::Int,
        mixin: false,
        flag: false,
        custom: false,
        value: Some(Value::Int(i as i64)),
    }))
}

/// Constants of `inspect` this module models.
pub(super) fn constant(full: &str) -> Option<Value> {
    let attr = full
        .strip_prefix("inspect.Parameter.")
        .or_else(|| full.strip_prefix("inspect._ParameterKind."));
    if let Some(i) = attr.and_then(|a| KINDS.iter().position(|k| *k == a)) {
        return Some(kind(i));
    }
    match full {
        "inspect._empty" | "inspect.Parameter.empty" | "inspect.Signature.empty" => Some(empty()),
        "inspect._void" => Some(Value::Class(full.into())),
        _ => None,
    }
}

const NOT_EVALUATED: &str = "annotations are not evaluated";

/// In the name of an annotation that is a value from outside.
const ANNOTATIONS: &str = ".__annotations__['";

/// Whether one of `l` and `r` is an annotation and the other surely
/// something else: `inspect.Parameter.empty`, which says that there is none,
/// or a class while the annotation is `X[...]` or `X | Y`.
pub(super) fn annotation_and_other(l: &Value, r: &Value) -> bool {
    let note = |v: &Value| {
        matches!(v, Value::Object(o) if value::is_external(&o.class)
            && value::placeholder_label(&o.class).contains(ANNOTATIONS)
            && value::placeholder_label(&o.class).ends_with("']"))
    };
    let none = |v: &Value| matches!(v, Value::Class(c) if &**c == "inspect._empty");
    // `Optional[int]` is no class, but `Union[int]` is `int`.
    let made = |v: &Value| {
        let Value::Object(o) = v else { return false };
        let Some(Value::Tuple(kept)) = value::opaque_args(o) else {
            return false;
        };
        matches!(&kept[..], [Value::Str(text)] if text.strip_prefix(value::IMPORT_DIGEST)
            .is_some_and(|t| t.contains(['[', '|']) && (t.contains(',') || !t.contains("Union["))
                && !t.starts_with(['"', '\'']) && !t.contains("[None]")))
    };
    let class = |v: &Value| matches!(v, Value::Class(_));
    note(l) && (none(r) || made(l) && class(r)) || note(r) && (none(l) || made(r) && class(l))
}

fn empty() -> Value {
    Value::Class("inspect._empty".into())
}

/// One parameter: (name, kind index, default: absent / known / unknown,
/// the text of its annotation).
pub(super) type Param = (String, usize, Option<Option<Value>>, Option<String>);

/// Where a signature comes from.
enum Source {
    /// The signature a callable keeps as `__signature__`.
    Ready(Value),
    /// A callable from outside the analyzed code.
    Outside(Value),
    /// Its parameters, and the function whose annotations they have.
    Params(Vec<Param>, Option<String>),
}

impl Source {
    /// The same with other parameters.
    fn with(
        self,
        change: impl FnOnce(Vec<Param>) -> Result<Vec<Param>, String>,
    ) -> Result<Source, String> {
        match self {
            Source::Params(params, of) => Ok(Source::Params(change(params)?, of)),
            _ => Err("the signature of what wraps this callable is not known".into()),
        }
    }
}

fn same_function(f: &value::FuncVal) -> value::FuncVal {
    value::FuncVal {
        symbol: f.symbol.clone(),
        captured: f.captured.clone(),
        bound: f.bound.clone(),
        raw: f.raw,
        lambda: f.lambda.clone(),
        partial: f.partial.clone(),
        partial_kwargs: f.partial_kwargs.clone(),
        attrs: Tracked::new(f.attrs.borrow().clone()),
    }
}

/// The parameters of a method once it has its object.
fn without_first(mut params: Vec<Param>) -> Result<Vec<Param>, String> {
    match params.first().map(|p| p.1) {
        Some(0 | 1) => {
            params.remove(0);
        }
        Some(2) => {}
        _ => return Err("a bound method without a first parameter".into()),
    }
    Ok(params)
}

/// The parameters `functools.partial` leaves, given its `given` positional
/// arguments and its keywords `named`.
fn after_partial(
    params: Vec<Param>,
    given: usize,
    mut named: Vec<(String, Val)>,
) -> Result<Vec<Param>, String> {
    let mut out = Vec::new();
    let mut last = Vec::new();
    let mut taken = given;
    // From the first parameter given by keyword on, the others can only be
    // given by keyword too.
    let mut by_name = false;
    for (name, kind, default, note) in params {
        if taken > 0 && kind <= 1 {
            taken -= 1;
            continue;
        }
        let at = named.iter().position(|(n, _)| *n == name && kind != 0);
        let default = match at.map(|at| named.remove(at).1) {
            Some(v) => {
                by_name |= kind == 1;
                Some(v)
            }
            None => default,
        };
        match kind {
            2 if by_name => {}
            2 => {
                taken = 0;
                out.push((name, kind, default, note));
            }
            1 if by_name => last.push((name, 3, default, note)),
            _ if by_name => last.push((name, kind, default, note)),
            _ => out.push((name, kind, default, note)),
        }
    }
    if taken > 0 {
        return Err("the partial has more arguments than the callable takes".into());
    }
    out.append(&mut last);
    Ok(out)
}

const HINTS: &str = "typing.get_type_hints";

/// The annotations of a function in the order of `f.__annotations__`, which
/// has the parameters given only by position after the others.
fn annotations_of(def: &ast::StmtFunctionDef) -> Vec<(&str, &Expr)> {
    let p = &def.parameters;
    let given = p.args.iter().chain(&p.posonlyargs).map(|p| &p.parameter);
    let named = p.kwonlyargs.iter().map(|p| &p.parameter);
    given
        .chain(p.vararg.as_deref())
        .chain(named)
        .chain(p.kwarg.as_deref())
        .filter_map(|p| Some((p.name.id.as_str(), p.annotation.as_deref()?)))
        .chain(def.returns.as_deref().map(|r| ("return", r)))
        .collect()
}

/// The names a module has only for type checkers (`if TYPE_CHECKING:`).
fn names_for_checkers(module: &ParsedModule) -> Vec<&str> {
    let mut out = Vec::new();
    for s in &module.ast.body {
        let Stmt::If(i) = s else { continue };
        if !dotted(&i.test).is_some_and(|p| p.last() == Some(&"TYPE_CHECKING")) {
            continue;
        }
        for s in &i.body {
            let names = match s {
                Stmt::Import(i) => &i.names,
                Stmt::ImportFrom(i) => &i.names,
                Stmt::ClassDef(c) => {
                    out.push(c.name.as_str());
                    continue;
                }
                Stmt::Assign(a) => {
                    out.extend(a.targets.iter().filter_map(|t| match t {
                        Expr::Name(n) => Some(n.id.as_str()),
                        _ => None,
                    }));
                    continue;
                }
                _ => continue,
            };
            out.extend(names.iter().map(|a| match &a.asname {
                Some(n) => n.as_str(),
                None => a.name.split('.').next().unwrap_or_default(),
            }));
        }
    }
    out
}

/// The names an annotation reads.
#[derive(Default)]
struct NamesOfNote<'e> {
    names: Vec<&'e Expr>,
    /// Text within it, which may name something, and what annotations
    /// hardly have.
    other: bool,
}

impl<'e> Visitor<'e> for NamesOfNote<'e> {
    fn visit_expr(&mut self, e: &'e Expr) {
        match e {
            Expr::Name(_) => self.names.push(e),
            Expr::StringLiteral(_) | Expr::Call(_) | Expr::Lambda(_) | Expr::Await(_) => {
                self.other = true;
            }
            e => ruff_python_ast::visitor::walk_expr(self, e),
        }
    }
}

impl Interp<'_> {
    /// The parameters of a def of the snapshot, as CPython's signature lists
    /// them, or why they are not known.
    pub(super) fn def_params(
        &mut self,
        f: &value::FuncVal,
        depth: usize,
    ) -> Result<Vec<Param>, String> {
        if f.is_partial() {
            return Err("the signature of a partial is outside the simulation subset".into());
        }
        let snap = self.snap;
        // One written at module or class level is of its module.
        let around = |owner: &str| match snap.function(owner) {
            Some(_) => snap.module_of(owner).unwrap_or_default().to_owned(),
            None => owner.to_owned(),
        };
        let of_lambda = f.lambda.as_ref().and_then(|(owner, start, end)| {
            let range = TextRange::new((*start).into(), (*end).into());
            let module = snap.parsed_module(&around(owner))?;
            find_lambda(AnyNodeRef::from(&module.ast), range)
        });
        let none = ast::Parameters::default();
        let p = match (&f.lambda, of_lambda, snap.function(&f.symbol)) {
            (Some(_), Some(l), _) => l.parameters.as_deref().unwrap_or(&none),
            (None, _, Some((def, _, _))) => &def.parameters,
            _ => {
                return Err(
                    "the signature of this callable is outside the simulation subset".into(),
                );
            }
        };
        if !f.raw && f.lambda.is_none() && self.has_decorators(&f.symbol) {
            return Err(
                "the signature of a decorated function is outside the simulation subset".into(),
            );
        }
        let module = match &f.lambda {
            Some((owner, _, _)) => around(owner),
            None => snap.module_of(&f.symbol).unwrap_or_default().to_owned(),
        };
        let set = self.set_defaults(f)?;
        let mut out = Vec::new();
        let note = |p: &ast::Parameter| {
            let text = &snap.parsed_module(&module)?.text;
            Some(text[p.annotation.as_ref()?.range()].to_owned())
        };
        let default = |pd: &ast::ParameterWithDefault| -> Option<Option<Value>> {
            let name = pd.parameter.name.id.as_str();
            if let Some((_, v)) = set.iter().find(|(n, _)| n == name) {
                return v.clone();
            }
            let d = pd.default.as_deref()?;
            if let Some((_, v)) = f
                .captured
                .iter()
                .find(|(k, _)| k.strip_prefix(DEFAULT_KEY) == Some(name))
            {
                return Some(v.clone());
            }
            Some(self.static_default(&module, d))
        };
        for pd in &p.posonlyargs {
            out.push((
                pd.parameter.name.id.to_string(),
                0,
                default(pd),
                note(&pd.parameter),
            ));
        }
        for pd in &p.args {
            out.push((
                pd.parameter.name.id.to_string(),
                1,
                default(pd),
                note(&pd.parameter),
            ));
        }
        if let Some(v) = &p.vararg {
            out.push((v.name.id.to_string(), 2, None, note(v)));
        }
        for pd in &p.kwonlyargs {
            out.push((
                pd.parameter.name.id.to_string(),
                3,
                default(pd),
                note(&pd.parameter),
            ));
        }
        if let Some(v) = &p.kwarg {
            out.push((v.name.id.to_string(), 4, None, note(v)));
        }
        // A default that is no literal: computed as a call computes it.
        let given = p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs);
        let mut todo = Vec::new();
        for pd in given {
            let name = pd.parameter.name.id.as_str();
            if let Some(d) = pd.default.as_deref()
                && let Some(at) = out.iter().position(|o| o.0 == name && o.2 == Some(None))
                && !f
                    .captured
                    .iter()
                    .any(|(k, _)| k.strip_prefix(DEFAULT_KEY) == Some(name))
            {
                todo.push((at, d, name.to_owned()));
            }
        }
        if !todo.is_empty()
            && let Some(parsed) = self.snap.parsed_module(&module)
        {
            let mut frame = self.module_frame(&module, parsed);
            frame.symbol = f.symbol.clone();
            for (at, d, name) in todo {
                let reason = self.reason.clone();
                if let Ok((Some(v), _)) = self.param_default(&frame, d, &f.symbol, &name, depth) {
                    out[at].2 = Some(Some(v));
                }
                self.reason = reason;
            }
        }
        Ok(out)
    }

    /// A default written at module or class level: a literal, a tuple of
    /// them or a constant; `None` when it is not known.
    fn static_default(&self, module: &str, d: &Expr) -> Option<Value> {
        if let Some(v) = literal(d) {
            return Some(v);
        }
        match d {
            Expr::Tuple(t) => t
                .elts
                .iter()
                .map(|e| self.static_default(module, e))
                .collect::<Option<Vec<_>>>()
                .map(Value::tuple),
            Expr::Name(_) | Expr::Attribute(_) => {
                let parts = dotted(d)?;
                let full = self.snap.enums().resolve(module, &parts)?;
                self.constant(&full)
                    .or_else(|| self.snap.enums().member_by_symbol(&full))
                    .or_else(|| stdlib_constant(&full))
            }
            _ => None,
        }
    }

    /// The parameters CPython's signature shows for a callable value.
    fn callable_params(&mut self, v: &Value, depth: usize) -> Result<Vec<Param>, String> {
        match v {
            Value::Func(f) if f.symbol == "<builtin>.object.__init__" && f.bound.is_none() => {
                Ok(vec![
                    ("self".into(), 0, None, None),
                    ("args".into(), 2, None, None),
                    ("kwargs".into(), 4, None, None),
                ])
            }
            Value::Func(f) if f.symbol.starts_with("<builtin>.") => {
                Err("the signature of a builtin is outside the simulation subset".into())
            }
            Value::Func(f) => {
                let params = self.def_params(f, depth)?;
                match &f.bound {
                    Some(_) => without_first(params),
                    None => Ok(params),
                }
            }
            Value::Class(c) => {
                let def = self
                    .snap
                    .enums()
                    .record_def(c)
                    .cloned()
                    .ok_or("the signature of this class is outside the simulation subset")?;
                let called = def.metaclass.as_deref();
                let called = called.and_then(|m| self.snap.enums().find_method(m, "__call__"));
                if def.opaque.is_some()
                    || called.is_some()
                    || def.kind != crate::languages::python::enums::RecordKind::Plain
                    || def.multiple_bases
                    || self.snap.enums().find_method(c, "__new__").is_some()
                {
                    return Err(
                        "the signature of this class is outside the simulation subset".into(),
                    );
                }
                let Some((init, _)) = self.snap.enums().find_method(c, "__init__") else {
                    return Err("the signature of a class without __init__ is outside the simulation subset".into());
                };
                let f = value::FuncVal {
                    symbol: init,
                    captured: Vec::new(),
                    bound: Some(Value::None),
                    raw: false,
                    lambda: None,
                    partial: Vec::new(),
                    partial_kwargs: Vec::new(),
                    attrs: Default::default(),
                };
                self.callable_params(&Value::Func(Rc::new(f)), depth)
            }
            _ => Err(format!(
                "the signature of a {} is outside the simulation subset",
                v.type_name()
            )),
        }
    }

    /// What the signature of `v` is read from: past decorators and the
    /// functions that wrap another one, the object of a method, the
    /// arguments of a `partial`.
    fn signature_source(&mut self, v: &Value, depth: usize) -> R<Result<Source, String>> {
        const MOST_WRAPPED: usize = 32;
        let mut v = v.clone();
        for _ in 0..MOST_WRAPPED {
            let next = match &v {
                Value::Func(f)
                    if f.symbol == value::MANAGED
                        && let Some(of) = f.attr("__wrapped__") =>
                {
                    of
                }
                Value::Func(f) if f.symbol.starts_with("<builtin>.") => break,
                Value::Func(f) if f.bound.is_some() => {
                    let mut own = same_function(f);
                    own.bound = None;
                    let of = self.signature_source(&Value::Func(Rc::new(own)), depth)?;
                    return Ok(of.and_then(|s| s.with(without_first)));
                }
                Value::Func(f) => {
                    let of_partial = f.is_partial();
                    let wrapped = match self.stored_on(f, "__signature__") {
                        Some(Some(Value::None)) | None => self.stored_on(f, "__wrapped__"),
                        Some(Some(sig @ Value::Object(_))) => {
                            return Ok(Ok(Source::Ready(sig)));
                        }
                        Some(_) => return Ok(Err("its __signature__ is not known".into())),
                    };
                    if let Some(wrapped) = wrapped {
                        match wrapped {
                            Some(wrapped) => wrapped,
                            None => return Ok(Err("its __wrapped__ is not known".into())),
                        }
                    } else if of_partial {
                        let mut own = same_function(f);
                        let (given, named) = (
                            std::mem::take(&mut own.partial).len(),
                            std::mem::take(&mut own.partial_kwargs),
                        );
                        let held = f.attr(value::PARTIAL_OF);
                        let own = held.unwrap_or_else(|| Value::Func(Rc::new(own)));
                        let of = self.signature_source(&own, depth)?;
                        return Ok(of.and_then(|s| s.with(|p| after_partial(p, given, named))));
                    } else if self.decorators_replace(f) {
                        match self.decorated(&f.symbol, depth)? {
                            Ok(made) => made,
                            Err(text) => {
                                return Ok(Err(format!(
                                    "the signature of what @{text} makes is not known"
                                )));
                            }
                        }
                    } else {
                        break;
                    }
                }
                Value::Object(o) if value::is_placeholder(&o.class) => break,
                Value::Object(o) => {
                    let known = |name: &str| o.get(name).filter(|v| !matches!(v, Value::None));
                    if let Some(sig @ Value::Object(_)) = known("__signature__") {
                        return Ok(Ok(Source::Ready(sig)));
                    }
                    if let Some(wrapped) = known("__wrapped__") {
                        wrapped
                    } else if self.has_method(&v, "__call__")
                        && let Some(Some(call)) = self.get_attribute(&v, "__call__", depth)?
                        && matches!(call, Value::Func(_))
                    {
                        call
                    } else {
                        break;
                    }
                }
                _ => break,
            };
            v = next;
        }
        if matches!(&v, Value::Object(o) if value::is_placeholder(&o.class)) {
            return Ok(Ok(Source::Outside(v)));
        }
        let of = self.signature_of(&v);
        let params = self.callable_params(&v, depth);
        Ok(params.map(|p| Source::Params(p, of)))
    }

    /// `inspect.signature(f)` and `inspect.getfullargspec(f)`.
    pub(super) fn signature_call(
        &mut self,
        name: &str,
        args: &[Value],
        kwargs: &[(String, Value)],
        depth: usize,
    ) -> R<Val> {
        let flags = kwargs.iter().all(|(_, v)| matches!(v, Value::Bool(_)));
        let ([v], true) = (args, flags) else {
            return Ok(self.unknown(format!(
                "{name}() with these arguments is outside the simulation subset"
            )));
        };
        let reason = self.reason.clone();
        let source = if name == "inspect.getfullargspec" {
            let made = match v {
                Value::Func(f) if f.bound.is_some() && self.has_decorators(&f.symbol) => {
                    let mut own = same_function(f);
                    own.bound = None;
                    match self.decorators_replace(&own) {
                        true => self.decorated(&f.symbol, depth)?.ok(),
                        false => None,
                    }
                }
                Value::Func(f) if self.decorators_replace(f) => {
                    self.decorated(&f.symbol, depth)?.ok()
                }
                _ => None,
            };
            let v = made.unwrap_or_else(|| v.clone());
            if !self.is_outside(&v) {
                let params = match self.callable_params(&v, depth) {
                    Ok(p) => p,
                    Err(why) => return Ok(self.unknown(why)),
                };
                self.reason = reason;
                return Ok(self.full_arg_spec(&v, params, depth));
            }
            Ok(Source::Outside(v))
        } else {
            self.signature_source(v, depth)?
        };
        let (params, of) = match source {
            Ok(Source::Params(params, of)) => (params, of),
            Ok(Source::Ready(sig)) => {
                self.reason = reason;
                return Ok(Some(sig));
            }
            // A callable from outside the analyzed code: its signature is a
            // value from outside.
            Ok(Source::Outside(v)) => {
                self.reason = reason;
                let kwargs: Vec<(String, Val)> = kwargs
                    .iter()
                    .map(|(n, v)| (n.clone(), Some(v.clone())))
                    .collect();
                return Ok(self.external_call(name, &[Some(v)], &kwargs));
            }
            Err(why) => return Ok(self.unknown(why)),
        };
        self.reason = reason;
        let notes = match &of {
            Some(f) => self.annotation_values(f, depth),
            None => Vec::new(),
        };
        let note = |name: &str| notes.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        let mut items = Vec::new();
        for (pname, k, default, annotated) in params {
            let o = self.library_object("inspect.Parameter");
            o.set("name", Value::str(&pname));
            o.set("kind", kind(k));
            match default {
                None => o.set("default", empty()),
                Some(Some(d)) => o.set("default", d),
                Some(None) => o.set_unknown(
                    "default",
                    "the default is not a literal or a constant".into(),
                ),
            }
            match (annotated, note(&pname)) {
                (None, _) => o.set("annotation", empty()),
                (_, Some(Some(v))) => o.set("annotation", v.clone()),
                _ => o.set_unknown("annotation", NOT_EVALUATED.into()),
            }
            items.push((Value::str(&pname), Value::Object(o)));
        }
        let sig = self.library_object("inspect.Signature");
        sig.set("parameters", Value::dict(items));
        match (&of, note("return")) {
            (_, Some(Some(v))) => sig.set("return_annotation", v.clone()),
            (Some(_), None) => sig.set("return_annotation", empty()),
            _ => sig.set_unknown("return_annotation", NOT_EVALUATED.into()),
        }
        Ok(Some(Value::Object(sig)))
    }

    /// An object of a class of the library (`library/_inspect.py`) without
    /// attributes yet.
    fn library_object(&self, class: &str) -> Rc<Object> {
        let def = library::record(class).expect("a class of the library");
        self.blank_object(class, def)
    }

    /// The function whose definition the signature of `v` is read from.
    fn signature_of(&self, v: &Value) -> Option<String> {
        match v {
            // One without a `def` has no annotations.
            Value::Func(f) if f.lambda.is_some() => Some(String::new()),
            Value::Func(f) => self.snap.function(&f.symbol).map(|_| f.symbol.clone()),
            Value::Class(c) => {
                let (init, _) = self.snap.enums().find_method(c, "__init__")?;
                self.snap.function(&init).map(|_| init)
            }
            _ => None,
        }
    }

    /// The annotations of the function `symbol` by the names of its
    /// parameters and `return`, as `f.__annotations__` lists them. A name is
    /// what the module has under it; another annotation is a value from
    /// outside, the same while its text is.
    fn annotation_values(&mut self, symbol: &str, depth: usize) -> Vec<(String, Val)> {
        // The run may have changed what it has read.
        if let Some(Value::Dict(d)) = self.class_parts.get(&format!("{symbol}.__annotations__")) {
            let named = |(k, v): &(Value, Value)| match k {
                Value::Str(k) => Some((k.to_string(), Some(v.clone()))),
                _ => None,
            };
            return d.borrow().iter().filter_map(named).collect();
        }
        let Some((def, _, _)) = self.snap.function(symbol) else {
            return Vec::new();
        };
        let module = self.snap.module_of(symbol).unwrap_or_default().to_owned();
        self.notes_as_values(symbol, &module, annotations_of(def), depth)
    }

    /// `f.__annotations__` of a function of a module or a class: one dict
    /// for the whole run.
    pub(super) fn annotations_dict(&mut self, symbol: &str, depth: usize) -> Val {
        let full = format!("{symbol}.__annotations__");
        if let Some(made) = self.class_parts.get(&full) {
            return Some(made.clone());
        }
        let notes = self.annotation_values(symbol, depth);
        // `__name` of a method has the name of its class before it.
        if notes.iter().any(|(k, _)| k.starts_with("__")) {
            return None;
        }
        let items: Option<Vec<_>> = notes
            .into_iter()
            .map(|(k, v)| Some((Value::str(&k), v?)))
            .collect();
        let made = Value::dict(items?);
        self.class_parts.insert(full, made.clone());
        Some(made)
    }

    /// What the annotations `notes` of the function or class `owner` are,
    /// by name.
    pub(super) fn notes_as_values(
        &mut self,
        owner: &str,
        module: &str,
        notes: Vec<(&str, &Expr)>,
        depth: usize,
    ) -> Vec<(String, Val)> {
        let Some(parsed) = self.snap.parsed_module(module) else {
            return Vec::new();
        };
        let as_text = no_annotations(parsed);
        let mut out = Vec::new();
        for (name, e) in notes {
            let text = &parsed.text[e.range()];
            let plain = matches!(e, Expr::Name(_) | Expr::Attribute(_)) && dotted(e).is_some();
            let v = match e {
                _ if as_text && plain => Some(Value::str(&dotted(e).unwrap_or_default().join("."))),
                Expr::StringLiteral(s) if !as_text => Some(Value::str(s.value.to_str())),
                Expr::NoneLiteral(_) if !as_text => Some(Value::None),
                _ if plain && !as_text => {
                    let reason = self.reason.clone();
                    let mut frame = self.module_frame(module, parsed);
                    let v = self.eval(&mut frame, e, depth).ok().flatten();
                    self.reason = reason;
                    v.filter(|v| matches!(v, Value::Class(_) | Value::None))
                }
                _ => None,
            };
            let v = match v {
                Some(v) => Some(v),
                None => self.environment_name(&format!("{owner}{ANNOTATIONS}{name}']"), text),
            };
            out.push((name.to_owned(), v));
        }
        out
    }

    /// `typing.get_type_hints(v)` of a function or a class of the analyzed
    /// code: its annotations by name, those written as text as what they
    /// name. One that is no class is a value from outside, the same while
    /// its text is. The whole is one when a name among them is there only
    /// for type checkers, and for all else that is asked.
    pub(super) fn type_hints_call(
        &mut self,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        let extras = match kwargs.as_slice() {
            [] => Some(false),
            [(k, Value::Bool(b))] if k == "include_extras" => Some(*b),
            _ => None,
        };
        if let ([v], Some(extras)) = (args.as_slice(), extras) {
            let reason = self.reason.clone();
            let found = match v {
                Value::Func(f) => self.hints_of_function(f, extras, depth),
                Value::Class(c) => self.hints_of_class(c, extras, depth),
                _ => None,
            };
            self.reason = reason;
            if let Some(hints) = found {
                let items = hints.into_iter().map(|(k, v)| (Value::str(&k), v));
                return Ok(Some(Value::dict(items.collect())));
            }
        }
        let args: Vec<Val> = args.into_iter().map(Some).collect();
        let kwargs: Vec<(String, Val)> = kwargs.into_iter().map(|(n, v)| (n, Some(v))).collect();
        Ok(self.external_call(HINTS, &args, &kwargs))
    }

    /// `None`: they are not known.
    fn hints_of_function(
        &mut self,
        f: &value::FuncVal,
        extras: bool,
        depth: usize,
    ) -> Option<Vec<(String, Value)>> {
        let plain = f.lambda.is_none() && !f.is_partial();
        if !plain || !f.raw && self.has_decorators(&f.symbol) || self.sets_annotations() {
            return None;
        }
        let (def, _, _) = self.snap.function(&f.symbol)?;
        let module = self.snap.module_of(&f.symbol)?.to_owned();
        let notes = annotations_of(def);
        // `__name` of a method has the name of its class before it.
        if notes.iter().any(|(n, _)| n.starts_with("__")) {
            return None;
        }
        self.hints(&f.symbol, &module, notes, extras, depth)
    }

    /// Those of a class and of what it derives from, the farthest first.
    fn hints_of_class(
        &mut self,
        class: &str,
        extras: bool,
        depth: usize,
    ) -> Option<Vec<(String, Value)>> {
        let line = self.class_line(class)?;
        if self.sets_annotations() {
            return None;
        }
        let mut out: Vec<(String, Value)> = Vec::new();
        for c in line.iter().rev() {
            let module = self.snap.enums().record_def(c)?.module.clone();
            let notes = self.class_notes(c)?;
            for (name, v) in self.hints(c, &module, notes, extras, depth)? {
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some(held) => held.1 = v,
                    None => out.push((name, v)),
                }
            }
        }
        Some(out)
    }

    /// Whether some code writes to the annotations of what it has.
    fn sets_annotations(&self) -> bool {
        let changed = &self.snap.enums().class_changed_names;
        let written = |n: &str| changed.contains(n) || self.class_stores.contains(n);
        written("__annotations__") || written("__no_type_check__")
    }

    fn hints(
        &mut self,
        owner: &str,
        module: &str,
        notes: Vec<(&str, &Expr)>,
        extras: bool,
        depth: usize,
    ) -> Option<Vec<(String, Value)>> {
        let parsed = self.snap.parsed_module(module)?;
        let unbound = names_for_checkers(parsed);
        let all = if extras { ", include_extras=True" } else { "" };
        let mut out = Vec::new();
        for (name, note) in notes {
            let (mut e, mut text) = (note, &parsed.text[note.range()]);
            let written;
            if let Expr::StringLiteral(s) = note {
                text = s.value.to_str();
                written = crate::languages::python::nesting::parse_expression(text)?;
                e = written.expr();
            }
            let mut names = NamesOfNote::default();
            names.visit_expr(e);
            if names.other {
                return None;
            }
            let mut frame = self.module_frame(module, parsed);
            for n in &names.names {
                // One that is not there is an error.
                let there = matches!(n, Expr::Name(n) if !unbound.contains(&n.id.as_str()));
                if !there || !matches!(self.eval(&mut frame, n, depth), Ok(Some(_))) {
                    return None;
                }
            }
            let v = match e {
                Expr::NoneLiteral(_) => self.type_value(&Value::None),
                Expr::Name(_) | Expr::Attribute(_) => {
                    match self.eval(&mut frame, e, depth).ok()?? {
                        Value::None => self.type_value(&Value::None),
                        v @ Value::Class(_) => Some(v),
                        _ => None,
                    }
                }
                _ => None,
            };
            let label = format!("{HINTS}({owner}{all})['{name}']");
            let v = v.or_else(|| self.environment_name(&label, text))?;
            out.push((name.to_owned(), v));
        }
        Some(out)
    }

    fn full_arg_spec(&mut self, v: &Value, mut params: Vec<Param>, depth: usize) -> Val {
        // getfullargspec keeps the bound first parameter.
        if let Value::Func(f) = v
            && f.bound.is_some()
        {
            match self.def_params(f, depth) {
                Ok(p) => params = p,
                Err(why) => return self.unknown(why),
            }
        }
        // The annotations are not evaluated: one value from outside, the
        // same while their text is.
        let mut notes: Vec<String> = params
            .iter()
            .filter_map(|p| Some(format!("{}: {}", p.0, p.3.as_ref()?)))
            .collect();
        let mut of = v.to_string();
        if let Value::Func(f) = v {
            of = f.symbol.clone();
            if let Some((def, _, module)) = self.snap.function(&f.symbol)
                && let Some(r) = &def.returns
            {
                notes.push(format!("-> {}", &module.text[r.range()]));
            }
        }
        let annotations = if notes.is_empty() {
            Value::dict(Vec::new())
        } else {
            let named = format!("inspect.getfullargspec({of}).annotations");
            self.environment_name(&named, &notes.join(", "))?
        };
        let mut args = Vec::new();
        let mut defaults = Vec::new();
        let mut kwonly = Vec::new();
        let mut kwdefaults = Vec::new();
        let (mut varargs, mut varkw) = (Value::None, Value::None);
        for (n, k, d, _) in params {
            let d = match d {
                Some(None) => return self.unknown("the default is not a literal or a constant"),
                other => other.flatten(),
            };
            match k {
                0 | 1 => {
                    args.push(Value::str(&n));
                    defaults.extend(d);
                }
                2 => varargs = Value::str(&n),
                3 => {
                    kwonly.push(Value::str(&n));
                    if let Some(d) = d {
                        kwdefaults.push((Value::str(&n), d));
                    }
                }
                _ => varkw = Value::str(&n),
            }
        }
        let fields = [
            ("args", Value::list(args)),
            ("varargs", varargs),
            ("varkw", varkw),
            (
                "defaults",
                if defaults.is_empty() {
                    Value::None
                } else {
                    Value::tuple(defaults)
                },
            ),
            ("kwonlyargs", Value::list(kwonly)),
            (
                "kwonlydefaults",
                if kwdefaults.is_empty() {
                    Value::None
                } else {
                    Value::dict(kwdefaults)
                },
            ),
            ("annotations", annotations),
        ];
        Some(Value::Object(Rc::new(Object {
            class: "inspect.FullArgSpec".into(),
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
        })))
    }
}
