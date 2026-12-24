//! `inspect.signature` and `inspect.getfullargspec` of functions and
//! classes of the analyzed code: parameter names, kinds and defaults come
//! from the source; annotations are not evaluated (unknown).

use super::*;
use crate::languages::python::value::{EnumKind, EnumMember, Object, ObjectKind};
use crate::languages::python::watch::Tracked;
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
    matches!(
        full,
        "inspect._empty" | "inspect.Parameter.empty" | "inspect.Signature.empty"
    )
    .then(empty)
}

fn empty() -> Value {
    Value::Class("inspect._empty".into())
}

/// One parameter: (name, kind index, default: absent / known / unknown,
/// the text of its annotation).
type Param = (String, usize, Option<Option<Value>>, Option<String>);

impl Interp<'_> {
    /// The parameters of a def of the snapshot, as CPython's signature lists
    /// them, or why they are not known.
    fn def_params(&mut self, f: &value::FuncVal, depth: usize) -> Result<Vec<Param>, String> {
        if f.lambda.is_some() || !f.partial.is_empty() || !f.partial_kwargs.is_empty() {
            return Err(
                "the signature of a lambda or partial is outside the simulation subset".into(),
            );
        }
        let Some((def, _, _)) = self.snap.function(&f.symbol) else {
            return Err("the signature of this callable is outside the simulation subset".into());
        };
        if !f.raw
            && def
                .decorator_list
                .iter()
                .any(|d| !is_method_kind_decorator(&d.expression))
        {
            return Err(
                "the signature of a decorated function is outside the simulation subset".into(),
            );
        }
        let module = self
            .snap
            .module_of(&f.symbol)
            .unwrap_or_default()
            .to_owned();
        let p = &def.parameters;
        let mut out = Vec::new();
        let note = |p: &ast::Parameter| {
            let text = &self.snap.parsed_module(&module)?.text;
            Some(text[p.annotation.as_ref()?.range()].to_owned())
        };
        let default = |pd: &ast::ParameterWithDefault| -> Option<Option<Value>> {
            let d = pd.default.as_deref()?;
            let name = pd.parameter.name.id.as_str();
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
                let mut params = self.def_params(f, depth)?;
                if f.bound.is_some() {
                    if params.first().is_none_or(|p| p.1 > 1) {
                        return Err("a bound method without a first parameter".into());
                    }
                    params.remove(0);
                }
                Ok(params)
            }
            Value::Class(c) => {
                let def = self
                    .snap
                    .enums()
                    .record_def(c)
                    .cloned()
                    .ok_or("the signature of this class is outside the simulation subset")?;
                if def.opaque.is_some()
                    || def.kind != crate::languages::python::enums::RecordKind::Plain
                    || def.multiple_bases
                    || self.snap.enums().find_method(c, "__new__").is_some()
                    || self.snap.enums().find_method(c, "__call__").is_some()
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

    /// `inspect.signature(f)` and `inspect.getfullargspec(f)`.
    pub(super) fn signature_call(
        &mut self,
        name: &str,
        args: &[Value],
        kwargs: &[(String, Value)],
        depth: usize,
    ) -> Val {
        let flags = kwargs.iter().all(|(_, v)| matches!(v, Value::Bool(_)));
        let ([v], true) = (args, flags) else {
            return self.unknown(format!(
                "{name}() with these arguments is outside the simulation subset"
            ));
        };
        // A callable from outside the analyzed code: its signature is a
        // value from outside.
        if matches!(v, Value::Object(o) if value::is_placeholder(&o.class)) {
            let args: Vec<Val> = args.iter().cloned().map(Some).collect();
            let kwargs: Vec<(String, Val)> = kwargs
                .iter()
                .map(|(n, v)| (n.clone(), Some(v.clone())))
                .collect();
            return self.external_call(name, &args, &kwargs);
        }
        let params = match self.callable_params(v, depth) {
            Ok(p) => p,
            Err(why) => return self.unknown(why),
        };
        if name == "inspect.getfullargspec" {
            return self.full_arg_spec(v, params, depth);
        }
        let mut items = Vec::new();
        for (pname, k, default, annotated) in params {
            let obj = value::plain_object("inspect.Parameter");
            let Value::Object(o) = &obj else {
                unreachable!()
            };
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
            if annotated.is_some() {
                o.set_unknown("annotation", "annotations are not evaluated".into());
            } else {
                o.set("annotation", empty());
            }
            o.set("empty", empty());
            for (i, kname) in KINDS.iter().enumerate() {
                o.set(kname, kind(i));
            }
            items.push((Value::str(&pname), obj));
        }
        let sig = value::plain_object("inspect.Signature");
        if let Value::Object(o) = &sig {
            o.set("parameters", Value::dict(items));
            o.set("empty", empty());
            o.set_unknown("return_annotation", "annotations are not evaluated".into());
        }
        Some(sig)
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
            eq: true,
            order: true,
            fields: fields.iter().map(|(k, _)| (*k).to_owned()).collect(),
            unshown: Vec::new(),
            uncompared: Vec::new(),
            attrs: Tracked::new(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
            unresolved: false,
            unknown: Default::default(),
            custom: false,
        })))
    }
}
