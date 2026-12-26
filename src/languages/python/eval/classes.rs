//! What code does to a class after its body, when its module is imported:
//! the `__init_subclass__` of a base, the decorators of the class, and
//! `Shape.area = compute_area` at module level. A run does it once, before
//! the first use of the class; what it sets is kept as what the run itself
//! sets on classes (`class_stored`).

use std::collections::BTreeSet;
use std::rc::Rc;

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, AnyNodeRef, Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::value::{self, FuncVal, Value};
use super::{Abort, Binding, Ctl, Frame, Interp, R, Val, dotted, is_known_exception};
use crate::languages::python::ParsedModule;
use crate::languages::python::enums::{CUSTOM_DUNDERS, ChangedBy, states_attribute};

/// Statements of one module a run repeats, and the steps it takes for
/// them, at most.
const REPLAY_STATEMENTS: usize = 128;
const REPLAY_STEPS: u64 = 20_000;

impl<'s> Interp<'s> {
    /// A frame that evaluates code of a module at import time.
    pub(super) fn module_frame(&self, name: &str, module: &'s ParsedModule) -> Frame<'s> {
        Frame {
            symbol: name.to_owned(),
            root: AnyNodeRef::from(&module.ast),
            module,
            module_name: name.to_owned(),
            locals: Default::default(),
            imports: Default::default(),
            handling: None,
            supers: Default::default(),
            env: Default::default(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: Default::default(),
            yields: None,
            watch: None,
            cm: None,
            class_body: None,
        }
    }

    /// The value of the class attribute `full` after the import, when code
    /// of the import changes it: computed, or one value from outside the
    /// run.
    pub(super) fn settle(&mut self, full: &str) {
        let snap = self.snap;
        let Some(change) = snap.enums().class_changed.get(full) else {
            return;
        };
        if !self.settled.insert(full.to_owned()) {
            return;
        }
        let known = match change.by {
            ChangedBy::Class => full
                .rsplit_once('.')
                .is_some_and(|(class, _)| self.ready_class(class).is_none()),
            ChangedBy::Module => {
                if let Some(m) = full
                    .rsplit_once('.')
                    .and_then(|(class, _)| snap.enums().record_def(class))
                {
                    self.replay(&m.module);
                }
                return;
            }
            ChangedBy::Stated => {
                self.run_statements(full, &change.statements);
                self.module_state.contains_key(full)
            }
            ChangedBy::Elsewhere => false,
        };
        if !known {
            self.set_from_import(full, &change.digest);
        }
    }

    /// Runs the statements at `ranges` that set the attribute `full` of a
    /// function of the same module.
    fn run_statements(&mut self, full: &str, ranges: &[[u32; 2]]) {
        let snap = self.snap;
        let Some((function, attr)) = full.rsplit_once('.') else {
            return;
        };
        let module = snap
            .module_of(function)
            .and_then(|name| Some((name, snap.parsed_module(name)?)));
        let Some((name, module)) = module else {
            return;
        };
        let owner = function.get(name.len() + 1..).unwrap_or_default();
        let asked = self.asked();
        self.reason = None;
        self.import_begins();
        let depth = self.depth_now;
        let mut frame = self.module_frame(name, module);
        let top = |s: &Stmt| {
            let body = crate::languages::python::effective_body(&module.ast.body);
            body.into_iter().any(|t| std::ptr::eq(t, s))
        };
        let done = depth < self.limits.max_depth
            && ranges.iter().all(|&range| {
                let Some(s) = states_attribute(module, owner, range) else {
                    return false;
                };
                // `act.label = "A"` in the class body.
                if let Stmt::Assign(a) = s
                    && !top(s)
                {
                    let Ok(Some(v)) = self.eval(&mut frame, &a.value, depth + 1) else {
                        return false;
                    };
                    self.store_class_attr(function, attr, Some(v));
                    return true;
                }
                matches!(
                    self.block(&mut frame, std::slice::from_ref(s), depth + 1),
                    Ok(Ctl::Normal)
                )
            });
        self.import_ends();
        self.forget_asked(asked);
        if !done || self.module_state.get(full).is_some_and(Option::is_none) {
            self.module_state.remove(full);
        }
    }

    /// Gives the class attribute `full` one value from outside the run.
    fn set_from_import(&mut self, full: &str, digest: &str) {
        let v = self.environment_name(full, digest);
        let name = full.rsplit('.').next().unwrap_or(full);
        self.class_stores.insert(name.to_owned());
        self.settled.insert(full.to_owned());
        self.module_state.insert(full.to_owned(), v);
    }

    /// The module-level name `full`, first bound to `start..end`, after the
    /// statements of its module that change it.
    pub(super) fn replayed_value(
        &mut self,
        full: &str,
        start: u32,
        end: u32,
        depth: usize,
    ) -> R<Option<Val>> {
        let Some((module_name, short)) = full.rsplit_once('.') else {
            return Ok(None);
        };
        self.replay(module_name);
        if let Some(v) = self.module_state.get(full) {
            return Ok(Some(v.clone()));
        }
        let snap = self.snap;
        let index = snap.enums();
        if index.module_exprs.contains_key(full) || index.module_objects.contains_key(full) {
            return self.unchanged_value(full, depth);
        }
        let Some(module) = snap.parsed_module(module_name) else {
            return Ok(None);
        };
        let range = TextRange::new(start.into(), end.into());
        let Some(expr) = super::assigned_value(&module.ast.body, range) else {
            return Ok(None);
        };
        self.import_time_value(full, module_name, short, module, expr, Vec::new(), depth)
    }

    /// Runs, once, the statements of `module` that change its names and
    /// classes through the functions they call (`@register("csv")`). When
    /// one cannot be run, each of those is one value from outside the run.
    fn replay(&mut self, module_name: &str) {
        let snap = self.snap;
        let Some(ranges) = snap.enums().module_replays.get(module_name) else {
            return;
        };
        if !self.replays.insert(module_name.to_owned()) {
            return;
        }
        let saved = (
            self.reason.take(),
            self.first_cause.clone(),
            self.unknown_calls.len(),
            self.questions.len(),
            self.limits.max_steps,
        );
        self.import_begins();
        self.limits.max_steps = saved.4.min(self.steps.saturating_add(REPLAY_STEPS));
        let depth = self.depth_now;
        let done = self.replay_statements(module_name, ranges, depth);
        self.limits.max_steps = saved.4;
        self.import_ends();
        self.reason = saved.0;
        self.first_cause = saved.1;
        self.unknown_calls.truncate(saved.2);
        self.questions.truncate(saved.3);
        let index = snap.enums();
        let prefix = format!("{module_name}.");
        if matches!(done, Ok(true)) {
            let names: Vec<String> = index
                .module_replayed
                .keys()
                .chain(index.class_changed.keys())
                .filter(|k| k.starts_with(&prefix))
                .cloned()
                .collect();
            for full in names {
                if let Some(v) = self.module_state.get(&full).cloned() {
                    let v = self.settled_value(&full, v);
                    self.module_state.insert(full, v);
                }
            }
            return;
        }
        let of_module = |k: &&String| k.starts_with(&prefix);
        for full in index.module_replayed.keys().filter(of_module) {
            if full[prefix.len()..].contains('.') {
                continue;
            }
            // One the statements only bind is computed when it is read.
            let Some(digest) = index.module_changed_digest.get(full) else {
                self.module_state.remove(full);
                continue;
            };
            let v = self.environment_name(full, digest);
            self.module_state.insert(full.clone(), v);
        }
        for (full, change) in &index.class_changed {
            if full.starts_with(&prefix)
                && change.by == ChangedBy::Module
                && full
                    .rsplit_once('.')
                    .and_then(|(class, _)| index.record_def(class))
                    .is_some_and(|r| r.module == module_name)
            {
                self.set_from_import(full, &change.digest);
            }
        }
    }

    /// Whether all statements of the module at `ranges` ran.
    fn replay_statements(
        &mut self,
        module_name: &str,
        ranges: &[[u32; 2]],
        depth: usize,
    ) -> R<bool> {
        let snap = self.snap;
        let Some(module) = snap.parsed_module(module_name) else {
            return Ok(false);
        };
        if ranges.len() > REPLAY_STATEMENTS || depth >= self.limits.max_depth {
            return Ok(false);
        }
        let mut frame = self.module_frame(module_name, module);
        let body = crate::languages::python::effective_body(&module.ast.body);
        for &[start, end] in ranges {
            let range = TextRange::new(start.into(), end.into());
            let Some(stmt) = body.iter().find(|s| s.range() == range).copied() else {
                return Ok(false);
            };
            let (decorators, mut value) = match stmt {
                Stmt::FunctionDef(d) => (
                    &d.decorator_list,
                    Value::Func(Rc::new(FuncVal {
                        symbol: format!("{module_name}.{}", d.name),
                        captured: Vec::new(),
                        bound: None,
                        // As written: the decorators are applied here.
                        raw: true,
                        lambda: None,
                        partial: Vec::new(),
                        partial_kwargs: Vec::new(),
                        attrs: Default::default(),
                    })),
                ),
                Stmt::ClassDef(d) => {
                    let class = format!("{module_name}.{}", d.name);
                    if self.ready_class(&class).is_some() {
                        return Ok(false);
                    }
                    if snap
                        .enums()
                        .record_def(&class)
                        .is_none_or(|r| r.runs_decorators)
                    {
                        continue;
                    }
                    (&d.decorator_list, Value::Class(class.as_str().into()))
                }
                _ => {
                    match self.block(&mut frame, std::slice::from_ref(stmt), depth + 1)? {
                        Ctl::Normal => {}
                        _ => return Ok(false),
                    }
                    let target = match stmt {
                        Stmt::Assign(a) => a.targets.first(),
                        Stmt::AnnAssign(a) => Some(a.target.as_ref()),
                        _ => None,
                    };
                    if let Some(Expr::Name(n)) = target {
                        let full = format!("{module_name}.{}", n.id);
                        if snap.enums().module_replayed.contains_key(&full)
                            && let Some(v) = frame.env.get(n.id.as_str()).cloned()
                        {
                            let v = match v {
                                None => self.settled_value(&full, None),
                                v => v,
                            };
                            self.module_state.insert(full, v);
                        }
                    }
                    continue;
                }
            };
            for d in decorators.iter().rev() {
                match self.decorate_in_frame(&mut frame, &d.expression, value, depth + 1)? {
                    Some(v) => value = v,
                    None => return Ok(false),
                }
            }
        }
        Ok(true)
    }

    /// The digest of the code that gives the module-level name or class
    /// attribute `full` its value at import.
    pub(super) fn import_digest(&self, full: &str) -> Option<String> {
        self.snap.enums().import_digest(full).cloned()
    }

    /// The value `v` the import gave `full`, where every part the run could
    /// not compute (all of it, an attribute, a container an attribute holds)
    /// is a value from outside the run, the same in both versions while the
    /// code that gives it is.
    pub(super) fn settled_value(&mut self, full: &str, v: Val) -> Val {
        let whole = match &v {
            None => true,
            Some(v) if !value::has_unknown_parts(v) => return Some(v.clone()),
            Some(_) => false,
        };
        let Some(digest) = self.import_digest(full) else {
            return v;
        };
        self.filled_in = true;
        if whole
            || v.as_ref()
                .is_some_and(|v| self.settle_parts(full, v, &digest, 0))
        {
            return self.environment_name(full, &digest);
        }
        v
    }

    /// Settles the attributes of the objects in `v`; whether `v` itself is
    /// not known.
    fn settle_parts(&mut self, path: &str, v: &Value, digest: &str, depth: usize) -> bool {
        if depth > 6 {
            return value::has_unknown_parts(v);
        }
        match v {
            Value::List(l) => {
                l.poisoned() || {
                    let items = l.quiet().clone();
                    self.settle_items(path, &items, digest, depth)
                }
            }
            Value::Tuple(items) => self.settle_items(path, items, digest, depth),
            Value::Dict(d) => {
                d.poisoned() || {
                    let items: Vec<Value> = d.quiet().iter().map(|(_, x)| x.clone()).collect();
                    self.settle_items(path, &items, digest, depth)
                }
            }
            Value::Set(items, _) => items.poisoned(),
            Value::Func(f) => f.attrs.poisoned(),
            Value::Object(o) if value::is_external(&o.class) => false,
            Value::Object(o) => {
                if o.attrs.poisoned() {
                    return true;
                }
                let mut open: Vec<String> = o.unknown_list().into_iter().map(|(k, _)| k).collect();
                let attrs = o.attrs.quiet().clone();
                for (name, x) in attrs {
                    if self.settle_parts(&format!("{path}.{name}"), &x, digest, depth + 1) {
                        open.push(name);
                    }
                }
                for name in open {
                    if value::is_hidden(&name) {
                        return true;
                    }
                    let Some(v) = self.environment_name(&format!("{path}.{name}"), digest) else {
                        return true;
                    };
                    o.set(&name, v);
                }
                false
            }
            _ => false,
        }
    }

    fn settle_items(&mut self, path: &str, items: &[Value], digest: &str, depth: usize) -> bool {
        items.iter().enumerate().any(|(i, x)| {
            value::has_unknown_parts(x)
                && self.settle_parts(&format!("{path}[{i}]"), x, digest, depth + 1)
        })
    }

    /// Why what the import does to `class` is not known in full; `None`
    /// when it is.
    pub(super) fn ready_class(&mut self, class: &str) -> Option<String> {
        let snap = self.snap;
        if !snap.enums().made_by_code.contains(class) {
            return None;
        }
        // The classes of a module are made in their order.
        if let Some(rec) = snap.enums().record_def(class) {
            self.replay(&rec.module);
        }
        if let Some(done) = self.classes_ready.get(class) {
            return done.clone();
        }
        // Code run for the class sees it as far as it is made.
        self.classes_ready.insert(class.to_owned(), None);
        let rec = snap.enums().record_def(class)?;
        // A hook that collects the subclasses of its class
        // (`cls.registry.append(cls)`) runs in the order of the classes.
        let mut before: Vec<String> = rec.bases.iter().rev().cloned().collect();
        for b in std::iter::once(class).chain(rec.bases.iter().map(String::as_str)) {
            before.extend(snap.enums().earlier_subclasses(b, class));
        }
        let mut open = None;
        for b in before {
            let why = self.ready_class(&b);
            if rec.bases.contains(&b) {
                open = open.or(why);
            }
        }
        let asked = self.asked();
        self.reason = None;
        self.import_begins();
        let depth = self.depth_now;
        let done = self.make_class(class, depth);
        self.import_ends();
        let failed = match done {
            Ok(why) => why,
            Err(Abort::Raise { exc, .. }) => Some(format!("it raised {exc} at import time")),
            Err(Abort::Budget(why)) => Some(why),
        };
        self.forget_asked(asked);
        let open = failed.or(open);
        self.classes_ready.insert(class.to_owned(), open.clone());
        open
    }

    /// Runs the hook of a base, the decorators and the updates of `class`:
    /// why one of them did not finish.
    fn make_class(&mut self, class: &str, depth: usize) -> R<Option<String>> {
        let snap = self.snap;
        let Some(rec) = snap.enums().record_def(class) else {
            return Ok(None);
        };
        let Some(module) = snap.parsed_module(&rec.module) else {
            return Ok(Some("its module is not in the slice".into()));
        };
        if depth >= self.limits.max_depth {
            return Ok(Some("too many nested calls".into()));
        }
        let body = crate::languages::python::effective_body(&module.ast.body);
        let own = class
            .strip_prefix(rec.module.as_str())
            .and_then(|c| c.strip_prefix('.'))
            .unwrap_or(class);
        let def = body.iter().find_map(|s| match s {
            Stmt::ClassDef(c) if c.name.as_str() == own => Some(c),
            _ => None,
        });
        let mut frame = self.module_frame(&rec.module, module);
        let me = Value::Class(class.into());
        if let Some((symbol, base)) = snap.enums().subclass_hook(class) {
            let Some(def) = def else {
                return Ok(Some(format!(
                    "the __init_subclass__ of {base} is not followed for it"
                )));
            };
            if let Some(why) = self.subclass_hook(&mut frame, def, &symbol, &me, depth)? {
                return Ok(Some(why));
            }
        }
        if let Some(why) = self.metaclass_hooks(class, depth)? {
            return Ok(Some(why));
        }
        let mut value = me.clone();
        if rec.runs_decorators {
            let Some(def) = def else {
                return Ok(Some("its decorators are not followed".into()));
            };
            for d in def.decorator_list.iter().rev() {
                let head = match &d.expression {
                    Expr::Call(c) => c.func.as_ref(),
                    e => e,
                };
                let name = dotted(head).and_then(|p| snap.enums().resolve(&rec.module, &p));
                if !rec
                    .class_decorators
                    .iter()
                    .any(|(n, _)| Some(n) == name.as_ref())
                {
                    continue;
                }
                let name = name.unwrap_or_default();
                let made =
                    self.decorate_in_frame(&mut frame, &d.expression, value.clone(), depth)?;
                match made {
                    // What a decorator from outside gives is taken to be the
                    // class, as it is for functions.
                    Some(Value::Object(o))
                        if value::is_external(&o.class)
                            && self.outside_head(&mut frame, head, &name, depth)? =>
                    {
                        self.notes.insert(format!(
                            "class decorator @{name} is outside the analyzed code: {class} is taken as written, without what the decorator adds"
                        ));
                    }
                    Some(v) => value = v,
                    None => {
                        let why = self
                            .reason
                            .clone()
                            .unwrap_or_else(|| "its result is unknown".into());
                        return Ok(Some(format!("class decorator @{name}: {why}")));
                    }
                }
            }
        }
        if !matches!(&value, Value::Class(c) if &**c == class) {
            self.class_values.insert(class.to_owned(), value);
        }
        let Some(updates) = snap.enums().class_updates.get(class) else {
            return Ok(None);
        };
        for &[start, end] in updates {
            let range = TextRange::new(start.into(), end.into());
            let Some(stmt) = body.iter().find(|s| s.range() == range) else {
                return Ok(Some("a statement that changes it was not found".into()));
            };
            let why = match self.block(&mut frame, std::slice::from_ref(*stmt), depth + 1)? {
                Ctl::Normal => continue,
                Ctl::Blocked(why) => why,
                _ => "a statement that changes it was left".into(),
            };
            return Ok(Some(format!("changing it at import time: {why}")));
        }
        Ok(None)
    }

    /// Whether the decorator `head`, which resolves to `name`, is no code of
    /// the analyzed modules: a method `App.command` has from outside them.
    fn outside_head(
        &mut self,
        f: &mut Frame<'s>,
        head: &Expr,
        name: &str,
        depth: usize,
    ) -> R<bool> {
        let index = self.snap.enums();
        if self.snap.function(name).is_some() || index.record_def(name).is_some() {
            return Ok(false);
        }
        let given = self.eval(f, head, depth)?;
        Ok(matches!(given, Some(Value::Object(o)) if value::is_external(&o.class)))
    }

    /// What the name of the class `full` holds when its decorators gave
    /// something else.
    pub(super) fn decorated_class(&mut self, full: &str) -> Option<Value> {
        let rec = self.snap.enums().record_def(full)?;
        if !rec.runs_decorators || rec.kept_by_decorators {
            return None;
        }
        self.ready_class(full);
        self.class_values.get(full).cloned()
    }

    /// `Base.__init_subclass__` for the new class `me` written `def`: why it
    /// did not finish.
    pub(super) fn subclass_hook(
        &mut self,
        f: &mut Frame<'s>,
        def: &'s ruff_python_ast::StmtClassDef,
        symbol: &str,
        me: &Value,
        depth: usize,
    ) -> R<Option<String>> {
        let mut kwargs: Vec<(String, Val)> = Vec::new();
        for k in def.arguments.iter().flat_map(|a| a.keywords.iter()) {
            match &k.arg {
                Some(name) if name.as_str() == "metaclass" => {}
                Some(name) => {
                    let v = self.eval(f, &k.value, depth)?;
                    kwargs.push((name.to_string(), v));
                }
                None => return Ok(Some("class keywords given with ** are not followed".into())),
            }
        }
        let args = vec![Some(me.clone())];
        match self.invoke(symbol, Binding::Call { args, kwargs }, depth + 1)? {
            Some(_) => Ok(None),
            None => Ok(Some(format!(
                "{symbol}: {}",
                self.reason
                    .clone()
                    .unwrap_or_else(|| "it did not finish".into())
            ))),
        }
    }

    /// What the metaclass of the new class `class` does in its `__new__` and
    /// `__init__`: why one of them did not finish.
    pub(super) fn metaclass_hooks(&mut self, class: &str, depth: usize) -> R<Option<String>> {
        let hooks = self.snap.enums().metaclass_hooks(class);
        if hooks.is_empty() {
            return Ok(None);
        }
        let me = Value::Class(class.into());
        let rec = self.snap.enums().record_def(class);
        let meta = rec.and_then(|r| r.metaclass.clone()).unwrap_or_default();
        let name = Value::str(class.rsplit('.').next().unwrap_or(class));
        // The bases when they are known, and not what the body holds: the
        // code asks for neither in most cases.
        let bases = self.direct_bases(class).map(|b| {
            Value::tuple(
                b.iter()
                    .filter(|b| *b != "object")
                    .map(|b| Value::Class(b.as_str().into()))
                    .collect(),
            )
        });
        for symbol in hooks {
            let makes = symbol.ends_with(".__new__");
            let first = match makes {
                true => Value::Class(meta.as_str().into()),
                false => me.clone(),
            };
            self.making.push((class.to_owned(), bases.clone()));
            let args = vec![Some(first), Some(name.clone()), bases.clone(), None];
            let done = self.invoke(
                &symbol,
                Binding::Call {
                    args,
                    kwargs: Vec::new(),
                },
                depth + 1,
            );
            self.making.pop();
            match done? {
                Some(Value::Class(c)) if makes && &*c == class => {}
                Some(_) if makes => {
                    return Ok(Some(format!("{symbol} gives another class")));
                }
                Some(_) => {}
                None => {
                    let why = self.reason.clone();
                    return Ok(Some(format!(
                        "{symbol}: {}",
                        why.unwrap_or_else(|| "it did not finish".into())
                    )));
                }
            }
        }
        Ok(None)
    }

    /// `type.__new__(mcs, name, bases, names)` while a metaclass makes a
    /// class: that class, when it is given what the class statement says.
    pub(super) fn made_by_type(&mut self, args: &[Val], kwargs: &[(String, Val)]) -> Option<Val> {
        let (class, bases) = self.making.last()?.clone();
        let own = class.rsplit('.').next().unwrap_or(&class).to_owned();
        let same = matches!(args.get(1), Some(Some(v)) if super::as_str(v) == Some(&own))
            && match (args.get(2), &bases) {
                (Some(Some(Value::Tuple(given))), Some(Value::Tuple(said))) => {
                    Rc::ptr_eq(given, said)
                }
                (Some(None), None) => true,
                _ => false,
            };
        Some(if same && args.len() == 4 && kwargs.is_empty() {
            Some(Value::Class(class.into()))
        } else {
            self.unknown("a metaclass that gives a class another name or other base classes")
        })
    }

    /// Why instances of `class` are not modeled: a decorator of the class or
    /// of a base could not be followed, and may have given another class.
    pub(super) fn not_made(&mut self, class: &str) -> Option<String> {
        let why = self.ready_class(class)?;
        let index = self.snap.enums();
        let rec = index.record_def(class)?;
        std::iter::once(class)
            .chain(rec.bases.iter().map(String::as_str))
            .any(|c| {
                index
                    .record_def(c)
                    .is_some_and(|r| r.runs_decorators && !r.kept_by_decorators)
                    && self.classes_ready.get(c).is_some_and(Option::is_some)
            })
            .then_some(why)
    }

    /// Whether the class of the object `v` has a method `name`, in its body,
    /// in a base or set on one of them.
    pub(super) fn has_method(&self, v: &Value, name: &str) -> bool {
        match v {
            Value::Object(o) => self.class_has(&o.class, name),
            Value::Enum(m) => self.class_has(&m.class, name),
            _ => false,
        }
    }

    /// The method `name` that Python runs for objects of `class`. An input
    /// made up for a parameter (`bag: Bag`) has the methods of the class it
    /// is named after, unless they only say that a derived class has them.
    pub(super) fn special_method(&self, class: &str, name: &str) -> Option<String> {
        if value::is_synthesized(class) {
            return self
                .synthesized_method(value::synthesized_label(class), name)
                .filter(|m| !self.placeholder_function(m));
        }
        let (symbol, _) = self.snap.enums().find_method(class, name)?;
        Some(symbol)
    }

    pub(super) fn class_has(&self, class: &str, name: &str) -> bool {
        self.set_on_class(class, name)
            .is_some_and(|v| !matches!(v, Some(Value::None)))
            || self.special_method(class, name).is_some()
            || super::iobuf::is_buffer(class) && matches!(name, "__iter__" | "__next__")
    }

    /// What the run set as `name` on `class` or on a base `class` has it
    /// from.
    pub(super) fn set_on_class(&self, class: &str, name: &str) -> Option<&Val> {
        if !self.class_stores.contains(name) {
            return None;
        }
        let index = self.snap.enums();
        let rec = index.record_def(class)?;
        for c in std::iter::once(class).chain(rec.bases.iter().map(String::as_str)) {
            if let Some(v) = self.module_state.get(&format!("{c}.{name}")) {
                return Some(v);
            }
            if index
                .record_def(c)
                .is_none_or(|r| r.body_names.contains(name) || r.methods.contains_key(name))
            {
                return None;
            }
        }
        None
    }

    /// Whether comparing, hashing or testing an object of `class` calls a
    /// method set on the class.
    pub(super) fn custom_by_run(&self, class: &str) -> bool {
        !self.class_stores.is_empty()
            && CUSTOM_DUNDERS
                .iter()
                .any(|d| self.set_on_class(class, d).is_some())
    }

    /// Why reading `name` of `class`, which nothing known binds, has no
    /// known result: code that changes the class was not followed.
    pub(super) fn open_name(&self, class: &str, name: &str) -> Option<String> {
        if self.classes_ready.is_empty() || name.starts_with("__") && name.ends_with("__") {
            return None;
        }
        let index = self.snap.enums();
        let rec = index.record_def(class)?;
        let why = std::iter::once(class)
            .chain(rec.bases.iter().map(String::as_str))
            .find_map(|c| self.classes_ready.get(c)?.as_ref())?;
        (!index.class_binds(class, name)
            && index.find_method(class, name).is_none()
            && index.member(class, name).is_none())
        .then(|| {
            format!(
                "attribute .{name} of class {class} may be set at import time ({why}), which is not known"
            )
        })
    }

    /// The class statement of a class of the analyzed code, and those of its
    /// body that run.
    pub(super) fn class_body(&self, class: &str) -> Option<(&'s ast::StmtClassDef, Vec<&'s Stmt>)> {
        let snap = self.snap;
        let rec = snap.enums().record_def(class)?;
        let path = class.strip_prefix(&format!("{}.", rec.module))?;
        let module = snap.parsed_module(&rec.module)?;
        let mut body = super::super::effective_body(&module.ast.body);
        let mut found = None;
        for part in path.split('.') {
            let mut named = body.iter().filter_map(|s| match s {
                Stmt::ClassDef(c) if c.name.id.as_str() == part => Some(c),
                _ => None,
            });
            let c = named.next().filter(|_| named.next().is_none())?;
            found = Some(c);
            body = super::super::class_statements(c, &module.ast.body);
        }
        Some((found?, body))
    }

    /// The names in `C.__dict__`, in the order CPython 3.13 puts them there;
    /// `None` when not all are known.
    fn class_dict_names(&self, class: &str) -> Option<Vec<String>> {
        if let Some(names) = super::super::builtin_attrs::class_dict_names(class) {
            return Some(names.split(' ').map(str::to_owned).collect());
        }
        let index = self.snap.enums();
        let rec = index.record_def(class)?;
        let direct = rec.direct.as_ref()?;
        if rec.kind != super::super::enums::RecordKind::Plain
            || !(rec.class_decorators.is_empty() || rec.runs_decorators)
            || rec.opaque.is_some()
            || rec.metaclass.is_some()
            || direct.iter().any(|b| b == "typing.Protocol")
        {
            return None;
        }
        let line = self.class_line(class)?;
        let (def, body) = self.class_body(class)?;
        let mut names: Vec<String> = Vec::new();
        let mut annotated = false;
        for &s in &body {
            let bound = |t: &Expr| match t {
                Expr::Name(n) => Some(vec![n.id.to_string()]),
                Expr::Tuple(t) => t
                    .elts
                    .iter()
                    .map(|e| e.as_name_expr().map(|n| n.id.to_string()))
                    .collect(),
                _ => None,
            };
            let more = match s {
                Stmt::FunctionDef(d) => vec![d.name.id.to_string()],
                Stmt::ClassDef(d) => vec![d.name.id.to_string()],
                Stmt::Assign(a) => {
                    let all: Option<Vec<_>> = a.targets.iter().map(bound).collect();
                    all?.concat()
                }
                Stmt::AnnAssign(a) => {
                    annotated = true;
                    match (&a.value, &*a.target) {
                        (Some(_), t) => bound(t)?,
                        (None, Expr::Name(_)) => Vec::new(),
                        (None, _) => return None,
                    }
                }
                Stmt::Delete(_) => return None,
                s if super::super::enums::names_bound_in(s).is_empty() => Vec::new(),
                _ => return None,
            };
            names.extend(more);
        }
        const OWN: [&str; 6] = [
            "__slots__",
            "__module__",
            "__qualname__",
            "__doc__",
            "__dict__",
            "__weakref__",
        ];
        if names.iter().any(|n| OWN.contains(&n.as_str())) {
            return None;
        }
        // A name mangled for the class (`__cache`).
        let short = class.rsplit('.').next().unwrap_or(class);
        for n in &mut names {
            if n.starts_with("__") && !n.ends_with("__") {
                *n = format!("_{}{n}", short.trim_start_matches('_'));
            }
        }
        let stored = format!("{class}.");
        let set_later = self.module_state.keys().any(|k| {
            k.strip_prefix(&stored)
                .is_some_and(|n| !n.contains('.') && !names.iter().any(|x| x == n))
        });
        if set_later {
            return None;
        }
        let mut all: Vec<String> = Vec::new();
        let mut add = |n: &str| {
            if !all.iter().any(|x| x == n) {
                all.push(n.to_owned());
            }
        };
        add("__module__");
        add("__firstlineno__");
        if annotated {
            add("__annotations__");
        }
        let doc = matches!(body.first(), Some(Stmt::Expr(e)) if e.value.is_string_literal_expr());
        if doc {
            add("__doc__");
        }
        names.iter().for_each(|n| add(n));
        add("__static_attributes__");
        if def.bases().iter().any(Expr::is_subscript_expr) {
            add("__orig_bases__");
        }
        // Classes derived from one with these have them from it.
        let from = |c: &String| index.record_def(c).is_some();
        if !line[1..].iter().any(from) {
            if !line.iter().any(|c| is_known_exception(c)) {
                add("__dict__");
            }
            add("__weakref__");
        }
        add("__doc__");
        if names.iter().any(|n| n == "__eq__") {
            add("__hash__");
        }
        if line.iter().any(|c| c == "typing.Generic") {
            add("__parameters__");
        }
        if index.by_abc_meta(class) {
            add("__abstractmethods__");
            add("_abc_impl");
        }
        Some(all)
    }

    /// The names in the `__dict__` of `class` and of all it derives from but
    /// `object`.
    pub(super) fn dict_names_along(&self, class: &str) -> Option<BTreeSet<String>> {
        let line = match self.class_name_attr(class, "__mro__")? {
            Value::Tuple(t) => t.to_vec(),
            _ => return None,
        };
        let mut all = BTreeSet::new();
        for c in line {
            let Value::Class(c) = c else { return None };
            if &*c != "object" {
                all.extend(self.class_dict_names(&c)?);
            }
        }
        Some(all)
    }

    /// `Class.__dict__`: what the class body binds, with what Python adds.
    pub(super) fn class_dict(&mut self, class: &str, depth: usize) -> R<Val> {
        let made = self.ready_class(class);
        let names = match made {
            None => self.class_dict_names(class),
            Some(_) => None,
        };
        let Some(names) = names else {
            return Ok(self.unknown(format!(
                "attribute .__dict__ of class {class} is outside the simulation subset"
            )));
        };
        let of = Value::Class(class.into());
        let index = self.snap.enums();
        let mut items = Vec::new();
        for name in names {
            // A `property` or `staticmethod` object, or a value that is not
            // known: the run knows only that it is there.
            let stored = self.stored_in(class, &name, None);
            let held = match index.record_def(class) {
                _ if let Some(stored) = stored => stored,
                Some(r)
                    if r.methods.get(&name).is_some_and(|k| {
                        matches!(k.as_str(), "property" | "staticmethod" | "classmethod")
                    }) =>
                {
                    self.class_part(class, &name, depth)?
                }
                Some(_) if name == "__module__" => self.class_name_attr(class, &name),
                Some(_) if name == "__doc__" => {
                    Some(self.doc_of_class(class).flatten().unwrap_or(Value::None))
                }
                Some(_) if let Some(v) = self.added_to_dict(class, &name, depth)? => Some(v),
                Some(r)
                    if r.methods.get(&name).is_none_or(String::is_empty)
                        && index.class_binds(class, &name)
                        && name != "__annotations__" =>
                {
                    self.get_attribute(&of, &name, depth)?.flatten()
                }
                _ => None,
            };
            let v = match held {
                Some(v) => Some(v),
                None => self.external_name(&format!("{class}.__dict__['{name}']")),
            };
            let Some(v) = v else { return Ok(None) };
            items.push((Value::str(&name), v));
        }
        Ok(Some(Value::dict(items)))
    }

    /// What Python itself puts into the `__dict__` of `class` as `name`.
    fn added_to_dict(&mut self, class: &str, name: &str, depth: usize) -> R<Option<Value>> {
        let snap = self.snap;
        let index = snap.enums();
        if index.class_binds(class, name) {
            return Ok(None);
        }
        Ok(match name {
            // Where the class stands in its file: any line is one a file
            // with the same code can have.
            "__firstlineno__" => Some(Value::Int(1)),
            "__static_attributes__" => self.class_body(class).map(|(def, _)| {
                let mut found = StoredOnSelf::default();
                found.visit_body(&def.body);
                Value::tuple(found.names.iter().map(|n| Value::str(n)).collect())
            }),
            "__abstractmethods__" => {
                let left = index.abstract_left(class);
                Some(Value::Set(
                    Rc::new(super::super::watch::Tracked::new(
                        left.iter().map(|n| Value::str(n)).collect(),
                    )),
                    true,
                ))
            }
            "__dict__" | "__weakref__" | "_abc_impl" => {
                let full = format!("{class}.{name}");
                if let Some(part) = self.class_parts.get(&full) {
                    return Ok(Some(part.clone()));
                }
                let short = class.rsplit('.').next().unwrap_or(class);
                let made = match name {
                    "_abc_impl" => {
                        self.construct(super::super::library::ABC_DATA, vec![], vec![], depth + 1)?
                    }
                    _ => {
                        let args = vec![Some(Value::str(name)), Some(Value::str(short))];
                        self.construct(super::super::library::GETSET, args, vec![], depth + 1)?
                    }
                };
                if let Some(v) = &made {
                    self.class_parts.insert(full, v.clone());
                }
                made
            }
            _ => None,
        })
    }

    /// The object the body of `class` binds to `name` with `@property`,
    /// `@staticmethod` or `@classmethod`.
    fn class_part(&mut self, class: &str, name: &str, depth: usize) -> R<Val> {
        let full = format!("{class}.{name}");
        if let Some(part) = self.class_parts.get(&full) {
            return Ok(Some(part.clone()));
        }
        let snap = self.snap;
        let Some(rec) = snap.enums().record_def(class) else {
            return Ok(None);
        };
        let function = |symbol: String| {
            Some(Value::Func(std::rc::Rc::new(value::FuncVal {
                symbol,
                captured: Vec::new(),
                bound: None,
                raw: true,
                lambda: None,
                partial: Vec::new(),
                partial_kwargs: Vec::new(),
                attrs: Default::default(),
            })))
        };
        let symbol = match rec.repeated.get(name) {
            Some(last) => format!("{class}.{last}"),
            None => full.clone(),
        };
        // More decorators, or a deleter, make another object.
        let decorators: Vec<_> = self
            .class_body(class)
            .into_iter()
            .flat_map(|(_, body)| body)
            .filter_map(|s| match s {
                Stmt::FunctionDef(d) if d.name.id.as_str() == name => Some(&d.decorator_list),
                _ => None,
            })
            .flatten()
            .filter_map(|d| dotted(&d.expression).map(|p| p.join(".")))
            .collect();
        let setter = rec.property_setters.get(name).cloned();
        if decorators.len() != 1 + usize::from(setter.is_some()) {
            return Ok(None);
        }
        let mut args = vec![function(symbol)];
        let kind = match rec.methods.get(name).map(String::as_str) {
            Some("staticmethod") => super::super::library::STATICMETHOD,
            Some("classmethod") => super::super::library::CLASSMETHOD,
            _ => {
                args.extend(setter.map(function));
                super::super::library::PROPERTY
            }
        };
        let made = self.construct(kind, args, Vec::new(), depth + 1)?;
        if let Some(v) = &made {
            self.class_parts.insert(full, v.clone());
        }
        Ok(made)
    }

    /// The attributes of `v` that the name `n` from outside the analyzed
    /// code may stand for, when they are known and few: those that begin and
    /// end as its text does.
    pub(super) fn named_by(&self, v: &Value, n: &Value) -> Option<Vec<String>> {
        const MOST: usize = 12;
        let class = match v {
            Value::Class(c) => c,
            Value::Object(o) if !value::is_placeholder(&o.class) => o.class.as_str(),
            _ => return None,
        };
        if self.class_has(class, "__getattr__") {
            return None;
        }
        let parts = match n {
            Value::Object(o) => self.text_parts.get(&o.class),
            _ => None,
        };
        let end = |p: Option<&Value>| match p {
            Some(Value::Str(s)) => s.to_string(),
            _ => String::new(),
        };
        let first = end(parts.and_then(|p| p.first()));
        let last = end(parts.and_then(|p| p.last()));
        let names: Vec<String> = (self.names_of(v)?.into_iter())
            .filter(|name| {
                name.len() >= first.len() + last.len()
                    && name.starts_with(&first)
                    && name.ends_with(&last)
                    && (!name.starts_with("__") || first.starts_with("__"))
            })
            .collect();
        (names.len() <= MOST).then_some(names)
    }

    /// `dir(v)` of a class of the analyzed code or an object of one: sorted
    /// names. `None` when a base class or an attribute is not known.
    pub(super) fn names_of(&self, v: &Value) -> Option<Vec<String>> {
        let (class, own) = match v {
            Value::Class(c) => (c.to_string(), Vec::new()),
            Value::Object(o)
                if !value::is_placeholder(&o.class)
                    && !o.unresolved
                    && o.named_after("").0.is_empty() =>
            {
                let mut own: Vec<String> = o
                    .attrs
                    .borrow()
                    .iter()
                    .filter(|(k, _)| !value::is_hidden(k))
                    .map(|(k, _)| k.clone())
                    .collect();
                own.extend(o.unknown.borrow().iter().map(|(k, _)| k.clone()));
                (o.class.clone(), own)
            }
            _ => return None,
        };
        let mut names = self.dict_names_along(&class)?;
        names.extend(own);
        names.extend(self.class_dict_names("object")?);
        // A class finds this one through its metaclass, and leaves it out.
        names.remove("__abstractmethods__");
        Some(names.into_iter().collect())
    }
}

/// The attributes a class body assigns on `self` in functions, as CPython
/// collects them (`__static_attributes__`): not in nested classes.
#[derive(Default)]
struct StoredOnSelf {
    names: BTreeSet<String>,
}

impl<'a> Visitor<'a> for StoredOnSelf {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::ClassDef(_) => {}
            Stmt::AugAssign(a) => self.visit_expr(&a.value),
            Stmt::AnnAssign(a) => {
                if let Some(value) = &a.value {
                    self.visit_expr(value);
                    self.visit_expr(&a.target);
                }
            }
            _ => visitor::walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Attribute(a) = e
            && a.ctx.is_store()
            && matches!(&*a.value, Expr::Name(n) if n.id.as_str() == "self")
        {
            self.names.insert(a.attr.to_string());
        }
        visitor::walk_expr(self, e);
    }
}
