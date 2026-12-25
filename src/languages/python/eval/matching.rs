//! `match` statements (PEP 634): value, singleton, capture, wildcard, `|`,
//! sequence, mapping and class patterns, and guards.

use ruff_python_ast::{self as ast, Expr, Pattern};

use super::value::{Flow, Value};
use super::{Abort, Ctl, Frame, Interp, R, dotted, shadowed, value};

/// Whether a pattern matched: `None` when it depends on something unknown,
/// with the reason.
type Matched = Result<bool, String>;

const BUILTIN_SELF_MATCHING: &[&str] = &[
    "bool",
    "bytearray",
    "bytes",
    "dict",
    "float",
    "frozenset",
    "int",
    "list",
    "set",
    "str",
    "tuple",
];

impl<'s> Interp<'s> {
    pub(super) fn match_stmt(
        &mut self,
        f: &mut Frame<'s>,
        m: &'s ast::StmtMatch,
        depth: usize,
    ) -> R<Ctl> {
        let Some(subject) = self.eval(f, &m.subject, depth)? else {
            return Ok(Ctl::Blocked(self.reason.clone().map_or_else(
                || "unknown match subject".into(),
                |r| format!("unknown match subject (first unknown value: {r})"),
            )));
        };
        for case in &m.cases {
            match self.pattern(f, &case.pattern, &subject, depth)? {
                Err(reason) => return Ok(Ctl::Blocked(reason)),
                Ok(false) => continue,
                Ok(true) => {}
            }
            if let Some(guard) = &case.guard {
                let v = self.eval(f, guard, depth)?;
                match self.truth_value(v)? {
                    Some(v) if v.truthy() => {}
                    Some(_) => continue,
                    None => {
                        return Ok(Ctl::Blocked("unknown guard: case cannot be chosen".into()));
                    }
                }
            }
            return self.block(f, &case.body, depth);
        }
        Ok(Ctl::Normal)
    }

    fn bind_pattern_name(
        &mut self,
        f: &mut Frame<'s>,
        name: &ast::Identifier,
        v: Value,
    ) -> R<Option<String>> {
        let target = Expr::Name(ast::ExprName {
            node_index: Default::default(),
            range: name.range,
            id: name.id.clone(),
            ctx: ast::ExprContext::Store,
        });
        match self.assign(f, &target, Some(v), 0)? {
            Some(Ctl::Blocked(r)) => Ok(Some(r)),
            _ => Ok(None),
        }
    }

    fn pattern(
        &mut self,
        f: &mut Frame<'s>,
        p: &'s Pattern,
        v: &Value,
        depth: usize,
    ) -> R<Matched> {
        self.step()?;
        match p {
            Pattern::MatchAs(a) => {
                if let Some(inner) = &a.pattern {
                    match self.pattern(f, inner, v, depth)? {
                        Ok(true) => {}
                        other => return Ok(other),
                    }
                }
                if let Some(name) = &a.name
                    && let Some(r) = self.bind_pattern_name(f, name, v.clone())?
                {
                    return Ok(Err(r));
                }
                Ok(Ok(true))
            }
            Pattern::MatchOr(o) => {
                for alt in &o.patterns {
                    match self.pattern(f, alt, v, depth)? {
                        Ok(false) => continue,
                        other => return Ok(other),
                    }
                }
                Ok(Ok(false))
            }
            Pattern::MatchSingleton(s) => Ok(Ok(match s.value {
                ast::Singleton::None => matches!(v, Value::None),
                ast::Singleton::True => matches!(v, Value::Bool(true)),
                ast::Singleton::False => matches!(v, Value::Bool(false)),
            })),
            Pattern::MatchValue(mv) => {
                let Some(want) = self.eval(f, &mv.value, depth)? else {
                    return Ok(Err(self
                        .reason
                        .clone()
                        .unwrap_or_else(|| "unknown value pattern".into())));
                };
                self.pattern_equals(v, &want)
            }
            Pattern::MatchSequence(s) => self.sequence_pattern(f, &s.patterns, v, depth),
            Pattern::MatchMapping(m) => self.mapping_pattern(f, m, v, depth),
            Pattern::MatchClass(c) => self.class_pattern(f, c, v, depth),
            Pattern::MatchStar(_) => Ok(Err("a star pattern outside a sequence".into())),
        }
    }

    fn pattern_equals(&mut self, v: &Value, want: &Value) -> R<Matched> {
        if super::is_custom_object(v) || super::is_custom_object(want) {
            return match self.object_compare(&ast::CmpOp::Eq, v, want)? {
                Some(r) => Ok(Ok(r.truthy())),
                None => Ok(Err(self
                    .reason
                    .clone()
                    .unwrap_or_else(|| "custom comparison result is unknown".into()))),
            };
        }
        let outside = |v: &Value| matches!(v, Value::Object(o) if value::is_external(&o.class));
        if outside(v) || outside(want) {
            let equal = self.equal_items(want, v)?;
            let why = || self.reason.clone().unwrap_or_default();
            return Ok(equal.ok_or_else(why));
        }
        match value::equals(v, want) {
            Ok(b) => Ok(Ok(b)),
            Err(value::Flow::Raise { exc, msg }) => Err(Abort::Raise { exc, msg }),
            Err(value::Flow::Unknown(r)) => Ok(Err(if r.is_empty() {
                "unknown comparison in a value pattern".into()
            } else {
                r
            })),
            Err(value::Flow::Value(_)) => Ok(Err("unknown comparison".into())),
        }
    }

    fn sequence_pattern(
        &mut self,
        f: &mut Frame<'s>,
        patterns: &'s [Pattern],
        v: &Value,
        depth: usize,
    ) -> R<Matched> {
        let items: Vec<Value> = match v {
            Value::List(l) if l.kind != value::ListKind::Bytes => l.borrow().clone(),
            Value::Object(o) if o.kind == value::ObjectKind::Plain && !self.is_outside(v) => {
                match self.class_abc(&o.class, "Sequence") {
                    Some(true) => {}
                    Some(false) => return Ok(Ok(false)),
                    None => {
                        return Ok(Err(
                            "whether the object is a sequence for a pattern is not known".into(),
                        ));
                    }
                }
                let items = match self.iterate(v) {
                    Ok(items) => items,
                    Err(e) => return Ok(Err(self.pattern_end(e)?)),
                };
                // The pattern first compares `len()`.
                let n = self.call_dunder(v, "__len__", Vec::new())?;
                if !matches!(n, Some(Value::Int(n)) if n == items.len() as i64) {
                    return Ok(Err(
                        "a sequence pattern on an object whose length is not that of its items"
                            .into(),
                    ));
                }
                items
            }
            // A bytearray is none, a deque is.
            Value::List(_) => return Ok(Ok(false)),
            Value::Tuple(t) => t.to_vec(),
            // str, bytes and mappings are no sequences for `match`.
            Value::Str(_) | Value::Bytes(_) | Value::Dict(_) | Value::Set(..) => {
                return Ok(Ok(false));
            }
            Value::Int(_) | Value::Float(_) | Value::Bool(_) | Value::None | Value::BigInt(_) => {
                return Ok(Ok(false));
            }
            Value::Object(o) if o.kind == value::ObjectKind::NamedTuple => match v.seq_items() {
                Some(items) => items,
                None => return Ok(Err("a sequence pattern on this NamedTuple".into())),
            },
            other => {
                return Ok(Err(format!(
                    "a sequence pattern on a {} is outside the simulation subset",
                    other.type_name()
                )));
            }
        };
        let star = patterns
            .iter()
            .position(|p| matches!(p, Pattern::MatchStar(_)));
        let fixed = patterns.len() - usize::from(star.is_some());
        if star.is_none() && items.len() != fixed || items.len() < fixed {
            return Ok(Ok(false));
        }
        let after = star.map_or(0, |s| patterns.len() - s - 1);
        for (i, p) in patterns.iter().enumerate() {
            match (star, p) {
                (Some(s), Pattern::MatchStar(ms)) if i == s => {
                    if let Some(name) = &ms.name {
                        let rest = items[s..items.len() - after].to_vec();
                        if let Some(r) = self.bind_pattern_name(f, name, Value::list(rest))? {
                            return Ok(Err(r));
                        }
                    }
                }
                _ => {
                    let j = match star {
                        Some(s) if i > s => items.len() - (patterns.len() - i),
                        _ => i,
                    };
                    match self.pattern(f, p, &items[j], depth)? {
                        Ok(true) => {}
                        other => return Ok(other),
                    }
                }
            }
        }
        Ok(Ok(true))
    }

    fn mapping_pattern(
        &mut self,
        f: &mut Frame<'s>,
        m: &'s ast::PatternMatchMapping,
        v: &Value,
        depth: usize,
    ) -> R<Matched> {
        let held = match self.held(v) {
            Some((held, _)) if !self.overrides(v, "get") && !self.overrides(v, "keys") => {
                Some(held)
            }
            _ => None,
        };
        let v = held.as_ref().unwrap_or(v);
        let Value::Dict(d) = v else {
            return match v {
                Value::Object(o) if self.is_outside(v) || !o.custom => Ok(Ok(false)),
                Value::Object(o) => match self.class_abc(&o.class, "Mapping") {
                    Some(true) => self.object_mapping(f, m, v, depth),
                    Some(false) => Ok(Ok(false)),
                    None => Ok(Err(
                        "whether the object is a mapping for a pattern is not known".into(),
                    )),
                },
                _ => Ok(Ok(false)),
            };
        };
        let pairs = d.borrow().clone();
        let mut used = Vec::new();
        for (key, p) in m.keys.iter().zip(m.patterns.iter()) {
            let Some(k) = self.eval(f, key, depth)? else {
                return Ok(Err("unknown key in a mapping pattern".into()));
            };
            let found = match value::dict_find(&pairs, &k) {
                Ok(found) => found,
                Err(_) => return Ok(Err("unknown key comparison in a mapping pattern".into())),
            };
            let Some(i) = found else {
                return Ok(Ok(false));
            };
            used.push(i);
            match self.pattern(f, p, &pairs[i].1, depth)? {
                Ok(true) => {}
                other => return Ok(other),
            }
        }
        if let Some(rest) = &m.rest {
            let left: Vec<(Value, Value)> = pairs
                .iter()
                .enumerate()
                .filter(|(i, _)| !used.contains(i))
                .map(|(_, kv)| kv.clone())
                .collect();
            if let Some(r) = self.bind_pattern_name(f, rest, Value::dict(left))? {
                return Ok(Err(r));
            }
        }
        Ok(Ok(true))
    }

    /// A mapping pattern on an object of a mapping class: each key by its
    /// `get()`, the rest by its keys.
    fn object_mapping(
        &mut self,
        f: &mut Frame<'s>,
        m: &'s ast::PatternMatchMapping,
        v: &Value,
        depth: usize,
    ) -> R<Matched> {
        let unknown = |me: &mut Self| {
            me.reason
                .clone()
                .unwrap_or_else(|| "an item of a mapping pattern is unknown".into())
        };
        if !m.keys.is_empty() {
            let Some(n) = self.call_dunder(v, "__len__", Vec::new())? else {
                return Ok(Err(unknown(self)));
            };
            if !matches!(n, Value::Int(n) if n >= m.keys.len() as i64) {
                return Ok(Ok(false));
            }
        }
        let absent = value::plain_object("object");
        let mut found = Vec::new();
        for key in &m.keys {
            let Some(k) = self.eval(f, key, depth)? else {
                return Ok(Err("unknown key in a mapping pattern".into()));
            };
            let args = vec![Some(k.clone()), Some(absent.clone())];
            let Some(x) = self.call_dunder(v, "get", args)? else {
                return Ok(Err(unknown(self)));
            };
            if matches!(
                value::identical(&x, &absent),
                Flow::Value(Value::Bool(true))
            ) {
                return Ok(Ok(false));
            }
            found.push((k, x));
        }
        for ((_, x), p) in found.iter().zip(m.patterns.iter()) {
            match self.pattern(f, p, x, depth)? {
                Ok(true) => {}
                other => return Ok(other),
            }
        }
        if let Some(rest) = &m.rest {
            let left = Value::dict(Vec::new());
            let Value::Dict(d) = &left else {
                unreachable!()
            };
            if self.dict_merge(d, v)?.is_none() {
                return Ok(Err(unknown(self)));
            }
            for (k, _) in &found {
                if let Ok(Some(at)) = value::dict_find(&d.borrow(), k) {
                    d.borrow_mut().remove(at);
                }
            }
            if let Some(r) = self.bind_pattern_name(f, rest, left)? {
                return Ok(Err(r));
            }
        }
        Ok(Ok(true))
    }

    /// Why a pattern's outcome is not known when what it reads ends in `e`.
    fn pattern_end(&mut self, e: Flow) -> R<String> {
        self.flow(e)?;
        Ok(self
            .reason
            .clone()
            .unwrap_or_else(|| "the items of an object in a pattern are unknown".into()))
    }

    fn class_pattern(
        &mut self,
        f: &mut Frame<'s>,
        c: &'s ast::PatternMatchClass,
        v: &Value,
        depth: usize,
    ) -> R<Matched> {
        let Some(parts) = dotted(&c.cls).filter(|p| !shadowed(f, p[0])) else {
            return Ok(Err("a class pattern with a computed class".into()));
        };
        let builtin = parts.len() == 1
            && BUILTIN_SELF_MATCHING.contains(&parts[0])
            && self.resolve_in(f, &parts).is_none();
        let (is, class) = if builtin {
            let is = match (parts[0], v) {
                ("int", Value::Int(_) | Value::Bool(_) | Value::BigInt(_)) => true,
                ("int", Value::Enum(m)) => m.kind == value::EnumKind::Int,
                ("bool", Value::Bool(_)) => true,
                ("float", Value::Float(_)) => true,
                ("str", Value::Str(_)) => true,
                ("str", Value::Enum(m)) => m.kind == value::EnumKind::Str,
                ("bytes", Value::Bytes(_)) => true,
                ("list", Value::List(l)) => l.kind == value::ListKind::Plain,
                ("tuple", Value::Tuple(_)) => true,
                ("tuple", Value::Object(o)) => o.kind == value::ObjectKind::NamedTuple,
                ("dict", Value::Dict(_)) => true,
                ("set", Value::Set(_, false)) | ("frozenset", Value::Set(_, true)) => true,
                (name, Value::Object(o)) if self.held(v).is_some() => {
                    self.derives_from(&o.class, name) == Some(true)
                }
                (_, Value::Object(o)) if o.custom => {
                    return Ok(Err(format!(
                        "a class pattern {}() on an object of the analyzed code",
                        parts[0]
                    )));
                }
                _ => false,
            };
            (is, None)
        } else {
            let Some(full) = self.resolve_in(f, &parts) else {
                return Ok(Err(format!(
                    "class pattern {}() is outside the simulation subset",
                    parts.join(".")
                )));
            };
            let enums = self.snap.enums();
            let Some(rec) = enums.record_def(&full) else {
                return Ok(Err(format!(
                    "class pattern {full}() is outside the simulation subset"
                )));
            };
            if rec.opaque.is_some() || rec.multiple_bases {
                return Ok(Err(format!(
                    "class pattern {full}() is outside the simulation subset"
                )));
            }
            let is = match v {
                // The class of a synthesized input or an outside value is
                // not known: the pattern asks what `isinstance` would, and
                // gets the same answer.
                Value::Object(o) if value::is_placeholder(&o.class) => {
                    let question = format!("isinstance({}, {full})", value::question_label(o));
                    let about = [value::placeholder_label(&o.class).to_owned()];
                    match self.decide(&about, &question) {
                        Some(answer) => answer,
                        None => {
                            return Ok(Err(format!(
                                "class pattern {full}() on a value whose class is not known"
                            )));
                        }
                    }
                }
                Value::Object(o) => {
                    o.class == full
                        || enums
                            .record_def(&o.class)
                            .is_some_and(|r| r.bases.contains(&full))
                }
                _ => false,
            };
            (is, Some((full, rec.clone())))
        };
        if !is {
            return Ok(Ok(false));
        }
        let args = &c.arguments;
        match &class {
            None => {
                if args.patterns.len() > 1 {
                    return Err(Abort::Raise {
                        exc: "TypeError".into(),
                        msg: format!(
                            "{}() accepts 1 positional sub-pattern ({} given)",
                            parts[0],
                            args.patterns.len()
                        ),
                    });
                }
                if let Some(p) = args.patterns.first() {
                    match self.pattern(f, p, v, depth)? {
                        Ok(true) => {}
                        other => return Ok(other),
                    }
                }
            }
            Some((full, rec)) => {
                if !args.patterns.is_empty() {
                    let names: Vec<String> = match rec.class_attrs.get("__match_args__") {
                        Some(super::super::enums::Lit::Tuple(items)) => {
                            let mut out = Vec::new();
                            for it in items {
                                match it {
                                    super::super::enums::Lit::Str(s) => out.push(s.clone()),
                                    _ => {
                                        return Ok(Err("__match_args__ holds a non-str".into()));
                                    }
                                }
                            }
                            out
                        }
                        Some(_) => return Ok(Err("__match_args__ is not a tuple".into())),
                        None if rec.kind != super::super::enums::RecordKind::Plain => {
                            rec.fields.iter().map(|fd| fd.name.clone()).collect()
                        }
                        None => Vec::new(),
                    };
                    if args.patterns.len() > names.len() {
                        let short = full.rsplit('.').next().unwrap_or(full);
                        return Err(Abort::Raise {
                            exc: "TypeError".into(),
                            msg: format!(
                                "{short}() accepts {} positional sub-pattern{} ({} given)",
                                names.len(),
                                if names.len() == 1 { "" } else { "s" },
                                args.patterns.len()
                            ),
                        });
                    }
                    for (p, name) in args.patterns.iter().zip(names.iter()) {
                        match self.attribute_for_pattern(v, name, depth)? {
                            Err(r) => return Ok(Err(r)),
                            Ok(None) => return Ok(Ok(false)),
                            Ok(Some(x)) => match self.pattern(f, p, &x, depth)? {
                                Ok(true) => {}
                                other => return Ok(other),
                            },
                        }
                    }
                }
            }
        }
        for kw in &args.keywords {
            match self.attribute_for_pattern(v, kw.attr.id.as_str(), depth)? {
                Err(r) => return Ok(Err(r)),
                Ok(None) => return Ok(Ok(false)),
                Ok(Some(x)) => match self.pattern(f, &kw.pattern, &x, depth)? {
                    Ok(true) => {}
                    other => return Ok(other),
                },
            }
        }
        Ok(Ok(true))
    }

    /// `getattr(v, name)` for a class pattern: `Ok(None)` when the
    /// attribute is missing (no match).
    fn attribute_for_pattern(
        &mut self,
        v: &Value,
        name: &str,
        depth: usize,
    ) -> R<Result<Option<Value>, String>> {
        if let Some(found) = self.changed_member(v, name, depth)? {
            return Ok(match found {
                Some(x) => Ok(Some(x)),
                None => Err(self.reason.clone().unwrap_or_default()),
            });
        }
        match v {
            // A question about an outside value is left to be answered.
            Value::Object(o) if value::is_external(&o.class) && o.get(name).is_none() => {
                let Some(x) = o.grow(name) else {
                    return Ok(Err(format!(
                        "attribute .{name} of {} is not known",
                        value::placeholder_label(&o.class)
                    )));
                };
                self.external_seen(&x);
                Ok(Ok(Some(x)))
            }
            Value::Object(o) => {
                if let Some(r) = o.unknown_reason(name) {
                    return Ok(Err(r));
                }
                if let Some(x) = o.get(name) {
                    return Ok(Ok(Some(x)));
                }
                let enums = self.snap.enums();
                let class_level = enums.record_def(&o.class).is_some_and(|r| {
                    r.methods.contains_key(name)
                        || r.class_attrs.contains_key(name)
                        || r.class_exprs.contains_key(name)
                });
                if value::is_placeholder(&o.class)
                    || class_level
                    || enums.find_method(&o.class, name).is_some()
                {
                    let args = vec![Some(v.clone()), Some(Value::str(name))];
                    return match self.call_builtin("getattr", args, Vec::new(), depth) {
                        Ok(Some(x)) => Ok(Ok(Some(x))),
                        Ok(None) => Ok(Err(self.reason.clone().unwrap_or_default())),
                        Err(Abort::Raise { exc, .. }) if exc == "AttributeError" => Ok(Ok(None)),
                        Err(e) => Err(e),
                    };
                }
                Ok(Ok(None))
            }
            _ => Ok(Err(format!(
                "attribute .{name} of a {} in a class pattern is outside the simulation subset",
                v.type_name()
            ))),
        }
    }
}
