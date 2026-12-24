//! Enum classes of the analyzed code: the methods and properties of their
//! members, what `__init__` and `__new__` set on them, what the class
//! itself tells (`__members__`), and the operators of `Flag` classes.

use std::rc::Rc;

use ruff_python_ast::Operator;

use super::value::{self, EnumKind, EnumMember, Flow, Value};
use super::{Abort, Binding, Interp, R, Val};
use crate::languages::python::enums::{EnumDef, Label, REBOUND};

/// `enum.bin(n, bits)` of a number that is not negative.
fn shown_bits(n: i64, bits: usize) -> String {
    let digits = if n == 0 {
        String::new()
    } else {
        format!("{n:b}")
    };
    format!("0b0 {digits:0>bits$}")
}

/// The attribute a new member keeps what `str.__new__` was given under,
/// until its value is known.
const HELD: &str = "<held>";

impl<'s> Interp<'s> {
    pub(super) fn enum_def(&self, class: &str) -> Option<&'s EnumDef> {
        self.snap.enums().classes.get(class)
    }

    /// Whether every class an Enum class derives from is known: of the
    /// analyzed code, of `enum`, or a builtin type.
    pub(super) fn enum_known(&self, class: &str) -> bool {
        let index = self.snap.enums();
        index
            .enum_line(class)
            .iter()
            .all(|c| match index.classes.get(*c) {
                Some(d) => d.kind != EnumKind::Other,
                None => {
                    index.record_def(c).is_some_and(|r| r.opaque.is_none())
                        && self.outside_base(c).is_none()
                }
            })
    }

    /// The members a loop over an Enum class gives: for a `Flag` those of
    /// one bit, the others are names of combinations.
    pub(super) fn listed_members(&mut self, class: &str) -> Vec<Value> {
        let mut out = self.canonical_members(class);
        for v in &mut out {
            if let Some(known) = self.settled_member(v) {
                *v = known;
            }
        }
        out
    }

    fn canonical_members(&self, class: &str) -> Vec<Value> {
        let mut out = self.snap.enums().members(class);
        if self.enum_def(class).is_some_and(|d| d.flag) {
            out.retain(|m| match m {
                Value::Enum(m) => match &m.value {
                    Some(Value::Int(i)) => i.count_ones() == 1,
                    _ => true,
                },
                _ => true,
            });
        }
        out
    }

    /// What an Enum class has beside its members and the names of its body
    /// (`Color.__members__`).
    pub(super) fn enum_class_attr(
        &mut self,
        class: &str,
        name: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        let Some(def) = self.enum_def(class) else {
            return Ok(None);
        };
        let index = self.snap.enums();
        Ok(Some(match name {
            "__members__" | "_member_map_" => Some(Value::dict(
                def.members
                    .iter()
                    .filter_map(|m| Some((Value::str(&m.name), index.member(class, &m.name)?)))
                    .collect(),
            )),
            "_member_names_" => Some(Value::list(
                self.listed_members(class)
                    .iter()
                    .filter_map(|m| match m {
                        Value::Enum(m) => Some(Value::str(&m.name)),
                        _ => None,
                    })
                    .collect(),
            )),
            "_value2member_map_" => {
                let mut out = Vec::new();
                for m in index.members(class) {
                    let Value::Enum(e) = &m else { continue };
                    match self.member_value(&e.clone(), depth)? {
                        Some(v) => out.push((v, m.clone())),
                        None => return Ok(Some(None)),
                    }
                }
                Some(Value::dict(out))
            }
            "names" | "values" | "labels" | "choices" if def.choices => {
                return self.choices_attr(def, class, name, depth).map(Some);
            }
            "__empty__" if def.choices => {
                if let Some(v) = index.class_attr(class, name) {
                    return Ok(Some(Some(v)));
                }
                return self.class_expr_value(class, name, None, depth);
            }
            "__name__" => Some(Value::str(class.rsplit('.').next().unwrap_or(class))),
            "__module__" => Some(Value::str(&def.module)),
            "__qualname__" => match self.qualname_in(&def.module, class) {
                Some(q) => Some(Value::str(&q)),
                None => return Ok(None),
            },
            "__doc__" => match self.doc_of_class(class) {
                Some(d) => d,
                None => return Ok(None),
            },
            _ => return Ok(None),
        }))
    }

    /// `Status.choices` and the like of a Django `Choices` class.
    fn choices_attr(&mut self, def: &EnumDef, class: &str, name: &str, depth: usize) -> R<Val> {
        let mut out = Vec::new();
        let empty = def.body.as_ref().is_some_and(|b| b.binds("__empty__"));
        let blank = match empty && matches!(name, "labels" | "choices") {
            true => match self.get_attribute(&Value::Class(class.into()), "__empty__", depth)? {
                Some(Some(v)) => Some(v),
                _ => return Ok(None),
            },
            false => None,
        };
        if empty {
            out.push(match (name, blank) {
                ("names", _) => Value::str("__empty__"),
                ("labels", Some(label)) => label,
                (_, Some(label)) => Value::tuple(vec![Value::None, label]),
                _ => Value::None,
            });
        }
        for v in self.listed_members(class) {
            let Value::Enum(m) = &v else { continue };
            if name == "names" {
                out.push(Value::str(&m.name));
                continue;
            }
            let label = match name {
                "values" => None,
                _ => match self.member_label(m, depth)? {
                    Some(label) => Some(label),
                    None => return Ok(None),
                },
            };
            if name == "labels" {
                out.extend(label);
                continue;
            }
            let Some(value) = self.member_value(m, depth)? else {
                return Ok(None);
            };
            out.push(match label {
                Some(label) => Value::tuple(vec![value, label]),
                None => value,
            });
        }
        Ok(Some(Value::list(out)))
    }

    /// The label of a member of a Django `Choices` class: what is written
    /// after its value, or its name in words.
    fn member_label(&mut self, m: &EnumMember, depth: usize) -> R<Val> {
        let def = self.enum_def(&m.class);
        let found = def.and_then(|d| Some((d, d.members.iter().find(|x| x.name == m.name)?)));
        let Some((def, member)) = found else {
            return Ok(self.unknown(format!("the label of {} is not known", m.symbol())));
        };
        match &member.label {
            Some(Label::Text(s)) => Ok(Some(Value::str(s))),
            Some(Label::Expr(start, end)) => {
                let short = m
                    .class
                    .strip_prefix(&format!("{}.", def.module))
                    .unwrap_or(&m.class);
                let name = format!("{short}.{}.label", m.name);
                self.class_value(&name, &def.module, *start, *end, None, depth)
            }
            None => {
                let words = m.name.replace('_', " ");
                match crate::languages::python::unicode::title(&words) {
                    Some(label) => Ok(Some(Value::str(&label))),
                    None => Ok(self.unknown(format!("the label of {} is not known", m.symbol()))),
                }
            }
        }
    }

    /// The member `v` of a class with `str` or `int` among its bases with
    /// the value the class computes for it, which operators and methods of
    /// those types need; `None` when there is nothing to add.
    pub(super) fn settled_member(&mut self, v: &Value) -> Option<Value> {
        let Value::Enum(m) = v else { return None };
        if m.value.is_some() || !matches!(m.kind, EnumKind::Int | EnumKind::Str) {
            return None;
        }
        let value = self.member_value_known(m)?;
        Some(Value::Enum(Rc::new(EnumMember {
            value: Some(value),
            ..(**m).clone()
        })))
    }

    /// The value of a member, when it can be computed; leaves no trace of
    /// why it cannot.
    pub(super) fn member_value_known(&mut self, m: &EnumMember) -> Option<Value> {
        if m.value.is_some() {
            return m.value.clone();
        }
        let key = m.symbol();
        if let Some(v) = self.member_values.get(&key) {
            return v.clone();
        }
        // One whose value reads the member itself.
        self.member_values.insert(key.clone(), None);
        let before = self.reason.clone();
        let value = self.member_value(m, self.depth_now).ok().flatten();
        self.reason = before;
        self.member_values.insert(key, value.clone());
        value
    }

    /// The object `__new__` and `__init__` of an Enum class make for a
    /// member; `None` when the class has neither, `Some(None)` when what
    /// they do is not known.
    fn member_object(&mut self, m: &EnumMember, depth: usize) -> R<Option<Val>> {
        let index = self.snap.enums();
        let new = index.find_method(&m.class, "__new__").map(|(s, _)| s);
        let init = index.find_method(&m.class, "__init__").map(|(s, _)| s);
        if new.is_none() && init.is_none() || self.enum_def(&m.class).is_none() {
            return Ok(None);
        }
        let key = m.symbol();
        if let Some((held, why)) = self.members_made.get(&key).cloned() {
            if held.is_none()
                && let Some(why) = why
            {
                self.unknown(why);
            }
            return Ok(Some(held));
        }
        // One whose methods read the member itself.
        let own = format!("what {} makes of {key} reads the member itself", m.class);
        self.members_made.insert(key.clone(), (None, Some(own)));
        self.import_begins();
        let made = self.make_member(m, new, init, depth);
        self.import_ends();
        let made = made?;
        let why = self.reason.clone().filter(|_| made.is_none());
        self.members_made.insert(key, (made.clone(), why));
        Ok(Some(made))
    }

    fn make_member(
        &mut self,
        m: &EnumMember,
        new: Option<String>,
        init: Option<String>,
        depth: usize,
    ) -> R<Val> {
        let Some(written) = self.written_value(m, depth)? else {
            return Ok(None);
        };
        let args: Vec<Val> = match &written {
            Value::Tuple(items) => items.iter().cloned().map(Some).collect(),
            v => vec![Some(v.clone())],
        };
        let call = |me: &mut Self, symbol: &str, first: Value| {
            let mut all = vec![Some(first)];
            all.extend(args.iter().cloned());
            let kwargs = Vec::new();
            me.invoke(symbol, Binding::Call { args: all, kwargs }, depth + 1)
        };
        let made = match new {
            Some(symbol) => match call(self, &symbol, Value::Class(m.class.as_str().into()))? {
                Some(v) => v,
                None => return Ok(None),
            },
            None => value::plain_object(&m.class),
        };
        let Value::Object(o) = &made else {
            return Ok(self.unknown(format!("what {}.__new__ gives is not an object", m.class)));
        };
        // What `str.__new__(cls, x)` was given; `==` compares that, not the
        // value.
        if let Some(held) = o.get(HELD) {
            let own = match m.kind {
                EnumKind::Str => value::to_str(&held).map(|s| Value::str(&s)),
                _ => Some(held),
            };
            if o.get("_value_").is_some() && o.get("_value_") != own {
                return Ok(self.unknown(format!(
                    "{} holds something else than its value",
                    m.symbol()
                )));
            }
            if let Some(own) = own {
                o.set("_value_", own);
            }
            o.remove(HELD);
        }
        if o.get("_value_").is_none() {
            let fits = matches!(
                (m.kind, &written),
                (EnumKind::Plain, _)
                    | (EnumKind::Int, Value::Int(_))
                    | (EnumKind::Str, Value::Str(_))
            );
            if !fits {
                return Ok(self.unknown(format!("value of {} is not a literal", m.symbol())));
            }
            o.set("_value_", written.clone());
        }
        o.set("_name_", Value::str(&m.name));
        o.set("name", Value::str(&m.name));
        if let Some(v) = o.get("_value_") {
            o.set("value", v);
        }
        if let Some(symbol) = init
            && call(self, &symbol, made.clone())?.is_none()
        {
            return Ok(None);
        }
        Ok(Some(made))
    }

    /// `object.__new__(cls)`, `str.__new__(cls, text)` in the `__new__` of
    /// an Enum class; `None` for another class.
    pub(super) fn new_member(&mut self, base: &str, class: &str, args: &[Val]) -> Option<Val> {
        let def = self.enum_def(class)?;
        let made = value::plain_object(class);
        let of_type = match def.kind {
            EnumKind::Plain => "object",
            EnumKind::Int => "int",
            EnumKind::Str => "str",
            EnumKind::Other => return None,
        };
        match (args, &made) {
            ([], _) if base == "object" && of_type == "object" => Some(Some(made)),
            ([v], Value::Object(o)) if base == of_type => {
                o.set(HELD, v.clone()?);
                Some(Some(made))
            }
            _ => None,
        }
    }

    /// A method a member has from `Enum` itself, called by
    /// `super().method(...)` in its class; `None` when it is not modeled.
    pub(super) fn plain_member_method(
        &mut self,
        m: &Rc<EnumMember>,
        method: &str,
        args: &[Val],
    ) -> R<Option<Val>> {
        let me = Value::Enum(m.clone());
        if m.kind == EnumKind::Other {
            return Ok(None);
        }
        Ok(match (method, args) {
            ("__str__", []) => Some(value::to_str(&me).map(|s| Value::str(&s))),
            ("__repr__", []) => Some(Some(Value::str(&me.to_string()))),
            ("__init__", _) => Some(Some(Value::None)),
            ("__format__", [Some(Value::Str(spec))]) => {
                Some(self.flow(value::format_value(&me, spec))?)
            }
            ("__eq__", [Some(other)]) if m.kind == EnumKind::Plain => {
                let same =
                    matches!(other, Value::Enum(o) if o.class == m.class && o.name == m.name);
                Some(Some(match same {
                    true => Value::Bool(true),
                    false => Value::Class("NotImplemented".into()),
                }))
            }
            _ => None,
        })
    }

    /// Whether the `__getattr__` of the class of `m` gives something for
    /// `_value_`: `Enum` then does not set the value itself.
    pub(super) fn hook_gives_value(&mut self, m: &EnumMember, depth: usize) -> R<bool> {
        let Some((symbol, _)) = self.snap.enums().find_method(&m.class, "__getattr__") else {
            return Ok(false);
        };
        let args = vec![
            Some(value::plain_object(&m.class)),
            Some(Value::str("_value_")),
        ];
        let binding = Binding::Call {
            args,
            kwargs: Vec::new(),
        };
        match self.invoke(&symbol, binding, depth + 1) {
            Ok(_) => Ok(true),
            Err(Abort::Raise { exc, .. }) => Ok(exc != "AttributeError"),
            Err(other) => Err(other),
        }
    }

    /// The hash of a member whose class has an `__eq__` or `__hash__`: an
    /// error when it has the first alone, `None` when the class of the
    /// member says nothing.
    pub(super) fn member_hash(&mut self, m: &Rc<EnumMember>) -> Result<Option<Val>, Flow> {
        let index = self.snap.enums();
        for c in index.enum_line(&m.class) {
            let Some(body) = index.body_of(c) else {
                continue;
            };
            if body.methods.contains_key("__hash__") {
                let me = Value::Enum(m.clone());
                return match self.call_dunder(&me, "__hash__", Vec::new()) {
                    Ok(v) => Ok(Some(v)),
                    Err(Abort::Raise { exc, msg }) => Err(Flow::Raise { exc, msg }),
                    Err(Abort::Budget(why)) => Err(Flow::Unknown(why)),
                };
            }
            if body.binds("__hash__") {
                return Err(Flow::Unknown(format!(
                    "the hash of {} is not known",
                    m.symbol()
                )));
            }
            if body.binds("__eq__") {
                let short = m.class.rsplit('.').next().unwrap_or(&m.class);
                return Err(value::raise(
                    "TypeError",
                    &format!("unhashable type: '{short}'"),
                ));
            }
        }
        Ok(None)
    }

    /// The value a class that computes it (`obj._value_ = ...`) gives a
    /// member.
    pub(super) fn made_value(&mut self, m: &EnumMember, depth: usize) -> R<Option<Val>> {
        if !self
            .snap
            .enums()
            .enum_line(&m.class)
            .iter()
            .any(|c| self.enum_def(c).is_some_and(|d| d.made))
        {
            return Ok(None);
        }
        Ok(match self.member_object(m, depth)? {
            Some(Some(Value::Object(o))) => Some(match o.get("_value_") {
                Some(v) => Some(v),
                None => self.unknown(format!("the value of {} is not known", m.symbol())),
            }),
            Some(_) => Some(None),
            None => None,
        })
    }

    /// `member.name`: `None` when it has no such attribute.
    pub(super) fn member_attribute(
        &mut self,
        m: &Rc<EnumMember>,
        name: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        let me = Value::Enum(m.clone());
        let class = &m.class;
        match name {
            "__class__" => return Ok(Some(Some(Value::Class(class.as_str().into())))),
            "_name_" if m.name.is_empty() => return Ok(Some(Some(Value::None))),
            "_name_" => return Ok(Some(Some(Value::str(&m.name)))),
            "_value_" => return Ok(Some(self.member_value(m, depth)?)),
            _ => {}
        }
        if let Some(v) = self.class_held(class, name, Some(&me), depth)? {
            return Ok(Some(v));
        }
        let index = self.snap.enums();
        if let Some((symbol, kind)) = index
            .find_method(class, name)
            .map(|(s, k)| (s, k.to_owned()))
        {
            let bound = match kind.as_str() {
                "property" | "cached_property" => {
                    let binding = Binding::Call {
                        args: vec![Some(me)],
                        kwargs: Vec::new(),
                    };
                    return Ok(Some(self.invoke(&symbol, binding, depth + 1)?));
                }
                "staticmethod" => None,
                "classmethod" => Some(Value::Class(class.as_str().into())),
                "decorated" => {
                    if let Some(v) =
                        self.decorated_descriptor(&symbol, Some(&me), class, name, depth)?
                    {
                        return Ok(Some(v));
                    }
                    Some(me)
                }
                _ => Some(me),
            };
            return Ok(Some(Some(Value::Func(Rc::new(value::FuncVal {
                symbol,
                captured: Vec::new(),
                bound,
                raw: false,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            })))));
        }
        match name {
            "label" | "_label_" if self.enum_def(class).is_some_and(|d| d.choices) => {
                return self.member_label(m, depth).map(Some);
            }
            "name" => return self.member_attribute(m, "_name_", depth),
            "value" => return self.member_attribute(m, "_value_", depth),
            _ => {}
        }
        match self.member_object(m, depth)? {
            Some(Some(Value::Object(o))) => {
                if let Some(v) = o.get(name) {
                    return Ok(Some(Some(v)));
                }
                if let Some(why) = o.reason_of(name) {
                    return Ok(Some(self.unknown_attr(name, &why)));
                }
            }
            Some(_) => return Ok(Some(None)),
            None => {}
        }
        // The names of the class: `self.RED`, `self._private`.
        if let Some(v) = index
            .member(class, name)
            .or_else(|| index.class_attr(class, name))
        {
            return Ok(Some(Some(v)));
        }
        if let Some(v) = self.class_expr_value(class, name, Some(&me), depth)? {
            return Ok(Some(v));
        }
        if let Some((symbol, kind)) = index.find_method(class, "__getattr__")
            && kind.is_empty()
            && !index.class_binds(class, name)
        {
            let args = vec![Some(me), Some(Value::str(name))];
            let binding = Binding::Call {
                args,
                kwargs: Vec::new(),
            };
            return Ok(Some(self.invoke(&symbol, binding, depth + 1)?));
        }
        let line = index.enum_line(class);
        let rebound = |c: &&str| {
            index
                .body_of(c)
                .is_some_and(|r| r.binds(name) || r.methods.get(name).is_some_and(|k| k == REBOUND))
        };
        if line.iter().any(rebound) {
            return Ok(Some(self.unknown(format!(
                "class attribute .{name} of {class} is not a known constant"
            ))));
        }
        Ok(None)
    }

    /// The error for an attribute a member does not have, when what its
    /// class derives from is known.
    pub(super) fn member_lacks(&self, m: &EnumMember, name: &str) -> Option<Abort> {
        let dunder = name.starts_with("__") && name.ends_with("__");
        let of_type = match m.kind {
            EnumKind::Plain => false,
            EnumKind::Int => super::super::builtin_attrs::instance_attrs("int")
                .is_none_or(|a| a.binary_search(&name).is_ok()),
            EnumKind::Str => super::super::builtin_attrs::instance_attrs("str")
                .is_none_or(|a| a.binary_search(&name).is_ok()),
            EnumKind::Other => true,
        };
        let hook = self.snap.enums().find_method(&m.class, "__getattr__");
        (!dunder
            && !of_type
            && hook.is_none()
            && !name.starts_with('_')
            && self.enum_known(&m.class))
        .then(|| Abort::Raise {
            exc: "AttributeError".into(),
            msg: format!(
                "'{}' object has no attribute '{name}'",
                m.class.rsplit('.').next().unwrap_or(&m.class)
            ),
        })
    }

    /// `member.method(...)`: `None` when the class has no such name and it
    /// may be one of `str` or `int`.
    pub(super) fn member_call(
        &mut self,
        m: &Rc<EnumMember>,
        method: &str,
        args: &[Val],
        kwargs: &[(String, Val)],
        depth: usize,
    ) -> R<Option<Val>> {
        if self.enum_def(&m.class).is_none() {
            return Ok(None);
        }
        let index = self.snap.enums();
        let found = index
            .find_method(&m.class, method)
            .map(|(s, k)| (s, k.to_owned()));
        if let Some((symbol, kind)) = found
            && matches!(
                kind.as_str(),
                "" | "decorated" | "classmethod" | "staticmethod"
            )
            && self.class_stored(&m.class, method, None).is_none()
        {
            let mut all = match kind.as_str() {
                "staticmethod" => Vec::new(),
                "classmethod" => vec![Some(Value::Class(m.class.as_str().into()))],
                _ => vec![Some(Value::Enum(m.clone()))],
            };
            all.extend(args.iter().cloned());
            let kwargs = kwargs.to_vec();
            let binding = Binding::Call { args: all, kwargs };
            return self.invoke(&symbol, binding, depth + 1).map(Some);
        }
        match self.member_attribute(m, method, depth)? {
            Some(Some(v)) => self
                .call_value(&v, args.to_vec(), kwargs.to_vec(), depth)
                .map(Some),
            Some(None) => Ok(Some(None)),
            None => match self.member_lacks(m, method) {
                Some(error) => Err(error),
                None => Ok(None),
            },
        }
    }

    /// `Class(v)` where no member has the value `v`: what `_missing_` of
    /// the class says, or a combination of a `Flag`; `None` for the usual
    /// error.
    pub(super) fn missing_member(
        &mut self,
        class: &str,
        v: &Value,
        depth: usize,
    ) -> R<Option<Val>> {
        if let Some((symbol, _)) = self.snap.enums().find_method(class, "_missing_") {
            let args = vec![Some(Value::Class(class.into())), Some(v.clone())];
            let binding = Binding::Call {
                args,
                kwargs: Vec::new(),
            };
            return Ok(match self.invoke(&symbol, binding, depth + 1)? {
                Some(Value::None) => None,
                Some(Value::Enum(m)) if m.class == class => Some(Some(Value::Enum(m))),
                Some(_) => Some(self.unknown(format!(
                    "what {class}._missing_ gives is no member of the class"
                ))),
                None => Some(None),
            });
        }
        let Some(def) = self.enum_def(class).filter(|d| d.flag) else {
            return Ok(None);
        };
        match v {
            Value::Int(bits) => self.flag_member(def, class, *bits).map(Some),
            Value::Bool(b) => self.flag_member(def, class, i64::from(*b)).map(Some),
            _ => Ok(None),
        }
    }

    /// The member of a `Flag` class with these bits, or the combination of
    /// members that has them.
    fn flag_member(&mut self, def: &EnumDef, class: &str, bits: i64) -> R<Val> {
        let mut known: Vec<(Value, i64, String)> = Vec::new();
        for m in self.snap.enums().members(class) {
            let Value::Enum(e) = &m else { continue };
            let (name, value) = (e.name.clone(), e.value.clone());
            match value {
                Some(Value::Int(i)) if i >= 0 => known.push((m, i, name)),
                _ => return Ok(self.unknown(format!("the values of {class} are not known"))),
            }
        }
        let mask = known.iter().fold(0, |all, (_, i, _)| all | i);
        let length = |n: i64| 64 - n.leading_zeros();
        let every = if mask == 0 {
            0
        } else {
            (1i64 << length(mask)) - 1
        };
        let keeps = def.kind == EnumKind::Int;
        let mut bits = bits;
        if bits < 0 && bits >= !every {
            bits += every + 1;
        } else if bits < 0 && keeps && bits > -(1 << 60) {
            // `int.bit_length()` leaves the sign out.
            bits += (every + 1).max(1 << length(-bits));
        }
        let unknown = bits & !mask;
        if bits < 0 || unknown != 0 && !keeps {
            if bits < 0 {
                return Ok(self.unknown(format!("{class}({bits}) is not followed")));
            }
            let short = class.rsplit('.').next().unwrap_or(class);
            let width = length(bits).max(length(mask)) as usize;
            return Err(Abort::Raise {
                exc: "ValueError".into(),
                msg: format!(
                    "<flag '{short}'> invalid value {bits}\n    given {}\n  allowed {}",
                    shown_bits(bits, width),
                    shown_bits(mask, width)
                ),
            });
        }
        if let Some((m, ..)) = known.iter().find(|(_, i, _)| *i == bits) {
            return Ok(Some(m.clone()));
        }
        let mut names: Vec<String> = known
            .iter()
            .filter(|(_, i, _)| i.count_ones() == 1 && bits & i != 0)
            .map(|(_, _, name)| name.clone())
            .collect();
        if !names.is_empty() && unknown != 0 {
            names.push(unknown.to_string());
        }
        Ok(Some(Value::Enum(Rc::new(EnumMember {
            class: class.to_owned(),
            name: names.join("|"),
            kind: def.kind,
            mixin: def.mixin,
            flag: true,
            custom: def.custom,
            value: Some(Value::Int(bits)),
        }))))
    }

    /// `a | b`, `a & b`, `a ^ b` where one side is of a `Flag` class;
    /// `None` when the usual rules hold.
    pub(super) fn flag_binop(&mut self, op: Operator, l: &Value, r: &Value) -> R<Option<Val>> {
        if !matches!(op, Operator::BitOr | Operator::BitAnd | Operator::BitXor) {
            return Ok(None);
        }
        let flag = |v: &Value| match v {
            Value::Enum(m) if m.flag => Some(m.clone()),
            _ => None,
        };
        let Some(of) = flag(l).or_else(|| flag(r)) else {
            return Ok(None);
        };
        let Some(def) = self.enum_def(&of.class) else {
            return Ok(None);
        };
        let mut bits = [0i64; 2];
        for (at, v) in [l, r].into_iter().enumerate() {
            bits[at] = match v {
                Value::Enum(m) if m.class == of.class || def.kind == EnumKind::Int => {
                    match self.member_value(&m.clone(), 0)? {
                        Some(Value::Int(i)) => i,
                        Some(_) => return Ok(None),
                        None => return Ok(Some(None)),
                    }
                }
                Value::Int(i) if def.kind == EnumKind::Int => *i,
                Value::Bool(b) if def.kind == EnumKind::Int => i64::from(*b),
                _ => return Ok(None),
            };
        }
        let bits = match op {
            Operator::BitOr => bits[0] | bits[1],
            Operator::BitAnd => bits[0] & bits[1],
            _ => bits[0] ^ bits[1],
        };
        self.flag_member(def, &of.class, bits).map(Some)
    }

    /// `~member` of a `Flag` class.
    pub(super) fn flag_invert(&mut self, v: &Value) -> R<Option<Val>> {
        let Value::Enum(m) = v else { return Ok(None) };
        let Some(def) = self.enum_def(&m.class).filter(|_| m.flag) else {
            return Ok(None);
        };
        let bits = match self.member_value(&m.clone(), 0)? {
            Some(Value::Int(i)) => i,
            _ => return Ok(Some(None)),
        };
        if def.kind == EnumKind::Int {
            return self.flag_member(def, &m.class, !bits).map(Some);
        }
        let singles = self
            .listed_members(&m.class)
            .iter()
            .fold(0, |all, m| match m {
                Value::Enum(m) => match &m.value {
                    Some(Value::Int(i)) => all | i,
                    _ => all,
                },
                _ => all,
            });
        self.flag_member(def, &m.class, singles & !bits).map(Some)
    }

    /// The members of one bit in a value of a `Flag` class.
    pub(super) fn flags_in(&self, m: &EnumMember) -> Option<Vec<Value>> {
        let Some(Value::Int(bits)) = &m.value else {
            return None;
        };
        m.flag.then(|| {
            let mut out = self.canonical_members(&m.class);
            out.retain(|x| {
                matches!(x, Value::Enum(x) if matches!(&x.value, Some(Value::Int(i)) if i & bits != 0))
            });
            out
        })
    }

    /// `x in flags`.
    pub(super) fn flag_holds(&self, flags: &EnumMember, x: &Value) -> R<Option<bool>> {
        match (x, &flags.value) {
            (Value::Enum(m), Some(Value::Int(all))) if m.class == flags.class => {
                Ok(match &m.value {
                    Some(Value::Int(i)) => Some(i & all == *i),
                    _ => None,
                })
            }
            (Value::Enum(m), _) if m.class == flags.class => Ok(None),
            (x, _) => Err(Abort::Raise {
                exc: "TypeError".into(),
                msg: format!(
                    "unsupported operand type(s) for 'in': '{}' and '{}'",
                    x.type_name(),
                    flags.class.rsplit('.').next().unwrap_or(&flags.class)
                ),
            }),
        }
    }

    /// Whether members are ordered by a method of their class.
    pub(super) fn orders(&self, v: &Value) -> bool {
        matches!(v, Value::Enum(_))
            && ["__lt__", "__le__", "__gt__", "__ge__"]
                .iter()
                .any(|m| self.has_method(v, m))
    }

    /// `x in Class`: whether `x` is a member or the value of one.
    pub(super) fn enum_holds(&mut self, class: &str, x: &Value, depth: usize) -> R<Option<bool>> {
        if let Value::Enum(m) = x
            && m.class == class
        {
            return Ok(Some(true));
        }
        if self.is_outside(x) {
            return Ok(None);
        }
        for member in self.snap.enums().members(class) {
            let Value::Enum(m) = &member else { continue };
            let Some(v) = self.member_value(&m.clone(), depth)? else {
                return Ok(None);
            };
            match value::equals(&v, x) {
                Ok(true) => return Ok(Some(true)),
                Ok(false) => {}
                Err(_) => return Ok(None),
            }
        }
        Ok(Some(false))
    }
}
