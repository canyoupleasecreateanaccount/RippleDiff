//! Classes whose constructor is outside the analyzed code and sets the
//! fields the class body declares (pydantic models), built from a mapping:
//! `Model(**row)`, `Model.model_validate(row)`.

use super::validation::{KIND, Made, Problem, Site, named};
use super::*;
use crate::languages::python::enums::models::{Does, Mode, ModelDef, ModelField, Setting};
use crate::languages::python::enums::{FieldDefault, Written};
use crate::languages::python::library;

/// The base classes of pydantic models.
pub(super) const PYDANTIC: &[&str] = &["pydantic.BaseModel", "pydantic.main.BaseModel"];

impl Interp<'_> {
    /// The base class outside the analyzed code whose constructor got a
    /// mapping from outside (`Model(**row)`) for `o`, when the class body
    /// declares a field `name`: the mapping may have it, so what the body
    /// gives it is not what the object has.
    pub(super) fn spread_field(&self, o: &value::Object, name: &str) -> Option<String> {
        let base = value::outside_init_keyword(o, SPREAD)?;
        let enums = self.snap.enums();
        let bases = enums.record_def(&o.class).map(|r| &r.bases[..]);
        std::iter::once(o.class.as_str())
            .chain(bases.unwrap_or_default().iter().map(String::as_str))
            .any(|c| self.declares_field(c, name))
            .then_some(base)
    }

    /// Whether the body of the class `class` has `name: T` or `name: T = x`
    /// for a `T` other than `ClassVar`.
    fn declares_field(&self, class: &str, name: &str) -> bool {
        let find = || {
            let (_, body) = self.written_body(class)?;
            let of_class = |ann: &Expr| {
                let named = match ann {
                    Expr::Subscript(s) => &s.value,
                    other => other,
                };
                dotted(named).is_some_and(|p| p.last() == Some(&"ClassVar"))
            };
            body.iter().find_map(|s| match s {
                Stmt::AnnAssign(a) if matches!(a.target.as_ref(), Expr::Name(n) if n.id.as_str() == name) => {
                    Some(!of_class(&a.annotation))
                }
                _ => None,
            })
        };
        !name.starts_with('_') && find().unwrap_or(false)
    }

    /// The statements of the body of `class`, with their module.
    fn written_body(&self, class: &str) -> Option<(&ParsedModule, Vec<&Stmt>)> {
        let rec = self.snap.enums().record_def(class)?;
        let path = class.strip_prefix(&format!("{}.", rec.module))?;
        let module = self.snap.parsed_module(&rec.module)?;
        let mut body = super::super::effective_body(&module.ast.body);
        for part in path.split('.') {
            let c = body.iter().find_map(|s| match s {
                Stmt::ClassDef(c) if c.name.id.as_str() == part => Some(c),
                _ => None,
            })?;
            body = c.body.iter().collect();
        }
        Some((module, body))
    }

    /// The fields and options in the body of a model, as text.
    fn model_text(&self, class: &str) -> Option<String> {
        let (module, body) = self.written_body(class)?;
        let says = |s: &&&Stmt| {
            matches!(s, Stmt::Assign(_) | Stmt::AnnAssign(_))
                || matches!(s, Stmt::ClassDef(c) if c.name.id.as_str() == "Config")
        };
        let words = body.iter().filter(says).flat_map(|s| {
            let text = &module.text[s.range()];
            text.split_whitespace().chain(["\n"])
        });
        Some(words.collect::<Vec<_>>().join(" "))
    }
}

/// Hidden attribute of a model: the names of the fields it was given.
const GIVEN: &str = "(fields set)";

/// What the constructor of a model is given.
pub(super) enum Data {
    /// By name, and a mapping from outside with the rest.
    Names(Vec<(String, Value)>, Option<std::rc::Rc<value::Object>>),
    /// An object whose attributes are read (`from_attributes`).
    Attributes(Value),
}

impl<'a> Interp<'a> {
    /// What makes `class` a model whose fields are all known.
    pub(super) fn model_def(&self, class: &str) -> Option<&'a ModelDef> {
        self.snap.enums().record_def(class)?.model.as_deref()
    }

    /// Whether `name` is a field of the model `class`: pydantic takes it out
    /// of the class, which has no attribute of that name.
    pub(super) fn taken_as_field(&self, class: &str, name: &str) -> bool {
        self.model_def(class)
            .is_some_and(|m| m.field(name).is_some())
    }

    /// The names of the fields `o` was given.
    pub(super) fn fields_given(&self, o: &value::Object) -> Option<Vec<Value>> {
        match o.get(GIVEN)? {
            Value::Set(s, _) => Some(s.borrow().clone()),
            _ => None,
        }
    }

    /// The errors a `ValidationError` holds, for the model around it.
    pub(super) fn problems_of(&self, o: &value::Object) -> Option<Vec<Problem>> {
        const KINDS: &[&str] = &["value_error", "assertion_error", "missing"];
        let Value::List(all) = o.get("_errors")? else {
            return None;
        };
        let one = |v: &Value| {
            let Value::Dict(d) = v else { return None };
            let of = |name: &str| {
                let d = d.borrow();
                let held = d.iter().find(|(k, _)| as_str(k) == Some(name));
                held.map(|(_, v)| v.clone())
            };
            let kind = of("type")?;
            let kind = as_str(&kind)?;
            let known = KINDS.iter().find(|k| **k == kind);
            let Value::Tuple(loc) = of("loc")? else {
                return None;
            };
            let mut p = Problem::new(known.copied().unwrap_or(""), "", &of("input")?);
            if known.is_none() {
                p.ctx.push((KIND, Value::str(kind)));
            }
            p.loc = loc.to_vec();
            p.msg = of("msg")?;
            if let Some(Value::Dict(ctx)) = of("ctx") {
                p.more = ctx.borrow().clone();
            }
            Some(p)
        };
        all.borrow().iter().map(one).collect()
    }

    /// The `ValidationError` with `problems`, raised.
    fn refuse_model(
        &mut self,
        title: &str,
        either: bool,
        problems: Vec<Problem>,
        depth: usize,
    ) -> R<Val> {
        let mut told = Vec::new();
        let mut shown = Vec::new();
        for (i, p) in problems.into_iter().enumerate() {
            let place: Vec<String> = p.loc.iter().filter_map(value::to_str).collect();
            let msg = value::to_str(&p.msg).filter(|_| !is_placeholder_value(&p.msg));
            shown.push(format!(
                "{}{}",
                match place.is_empty() {
                    true => String::new(),
                    false => format!("{}: ", place.join(".")),
                },
                msg.as_deref().unwrap_or("...")
            ));
            // Which of the texts it is depends on the version.
            let (kind, msg) = match either {
                true => {
                    let of = format!("pydantic.ValidationError.errors()[{i}]");
                    let kind = self.external(&format!("{of}['type']"));
                    let msg = self.external(&format!("{of}['msg']"));
                    let (Some(kind), Some(msg)) = (kind, msg) else {
                        return Ok(None);
                    };
                    (kind, msg)
                }
                false => (p.kind_value(), p.msg.clone()),
            };
            let mut one = vec![
                (Value::str("type"), kind),
                (Value::str("loc"), Value::tuple(p.loc.clone())),
                (Value::str("msg"), msg),
                (Value::str("input"), p.input.clone()),
            ];
            let ctx = p.context();
            if !ctx.is_empty() && !either {
                one.push((Value::str("ctx"), Value::dict(ctx)));
            }
            told.push(Value::dict(one));
        }
        let args = vec![Some(Value::str(title)), Some(Value::list(told))];
        let Some(error) = self.construct(library::MODEL_ERROR, args, Vec::new(), depth + 1)? else {
            return Ok(None);
        };
        let exc = library::MODEL_ERROR.to_owned();
        let msg = shown.join("; ");
        self.user_raise = Some((exc.clone(), msg.clone(), Some(error)));
        self.code_raise = Some((exc.clone(), msg.clone()));
        if self.handlers == 0 {
            self.own_raise = Some((exc.clone(), msg.clone()));
        }
        Err(Abort::Raise { exc, msg })
    }

    /// The native functions of the module `_pydantic` of the library.
    /// `None` for another function.
    pub(super) fn model_native(
        &mut self,
        symbol: &str,
        binding: &Binding,
        depth: usize,
    ) -> Option<R<Val>> {
        let name = symbol.strip_prefix("_pydantic.")?;
        let Binding::Call { args, kwargs } = binding else {
            return None;
        };
        if !matches!(
            name,
            "BaseModel.__init__"
                | "_validated"
                | "_built"
                | "_given"
                | "_more"
                | "_either"
                | "_dumped"
                | "_copied"
                | "_items"
                | "_state"
                | "_shown"
        ) {
            return None;
        }
        if name == "BaseModel.__init__" {
            let [Some(Value::Object(o)), rest @ ..] = args.as_slice() else {
                return None;
            };
            if !rest.is_empty() {
                // The error Python gives for it.
                return None;
            }
            return Some(self.model_init(o, kwargs, depth));
        }
        let mut given = Vec::new();
        for a in args {
            match a {
                Some(v) => given.push(v.clone()),
                None => return Some(Ok(None)),
            }
        }
        Some(self.model_call(name, given, depth))
    }

    fn model_call(&mut self, name: &str, args: Vec<Value>, depth: usize) -> R<Val> {
        let object = match args.first() {
            Some(Value::Object(o)) => Some(o.clone()),
            _ => None,
        };
        match (name, object, args.as_slice()) {
            ("_validated", _, [Value::Class(c), data, attributes, context]) => {
                let Some(def) = self.model_def(c) else {
                    return Ok(self.unknown(format!("{c} is no model with known fields")));
                };
                let reads = match attributes {
                    Value::None => def.flag("from_attributes") || def.flag("orm_mode"),
                    v => v.truthy(),
                };
                let context = Some(context.clone());
                let saved = std::mem::replace(&mut self.validation_context, context);
                let made = self.model_of(c, data.clone(), reads, depth);
                self.validation_context = saved;
                match made? {
                    Some(Ok(v)) => Ok(Some(v)),
                    Some(Err(problems)) => {
                        let title = self.model_title(c);
                        self.refuse_model(&title, def.either, problems, depth)
                    }
                    None => Ok(None),
                }
            }
            ("_built", _, [Value::Class(c), given, values]) => {
                self.model_built(c, given, values, depth)
            }
            ("_given", Some(o), _) => Ok(Some(match o.get(GIVEN) {
                Some(v) => v,
                None => Value::Set(std::rc::Rc::new(Tracked::new(Vec::new())), false),
            })),
            ("_either", Some(o), _) => {
                let either = self.model_def(&o.class).is_none_or(|d| d.either);
                Ok(Some(Value::Bool(either)))
            }
            ("_more", Some(o), _) => {
                let Some(def) = self.model_def(&o.class) else {
                    return Ok(None);
                };
                if def.extra() != "allow" {
                    return Ok(Some(Value::None));
                }
                let more = self.model_pairs(&o, def)?;
                Ok(more.map(|(_, more)| named(&more)))
            }
            ("_items", Some(o), _) => {
                let Some(def) = self.model_def(&o.class) else {
                    return Ok(None);
                };
                let pairs = self.model_pairs(&o, def)?;
                Ok(pairs.map(|(own, more)| {
                    let all = own.into_iter().chain(more);
                    Value::list(
                        all.map(|(k, v)| Value::tuple(vec![Value::str(&k), v]))
                            .collect(),
                    )
                }))
            }
            ("_state", Some(o), _) => {
                if let Some(why) = value::first_unknown_attr(&args[0]) {
                    return Ok(self.unknown(why));
                }
                let attrs = o.attrs.borrow().clone();
                let shown = attrs.into_iter().filter(|(k, _)| !value::is_hidden(k));
                Ok(Some(named(&shown.collect::<Vec<_>>())))
            }
            ("_shown", Some(o), _) => self.model_shown(&o, depth),
            ("_copied", Some(o), [_, update, deep]) => self.model_copied(&o, update, deep),
            ("_dumped", Some(o), [_, mode, include, exclude, by_alias, Value::Tuple(without)]) => {
                let how = Dump {
                    json: as_str(mode) == Some("json"),
                    by_alias: by_alias.truthy(),
                    without: std::array::from_fn(|i| without.get(i).is_some_and(Value::truthy)),
                };
                self.model_dumped(&o, &o.class, how, include, exclude, depth)
            }
            _ => Ok(self.unknown(format!(
                "a call of {name} of a pydantic model is not known here"
            ))),
        }
    }

    /// The name errors give the model.
    fn model_title(&self, class: &str) -> String {
        class.rsplit('.').next().unwrap_or(class).to_owned()
    }

    /// `BaseModel.__init__(o, **kwargs)`.
    fn model_init(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        kwargs: &[(String, Val)],
        depth: usize,
    ) -> R<Val> {
        let class = o.class.clone();
        let Some(def) = self.model_def(&class) else {
            return Ok(self.unknown(format!("{class} is no model with known fields")));
        };
        let mut names: Vec<(String, Value)> = Vec::new();
        let mut rest = None;
        for (k, v) in kwargs {
            let Some(v) = v else {
                let why = self.reason.clone().unwrap_or_default();
                return Ok(self.unknown(format!(
                    "the value given to {}.{k} is not known ({why})",
                    self.model_title(&class)
                )));
            };
            match (k.as_str(), v) {
                (SPREAD, Value::Object(m)) => rest = Some(m.clone()),
                (SPREAD, _) => {
                    return Ok(self.unknown("what is given to a model with ** is not known"));
                }
                _ => names.push((k.clone(), v.clone())),
            }
        }
        match self.model_filled(o, def, Data::Names(names, rest), depth)? {
            Some(Ok(_)) => Ok(Some(Value::None)),
            Some(Err(problems)) => {
                let title = self.model_title(&class);
                self.refuse_model(&title, def.either, problems, depth)
            }
            None => Ok(None),
        }
    }

    /// `v` as a model of the class `class`: an object of it as it is, one
    /// made from a mapping, or from the attributes of another object.
    pub(super) fn model_of(
        &mut self,
        class: &str,
        v: Value,
        reads_attributes: bool,
        depth: usize,
    ) -> Made {
        let enums = self.snap.enums();
        let (Some(def), Some(record)) = (self.model_def(class), enums.record_def(class)) else {
            return Ok(None);
        };
        if let Value::Object(o) = &v
            && !value::is_placeholder(&o.class)
            && (o.class == class
                || (enums.record_def(&o.class)).is_some_and(|r| r.bases.iter().any(|b| b == class)))
        {
            return Ok(Some(Ok(v)));
        }
        let mut names = Vec::new();
        let data = match &v {
            Value::Dict(d) => {
                for (k, v) in d.borrow().iter() {
                    match as_str(k) {
                        Some(k) => names.push((k.to_owned(), v.clone())),
                        None if def.extra() == "ignore" => {}
                        None => {
                            return Ok(self
                                .unknown("a mapping given to a model has a key that is no text")
                                .map(Ok));
                        }
                    }
                }
                Data::Names(names, None)
            }
            Value::Object(o) if self.is_outside(&v) => match reads_attributes {
                true => Data::Attributes(v.clone()),
                false => Data::Names(names, Some(o.clone())),
            },
            Value::Object(_) if reads_attributes => Data::Attributes(v.clone()),
            _ => {
                let short = self.model_title(class);
                let p = match reads_attributes {
                    true => Problem::new(
                        "model_attributes_type",
                        "Input should be a valid dictionary or object to extract fields from",
                        &v,
                    ),
                    false => Problem::new(
                        "model_type",
                        &format!("Input should be a valid dictionary or instance of {short}"),
                        &v,
                    )
                    .with("class_name", Value::str(&short)),
                };
                return Ok(Some(Err(vec![p])));
            }
        };
        // A constructor of its own is called with the keywords.
        let own = enums.find_method(class, "__init__");
        if own.is_some_and(|(s, _)| s != library::MODEL_INIT)
            && let Data::Names(names, rest) = data
        {
            let mut kwargs: Vec<(String, Val)> =
                names.into_iter().map(|(k, v)| (k, Some(v))).collect();
            kwargs.extend(rest.map(|m| (SPREAD.to_owned(), Some(Value::Object(m)))));
            let class = Value::Class(class.into());
            let made = self.call_value(&class, Vec::new(), kwargs, depth + 1);
            return match made {
                Err(Abort::Raise { ref exc, ref msg }) if exc == library::MODEL_ERROR => {
                    let held = self.exception_value(exc, msg);
                    match held {
                        Some(Value::Object(o)) if let Some(all) = self.problems_of(&o) => {
                            Ok(Some(Err(all)))
                        }
                        _ => Ok(made?.map(Ok)),
                    }
                }
                made => Ok(made?.map(Ok)),
            };
        }
        let o = self.blank_object(class, record);
        self.model_filled(&o, def, data, depth)
    }

    /// Sets the fields of `o` to what `data` gives them. The object, or
    /// what a validator of the whole model gave in its place.
    fn model_filled(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        def: &'a ModelDef,
        data: Data,
        depth: usize,
    ) -> Made {
        let class = o.class.clone();
        let mut data = data;
        let site = |field: &'a str, owner: &'a str| (field, owner);
        // The validators that see the data first, the last one first.
        for c in def.whole.iter().rev().filter(|c| c.mode == Mode::Before) {
            let given = match &data {
                Data::Names(names, None) => named(names),
                Data::Names(names, Some(rest)) if names.is_empty() => Value::Object(rest.clone()),
                Data::Names(..) => {
                    return Ok(self
                        .unknown(format!(
                            "what the validator {class}.{} gets is not known",
                            c.name
                        ))
                        .map(Ok));
                }
                Data::Attributes(v) => v.clone(),
            };
            let Does::Method(symbol, takes_class) = &c.does else {
                return Ok(None);
            };
            let mut args = Vec::new();
            if *takes_class {
                args.push(Some(Value::Class(class.as_str().into())));
            }
            args.push(Some(given.clone()));
            let takes = (self.snap.function(symbol)).map(|(d, _, _)| {
                let p = d.parameters.posonlyargs.len() + d.parameters.args.len();
                p > args.len()
            });
            if takes == Some(true) && !c.classic {
                let at = Site {
                    class: &class,
                    owner: &class,
                    field: "",
                    model: def,
                };
                args.push(self.validation_info(at, &[], depth)?);
            }
            let r = self.undecorated(symbol, args, Vec::new(), depth);
            let new = match self.refusal(&given, r)? {
                Some(Ok(v)) => v,
                Some(Err(all)) => return Ok(Some(Err(all))),
                None => return Ok(None),
            };
            data = match &new {
                Value::Dict(d) => {
                    let mut names = Vec::new();
                    for (k, v) in d.borrow().iter() {
                        match as_str(k) {
                            Some(k) => names.push((k.to_owned(), v.clone())),
                            None => {
                                return Ok(self
                                    .unknown(
                                        "a validator gave a mapping with a key that is no text",
                                    )
                                    .map(Ok));
                            }
                        }
                    }
                    Data::Names(names, None)
                }
                Value::Object(m) if self.is_outside(&new) => match data {
                    Data::Attributes(_) => Data::Attributes(new.clone()),
                    Data::Names(..) => Data::Names(Vec::new(), Some(m.clone())),
                },
                Value::Object(m) if m.class == class => return Ok(Some(Ok(new))),
                _ => {
                    let short = self.model_title(&class);
                    let msg = format!("Input should be a valid dictionary or instance of {short}");
                    let p = Problem::new("model_type", &msg, &new);
                    return Ok(Some(Err(vec![p.with("class_name", Value::str(&short))])));
                }
            };
        }
        let input = match &data {
            Data::Names(names, None) => named(names),
            Data::Names(names, Some(rest)) if names.is_empty() => Value::Object(rest.clone()),
            Data::Names(names, Some(_)) => named(names),
            Data::Attributes(v) => v.clone(),
        };
        let mut found: Vec<(String, Value)> = Vec::new();
        let mut set: Vec<Value> = Vec::new();
        let mut problems = Vec::new();
        let mut used: HashSet<String> = HashSet::default();
        let mut asked = 0;
        for field in &def.fields {
            let (name, owner) = site(&field.name, &field.owner);
            let at = Site {
                class: &class,
                owner,
                field: name,
                model: def,
            };
            let aliases = self.input_names(def, field, depth)?;
            let Some(aliases) = aliases else {
                return Ok(None);
            };
            used.extend(aliases.iter().cloned());
            let optional = !matches!(field.default, FieldDefault::Required);
            let given = match &data {
                Data::Names(names, rest) => {
                    let mut held = None;
                    for a in &aliases {
                        if let Some((_, v)) = names.iter().rfind(|(k, _)| k == a) {
                            held = Some(v.clone());
                            break;
                        }
                    }
                    match (held, rest) {
                        (Some(v), _) => Some(v),
                        (None, Some(m)) => {
                            match self.spread_param(&m.clone(), &aliases[0], optional, &mut asked) {
                                Some(Some(Some(v))) => Some(v),
                                Some(None) => None,
                                _ => return Ok(None),
                            }
                        }
                        (None, None) => None,
                    }
                }
                Data::Attributes(from) => {
                    let mut held = None;
                    for a in &aliases {
                        match self.attribute_given(from, a, depth)? {
                            Some(Some(v)) => {
                                held = Some(v);
                                break;
                            }
                            Some(None) => return Ok(None),
                            None => {}
                        }
                    }
                    held
                }
            };
            let v = match given {
                Some(v) => {
                    set.push(Value::str(name));
                    self.field_value(at, field, v, &found, depth)?
                }
                None => match self.field_default(at, field, &found, depth)? {
                    Some(Some(v)) => {
                        let checked = def.flag("validate_default")
                            || def.flag("validate_all")
                            || def.checks.iter().any(|c| {
                                c.always && c.fields.iter().any(|f| f == "*" || f == name)
                            })
                            || self.field_flag(field, "validate_default");
                        match checked {
                            true => self.field_value(at, field, v, &found, depth)?,
                            false => Some(Ok(v)),
                        }
                    }
                    Some(None) => {
                        let msg = "Field required";
                        Some(Err(vec![Problem::new("missing", msg, &input)]))
                    }
                    None => return Ok(None),
                },
            };
            match v {
                Some(Ok(v)) => found.push((name.to_owned(), v)),
                Some(Err(all)) => {
                    let place = Value::str(&aliases[0]);
                    problems.extend(all.into_iter().map(|p| p.below(place.clone())));
                }
                None => return Ok(None),
            }
        }
        if let Data::Names(names, _) = &data {
            for (k, v) in names.iter().filter(|(k, _)| !used.contains(k)) {
                match def.extra() {
                    "forbid" => {
                        let msg = "Extra inputs are not permitted";
                        let p = Problem::new("extra_forbidden", msg, v);
                        problems.push(p.below(Value::str(k)));
                    }
                    "allow" => {
                        set.push(Value::str(k));
                        found.push((k.clone(), v.clone()));
                    }
                    _ => {}
                }
            }
        }
        // `@root_validator` of pydantic 1 sees the values.
        for c in def
            .whole
            .iter()
            .filter(|c| c.classic && c.mode == Mode::After)
        {
            if !problems.is_empty() {
                break;
            }
            let Does::Method(symbol, _) = &c.does else {
                return Ok(None);
            };
            let given = named(&found);
            let args = vec![
                Some(Value::Class(class.as_str().into())),
                Some(given.clone()),
            ];
            let r = self.undecorated(symbol, args, Vec::new(), depth);
            match self.refusal(&given, r)? {
                Some(Ok(Value::Dict(d))) => {
                    found = (d.borrow().iter())
                        .filter_map(|(k, v)| Some((as_str(k)?.to_owned(), v.clone())))
                        .collect();
                }
                Some(Err(all)) => problems.extend(all),
                _ => return Ok(None),
            }
        }
        if !problems.is_empty() {
            return Ok(Some(Err(problems)));
        }
        for (name, v) in found {
            o.set(&name, v);
        }
        o.set(
            GIVEN,
            Value::Set(std::rc::Rc::new(Tracked::new(set)), false),
        );
        if self.private_set(o, def, depth)?.is_none() {
            return Ok(None);
        }
        let me = Some(Value::Object(o.clone()));
        let enums = self.snap.enums();
        if let Some((symbol, _)) = enums.find_method(&class, "model_post_init")
            && !symbol.starts_with("_pydantic.")
        {
            let context = Some(self.validation_context.clone().unwrap_or(Value::None));
            let kwargs = Vec::new();
            let binding = Binding::Call {
                args: vec![me.clone(), context],
                kwargs,
            };
            if self.after_fields(&symbol, o, binding, depth + 1)?.is_none() {
                return Ok(None);
            }
        }
        let mut whole = Value::Object(o.clone());
        for c in def
            .whole
            .iter()
            .filter(|c| !c.classic && c.mode == Mode::After)
        {
            let Does::Method(symbol, _) = &c.does else {
                return Ok(None);
            };
            let first = (self.snap.function(symbol))
                .and_then(|(d, _, _)| d.parameters.iter_non_variadic_params().next())
                .map(|p| p.parameter.name.to_string());
            let takes = (self.snap.function(symbol)).map_or(0, |(d, _, _)| {
                d.parameters.iter_non_variadic_params().count()
            });
            let mut args = Vec::new();
            if first.as_deref() == Some("cls") {
                args.push(Some(Value::Class(class.as_str().into())));
            }
            args.push(Some(whole.clone()));
            if takes > args.len() {
                let at = Site {
                    class: &class,
                    owner: &class,
                    field: "",
                    model: def,
                };
                args.push(self.validation_info(at, &[], depth)?);
            }
            let r = self.undecorated(symbol, args, Vec::new(), depth);
            whole = match self.refusal(&input, r)? {
                Some(Ok(v)) => v,
                other => return Ok(other),
            };
        }
        Ok(Some(Ok(whole)))
    }

    /// `from.name`, when it has one.
    fn attribute_given(&mut self, from: &Value, name: &str, depth: usize) -> R<Option<Val>> {
        self.handlers += 1;
        let r = self.get_attribute(from, name, depth);
        self.handlers -= 1;
        match r {
            Err(Abort::Raise { exc, .. }) if exc == "AttributeError" => Ok(None),
            Ok(None) => Ok(None),
            r => r,
        }
    }

    /// The names the constructor takes a field by, the first one being the
    /// one its errors have.
    fn input_names(
        &mut self,
        def: &ModelDef,
        field: &ModelField,
        depth: usize,
    ) -> R<Option<Vec<String>>> {
        let mut names = field.aliases.clone();
        if names.is_empty()
            && let Some(Setting::Code(w, owner)) = def.config.get("alias_generator")
        {
            let v = match self.written(w) {
                Some(e) => {
                    let range = e.range();
                    let (start, end) = (u32::from(range.start()), u32::from(range.end()));
                    let owner = Some(owner.as_str()).filter(|o| !o.is_empty());
                    let f =
                        self.class_value("alias_generator", &w.module, start, end, owner, depth)?;
                    match f {
                        Some(f) => {
                            let given = vec![Some(Value::str(&field.name))];
                            self.call_value(&f, given, Vec::new(), depth + 1)?
                        }
                        None => None,
                    }
                }
                None => None,
            };
            match v {
                Some(Value::Str(s)) => names.push(s.to_string()),
                _ => {
                    self.unknown(format!(
                        "the alias of the field {} is not known",
                        field.name
                    ));
                    return Ok(None);
                }
            }
        }
        if names.is_empty() || def.by_name() {
            names.push(field.name.clone());
        }
        Ok(Some(names))
    }

    /// Whether `Field(..., name=True)` says so for the field.
    fn field_flag(&self, field: &ModelField, name: &str) -> bool {
        matches!(
            self.field_option(field, name),
            Some(Expr::BooleanLiteral(b)) if b.value
        )
    }

    fn field_option(&self, field: &ModelField, name: &str) -> Option<&'a Expr> {
        let w = field.value.as_ref()?;
        let Expr::Call(c) = self.written(w)? else {
            return None;
        };
        let of = self.snap.enums().of_pydantic(&w.module, &c.func)?;
        let mut all = c.arguments.keywords.iter();
        let k = all.find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == name))?;
        (of == "Field").then_some(&k.value)
    }

    /// The default of a field: `Some(None)` for a required one, `None` when
    /// it is not known.
    fn field_default(
        &mut self,
        at: Site<'_>,
        field: &ModelField,
        found: &[(String, Value)],
        depth: usize,
    ) -> R<Option<Option<Value>>> {
        let short = self.model_title(at.class);
        let v = match &field.default {
            FieldDefault::Required => {
                // `x: Optional[int]` has the default None in pydantic 1.
                let optional = at.model.either && field.annotation.contains("Optional[");
                if optional {
                    self.notes.insert(format!(
                        "{short}.{} without a value is taken as None, as in pydantic 1",
                        field.name
                    ));
                }
                return Ok(Some(optional.then_some(Value::None)));
            }
            FieldDefault::Literal(l) => Some(Value::from_json_lit(l)),
            FieldDefault::Factory(name) => match self.symbol_value(name, true, depth)? {
                Some(Some(f)) => {
                    let args = match self.takes_positional(&f) {
                        Some(1) => vec![Some(named(found))],
                        _ => Vec::new(),
                    };
                    self.call_value(&f, args, Vec::new(), depth + 1)?
                }
                _ => None,
            },
            FieldDefault::Lambda { module, start, end } => {
                let w = Written {
                    module: module.clone(),
                    start: *start,
                    end: *end,
                };
                match self.written(&w) {
                    Some(Expr::Lambda(l)) if l.parameters.is_some() => {
                        let owner = Some(field.owner.as_str());
                        let f =
                            self.class_value(&field.name, module, *start, *end, owner, depth)?;
                        match f {
                            Some(f) => {
                                let args = vec![Some(named(found))];
                                self.call_value(&f, args, Vec::new(), depth + 1)?
                            }
                            None => None,
                        }
                    }
                    _ => self.lambda_default(module, *start, *end, depth)?,
                }
            }
            FieldDefault::Expr { module, start, end } => {
                let owner = Some(field.owner.as_str());
                match self.class_value(&field.name, module, *start, *end, owner, depth)? {
                    // Every object has its own copy of what can change.
                    Some(v) if self.is_copied(&v) => self.copy_value(&v, true, None)?,
                    v => v,
                }
            }
            FieldDefault::Opaque => None,
        };
        Ok(match v {
            Some(v) => Some(Some(v)),
            None => {
                let why = self.reason.clone().unwrap_or_default();
                self.unknown(format!(
                    "the default of {short}.{} is not known ({why})",
                    field.name
                ));
                None
            }
        })
    }

    fn is_copied(&self, v: &Value) -> bool {
        match v {
            Value::List(_) | Value::Dict(_) | Value::Set(_, false) => true,
            Value::Object(o) => self.model_def(&o.class).is_some_and(|d| !d.frozen()),
            _ => false,
        }
    }

    /// Sets the private attributes of `o` to their defaults.
    fn private_set(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        def: &'a ModelDef,
        depth: usize,
    ) -> R<Option<()>> {
        let class = o.class.clone();
        for field in &def.private {
            let at = Site {
                class: &class,
                owner: &field.owner,
                field: &field.name,
                model: def,
            };
            if let FieldDefault::Required = field.default {
                continue;
            }
            match self.field_default(at, field, &[], depth)? {
                Some(Some(v)) => o.set(&field.name, v),
                Some(None) => {}
                None => return Ok(None),
            }
        }
        Ok(Some(()))
    }

    /// `Model.model_construct(_fields_set, **values)`.
    fn model_built(&mut self, class: &str, given: &Value, values: &Value, depth: usize) -> R<Val> {
        let enums = self.snap.enums();
        let (Some(def), Some(record)) = (self.model_def(class), enums.record_def(class)) else {
            return Ok(self.unknown(format!("{class} is no model with known fields")));
        };
        let Value::Dict(values) = values else {
            return Ok(self.unknown("the values given to model_construct are not known"));
        };
        let values = values.borrow().clone();
        let value = |name: &str| {
            let held = values.iter().rfind(|(k, _)| as_str(k) == Some(name));
            held.map(|(_, v)| v.clone())
        };
        let o = self.blank_object(class, record);
        let mut set = Vec::new();
        let mut used: Vec<String> = Vec::new();
        for field in &def.fields {
            let Some(mut names) = self.input_names(def, field, depth)? else {
                return Ok(None);
            };
            names.push(field.name.clone());
            let held = names.iter().find_map(|n| value(n));
            used.extend(names);
            if let Some(v) = held {
                set.push(Value::str(&field.name));
                o.set(&field.name, v);
                continue;
            }
            let at = Site {
                class,
                owner: &field.owner,
                field: &field.name,
                model: def,
            };
            match self.field_default(at, field, &[], depth)? {
                Some(Some(v)) => o.set(&field.name, v),
                Some(None) => {}
                None => return Ok(None),
            }
        }
        if def.extra() == "allow" {
            for (k, v) in &values {
                if let Some(k) = as_str(k)
                    && !used.iter().any(|u| u == k)
                {
                    set.push(Value::str(k));
                    o.set(k, v.clone());
                }
            }
        }
        let set = match given {
            Value::None => Value::Set(std::rc::Rc::new(Tracked::new(set)), false),
            v => v.clone(),
        };
        o.set(GIVEN, set);
        if self.private_set(&o, def, depth)?.is_none() {
            return Ok(None);
        }
        Ok(Some(Value::Object(o)))
    }

    /// The fields of `o` that are set, and what it was given beside them.
    #[allow(clippy::type_complexity)]
    fn model_pairs(
        &mut self,
        o: &value::Object,
        def: &ModelDef,
    ) -> R<Option<(Vec<(String, Value)>, Vec<(String, Value)>)>> {
        if let Some((name, why)) = o.unknown.borrow().first() {
            let why = format!("attribute .{name} of a model is not known: {why}");
            self.unknown(why);
            return Ok(None);
        }
        let attrs = o.attrs.borrow().clone();
        let mut own = Vec::new();
        for f in &def.fields {
            if let Some((_, v)) = attrs.iter().find(|(k, _)| *k == f.name) {
                own.push((f.name.clone(), v.clone()));
            }
        }
        let more = match def.extra() {
            "allow" => (attrs.into_iter())
                .filter(|(k, _)| {
                    !value::is_hidden(k) && !k.starts_with('_') && def.field(k).is_none()
                })
                .collect(),
            _ => Vec::new(),
        };
        Ok(Some((own, more)))
    }

    /// The names and values the text of a model shows.
    fn model_shown(&mut self, o: &std::rc::Rc<value::Object>, depth: usize) -> R<Val> {
        let Some(def) = self.model_def(&o.class) else {
            return Ok(None);
        };
        let Some((own, more)) = self.model_pairs(o, def)? else {
            return Ok(None);
        };
        let hidden = |me: &Self, name: &str| {
            def.field(name).is_some_and(
                |f| matches!(me.field_option(f, "repr"), Some(Expr::BooleanLiteral(b)) if !b.value),
            )
        };
        let mut all: Vec<(String, Value)> = own
            .into_iter()
            .filter(|(k, _)| !hidden(self, k))
            .chain(more)
            .collect();
        let me = Value::Object(o.clone());
        for name in &def.computed {
            match self.get_attribute(&me, name, depth + 1)? {
                Some(Some(v)) => all.push((name.clone(), v)),
                _ => return Ok(None),
            }
        }
        let pairs = all
            .into_iter()
            .map(|(k, v)| Value::tuple(vec![Value::str(&k), v]));
        Ok(Some(Value::list(pairs.collect())))
    }

    fn model_copied(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        update: &Value,
        deep: &Value,
    ) -> R<Val> {
        let me = Value::Object(o.clone());
        let Some(made) = self.copy_value(&me, deep.truthy(), None)? else {
            return Ok(None);
        };
        let Value::Object(new) = &made else {
            return Ok(Some(made));
        };
        let mut set = self.fields_given(o).unwrap_or_default();
        match update {
            Value::None => {}
            Value::Dict(d) => {
                for (k, v) in d.borrow().iter() {
                    let Some(name) = as_str(k) else {
                        return Ok(self.unknown("a key of the update of a model is no text"));
                    };
                    new.set(name, v.clone());
                    if !set.iter().any(|x| as_str(x) == Some(name)) {
                        set.push(Value::str(name));
                    }
                }
            }
            _ => {
                return Ok(self.unknown("what a copy of a model is updated with is not known"));
            }
        }
        new.set(
            GIVEN,
            Value::Set(std::rc::Rc::new(Tracked::new(set)), false),
        );
        Ok(Some(made))
    }

    /// `o.name = v` for a model. `None` for an object of another class;
    /// `Some(false)` when what happens is not known.
    pub(super) fn model_assigned(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        name: &str,
        v: &Value,
        depth: usize,
    ) -> R<Option<bool>> {
        let Some(def) = self.model_def(&o.class) else {
            return Ok(None);
        };
        if name.starts_with('_') {
            return Ok(None);
        }
        let title = self.model_title(&o.class);
        let place = Value::str(name);
        let field = def.field(name);
        if def.frozen() || field.is_some_and(|f| self.field_flag(f, "frozen")) {
            let p = match def.frozen() {
                true => Problem::new("frozen_instance", "Instance is frozen", v),
                false => Problem::new("frozen_field", "Field is frozen", v),
            };
            if def.either {
                return Err(Abort::Raise {
                    exc: "TypeError".into(),
                    msg: format!("\"{title}\" is immutable and does not support item assignment"),
                });
            }
            self.refuse_model(&title, def.either, vec![p.below(place)], depth)?;
            return Ok(Some(false));
        }
        let Some(field) = field else {
            if def.extra() == "allow" {
                o.set(name, v.clone());
                return Ok(Some(true));
            }
            let (exc, msg) = (
                "ValueError".to_owned(),
                format!("\"{title}\" object has no field \"{name}\""),
            );
            self.user_raise = Some((exc.clone(), msg.clone(), None));
            return Err(Abort::Raise { exc, msg });
        };
        let mut v = v.clone();
        if def.flag("validate_assignment") {
            if def.whole.iter().any(|c| c.mode != Mode::After || c.classic) {
                self.unknown("what the validators of a whole model do with an assignment");
                return Ok(Some(false));
            }
            let class = o.class.clone();
            let at = Site {
                class: &class,
                owner: &field.owner,
                field: &field.name,
                model: def,
            };
            let Some((found, _)) = self.model_pairs(o, def)? else {
                return Ok(Some(false));
            };
            let found: Vec<_> = found.into_iter().filter(|(k, _)| k != name).collect();
            v = match self.field_value(at, field, v, &found, depth)? {
                Some(Ok(v)) => v,
                Some(Err(all)) => {
                    let all = all.into_iter().map(|p| p.below(place.clone())).collect();
                    self.refuse_model(&title, def.either, all, depth)?;
                    return Ok(Some(false));
                }
                None => return Ok(Some(false)),
            };
        }
        let old = o.get(name);
        o.set(name, v);
        let mut set = self.fields_given(o).unwrap_or_default();
        if !set.contains(&place) {
            set.push(place);
            o.set(
                GIVEN,
                Value::Set(std::rc::Rc::new(Tracked::new(set)), false),
            );
        }
        if def.flag("validate_assignment") {
            for c in &def.whole {
                let Does::Method(symbol, _) = &c.does else {
                    continue;
                };
                let me = Value::Object(o.clone());
                let r = self.undecorated(symbol, vec![Some(me.clone())], Vec::new(), depth);
                match self.refusal(&me, r)? {
                    Some(Ok(_)) => {}
                    Some(Err(all)) => {
                        if let Some(old) = old {
                            o.set(name, old);
                        }
                        self.refuse_model(&title, def.either, all, depth)?;
                        return Ok(Some(false));
                    }
                    None => return Ok(Some(false)),
                }
            }
        }
        Ok(Some(true))
    }

    /// `o.model_dump(...)`, `o` being taken as one of the class `class`.
    fn model_dumped(
        &mut self,
        o: &std::rc::Rc<value::Object>,
        class: &str,
        how: Dump,
        include: &Value,
        exclude: &Value,
        depth: usize,
    ) -> R<Val> {
        self.steps += 1;
        if depth > self.limits.max_depth {
            return Ok(self.unknown("models nested too deep"));
        }
        let me = Value::Object(o.clone());
        let def = match self.model_def(class) {
            Some(def) if !def.serializes => def,
            _ => return Ok(self.external_call("pydantic.BaseModel.model_dump", &[Some(me)], &[])),
        };
        let (Some(include), Some(exclude)) = (Chosen::of(include), Chosen::of(exclude)) else {
            return Ok(self.unknown("which fields model_dump writes is not known"));
        };
        let Some((own, more)) = self.model_pairs(o, def)? else {
            return Ok(None);
        };
        let set = self.fields_given(o);
        let [unset, defaults, none] = how.without;
        let mut out = Vec::new();
        let computed: Vec<(String, Value)> = {
            let mut all = Vec::new();
            for name in &def.computed {
                match self.get_attribute(&me, name, depth + 1)? {
                    Some(Some(v)) => all.push((name.clone(), v)),
                    _ => return Ok(None),
                }
            }
            all
        };
        let fields = own.len();
        for (i, (name, v)) in own.into_iter().chain(more).chain(computed).enumerate() {
            let field = def.field(&name).filter(|_| i < fields);
            let key = Value::str(&name);
            let (Some(inner), Some(left)) = (include.inside(&name), exclude.outside(&name)) else {
                continue;
            };
            if none && matches!(v, Value::None)
                || field.is_some_and(|f| self.field_flag(f, "exclude"))
                || unset
                    && !def.computed.contains(&name)
                    && set.as_ref().is_some_and(|s| !s.contains(&key))
            {
                continue;
            }
            if defaults && let Some(field) = field {
                let at = Site {
                    class,
                    owner: &field.owner,
                    field: &field.name,
                    model: def,
                };
                match self.field_default(at, field, &[], depth)? {
                    Some(Some(d)) => {
                        let same = self.operator_call("eq", &[v.clone(), d], depth)?;
                        match same {
                            Some(same) if same.truthy() => continue,
                            Some(_) => {}
                            None => return Ok(None),
                        }
                    }
                    Some(None) => {}
                    None => return Ok(None),
                }
            }
            let of = field.map_or("", |f| f.annotation.as_str());
            let module = field
                .and_then(|f| f.kind.as_ref())
                .map_or("", |k| k.module.as_str());
            let Some(v) = self.dumped(&v, (module, of), how, &inner, &left, depth + 1)? else {
                return Ok(None);
            };
            let mut key = name.clone();
            if how.by_alias
                && let Some(f) = field
            {
                key = match self.field_option(f, "serialization_alias") {
                    Some(Expr::StringLiteral(s)) => s.value.to_str().to_owned(),
                    _ => match self.field_option(f, "alias") {
                        Some(Expr::StringLiteral(s)) => s.value.to_str().to_owned(),
                        _ if def.config.contains_key("alias_generator") => {
                            match self.input_names(def, f, depth)? {
                                Some(names) => names[0].clone(),
                                None => return Ok(None),
                            }
                        }
                        _ => key,
                    },
                };
            }
            out.push((Value::str(&key), v));
        }
        Ok(Some(Value::dict(out)))
    }

    /// A value inside a model as `model_dump` writes it, for a field with
    /// the annotation `of`.
    fn dumped(
        &mut self,
        v: &Value,
        of: (&str, &str),
        how: Dump,
        include: &Value,
        exclude: &Value,
        depth: usize,
    ) -> R<Val> {
        self.steps += 1;
        let all = |me: &mut Self, items: &[Value]| -> R<Option<Vec<Value>>> {
            let mut out = Vec::with_capacity(items.len());
            for v in items {
                match me.dumped(v, of, how, &Value::None, &Value::None, depth + 1)? {
                    Some(v) => out.push(v),
                    None => return Ok(None),
                }
            }
            Ok(Some(out))
        };
        Ok(match v {
            Value::Object(o) if !value::is_placeholder(&o.class) => {
                if self.model_def(&o.class).is_some() {
                    // Of a class derived from the one of the field, what
                    // that has.
                    let class = self.class_of_field(of, &o.class);
                    return self.model_dumped(o, &class, how, include, exclude, depth);
                }
                if o.kind == value::ObjectKind::Dataclass && !o.has_unknown() {
                    let mut out = Vec::new();
                    for name in &o.fields {
                        let Some(v) = o.get(name) else { continue };
                        match self.dumped(
                            &v,
                            ("", ""),
                            how,
                            &Value::None,
                            &Value::None,
                            depth + 1,
                        )? {
                            Some(v) => out.push((Value::str(name), v)),
                            None => return Ok(None),
                        }
                    }
                    return Ok(Some(Value::dict(out)));
                }
                match how.json {
                    true => self.json_form(v),
                    false => Some(v.clone()),
                }
            }
            Value::List(l) => {
                let items = l.borrow().clone();
                let made = all(self, &items)?;
                made.map(|items| match how.json {
                    true => Value::list(items),
                    false => Value::list_of(l.kind, items),
                })
            }
            Value::Tuple(items) => all(self, items)?.map(|items| match how.json {
                true => Value::list(items),
                false => Value::tuple(items),
            }),
            Value::Set(items, frozen) => {
                let items = items.borrow().clone();
                match (all(self, &items)?, how.json) {
                    (Some(items), true) => Some(Value::list(items)),
                    (Some(items), false) => self.flow(value::set_of(items, *frozen))?,
                    (None, _) => None,
                }
            }
            Value::Dict(d) => {
                let pairs = d.borrow().clone();
                let mut out = Vec::with_capacity(pairs.len());
                for (k, v) in pairs {
                    if how.without[2] && matches!(v, Value::None) {
                        continue;
                    }
                    let k = match (&k, how.json) {
                        (Value::Str(_), _) | (_, false) => k,
                        (Value::Int(_), true) => Value::str(&k.to_string()),
                        (k, true) => match self.json_form(k) {
                            Some(k) => k,
                            None => return Ok(None),
                        },
                    };
                    match self.dumped(&v, of, how, &Value::None, &Value::None, depth + 1)? {
                        Some(v) => out.push((k, v)),
                        None => return Ok(None),
                    }
                }
                Some(Value::dict(out))
            }
            v if how.json => self.json_form(v),
            v => Some(v.clone()),
        })
    }

    /// The class the annotation of a field names for an object of `class`:
    /// that one, or a base of it.
    fn class_of_field(&self, (module, of): (&str, &str), class: &str) -> String {
        let enums = self.snap.enums();
        let names = |c: &str| {
            let word = |ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '.');
            of.split(word).filter(|w| !w.is_empty()).any(|w| {
                let parts: Vec<&str> = w.split('.').collect();
                enums.resolve(module, &parts).as_deref() == Some(c)
            })
        };
        if of.is_empty() || names(class) {
            return class.to_owned();
        }
        let bases = enums
            .record_def(class)
            .map(|r| &r.bases[..])
            .unwrap_or_default();
        let found = bases
            .iter()
            .find(|b| names(b) && self.model_def(b).is_some());
        found.cloned().unwrap_or_else(|| class.to_owned())
    }

    /// A plain value as `model_dump(mode="json")` writes it.
    fn json_form(&mut self, v: &Value) -> Val {
        match v {
            Value::None | Value::Bool(_) | Value::Int(_) | Value::BigInt(_) | Value::Str(_) => {
                Some(v.clone())
            }
            Value::Float(f) if f.is_finite() => Some(v.clone()),
            Value::Float(_) => Some(Value::None),
            Value::Enum(m) => match &m.value {
                Some(v) => self.json_form(v),
                None => self.unknown("the value of a member of an Enum is not known"),
            },
            Value::Decimal(_) => value::to_str(v).map(|s| Value::str(&s)),
            Value::Date(_) => value::to_str(v).map(|s| Value::str(&s)),
            v if self.is_outside(v) => {
                let args = [Some(v.clone())];
                self.external_call("pydantic_core.to_jsonable_python", &args, &[])
            }
            Value::DateTime(_) => {
                let text = value::to_str(v)?.replacen(' ', "T", 1);
                let utc = text.strip_suffix("+00:00").map(|t| format!("{t}Z"));
                Some(Value::str(&utc.unwrap_or(text)))
            }
            v => {
                let args = [Some(v.clone())];
                self.external_call("pydantic_core.to_jsonable_python", &args, &[])
            }
        }
    }

    /// What the constructor of `base` finds in `class` and in its bases:
    /// the methods under a decorator of the package it is from
    /// (`@field_validator`, `@validates` of marshmallow), which it calls,
    /// and the fields and options of a pydantic model.
    pub(super) fn called_by_base(&self, class: &str, base: &str) -> Vec<Value> {
        let index = self.snap.enums();
        let package = |full: &str| full.split('.').next().map(str::to_owned);
        let theirs = package(base);
        let mut found = Vec::new();
        for c in index.line_of(class).unwrap_or_default() {
            let Some(record) = index.module_record(c) else {
                continue;
            };
            if index.is_model(c)
                && let Some(body) = self.model_text(c)
            {
                found.push(Value::str(&body));
            }
            for name in record.methods.keys() {
                let symbol = format!("{c}.{name}");
                let named = |e: &Expr| {
                    let f = match e {
                        Expr::Call(call) => call.func.as_ref(),
                        e => e,
                    };
                    index.resolve(&record.module, &dotted(f)?)
                };
                let calls = (self.decorators(&symbol).into_iter())
                    .filter_map(named)
                    .any(|full| package(&full) == theirs);
                if calls {
                    found.push(plain_function(&symbol));
                }
            }
        }
        found
    }

    /// Whether the class `c`, a model whose fields are known, derives from
    /// one of the classes outside the code `outside`.
    pub(super) fn derives_from_model(&self, c: &str, outside: &[String]) -> bool {
        self.model_def(c).is_some()
            && outside.iter().any(|b| {
                crate::languages::python::enums::models::BASES.contains(&b.as_str())
                    || b == library::MODEL
            })
    }

    /// What a class or an object has because it is a model
    /// (`Model.model_fields`), when no body on the way defines it.
    pub(super) fn model_attribute(&mut self, class: &str, name: &str) -> Option<Val> {
        let def = self.model_def(class)?;
        match name {
            "model_fields" | "__fields__" | "model_computed_fields" => {
                let names: Vec<String> = match name {
                    "model_computed_fields" => def.computed.clone(),
                    _ => def.fields.iter().map(|f| f.name.clone()).collect(),
                };
                let mut pairs = Vec::new();
                for n in names {
                    let v = self.external(&format!("{class}.{name}['{n}']"))?;
                    pairs.push((Value::str(&n), v));
                }
                Some(Some(Value::dict(pairs)))
            }
            "model_config"
            | "__config__"
            | "__signature__"
            | "__pydantic_extra__"
            | "__pydantic_private__"
            | "__pydantic_validator__"
            | "__pydantic_serializer__"
            | "__pydantic_core_schema__"
            | "__pydantic_decorators__"
            | "__pydantic_complete__"
            | "__pydantic_generic_metadata__"
            | "__private_attributes__"
            | "__class_vars__"
            | "model_parametrized_name"
            | "schema_json"
            | "validate"
            | "__validators__"
            | "__get_validators__"
            | "__get_pydantic_core_schema__"
            | "__get_pydantic_json_schema__"
            | "__try_update_forward_refs__" => Some(self.external(&format!("{class}.{name}"))),
            _ => None,
        }
    }
}

/// How `model_dump` writes: for JSON, by alias, and without the fields that
/// were not given, that have their default, that are None.
#[derive(Clone, Copy)]
struct Dump {
    json: bool,
    by_alias: bool,
    without: [bool; 3],
}

/// What `include=` or `exclude=` names: nothing, names, or names with what
/// is chosen inside of each.
enum Chosen {
    All,
    Names(Vec<(String, Value)>),
}

impl Chosen {
    fn of(v: &Value) -> Option<Chosen> {
        let name = |v: &Value| as_str(v).map(|s| (s.to_owned(), Value::Bool(true)));
        Some(match v {
            Value::None => Chosen::All,
            Value::Set(s, _) => Chosen::Names(s.borrow().iter().map(name).collect::<Option<_>>()?),
            Value::List(s) => Chosen::Names(s.borrow().iter().map(name).collect::<Option<_>>()?),
            Value::Tuple(s) => Chosen::Names(s.iter().map(name).collect::<Option<_>>()?),
            Value::Dict(d) => {
                let pairs = d.borrow().clone();
                let one = |(k, v): (Value, Value)| Some((as_str(&k)?.to_owned(), v));
                Chosen::Names(pairs.into_iter().map(one).collect::<Option<_>>()?)
            }
            _ => return None,
        })
    }

    /// What to include of the field `name`: `None` for nothing.
    fn inside(&self, name: &str) -> Option<Value> {
        match self {
            Chosen::All => Some(Value::None),
            Chosen::Names(all) => {
                let (_, v) = all.iter().find(|(n, _)| n == name)?;
                Some(match v {
                    Value::Bool(_) => Value::None,
                    v if as_str(v) == Some("...") => Value::None,
                    v => v.clone(),
                })
            }
        }
    }

    /// What to leave out of it: `None` for all of it.
    fn outside(&self, name: &str) -> Option<Value> {
        match self {
            Chosen::All => Some(Value::None),
            Chosen::Names(all) => match all.iter().find(|(n, _)| n == name) {
                None => Some(Value::None),
                Some((_, v @ (Value::Set(..) | Value::Dict(_)))) => Some(v.clone()),
                Some(_) => None,
            },
        }
    }
}
