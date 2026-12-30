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

use super::func_attrs::marks_abstract;
use super::value::{self, FuncVal, Value};
use super::{Abort, Binding, Ctl, Frame, Interp, R, Val, dotted, is_known_exception};
use crate::languages::python::ParsedModule;
use crate::languages::python::enums::{CUSTOM_DUNDERS, ChangedBy, states_attribute};

/// Statements of one module a run repeats, and the steps it takes for
/// them, at most.
const REPLAY_STATEMENTS: usize = 128;
const REPLAY_STEPS: u64 = 20_000;

/// Whether Python looks the name up on a class to do something with its
/// objects (`__init__`, `__eq__`, `__getattr__`), so that setting it changes
/// more than one attribute.
fn hooks_into(name: &str) -> bool {
    let Some(name) = name.strip_prefix("__").and_then(|n| n.strip_suffix("__")) else {
        return false;
    };
    let operators = "add sub mul matmul truediv floordiv mod divmod pow lshift rshift and xor or";
    let others = "init new del call class bases mro slots dict weakref hash bool len length_hint \
        eq ne lt le gt ge repr str bytes format dir sizeof fspath \
        getattr getattribute setattr delattr get set delete set_name init_subclass \
        class_getitem instancecheck subclasscheck subclasshook prepare \
        getitem setitem delitem missing iter next reversed contains \
        neg pos abs invert int float complex index round trunc floor ceil \
        enter exit await aiter anext aenter aexit \
        copy deepcopy reduce reduce_ex getstate setstate getnewargs getnewargs_ex \
        post_init match_args dataclass_fields dataclass_params";
    let plain = |n: &str| operators.split(' ').any(|o| o == n);
    plain(name)
        || name.strip_prefix(['r', 'i']).is_some_and(plain)
        || others.split_whitespace().any(|o| o == name)
}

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
            namespaces: Default::default(),
            env: Default::default(),
            blocked: None,
            current_stmt: None,
            globals: Default::default(),
            cells: Default::default(),
            yields: None,
            watch: None,
            cm: None,
            class_body: None,
            awaits: false,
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
        // The import of another module changes it once the class is made:
        // for the hook that runs at its class statement it is as written.
        let owner = full.rsplit_once('.').map_or("", |(class, _)| class);
        if change.by == ChangedBy::Elsewhere
            && let Some((_, read)) = self.being_made.iter_mut().find(|(c, _)| c == owner)
        {
            read.insert(full.to_owned());
            return;
        }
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
                    .and_then(|(class, _)| snap.enums().body_of(class))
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
        let of_enum = snap.enums().classes.contains_key(function);
        let done = depth < self.limits.max_depth
            && ranges.iter().all(|&range| {
                let Some(s) = states_attribute(module, owner, range) else {
                    return false;
                };
                // `act.label = "A"` in the class body, `Gate.I = Gate(0)`
                // after an enum.
                if let Stmt::Assign(a) = s
                    && (of_enum && a.targets.len() == 1 || !top(s))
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
                    // The statement is here for what it changes, which a
                    // metaclass that is not followed may do.
                    let turned_away = snap.enums().record_def(&class).is_some_and(|r| {
                        r.made_by_other()
                            || r.opaque.as_deref() == Some(super::super::enums::METACLASS)
                    });
                    if turned_away || self.ready_class(&class).is_some() {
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
        self.being_made.push((class.to_owned(), BTreeSet::new()));
        let done = self.make_class(class, depth);
        for full in self.being_made.pop().unwrap_or_default().1 {
            self.module_state.remove(&full);
        }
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
                let made = self.decorate_in_frame(&mut frame, &d.expression, value.clone(), depth);
                // What it sets is not known; the rest of the class is.
                if !matches!(made, Ok(Some(_)))
                    && let Some(set) = &rec.set_by_decorators
                    && !set.names.iter().any(|n| hooks_into(n))
                {
                    let with = &module.text[d.expression.range()];
                    for name in &set.names {
                        let digest = format!("{}{with}", set.digest);
                        self.set_from_import(&format!("{class}.{name}"), &digest);
                    }
                    self.reason = None;
                    continue;
                }
                match made? {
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
        let before = self.first_cause.take();
        let done = self.invoke(symbol, Binding::Call { args, kwargs }, depth + 1);
        let cause = std::mem::replace(&mut self.first_cause, before);
        Ok(match done? {
            Some(_) => None,
            None => {
                let why = cause.or_else(|| self.reason.clone());
                Some(format!(
                    "{symbol}: {}",
                    why.unwrap_or_else(|| "it did not finish".into())
                ))
            }
        })
    }

    /// What the metaclass of the new class `class` does in its `__new__` and
    /// `__init__`: why one of them did not finish.
    pub(super) fn metaclass_hooks(&mut self, class: &str, depth: usize) -> R<Option<String>> {
        let snap = self.snap;
        let hooks = snap.enums().metaclass_hooks(class);
        if hooks.is_empty() {
            return Ok(None);
        }
        let me = Value::Class(class.into());
        let rec = snap.enums().record_def(class);
        let meta = rec.and_then(|r| r.metaclass.clone()).unwrap_or_default();
        let name = Value::str(class.rsplit('.').next().unwrap_or(class));
        let reads_names = |symbol: &String| {
            let f = snap.function(symbol);
            f.is_some_and(|(def, _, _)| !super::super::enums::keeps_names(def))
        };
        let names = match hooks.iter().any(reads_names) {
            true => match self.names_of_body(class, depth)? {
                Some(names) => Some(names),
                // Only an `__init__` can do without them.
                None if !rec.is_some_and(|r| r.remade) => None,
                None => {
                    let why = self.reason.clone();
                    return Ok(Some(why.unwrap_or_else(|| {
                        format!("the names of the body of {class} are not known")
                    })));
                }
            },
            false => None,
        };
        // The bases when they are known: the code asks for them rarely.
        let bases = self.direct_bases(class).map(|b| {
            Value::tuple(
                b.iter()
                    .filter(|b| *b != "object")
                    .map(|b| Value::Class(b.as_str().into()))
                    .collect(),
            )
        });
        // What the hook reads of a base is what the hook made of it.
        for base in rec.map(|r| &r.bases[..]).unwrap_or_default() {
            if snap.enums().record_def(base).is_some_and(|r| r.remade)
                && let Some(why) = self.ready_class(base)
            {
                return Ok(Some(why));
            }
        }
        for symbol in hooks {
            let makes = symbol.ends_with(".__new__");
            let first = match makes {
                true => Value::Class(meta.as_str().into()),
                false => me.clone(),
            };
            self.making.push(Making {
                class: class.to_owned(),
                bases: bases.clone(),
                names: names.as_ref().map(items_of).unwrap_or_default(),
            });
            let args = vec![
                Some(first),
                Some(name.clone()),
                bases.clone(),
                names.clone(),
            ];
            let before = self.first_cause.take();
            // The import runs without an order of sets, which a hook may loop
            // over: the run has one, and is repeated with others.
            let paused = value::pause_set_order(false);
            let done = self.invoke(
                &symbol,
                Binding::Call {
                    args,
                    kwargs: Vec::new(),
                },
                depth + 1,
            );
            value::pause_set_order(paused);
            self.making.pop();
            let cause = std::mem::replace(&mut self.first_cause, before);
            match done? {
                Some(Value::Class(c)) if makes && &*c == class => {}
                Some(_) if makes => {
                    return Ok(Some(format!("{symbol} gives another class")));
                }
                Some(_) => {}
                None => {
                    let why = cause.or_else(|| self.reason.clone());
                    return Ok(Some(format!(
                        "{symbol}: {}",
                        why.unwrap_or_else(|| "it did not finish".into())
                    )));
                }
            }
        }
        Ok(None)
    }

    /// Whether the outside value `o` was made without anything of the
    /// analyzed code, so that it is no object of its classes.
    pub(super) fn of_outside_only(&self, o: &value::Object) -> bool {
        fn plain(v: &Value, depth: usize) -> bool {
            depth < 8
                && match v {
                    Value::None
                    | Value::Bool(_)
                    | Value::Int(_)
                    | Value::BigInt(_)
                    | Value::Float(_)
                    | Value::Str(_)
                    | Value::Bytes(_) => true,
                    Value::Tuple(t) => t.iter().all(|v| plain(v, depth + 1)),
                    Value::List(l) => l.borrow().iter().all(|v| plain(v, depth + 1)),
                    Value::Dict(d) => {
                        let mut items = d.borrow().iter().cloned().collect::<Vec<_>>();
                        items
                            .drain(..)
                            .all(|(k, v)| plain(&k, depth + 1) && plain(&v, depth + 1))
                    }
                    _ => false,
                }
        }
        let label = value::placeholder_label(&o.class);
        let root = label
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default();
        value::is_external(&o.class)
            && !root.is_empty()
            && !self.snap.enums().has_module(root)
            && value::opaque_args(o).is_none_or(|kept| plain(&kept, 0))
    }

    /// The names of the body of `class` as its metaclass gets them; `None`
    /// when not all are known.
    fn names_of_body(&mut self, class: &str, depth: usize) -> R<Val> {
        let Some(body) = self.body_names(class) else {
            return Ok(self.unknown(format!("the names of the body of {class} are not known")));
        };
        let mut items = Vec::new();
        for name in body.for_metaclass() {
            let made = self.name_of_body(class, &name, depth)?;
            let v = match name.as_str() {
                "__annotations__" | "__classcell__" | "__type_params__" | "__orig_bases__"
                    if made.is_none() =>
                {
                    self.external_name(&format!("{class}.__dict__['{name}']"))
                }
                _ => made,
            };
            let Some(v) = v else {
                return Ok(self.unknown(format!(
                    "what the body of {class} binds to '{name}' is not known"
                )));
            };
            items.push((Value::str(&name), v));
        }
        Ok(Some(Value::dict(items)))
    }

    /// `type.__new__(mcs, name, bases, names)` while a metaclass makes a
    /// class: that class, with what the metaclass changed in the names of
    /// its body.
    pub(super) fn made_by_type(&mut self, args: &[Val], kwargs: &[(String, Val)]) -> Option<Val> {
        let making = self.making.last()?.clone();
        let class = making.class;
        let own = class.rsplit('.').next().unwrap_or(&class).to_owned();
        let same = matches!(args.get(1), Some(Some(v)) if super::as_str(v) == Some(&own))
            && match (args.get(2), &making.bases) {
                (Some(Some(Value::Tuple(given))), Some(Value::Tuple(said))) => Rc::ptr_eq(
                    given, said,
                ) || given.len()
                    == said.len()
                    && given.iter().zip(said.iter()).all(
                        |(x, y)| matches!((x, y), (Value::Class(x), Value::Class(y)) if x == y),
                    ),
                (Some(None), None) => true,
                _ => false,
            };
        if !same || args.len() != 4 || !kwargs.is_empty() {
            return Some(
                self.unknown("a metaclass that gives a class another name or other base classes"),
            );
        }
        let names = match &args[3] {
            Some(v @ Value::Dict(d)) if !d.poisoned() => items_of(v),
            // One that does nothing with them is not given them.
            None if making.names.is_empty() => return Some(Some(Value::Class(class.into()))),
            _ => {
                return Some(self.unknown("a metaclass whose names for the class are not known"));
            }
        };
        let mut order = Vec::new();
        for (k, _) in &names {
            let Some(k) = super::as_str(k) else {
                return Some(self.unknown("a metaclass that gives a class a name that is no str"));
            };
            order.push(k.to_owned());
        }
        let left_out = |(k, _): &&(Value, Value)| {
            super::as_str(k).is_some_and(|k| !order.iter().any(|o| o == k))
        };
        let snap = self.snap;
        for (k, _) in making.names.iter().filter(left_out) {
            let k = super::as_str(k).unwrap_or_default().to_owned();
            let a_method = snap
                .enums()
                .record_def(&class)
                .is_none_or(|r| r.methods.contains_key(&k));
            if a_method || k.starts_with("__") && k.ends_with("__") {
                return Some(self.unknown(format!("a metaclass that leaves out the name '{k}'")));
            }
            let full = format!("{class}.{k}");
            // The value its body made was kept for the metaclass.
            self.module_state.remove(&full);
            self.class_gone.insert(full);
            self.class_stores.insert(k);
        }
        for (k, v) in names {
            let was = making.names.iter().find(|(n, _)| *n == k).map(|(_, v)| v);
            if was.is_some_and(|was| unchanged(was, &v)) {
                continue;
            }
            let k = super::as_str(&k).unwrap_or_default().to_owned();
            // Something of the body the run knows only by its name.
            let open = format!("{class}.__dict__[");
            if value::holds_text_of(&v, &open) {
                return Some(self.unknown(format!(
                    "a metaclass that sets '{k}' to a part of the class body that is not known"
                )));
            }
            // How a class is laid out and what it is called.
            if matches!(k.as_str(), "__slots__" | "__qualname__" | "__module__") {
                if was.is_some_and(|was| *was == v) {
                    continue;
                }
                if k == "__slots__"
                    && was.is_none()
                    && let Some(slots) = match &v {
                        Value::Str(one) => Some(vec![one.to_string()]),
                        Value::Tuple(many) => texts(many.iter()),
                        _ => None,
                    }
                {
                    let mangled = |n: &String| super::super::privates::mangled(&class, n);
                    let slots = slots.iter().map(mangled).collect();
                    self.class_slots.insert(class.clone(), slots);
                    continue;
                }
                return Some(self.unknown(format!("a metaclass that sets {k} of a class")));
            }
            self.store_class_attr(&class, &k, Some(v));
        }
        self.class_names.insert(class.clone(), order);
        Some(Some(Value::Class(class.into())))
    }

    /// Why instances of `class` are not modeled: a decorator of the class or
    /// of a base could not be followed, and may have given another class, or
    /// its metaclass could not.
    pub(super) fn not_made(&mut self, class: &str) -> Option<String> {
        let why = self.ready_class(class)?;
        let index = self.snap.enums();
        let rec = index.record_def(class)?;
        std::iter::once(class)
            .chain(rec.bases.iter().map(String::as_str))
            .any(|c| {
                index
                    .record_def(c)
                    .is_some_and(|r| r.remade || r.runs_decorators && !r.kept_by_decorators)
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
            Value::Class(c) => self.metaclass_method(c, name).is_some(),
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

    /// What the body of `class` binds, in its order; `None` when that is not
    /// known.
    fn body_names(&self, class: &str) -> Option<BodyNames> {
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
        const OWN: [&str; 5] = [
            "__module__",
            "__qualname__",
            "__doc__",
            "__dict__",
            "__weakref__",
        ];
        if names.iter().any(|n| OWN.contains(&n.as_str())) {
            return None;
        }
        let doc = matches!(body.first(), Some(Stmt::Expr(e)) if e.value.is_string_literal_expr());
        Some(BodyNames {
            names,
            annotated,
            doc,
            of_generic: def.bases().iter().any(Expr::is_subscript_expr)
                || def.type_params.is_some(),
            type_params: def.type_params.is_some(),
            cell: names_its_class(&def.body),
        })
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
            || direct.iter().any(|b| b == "typing.Protocol")
        {
            return None;
        }
        let line = self.class_line(class)?;
        let body = self.body_names(class)?;
        let mut names = body.names.clone();
        // A class without `__slots__` gives its objects a `__dict__` and a
        // `__weakref__`, unless a base does.
        let slots = self.own_slots(class)?;
        let has = |c: &String, name: &str| -> Option<bool> {
            Some(match self.own_slots(c)? {
                Some(slots) => slots.iter().any(|s| s == name),
                None => index.record_def(c).is_some() || is_known_exception(c),
            })
        };
        let mut from_base = [false; 2];
        for c in &line[1..] {
            from_base[0] |= has(c, "__dict__")?;
            from_base[1] |= has(c, "__weakref__")? && !is_known_exception(c);
        }
        // What the metaclass put there, too.
        if let Some(made) = self.class_names.get(class) {
            names = made
                .iter()
                .filter(|n| *n != "__qualname__" && *n != "__classcell__")
                .cloned()
                .collect();
        }
        let stored = format!("{class}.");
        let mut later: Vec<&str> = (self.module_state.keys())
            .filter_map(|k| k.strip_prefix(&stored))
            .filter(|n| !n.contains('.') && !names.iter().any(|x| x == n))
            .collect();
        if !later.is_empty() {
            // They follow the others in the order they were stored, which
            // is known for those stored while the class is made, and one
            // after them.
            let log = self.names_stored.get(class)?;
            let order: Vec<&(String, bool)> = log
                .iter()
                .filter(|(n, _)| later.contains(&n.as_str()))
                .collect();
            let by_others = order.iter().filter(|(_, makes)| !makes).count();
            let last_only = by_others == 0 || by_others == 1 && order.last().is_some_and(|l| !l.1);
            if order.len() != later.len() || !last_only {
                return None;
            }
            later = order.iter().map(|(n, _)| n.as_str()).collect();
        }
        let mut all: Vec<String> = Vec::new();
        let mut add = |n: &str| {
            if !all.iter().any(|x| x == n) {
                all.push(n.to_owned());
            }
        };
        add("__module__");
        add("__firstlineno__");
        if body.annotated {
            add("__annotations__");
        }
        if body.doc {
            add("__doc__");
        }
        names.iter().for_each(|n| add(n));
        add("__static_attributes__");
        if body.of_generic {
            add("__orig_bases__");
        }
        if let Some(slots) = &slots {
            slots.iter().filter(|s| !added(s)).for_each(|s| add(s));
        }
        for (name, from_base) in ["__dict__", "__weakref__"].into_iter().zip(from_base) {
            let own = match &slots {
                Some(slots) => slots.iter().any(|s| s == name),
                None => !from_base,
            };
            if own {
                add(name);
            }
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
        later.into_iter().for_each(add);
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

    /// The names in the `__slots__` of the body of `class` as attributes,
    /// sorted; `Some(None)` when it has none, `None` when that is not known.
    pub(super) fn own_slots(&self, class: &str) -> Option<Option<Vec<String>>> {
        let index = self.snap.enums();
        if index.record_def(class).is_none() {
            return Some(None);
        }
        if let Some(made) = self.class_slots.get(class) {
            return Some(Some(made.clone()));
        }
        if !self
            .body_names(class)?
            .names
            .iter()
            .any(|n| n == "__slots__")
        {
            return Some(None);
        }
        // A list, set or dict in the text is no constant of the class.
        let given = match index.class_attr(class, "__slots__") {
            Some(Value::Str(one)) => vec![one.to_string()],
            Some(Value::Tuple(many)) => texts(many.iter())?,
            Some(_) => return None,
            None => {
                let mut given = None;
                for s in self.class_body(class)?.1 {
                    if let Stmt::Assign(a) = s
                        && a.targets
                            .iter()
                            .any(|t| matches!(t, Expr::Name(n) if n.id.as_str() == "__slots__"))
                    {
                        given = Some(literal_texts(&a.value)?);
                    }
                }
                given?
            }
        };
        let mut names: Vec<String> = given
            .iter()
            .map(|n| super::super::privates::mangled(class, n))
            .collect();
        names.sort();
        Some(Some(names))
    }

    /// The slots of the objects of `class` when these have no `__dict__`.
    pub(super) fn slots_only(&mut self, class: &str) -> Option<Rc<Vec<String>>> {
        if let Some(known) = self.all_slots.get(class) {
            return known.clone();
        }
        let index = self.snap.enums();
        let of = |c: &String| match super::super::enums::LINE_ENDS.contains(&c.as_str()) {
            true => Some(Vec::new()),
            false => {
                index.record_def(c)?;
                let slots = self.own_slots(c)??;
                (!slots.iter().any(|s| s == "__dict__")).then_some(slots)
            }
        };
        let line = self.class_line(class);
        let line = line.filter(|_| self.outside_base(class).is_none());
        let all: Option<Vec<Vec<String>>> = line.and_then(|l| l.iter().map(of).collect());
        let all = all.map(|slots| Rc::new(slots.concat()));
        // A metaclass that still makes the class may give it slots.
        if self.making.is_empty() {
            self.all_slots.insert(class.to_owned(), all.clone());
        }
        all
    }

    /// What `C.__dict__` has as `name`; `None` when that is not known.
    fn name_of_body(&mut self, class: &str, name: &str, depth: usize) -> R<Val> {
        let of = Value::Class(class.into());
        let index = self.snap.enums();
        if let Some(stored) = self.stored_in(class, name, None) {
            return Ok(stored);
        }
        let Some(rec) = index.record_def(class) else {
            return Ok(None);
        };
        match name {
            "__module__" | "__qualname__" => return Ok(self.class_name_attr(class, name)),
            "__doc__" => {
                let doc = self.doc_of_class(class).flatten();
                return Ok(Some(doc.unwrap_or(Value::None)));
            }
            "__annotations__" => return self.class_annotations(class, depth),
            "__classcell__" => {
                let full = format!("{class}.{name}");
                if let Some(part) = self.class_parts.get(&full) {
                    return Ok(Some(part.clone()));
                }
                let cell =
                    self.construct(super::super::library::CELL, vec![], vec![], depth + 1)?;
                if let Some(v) = &cell {
                    self.class_parts.insert(full, v.clone());
                }
                return Ok(cell);
            }
            _ => {}
        }
        let kind = rec.methods.get(name).map(String::as_str);
        if let Some("property" | "cached_property" | "staticmethod" | "classmethod") = kind {
            return self.class_part(class, name, depth);
        }
        if let Some(v) = self.added_to_dict(class, name, depth)? {
            return Ok(Some(v));
        }
        Ok(match kind {
            _ if !index.class_binds(class, name) => None,
            Some("decorated") => {
                let symbol = rec.symbol_of(class, name);
                self.decorated(&symbol, depth)?.ok()
            }
            // As the body has it, without what reading it from the class
            // makes of a descriptor.
            None if let Some(v) = self.class_expr_value(class, name, None, depth)? => v,
            None | Some("") => self.get_attribute(&of, name, depth)?.flatten(),
            _ => None,
        })
    }

    /// The annotations of the names of a class body; `None` when some may
    /// not be made.
    pub(super) fn class_notes(&self, class: &str) -> Option<Vec<(&'s str, &'s Expr)>> {
        let (_, body) = self.class_body(class)?;
        let mut notes: Vec<(&'s str, &'s Expr)> = Vec::new();
        for s in body {
            match s {
                Stmt::AnnAssign(a) => {
                    if let Expr::Name(n) = &*a.target {
                        notes.retain(|(name, _)| *name != n.id.as_str());
                        notes.push((n.id.as_str(), &a.annotation));
                    }
                }
                // One that may not run.
                Stmt::If(_) | Stmt::Try(_) | Stmt::With(_) | Stmt::For(_) | Stmt::While(_) => {
                    return None;
                }
                _ => {}
            }
        }
        Some(notes)
    }

    /// `Class.__annotations__`: of the names annotated in its body, `None`
    /// when they are not known.
    fn class_annotations(&mut self, class: &str, depth: usize) -> R<Val> {
        let full = format!("{class}.__annotations__");
        if let Some(part) = self.class_parts.get(&full) {
            return Ok(Some(part.clone()));
        }
        let Some(notes) = self.class_notes(class) else {
            return Ok(None);
        };
        let module = match self.snap.enums().record_def(class) {
            Some(rec) => rec.module.clone(),
            None => return Ok(None),
        };
        let mut items = Vec::new();
        for (name, v) in self.notes_as_values(class, &module, notes, depth) {
            let Some(v) = v else { return Ok(None) };
            items.push((Value::str(&name), v));
        }
        let made = Value::dict(items);
        self.class_parts.insert(full, made.clone());
        Ok(Some(made))
    }

    /// [`Interp::class_annotations`] of a class with a base outside the
    /// analyzed code: those of its own body. A `TypedDict` has those of its
    /// bases before them, and a text among them is a `ForwardRef`.
    fn annotations_over_outside(&mut self, class: &str, depth: usize) -> R<Val> {
        let typed = |b: &String| {
            matches!(
                b.as_str(),
                "typing.TypedDict" | "typing_extensions.TypedDict"
            )
        };
        let typed_dict = self.outside_bases(class).iter().any(typed);
        let own = match self.class_annotations(class, depth)? {
            Some(Value::Dict(d)) => d.borrow().to_vec(),
            _ => return Ok(None),
        };
        if !typed_dict {
            return match own.is_empty() {
                // Python before 3.14 gives those of a base then.
                true => Ok(None),
                false => Ok(self.class_annotations(class, depth)?),
            };
        }
        let full = format!("{class}.(typed)");
        if let Some(part) = self.class_parts.get(&full) {
            return Ok(Some(part.clone()));
        }
        let mut items: Vec<(Value, Value)> = Vec::new();
        let mut put = |k: Value, v: Value| match items.iter_mut().find(|(name, _)| *name == k) {
            Some(held) => held.1 = v,
            None => items.push((k, v)),
        };
        let bases = match self.snap.enums().record_def(class) {
            Some(rec) if depth < self.limits.max_depth => rec.bases.clone(),
            _ => return Ok(None),
        };
        for b in bases.iter().filter(|b| !typed(b)) {
            match self.annotations_over_outside(b, depth + 1)? {
                Some(Value::Dict(d)) => d
                    .borrow()
                    .iter()
                    .for_each(|(k, v)| put(k.clone(), v.clone())),
                _ => return Ok(None),
            }
        }
        for (k, v) in own {
            let v = match &v {
                Value::Str(text) => value::external_object(&format!("typing.ForwardRef({text:?})")),
                _ => v,
            };
            put(k, v);
        }
        let made = Value::dict(items);
        self.class_parts.insert(full, made.clone());
        Ok(Some(made))
    }

    /// Whether nothing `class` derives from is written as `Base[T]`, for
    /// which Python keeps the bases as they are written.
    pub(super) fn lacks_orig_bases(&self, class: &str) -> bool {
        let known = |c: &String| match self.snap.enums().record_def(c) {
            Some(_) => self.body_names(c).is_some_and(|b| !b.of_generic),
            None => true,
        };
        self.class_line(class)
            .is_some_and(|line| line.iter().all(known))
    }

    /// What Python itself gives the class `class` of the analyzed code as
    /// `name`, when nothing of its body or its bases does.
    pub(super) fn given_to_class(
        &mut self,
        class: &str,
        name: &str,
        depth: usize,
    ) -> R<Option<Val>> {
        let index = self.snap.enums();
        if index.record_def(class).is_none() {
            return Ok(None);
        }
        if self.class_line(class).is_none() {
            return match name {
                "__annotations__" => Ok(self.annotations_over_outside(class, depth)?.map(Some)),
                _ => Ok(None),
            };
        }
        Ok(match name {
            "__doc__" => Some(match self.doc_of_class(class) {
                Some(doc) => doc,
                // Made by a decorator, as for a dataclass without one.
                None => self.unknown(format!("the __doc__ of {class} is not known")),
            }),
            "__firstlineno__" | "__static_attributes__" => {
                self.added_to_dict(class, name, depth)?.map(Some)
            }
            "__annotations__" => self.class_annotations(class, depth)?.map(Some),
            // `Base[T]` is a value of `typing`.
            "__orig_bases__" => {
                let line = self.class_line(class).unwrap_or_default();
                let own = |c: &&String| self.body_names(c).is_some_and(|b| b.of_generic);
                let Some(of) = line.iter().find(own) else {
                    return Ok(None);
                };
                let count = self.class_body(of).map_or(0, |(def, _)| def.bases().len());
                let written = (0..count)
                    .map(|i| self.external_name(&format!("{of}.__orig_bases__[{i}]")))
                    .collect::<Option<Vec<_>>>();
                Some(written.map(Value::tuple))
            }
            "__type_params__" => {
                let plain = self
                    .class_body(class)
                    .is_some_and(|(def, _)| def.type_params.is_none());
                plain.then(|| Some(Value::tuple(Vec::new())))
            }
            _ => None,
        })
    }

    /// `Class.__dict__[name]` of a class whose whole dictionary is not
    /// known, because of a base from outside: its own body and the code
    /// that ran say whether the name is there. `Some(None)`: it is not.
    pub(super) fn class_dict_item(
        &mut self,
        class: &str,
        name: &str,
        depth: usize,
    ) -> Option<Option<Value>> {
        let rec = self.snap.enums().record_def(class)?;
        if name.starts_with("__")
            || rec.kind != super::super::enums::RecordKind::Plain
            || !(rec.class_decorators.is_empty() || rec.runs_decorators)
            || rec.metaclass.is_some()
            || self.ready_class(class).is_some()
        {
            return None;
        }
        let body = self.body_names(class)?;
        if let Some(v) = self.module_state.get(&format!("{class}.{name}")) {
            return v.clone().map(Some);
        }
        if !body.names.iter().any(|n| n == name) {
            let base = self.outside_base(class)?;
            self.notes.insert(format!(
                "{class} is taken to have only the names its own code gives it, not what its base class {base} from outside adds"
            ));
            return Some(None);
        }
        let held = self.name_of_body(class, name, depth).ok()?;
        held.or_else(|| self.external_name(&format!("{class}.__dict__['{name}']")))
            .map(Some)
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
        let mut items = Vec::new();
        for name in names {
            // A `property` or `staticmethod` object, or a value that is not
            // known: the run knows only that it is there.
            let held = match class {
                "object" => self.of_object(&name, depth)?,
                _ => self.name_of_body(class, &name, depth)?,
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

    /// `object.__dict__[name]`.
    fn of_object(&mut self, name: &str, depth: usize) -> R<Val> {
        const DOC: &str = "The base class of the class hierarchy.\n\nWhen called, it accepts no \
            arguments and returns a new featureless\ninstance that has no instance attributes and \
            cannot be given any.\n";
        if let Some(v) = self.object_slot("object", name) {
            return Ok(Some(v));
        }
        match name {
            "__doc__" => Ok(Some(Value::str(DOC))),
            "__class__" | "__init_subclass__" | "__subclasshook__" => {
                let full = format!("object.{name}");
                if let Some(part) = self.class_parts.get(&full) {
                    return Ok(Some(part.clone()));
                }
                let args = vec![Some(Value::str(name)), Some(Value::str("object"))];
                let class = match name {
                    "__class__" => super::super::library::GETSET,
                    _ => super::super::library::CLASS_SLOT,
                };
                let made = self.construct(class, args, vec![], depth + 1)?;
                if let Some(v) = &made {
                    self.class_parts.insert(full, v.clone());
                }
                Ok(made)
            }
            _ => Ok(None),
        }
    }

    /// What Python itself puts into the `__dict__` of `class` as `name`.
    pub(super) fn added_to_dict(
        &mut self,
        class: &str,
        name: &str,
        depth: usize,
    ) -> R<Option<Value>> {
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
                let Some(left) = self.abstract_names(class) else {
                    return Ok(None);
                };
                Some(Value::Set(
                    Rc::new(super::super::watch::Tracked::new(
                        left.iter().map(|n| Value::str(n)).collect(),
                    )),
                    true,
                ))
            }
            _ if let Some(slots) = self.own_slots(class).flatten()
                && !added(name)
                && slots.iter().any(|s| s == name) =>
            {
                let full = format!("{class}.{name}");
                if let Some(part) = self.class_parts.get(&full) {
                    return Ok(Some(part.clone()));
                }
                let short = class.rsplit('.').next().unwrap_or(class);
                let args = vec![Some(Value::str(name)), Some(Value::str(short))];
                let made =
                    self.construct(super::super::library::MEMBER, args, vec![], depth + 1)?;
                if let Some(v) = &made {
                    self.class_parts.insert(full, v.clone());
                }
                made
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

    /// The names in `Class.__abstractmethods__`, sorted; `None` when they
    /// are not known. A class can give itself others than its body has.
    pub(super) fn abstract_names(&self, class: &str) -> Option<Vec<String>> {
        const NAMES: &str = "__abstractmethods__";
        let index = self.snap.enums();
        if !self.class_stores.contains(NAMES) {
            return Some(index.abstract_in_bodies(class));
        }
        let stored = |c: &str, name: &str| self.module_state.get(&format!("{c}.{name}"));
        if let Some(set) = stored(class, NAMES) {
            let mut names: Vec<String> = match set {
                Some(Value::Set(s, _)) => (s.borrow().iter())
                    .map(|n| super::as_str(n).map(str::to_owned))
                    .collect::<Option<_>>()?,
                _ => return None,
            };
            names.sort();
            return Some(names);
        }
        let Some(rec) = index.record_def(class) else {
            return Some(Vec::new());
        };
        if !rec.bases.iter().any(|b| stored(b, NAMES).is_some()) {
            return Some(index.abstract_in_bodies(class));
        }
        // As `ABCMeta` finds them: the marked ones of the body, and those
        // of the bases that still are what the class has under the name.
        if !index.by_abc_meta(class) {
            return Some(Vec::new());
        }
        let mut left: BTreeSet<String> = rec.abstract_inherited.clone();
        for base in rec.direct.as_ref()? {
            left.extend(self.abstract_names(base)?);
        }
        let line = self.class_line(class)?;
        let marked = |name: &String| {
            for c in &line {
                match stored(c, name) {
                    Some(Some(Value::Func(f))) => return self.is_abstract(f),
                    Some(_) => return false,
                    None => {}
                }
                if let Some(rec) = index.record_def(c)
                    && rec.body_names.contains(name)
                {
                    return rec.abstract_methods.contains(name);
                }
            }
            true
        };
        left.retain(marked);
        left.extend(rec.abstract_methods.iter().cloned());
        Some(left.into_iter().collect())
    }

    /// The object the body of `class` binds to `name` with `@property`,
    /// `@staticmethod` or `@classmethod`.
    pub(super) fn class_part(&mut self, class: &str, name: &str, depth: usize) -> R<Val> {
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
        let symbol = rec.symbol_of(class, name);
        if rec.outside_properties.contains(name) {
            let args = [function(symbol), Some(Value::Class(class.into()))];
            return Ok(self.external_call(&full, &args, &[]));
        }
        // More decorators make another object. The mark of
        // `@abstractmethod` next to the function is one of the function.
        let decorators: usize = self
            .class_body(class)
            .into_iter()
            .flat_map(|(_, body)| body)
            .filter_map(|s| match s {
                Stmt::FunctionDef(d) if d.name.id.as_str() == name => Some(&d.decorator_list[..]),
                _ => None,
            })
            .map(|list| match list {
                [first @ .., last] if !first.is_empty() && marks_abstract(last) => first.len(),
                _ => list.len(),
            })
            .sum();
        let of_class = |s: &String| format!("{class}.{s}");
        let setter = rec.property_setters.get(name).map(of_class);
        let deleter = rec.property_deleters.get(name).map(of_class);
        if decorators != 1 + usize::from(setter.is_some()) + usize::from(deleter.is_some()) {
            return Ok(None);
        }
        let mut args = vec![function(symbol)];
        let kind = match rec.methods.get(name).map(String::as_str) {
            Some("staticmethod") => super::super::library::STATICMETHOD,
            Some("classmethod") => super::super::library::CLASSMETHOD,
            Some("cached_property") => super::super::library::CACHED_PROPERTY,
            _ => {
                if setter.is_some() || deleter.is_some() {
                    args.push(setter.map_or(Some(Value::None), &function));
                }
                args.extend(deleter.map(&function));
                super::super::library::PROPERTY
            }
        };
        let made = self.construct(kind, args, Vec::new(), depth + 1)?;
        if let Some(v) = &made {
            if let Value::Object(o) = v
                && kind == super::super::library::CACHED_PROPERTY
            {
                o.set("attrname", Value::str(name));
            }
            self.class_parts.insert(full, v.clone());
        }
        Ok(made)
    }

    /// The attributes of `v` that the name `n` from outside the analyzed
    /// code may stand for, when they are known and few: those that begin and
    /// end as its text does.
    pub(super) fn named_by(&mut self, v: &Value, n: &Value) -> Option<Vec<String>> {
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
    pub(super) fn names_of(&mut self, v: &Value) -> Option<Vec<String>> {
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
        for c in self.class_line(&class)? {
            if self.ready_class(&c).is_some() {
                return None;
            }
        }
        let mut names = self.dict_names_along(&class)?;
        names.extend(own);
        names.extend(self.class_dict_names("object")?);
        Some(names.into_iter().collect())
    }

    /// `inspect.getmembers(object, predicate)` of a class or an object of the
    /// analyzed code.
    pub(super) fn members_call(
        &mut self,
        mut args: Vec<Value>,
        mut kwargs: Vec<(String, Value)>,
        depth: usize,
    ) -> R<Val> {
        // What the interpreter keeps in a class: no function, method or
        // class.
        const DATA: &[&str] = &[
            "__abstractmethods__",
            "__annotations__",
            "__dict__",
            "__doc__",
            "__firstlineno__",
            "__module__",
            "__orig_bases__",
            "__parameters__",
            "__slots__",
            "__static_attributes__",
            "__type_params__",
            "__weakref__",
            "_abc_impl",
        ];
        for name in ["object", "predicate"].iter().skip(args.len()) {
            let Some(at) = kwargs.iter().position(|(k, _)| k == name) else {
                break;
            };
            args.push(kwargs.remove(at).1);
        }
        let names = match args.first() {
            Some(v) if kwargs.is_empty() && args.len() < 3 => self.names_of(v),
            _ => None,
        };
        let (Some(names), Some(of_object)) = (names, self.class_dict_names("object")) else {
            let args: Vec<Val> = args.into_iter().map(Some).collect();
            let kwargs: Vec<(String, Val)> =
                (kwargs.into_iter()).map(|(k, v)| (k, Some(v))).collect();
            return Ok(self.external_call("inspect.getmembers", &args, &kwargs));
        };
        let me = args[0].clone();
        let test = args.get(1).filter(|p| !matches!(p, Value::None)).cloned();
        let class = match &me {
            Value::Class(c) => c.to_string(),
            Value::Object(o) => o.class.clone(),
            _ => return Ok(None),
        };
        let given = self.dict_names_along(&class).unwrap_or_default();
        let made = |n: &String| match &me {
            Value::Object(o) => o.get(n).is_some(),
            _ => false,
        };
        // What tells functions, methods and classes from the rest.
        let kinds = match &test {
            Some(Value::Func(f)) => matches!(
                f.symbol.strip_prefix("<builtin>.inspect."),
                Some(
                    "isfunction"
                        | "ismethod"
                        | "isclass"
                        | "iscoroutinefunction"
                        | "isgeneratorfunction"
                        | "isasyncgenfunction"
                )
            ),
            _ => false,
        };
        let mut found = Vec::new();
        for n in &names {
            let slot = of_object.contains(n) && !given.contains(n) && !made(n);
            if kinds && n != "__class__" && (slot || DATA.contains(&n.as_str())) {
                continue;
            }
            let v = match self.get_attribute(&me, n, depth) {
                Ok(Some(Some(v))) => v,
                Ok(Some(None)) => return Ok(None),
                Err(Abort::Raise { exc, .. })
                    if exc == "AttributeError" && matches!(me, Value::Object(_)) =>
                {
                    continue;
                }
                Ok(None) => {
                    return Ok(self.unknown(format!(
                        "inspect.getmembers(): the member {n} of {class} is not known"
                    )));
                }
                Err(e) => return Err(e),
            };
            if let Some(test) = &test {
                let said = self.call_value(test, vec![Some(v.clone())], Vec::new(), depth)?;
                match self.truth_value(said)? {
                    Some(yes) if yes.truthy() => {}
                    Some(_) => continue,
                    None => return Ok(None),
                }
            }
            found.push(Value::tuple(vec![Value::str(n), v]));
        }
        Ok(Some(Value::list(found)))
    }
}

/// A class a metaclass is making: its bases, and the names of its body as
/// the metaclass got them.
#[derive(Clone, Default)]
pub(super) struct Making {
    pub(super) class: String,
    bases: Val,
    names: Vec<(Value, Value)>,
}

/// What a class body binds (see [`Interp::body_names`]).
struct BodyNames {
    names: Vec<String>,
    annotated: bool,
    doc: bool,
    of_generic: bool,
    type_params: bool,
    cell: bool,
}

impl BodyNames {
    /// The names a metaclass gets, in the order of CPython 3.13.
    fn for_metaclass(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        let mut add = |there: bool, n: &str| {
            if there && !all.iter().any(|x| x == n) {
                all.push(n.to_owned());
            }
        };
        add(true, "__module__");
        add(true, "__qualname__");
        add(true, "__firstlineno__");
        add(self.type_params, "__type_params__");
        add(self.annotated, "__annotations__");
        add(self.doc, "__doc__");
        self.names.iter().for_each(|n| add(true, n));
        add(true, "__static_attributes__");
        add(self.cell, "__classcell__");
        add(self.of_generic, "__orig_bases__");
        all
    }
}

/// Whether a method of the class body needs the cell Python keeps the class
/// in: it uses `super` or `__class__`.
fn names_its_class(body: &[Stmt]) -> bool {
    struct Uses(bool, u32);
    impl<'a> Visitor<'a> for Uses {
        fn visit_stmt(&mut self, s: &'a Stmt) {
            match s {
                Stmt::ClassDef(_) => {}
                Stmt::FunctionDef(_) => {
                    self.1 += 1;
                    visitor::walk_stmt(self, s);
                    self.1 -= 1;
                }
                _ => visitor::walk_stmt(self, s),
            }
        }
        fn visit_expr(&mut self, e: &'a Expr) {
            self.0 |= self.1 > 0
                && matches!(e, Expr::Name(n) if matches!(n.id.as_str(), "super" | "__class__"));
            visitor::walk_expr(self, e);
        }
    }
    let mut uses = Uses(false, 0);
    uses.visit_body(body);
    uses.0
}

fn items_of(v: &Value) -> Vec<(Value, Value)> {
    match v {
        Value::Dict(d) => d.quiet().clone(),
        _ => Vec::new(),
    }
}

/// Whether a metaclass left a name of the class body as it was.
fn unchanged(was: &Value, now: &Value) -> bool {
    match (was, now) {
        (Value::Object(x), Value::Object(y)) => Rc::ptr_eq(x, y),
        (Value::Func(x), Value::Func(y)) => Rc::ptr_eq(x, y),
        (Value::List(x), Value::List(y)) => Rc::ptr_eq(x, y),
        (Value::Dict(x), Value::Dict(y)) => Rc::ptr_eq(x, y),
        (Value::Set(x, _), Value::Set(y, _)) => Rc::ptr_eq(x, y),
        (Value::Class(x), Value::Class(y)) => x == y,
        (Value::None, Value::None) => true,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Tuple(x), Value::Tuple(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

/// The attributes a class body assigns on `self` in functions, as CPython
/// collects them (`__static_attributes__`): not in nested classes.
/// The names of `__slots__` that give the objects of a class more than an
/// attribute.
fn added(name: &str) -> bool {
    matches!(name, "__dict__" | "__weakref__")
}

fn texts<'v>(values: impl Iterator<Item = &'v Value>) -> Option<Vec<String>> {
    values
        .map(|v| super::as_str(v).map(str::to_owned))
        .collect()
}

/// The texts a list, a set or the keys of a dict are, as written.
fn literal_texts(e: &Expr) -> Option<Vec<String>> {
    let items: Vec<&Expr> = match e {
        Expr::List(l) => l.elts.iter().collect(),
        Expr::Set(s) => s.elts.iter().collect(),
        Expr::Dict(d) => d
            .items
            .iter()
            .map(|i| i.key.as_ref())
            .collect::<Option<_>>()?,
        _ => return None,
    };
    items
        .iter()
        .map(|e| e.as_string_literal_expr().map(|s| s.value.to_string()))
        .collect()
}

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
