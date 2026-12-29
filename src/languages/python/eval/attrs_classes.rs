//! What the methods `attrs` generates do with the options of its fields:
//! defaults computed from the object, converters and validators.

use super::*;
use crate::languages::python::enums::{
    AttrsHooks, BUILTIN_TYPES, FieldDef, FromSelf, OnSet, Written,
};

/// The library's validators that compare with one bound, named as the
/// functions of `operator`, and how their errors write that.
const BOUNDS: &[(&str, &str)] = &[("lt", "<"), ("le", "<="), ("ge", ">="), ("gt", ">")];

/// A field whose value a step works on.
#[derive(Clone, Copy)]
struct Place<'f> {
    /// The class of the object, and the one whose body has the field.
    class: &'f str,
    owner: Option<&'f str>,
    field: &'f FieldDef,
}

impl<'a> Interp<'a> {
    /// The expression at `w`.
    pub(super) fn written(&self, w: &Written) -> Option<&'a Expr> {
        let module = self.snap.parsed_module(&w.module)?;
        let range = TextRange::new(w.start.into(), w.end.into());
        find_expr(AnyNodeRef::from(&module.ast), range)
    }

    /// The value of `e`, a part of an option of a field, computed once as
    /// the class body is.
    fn option_value(&mut self, at: Place<'_>, module: &str, e: &Expr, depth: usize) -> R<Val> {
        let range = e.range();
        let name = format!("{}.{} option", at.class, at.field.name);
        let (start, end) = (u32::from(range.start()), u32::from(range.end()));
        self.class_value(&name, module, start, end, at.owner, depth)
    }

    /// The class whose body has `field`: `class` or a base.
    fn field_owner(&self, class: &str, field: &FieldDef) -> Option<String> {
        let enums = self.snap.enums();
        let line = enums.line_of(class)?;
        let has = |c: &&&str| {
            enums.record_def(c).is_some_and(|r| {
                r.body_names.contains(&field.name) && r.fields.iter().any(|f| f == field)
            })
        };
        // The furthest one: a class derived from it lists the field too.
        line.iter().rfind(has).map(|c| (*c).to_owned())
    }

    /// The default of `field` that is made from the object `obj`, which has
    /// what was set before it.
    pub(super) fn attrs_from_self(
        &mut self,
        class: &str,
        field: &FieldDef,
        from: &FromSelf,
        obj: &std::rc::Rc<value::Object>,
        depth: usize,
    ) -> R<Val> {
        let me = Some(Value::Object(obj.clone()));
        match from {
            FromSelf::Method(method) => {
                let owner = self.field_owner(class, field);
                let symbol = format!("{}.{method}", owner.as_deref().unwrap_or(class));
                let binding = Binding::Call {
                    args: vec![me],
                    kwargs: Vec::new(),
                };
                self.invoke(&symbol, binding, depth + 1)
            }
            FromSelf::Factory(w) => {
                let owner = self.field_owner(class, field);
                let at = Place {
                    class,
                    owner: owner.as_deref(),
                    field,
                };
                let Some(e) = self.written(w) else {
                    return Ok(None);
                };
                let Some(f) = self.option_value(at, &w.module, e, depth)? else {
                    return Ok(None);
                };
                self.call_value(&f, vec![me], Vec::new(), depth + 1)
            }
        }
    }

    /// `v` as the converter of `field` makes it.
    pub(super) fn attrs_converted(
        &mut self,
        class: &str,
        field: &FieldDef,
        v: Value,
        depth: usize,
    ) -> R<Val> {
        let Some(w) = field.hooks.as_ref().and_then(|h| h.converter.as_ref()) else {
            return Ok(Some(v));
        };
        let Some(e) = self.written(w) else {
            return Ok(None);
        };
        let owner = self.field_owner(class, field);
        let at = Place {
            class,
            owner: owner.as_deref(),
            field,
        };
        self.convert(at, &w.module, e, v, depth)
    }

    fn convert(
        &mut self,
        at: Place<'_>,
        module: &str,
        e: &'a Expr,
        v: Value,
        depth: usize,
    ) -> R<Val> {
        let items = |e: &'a Expr| match e {
            Expr::List(l) => Some(l.elts.as_slice()),
            Expr::Tuple(t) => Some(t.elts.as_slice()),
            _ => None,
        };
        let mut steps = items(e).unwrap_or_default();
        if let Expr::Call(c) = e
            && let Some(name) = self.snap.enums().attrs_name(module, &c.func)
        {
            match (
                name.as_str(),
                c.arguments.args.as_ref(),
                c.arguments.keywords.as_ref(),
            ) {
                ("converters.optional", [inner], []) => {
                    return match v {
                        Value::None => Ok(Some(v)),
                        v => self.convert(at, module, inner, v, depth),
                    };
                }
                ("converters.default_if_none", [default], []) => {
                    return match v {
                        Value::None => self.option_value(at, module, default, depth),
                        v => Ok(Some(v)),
                    };
                }
                ("converters.default_if_none", [], [k])
                    if k.arg.as_ref().is_some_and(|a| a.as_str() == "factory") =>
                {
                    let Value::None = v else {
                        return Ok(Some(v));
                    };
                    let Some(f) = self.option_value(at, module, &k.value, depth)? else {
                        return Ok(None);
                    };
                    return self.call_value(&f, Vec::new(), Vec::new(), depth + 1);
                }
                ("converters.pipe", steps_given, []) => steps = steps_given,
                ("Converter", ..) => {
                    return Ok(self.unknown("attrs Converter() is outside the simulation subset"));
                }
                _ => {}
            }
        }
        if !steps.is_empty() {
            let mut held = v;
            for step in steps {
                let Some(next) = self.convert(at, module, step, held, depth)? else {
                    return Ok(None);
                };
                held = next;
            }
            return Ok(Some(held));
        }
        // `int`, `str`, ... name nothing of the module.
        let Some(f) = self.option_value(at, module, e, depth)? else {
            return Ok(None);
        };
        self.call_value(&f, vec![Some(v)], Vec::new(), depth + 1)
    }

    /// Runs the validators of `field` on `v`, the value `obj` gets for it.
    /// `None` when what one of them does is not known.
    pub(super) fn attrs_checked(
        &mut self,
        class: &str,
        field: &FieldDef,
        obj: &std::rc::Rc<value::Object>,
        v: &Value,
        depth: usize,
    ) -> R<Option<()>> {
        let Some(hooks) = field.hooks.as_deref() else {
            return Ok(Some(()));
        };
        let owner = self.field_owner(class, field);
        let at = Place {
            class,
            owner: owner.as_deref(),
            field,
        };
        if let Some(w) = &hooks.validator {
            let Some(e) = self.written(w) else {
                return Ok(None);
            };
            if self.validate(at, &w.module, e, obj, v, depth)?.is_none() {
                return Ok(None);
            }
        }
        for method in &hooks.checks {
            let symbol = format!("{}.{method}", at.owner.unwrap_or(class));
            let args = self.given_to_validator(at, obj, v);
            let binding = Binding::Call {
                args,
                kwargs: Vec::new(),
            };
            if self.invoke(&symbol, binding, depth + 1)?.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(()))
    }

    /// What a validator is called with: the object, the `attrs.Attribute`
    /// of the field and the value.
    fn given_to_validator(
        &mut self,
        at: Place<'_>,
        obj: &std::rc::Rc<value::Object>,
        v: &Value,
    ) -> Vec<Val> {
        let of = at.owner.unwrap_or(at.class);
        let field = at.field;
        let attribute = self.external(&format!("attrs.fields({of}).{}", field.name));
        if let Some(Value::Object(a)) = &attribute {
            a.set("name", Value::str(&field.name));
            a.set("alias", Value::str(&field.parameter(true)));
            a.set("init", Value::Bool(!field.no_init));
            a.set("repr", Value::Bool(!field.no_repr));
            a.set("eq", Value::Bool(!field.no_compare));
            a.set("kw_only", Value::Bool(field.kw_only));
        }
        vec![Some(Value::Object(obj.clone())), attribute, Some(v.clone())]
    }

    /// Runs one validator, or the ones it is made of.
    fn validate(
        &mut self,
        at: Place<'_>,
        module: &str,
        e: &'a Expr,
        obj: &std::rc::Rc<value::Object>,
        v: &Value,
        depth: usize,
    ) -> R<Option<()>> {
        let all = match e {
            Expr::List(l) => Some(l.elts.as_slice()),
            Expr::Tuple(t) => Some(t.elts.as_slice()),
            _ => None,
        };
        if let Some(all) = all {
            for one in all {
                if self.validate(at, module, one, obj, v, depth)?.is_none() {
                    return Ok(None);
                }
            }
            return Ok(Some(()));
        }
        if let Expr::Call(c) = e
            && let Some(name) = self.snap.enums().attrs_name(module, &c.func)
            && let Some(name) = name.strip_prefix("validators.")
        {
            return self.library_validator(at, module, name, c, obj, v, depth);
        }
        let Some(f) = self.option_value(at, module, e, depth)? else {
            return Ok(None);
        };
        if self.is_outside(&f) {
            self.taken_unchecked(at);
            return Ok(Some(()));
        }
        let args = self.given_to_validator(at, obj, v);
        Ok(self
            .call_value(&f, args, Vec::new(), depth + 1)?
            .map(|_| ()))
    }

    /// A validator from outside, or one that asks about a value from there.
    fn taken_unchecked(&mut self, at: Place<'_>) {
        let class = at.class.rsplit('.').next().unwrap_or(at.class);
        self.notes.insert(format!(
            "the value given to {class}.{} is taken as one its validator lets through",
            at.field.name
        ));
    }

    /// `attrs.validators.NAME(...)` on `v`. Its errors have the message
    /// alone, without the attribute and the values that come with it.
    #[allow(clippy::too_many_arguments)]
    fn library_validator(
        &mut self,
        at: Place<'_>,
        module: &str,
        name: &str,
        call: &'a ast::ExprCall,
        obj: &std::rc::Rc<value::Object>,
        v: &Value,
        depth: usize,
    ) -> R<Option<()>> {
        let field = at.field.name.as_str();
        let (args, keywords) = (
            call.arguments.args.as_ref(),
            call.arguments.keywords.as_ref(),
        );
        match (name, args, keywords) {
            ("optional", [inner], []) => {
                return match v {
                    Value::None => Ok(Some(())),
                    v => self.validate(at, module, inner, obj, v, depth),
                };
            }
            ("and_", all, []) => {
                for one in all {
                    if self.validate(at, module, one, obj, v, depth)?.is_none() {
                        return Ok(None);
                    }
                }
                return Ok(Some(()));
            }
            _ if self.is_outside(v) => {}
            ("instance_of", [ty], []) => {
                let Some(ty) = self.option_value(at, module, ty, depth)? else {
                    return Ok(None);
                };
                let given = [v.clone(), ty.clone()];
                let is = match self.type_names(ty.clone()) {
                    Ok((names, outside)) => self.is_instance(v.clone(), names, outside)?.flatten(),
                    Err(why) => self.unknown(why),
                };
                return match is {
                    Some(is) if is.truthy() => Ok(Some(())),
                    Some(_) => {
                        let text = |me: &mut Self, v: &Value| me.str_of(v, true);
                        let (Some(shown), Some(wanted)) =
                            (text(self, &given[0])?, text(self, &given[1])?)
                        else {
                            return Ok(None);
                        };
                        let class = Value::Class(v.type_name().into());
                        let is = match v {
                            Value::Object(o) => format!("<class '{}'>", o.class),
                            _ => text(self, &class)?
                                .unwrap_or_else(|| format!("<class '{}'>", v.type_name())),
                        };
                        Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!(
                                "'{field}' must be {wanted} (got {shown} that is a {is})."
                            ),
                        })
                    }
                    None => Ok(None),
                };
            }
            ("in_", [options], []) => {
                let Some(options) = self.option_value(at, module, options, depth)? else {
                    return Ok(None);
                };
                let given = [options.clone(), v.clone()];
                let Some(held) = self.operator_call("contains", &given, depth)? else {
                    return Ok(None);
                };
                if held.truthy() {
                    return Ok(Some(()));
                }
                let (Some(shown), Some(all)) =
                    (self.str_of(v, true)?, self.str_of(&options, true)?)
                else {
                    return Ok(None);
                };
                return Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: format!("'{field}' must be in {all} (got {shown})"),
                });
            }
            (name, [bound], []) if let Some((_, sign)) = BOUNDS.iter().find(|b| b.0 == name) => {
                let Some(bound) = self.option_value(at, module, bound, depth)? else {
                    return Ok(None);
                };
                let given = [v.clone(), bound.clone()];
                let Some(held) = self.operator_call(name, &given, depth)? else {
                    return Ok(None);
                };
                if held.truthy() {
                    return Ok(Some(()));
                }
                let (Some(shown), Some(bound)) =
                    (self.str_of(v, false)?, self.str_of(&bound, false)?)
                else {
                    return Ok(None);
                };
                return Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: format!("'{field}' must be {sign} {bound}: {shown}"),
                });
            }
            ("min_len" | "max_len", [bound], []) => {
                let Some(bound) = self.option_value(at, module, bound, depth)? else {
                    return Ok(None);
                };
                let length = builtin_func("len");
                let Some(length) =
                    self.call_value(&length, vec![Some(v.clone())], Vec::new(), depth + 1)?
                else {
                    return Ok(None);
                };
                let (op, sign) = match name {
                    "min_len" => ("ge", ">="),
                    _ => ("le", "<="),
                };
                let given = [length.clone(), bound.clone()];
                let Some(held) = self.operator_call(op, &given, depth)? else {
                    return Ok(None);
                };
                if held.truthy() {
                    return Ok(Some(()));
                }
                let (Some(is), Some(bound)) =
                    (self.str_of(&length, false)?, self.str_of(&bound, false)?)
                else {
                    return Ok(None);
                };
                return Err(Abort::Raise {
                    exc: "ValueError".into(),
                    msg: format!("Length of '{field}' must be {sign} {bound}: {is}"),
                });
            }
            ("deep_iterable", [each, ..], _) if matches!(v, Value::List(_) | Value::Tuple(_)) => {
                if let Some(own) = args.get(1)
                    && self.validate(at, module, own, obj, v, depth)?.is_none()
                {
                    return Ok(None);
                }
                let items = match v {
                    Value::List(l) => l.borrow().iter().cloned().collect::<Vec<_>>(),
                    Value::Tuple(t) => t.to_vec(),
                    _ => Vec::new(),
                };
                for x in &items {
                    if self.validate(at, module, each, obj, x, depth)?.is_none() {
                        return Ok(None);
                    }
                }
                if !keywords.is_empty() {
                    self.taken_unchecked(at);
                }
                return Ok(Some(()));
            }
            _ => {}
        }
        self.taken_unchecked(at);
        Ok(Some(()))
    }

    /// `attrs.evolve`, `attrs.asdict`, `attrs.astuple` and `attrs.has` for
    /// classes of the analyzed code; others are calls outside it.
    pub(super) fn attrs_function(
        &mut self,
        name: &str,
        args: Vec<Value>,
        kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        let snap = self.snap;
        let of = |class: &str| {
            let def = snap.enums().record_def(class)?;
            (def.attrs && def.opaque.is_none()).then_some(def)
        };
        let what = name.rsplit('.').next().unwrap_or(name);
        let flag = |name: &str| kwargs.iter().find(|(k, _)| k == name).map(|(_, v)| v);
        match (what, args.as_slice()) {
            ("has", [Value::Class(c)]) if kwargs.is_empty() && of(c).is_some() => {
                return Ok(Some(Value::Bool(true)));
            }
            ("has", [Value::Class(c)]) if kwargs.is_empty() && BUILTIN_TYPES.contains(&&**c) => {
                return Ok(Some(Value::Bool(false)));
            }
            ("evolve", [Value::Object(o)]) if let Some(def) = of(&o.class) => {
                let mut given: Vec<(String, Val)> =
                    kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
                for f in def.fields.iter().filter(|f| !f.no_init) {
                    let name = f.parameter(true);
                    if given.iter().any(|(k, _)| *k == name) {
                        continue;
                    }
                    let Some(v) = self.get_attribute(&args[0], &f.name, depth)?.flatten() else {
                        return Ok(None);
                    };
                    given.push((name, Some(v)));
                }
                return self.construct(&o.class, Vec::new(), given, depth);
            }
            ("asdict" | "astuple", [v @ Value::Object(o)])
                if of(&o.class).is_some()
                    && kwargs.iter().all(|(k, v)| {
                        k == "recurse" && v.truthy() || k == "retain_collection_types"
                    }) =>
            {
                let keeps = flag("retain_collection_types")
                    .map_or(name.starts_with("attrs."), Value::truthy);
                let into = match what {
                    "asdict" => stdlib::Plain::AttrsDict { keeps },
                    _ => stdlib::Plain::AttrsTuple { keeps },
                };
                return self.as_plain(v, into, 0);
            }
            _ => {}
        }
        let given: Vec<Val> = args.into_iter().map(Some).collect();
        let named: Vec<(String, Val)> = kwargs.into_iter().map(|(k, v)| (k, Some(v))).collect();
        Ok(self.external_call(name, &given, &named))
    }

    /// What `attrs` does with a value assigned to the attribute `name` of
    /// an object made before: the value to store, `Some(None)` when that is
    /// not known, `None` when the class does nothing with it.
    pub(super) fn attrs_assigned(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        name: &str,
        v: &Value,
        depth: usize,
    ) -> R<Option<Val>> {
        let snap = self.snap;
        let Some(def) = snap.enums().record_def(&o.class).filter(|d| d.attrs) else {
            return Ok(None);
        };
        let Some(field) = def.fields.iter().find(|f| f.name == name) else {
            return Ok(None);
        };
        let hooks: Option<&AttrsHooks> = field.hooks.as_deref();
        let does = match hooks.and_then(|h| h.on_set) {
            Some(own) => own,
            None if def.on_set => OnSet::Both,
            None => return Ok(None),
        };
        let mut v = v.clone();
        if does == OnSet::Frozen {
            return Err(Abort::Raise {
                exc: "FrozenAttributeError".into(),
                msg: "can't set attribute".into(),
            });
        }
        if matches!(does, OnSet::Convert | OnSet::Both) {
            match self.attrs_converted(&o.class, field, v, depth)? {
                Some(made) => v = made,
                None => return Ok(Some(None)),
            }
        }
        if matches!(does, OnSet::Validate | OnSet::Both)
            && self.attrs_checked(&o.class, field, o, &v, depth)?.is_none()
        {
            return Ok(Some(None));
        }
        Ok(Some(Some(v)))
    }
}
