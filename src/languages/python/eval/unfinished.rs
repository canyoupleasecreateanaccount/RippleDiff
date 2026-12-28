//! An object whose constructor fails on every value made up for it
//! (`self.path = DATA[language]` with a made-up language): the constructor
//! runs past the statements that fail, and the attributes they would have
//! set are values from outside the analyzed code. What the constructor
//! could compute is kept.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, Stmt};

use super::value::{self, Object, Value};
use super::{Abort, Binding, Ctl, Frame, Interp, R, SimEnv, Val};
use crate::languages::python::enums::RecordKind;

/// The object being built.
pub(super) struct Building {
    class: String,
    /// Not there yet while `__new__` runs.
    object: Option<Rc<Object>>,
    /// Whether its constructor took the arguments and began to run.
    began: bool,
}

/// The attribute of the input `input` that its constructor left without a
/// value in only one of the versions, given the objects both made.
pub fn unevenly_built(input: &str, before: &Value, after: &Value) -> Option<String> {
    let (Value::Object(b), Value::Object(a)) = (before, after) else {
        return None;
    };
    let left_out = |name: &str, v: &Value| {
        let label = format!("{input}.{name}");
        matches!(v, Value::Object(o)
            if value::is_external(&o.class) && value::placeholder_label(&o.class) == label)
    };
    let attrs = b.attrs.borrow();
    let uneven = attrs.iter().find(|(name, v)| {
        a.get(name)
            .is_some_and(|w| left_out(name, v) != left_out(name, &w))
    });
    uneven.map(|(name, _)| name.to_string())
}

impl<'s> Interp<'s> {
    /// The object `class(...)` gives when its constructor goes on after what
    /// fails in it; `input` names the attributes that stay without a value.
    /// `None` when such an object is not made this way.
    pub(super) fn construct_on(
        &mut self,
        class: &str,
        input: &str,
        args: Vec<Val>,
        mut kwargs: Vec<(String, Val)>,
    ) -> Option<R<Val>> {
        let def = self.snap.enums().record_def(class)?.clone();
        // The fields of a dataclass are set before the code that may fail.
        let checked = def.kind == RecordKind::Dataclass
            && !def.own_init()
            && (self.snap.enums().find_method(class, def.post_init()))
                .is_some_and(|(_, kind)| kind.is_empty());
        let made_here = def.kind == RecordKind::Plain || def.own_init() || checked;
        if def.opaque.is_some()
            || def.exception_base.is_some()
            || !made_here
            || self.not_made(class).is_some()
        {
            return None;
        }
        if checked {
            let outer = self.building.replace(Building {
                class: class.to_owned(),
                object: None,
                began: false,
            });
            let made = self.construct(class, args, kwargs, 0);
            self.building = outer;
            if let Ok(Some(Value::Object(obj))) = &made {
                self.fill_in(obj, class, input);
            }
            return Some(made);
        }
        // One that always raises makes no object at all.
        let init = self.snap.enums().find_method(class, "__init__");
        let init = init.and_then(|(symbol, _)| self.snap.function(&symbol));
        if init.is_some_and(|(f, _, _)| f.body.iter().any(|s| matches!(s, Stmt::Raise(_)))) {
            return None;
        }
        // What it cannot do without and nothing was made up for, as only
        // this version has it: not known, and so is what comes from it.
        if let Some((f, _, _)) = init {
            let p = &f.parameters;
            let missing: Vec<String> = (p.args.iter().skip(1 + args.len()))
                .chain(&p.kwonlyargs)
                .filter(|x| x.default.is_none())
                .map(|x| x.parameter.name.id.to_string())
                .filter(|name| kwargs.iter().all(|(k, _)| k != name))
                .collect();
            if p.posonlyargs.is_empty() {
                kwargs.extend(missing.into_iter().map(|name| (name, None)));
            }
        }
        let outer = self.building.replace(Building {
            class: class.to_owned(),
            object: None,
            began: false,
        });
        let made = match self.snap.enums().find_method(class, "__new__") {
            Some((symbol, _)) => {
                let mut all = vec![Some(Value::Class(class.into()))];
                all.extend(args.iter().cloned());
                let kwargs = kwargs.clone();
                self.invoke(&symbol, Binding::Call { args: all, kwargs }, 1)
            }
            None => Ok(None),
        };
        if let Err(e @ Abort::Budget(_)) = made {
            self.building = outer;
            return Some(Err(e));
        }
        let obj = match made {
            Ok(Some(Value::Object(o))) if o.class == class => o,
            // `__new__` gives something else.
            Ok(Some(_)) => {
                self.building = outer;
                return None;
            }
            _ => self.blank_object(class, &def),
        };
        if let Some(b) = &mut self.building {
            b.object = Some(obj.clone());
            b.began = false;
        }
        let r = self.initialize(&obj, args, kwargs, false, 0);
        let began = std::mem::replace(&mut self.building, outer).is_some_and(|b| b.began);
        match r {
            Err(e @ Abort::Budget(_)) => return Some(Err(e)),
            // It does not take these arguments.
            Err(e) if !began => return Some(Err(e)),
            _ => {}
        }
        self.fill_in(&obj, class, input);
        Some(Ok(Some(Value::Object(obj))))
    }

    /// Values from outside for the attributes the constructor of `obj` did
    /// not get to set.
    fn fill_in(&mut self, obj: &Object, class: &str, input: &str) {
        self.reason = None;
        self.first_cause = None;
        for name in set_by_constructor(self.snap, class).iter() {
            if obj.get(name).is_none()
                && let Some(v) = self.external_name(&format!("{input}.{name}"))
            {
                obj.set(name, v);
            }
        }
    }

    /// `__post_init__` of the dataclass object `obj`: when the object is one
    /// of [`Self::construct_on`], it goes on after what fails in it.
    pub(super) fn after_fields(
        &mut self,
        symbol: &str,
        obj: &Rc<Object>,
        binding: Binding,
        depth: usize,
    ) -> R<Val> {
        let mine = match &mut self.building {
            Some(b) if b.class == obj.class && b.object.is_none() => {
                b.object = Some(obj.clone());
                true
            }
            _ => false,
        };
        match self.invoke(symbol, binding, depth) {
            Ok(None) | Err(Abort::Raise { .. }) if mine => Ok(Some(Value::None)),
            r => r,
        }
    }

    /// Whether `f` is a constructor or a `__new__` that builds the object
    /// of [`Self::construct_on`].
    pub(super) fn builds(&mut self, f: &Frame<'s>, me: Option<&str>) -> bool {
        let Some(b) = &mut self.building else {
            return false;
        };
        let of_it = |me: &str| match (&b.object, f.env.get(me)) {
            (Some(made), Some(Some(Value::Object(o)))) => {
                (f.symbol.ends_with(".__init__") || f.symbol.ends_with("_post_init__"))
                    && Rc::ptr_eq(o, made)
            }
            (None, Some(Some(Value::Class(c)))) => {
                f.symbol.ends_with(".__new__") && **c == *b.class
            }
            _ => false,
        };
        let builds = me.is_some_and(of_it);
        b.began |= builds;
        builds
    }

    /// Runs `body`, going on after a statement that raises or cannot be
    /// followed.
    pub(super) fn block_on(&mut self, f: &mut Frame<'s>, body: &'s [Stmt], depth: usize) -> R<Ctl> {
        for stmt in body {
            match self.block(f, std::slice::from_ref(stmt), depth) {
                Ok(Ctl::Normal) => {}
                Ok(Ctl::Blocked(_)) | Err(Abort::Raise { .. }) => {
                    f.blocked = None;
                    self.reason = None;
                    self.first_cause = None;
                }
                other => return other,
            }
        }
        Ok(Ctl::Normal)
    }
}

/// The attributes the constructors of `class` and of its bases set on the
/// object, and the methods they call on it.
fn set_by_constructor(env: &dyn SimEnv, class: &str) -> Arc<Vec<String>> {
    let kept = env.lookups().map(|l| &l.set_by_constructor);
    if let Some(found) = kept.and_then(|k| k.read().ok()?.get(class).cloned()) {
        return found;
    }
    let index = env.enums();
    let line = index.line_of(class).unwrap_or_default();
    let mut todo: Vec<String> = line
        .iter()
        .flat_map(|c| {
            let after = index
                .record_def(c)
                .map_or("__post_init__", |d| d.post_init());
            ["__new__", "__init__", after].map(|m| index.find_method(c, m))
        })
        .filter_map(|found| Some(found?.0))
        .collect();
    let mut seen = BTreeSet::new();
    let mut names: Vec<String> = Vec::new();
    while let Some(symbol) = todo.pop() {
        if !seen.insert(symbol.clone()) {
            continue;
        }
        let Some((def, _, _)) = env.function(&symbol) else {
            continue;
        };
        let me = if symbol.ends_with(".__new__") {
            made_by_new(&def.body)
        } else {
            def.parameters.iter().next().map(|p| p.name().as_str())
        };
        let Some(me) = me else {
            continue;
        };
        let mut on_self = OnSelf {
            me,
            set: Vec::new(),
            called: Vec::new(),
        };
        on_self.visit_body(&def.body);
        names.extend(on_self.set.into_iter().map(str::to_owned));
        let called = on_self.called.iter();
        todo.extend(called.filter_map(|m| Some(index.find_method(class, m)?.0)));
    }
    names.retain(|n| {
        // What a property or a slot of the class keeps is set elsewhere.
        index.find_method(class, n).is_none()
    });
    names.sort_unstable();
    names.dedup();
    let names = Arc::new(names);
    if let Some(mut kept) = kept.and_then(|k| k.write().ok()) {
        kept.insert(class.to_owned(), names.clone());
    }
    names
}

/// The variable a `__new__` keeps its object in (`node =
/// super().__new__(cls)`).
fn made_by_new(body: &[Stmt]) -> Option<&str> {
    body.iter().find_map(|s| {
        let Stmt::Assign(a) = s else { return None };
        let ([Expr::Name(n)], Expr::Call(c)) = (a.targets.as_slice(), a.value.as_ref()) else {
            return None;
        };
        let of_new = matches!(c.func.as_ref(), Expr::Attribute(f) if f.attr.id == "__new__");
        of_new.then_some(n.id.as_str())
    })
}

/// What a method does with its object `me`.
struct OnSelf<'a> {
    me: &'a str,
    set: Vec<&'a str>,
    called: Vec<&'a str>,
}

impl<'a> Visitor<'a> for OnSelf<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        let on_me = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == self.me);
        match e {
            Expr::Attribute(a) if a.ctx.is_store() && on_me(&a.value) => {
                self.set.push(a.attr.as_str());
            }
            Expr::Call(c) => {
                if let Expr::Attribute(a) = c.func.as_ref()
                    && on_me(&a.value)
                {
                    self.called.push(a.attr.as_str());
                }
            }
            _ => {}
        }
        walk_expr(self, e);
    }
}
