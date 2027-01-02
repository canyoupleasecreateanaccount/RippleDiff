//! Inputs that are objects of plain classes the change is made in: built by
//! their constructors, so that what it sets differently shows.

use super::*;
use crate::languages::python::library;
use crate::languages::python::value::NewVal;

/// Most classes inside one another built for an input.
const DEPTH: usize = 2;

thread_local! {
    /// Whether constructors get a value for a parameter that is `None` when
    /// it is not given.
    static GIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether an object was built by a constructor with such a parameter.
    static LEFT_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// From now on constructors get values for the parameters that are `None`
/// when not given, or do not.
pub(super) fn give_optional(give: bool) {
    GIVE.with(|g| g.set(give));
    LEFT_OUT.with(|l| l.set(false));
}

/// Whether an object made since `give_optional` could get more arguments.
pub(super) fn takes_more() -> bool {
    LEFT_OUT.with(|l| l.get())
}

/// The classes, and those derived from them, whose constructor is one of
/// `reached` (the changed functions and all that call them).
pub(crate) fn built_differently(
    reached: &BTreeSet<String>,
    envs: [&dyn SimEnv; 2],
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for f in reached {
        let Some((class, "__init__" | "__new__" | "__post_init__" | "__attrs_post_init__")) =
            f.rsplit_once('.')
        else {
            continue;
        };
        for e in envs.iter().map(|e| e.enums()) {
            if e.module_record(class).is_none() {
                continue;
            }
            out.insert(class.to_owned());
            let inherits = |c: &String| e.find_method(c, "__init__").is_none_or(|(s, _)| s == *f);
            out.extend(e.derived_from(class).into_iter().filter(inherits));
        }
    }
    out
}

/// Objects of the plain class `class`: with the first value of each
/// parameter its constructor needs, then one of them varied at a time.
/// `None` when both versions cannot build one.
pub(super) fn built_objects(
    class: &str,
    lits: &Literals,
    cap: usize,
    envs: &[&dyn SimEnv],
) -> Option<Vec<Value>> {
    let ready = |e: &&dyn SimEnv| {
        let en = e.enums();
        en.module_record(class)
            .is_some_and(|d| d.opaque.is_none() && d.kind == RecordKind::Plain)
            && en.abstract_left(class).is_empty()
    };
    if !envs.iter().all(ready) || RECORD_DEPTH.with(|d| d.get()) >= DEPTH {
        return None;
    }
    let make = |args: Vec<(String, Value)>| {
        Value::New(std::rc::Rc::new(NewVal {
            class: class.to_owned(),
            args,
            unfinished: lits.unfinished,
        }))
    };
    let ctor = envs.iter().find_map(|e| {
        let (symbol, _) = e.enums().find_method(class, "__init__")?;
        e.function(&symbol)?;
        Some(*e)
    });
    let Some(env) = ctor else {
        return Some(vec![make(Vec::new())]);
    };
    let all = taken(env, class).unwrap_or_default();
    RECORD_DEPTH.with(|d| d.set(d.get() + 1));
    let values_in =
        |env: &dyn SimEnv, module: &str, d: &StmtFunctionDef, x: &ast::ParameterWithDefault| {
            let name = x.parameter.name.id.to_string();
            let annotation = x.parameter.annotation.as_deref();
            let ty = telling(annotation_type(env, module, annotation));
            let ty = match ty {
                Some(t) if x.default.is_some() => {
                    t.strip_prefix("optional:").map(str::to_owned).or(Some(t))
                }
                ty => ty,
            };
            let object = ty.is_none() && ctor_param_is_object(env, class, d, &name);
            let ty = ty
                .or_else(|| infer_from_usage(d, &name))
                .or_else(|| ctor_param_usage(env, class, d, &name));
            let mut values = match ty.as_deref() {
                _ if object => vec![external_input(&name)],
                Some(ty) => held_candidates(ty, lits, 3, envs)?,
                None => named::candidates_named(None, &name, lits, 4, envs)?,
            };
            if let Some(shape) = lits.attributes.get(&name).filter(|_| !object) {
                let ty = ty.as_deref();
                values = nested::in_front(Some(values), shape, ty, ty, &name, lits, envs, 4)?;
                values.truncate(4);
            }
            (!values.is_empty()).then_some((name, values))
        };
    let values_of = |x: &Taken| values_in(env, &x.module, x.def, x.parameter);
    let given: Option<Vec<(String, Vec<Value>)>> = (all.iter())
        .filter(|x| x.parameter.default.is_none())
        .map(values_of)
        .collect();
    // `Database(url=None)`, which some constructors turn away.
    let optional: Vec<&Taken> = (all.iter())
        .filter(|x| matches!(x.parameter.default.as_deref(), Some(Expr::NoneLiteral(_))))
        .filter(|x| (envs.iter()).all(|e| constructor_accepts(*e, class, x.name())))
        .collect();
    if !optional.is_empty() {
        LEFT_OUT.with(|l| l.set(true));
    }
    let more: Vec<(String, Value)> = (optional.into_iter())
        .filter(|_| GIVE.with(|g| g.get()))
        .filter_map(values_of)
        .filter_map(|(name, values)| {
            let one = values.into_iter().find(|v| !matches!(v, Value::None))?;
            Some((name, one))
        })
        .collect();
    // What only the other version's constructor needs goes to it alone.
    let mut other = Vec::new();
    for e in envs.iter().filter(|e| !std::ptr::addr_eq(**e, env)) {
        for one in only_there(class, env, *e) {
            let of = one.stands_for.as_ref();
            let name = one.takes.name().to_owned();
            let same = |all: &Vec<(String, Vec<Value>)>| {
                let (_, values) = all.iter().find(|(n, _)| Some(n) == of)?;
                values.first().cloned()
            };
            let value = match of {
                Some(_) => given.as_ref().and_then(same),
                None => values_in(*e, &one.takes.module, one.takes.def, one.takes.parameter)
                    .and_then(|(_, values)| values.into_iter().next()),
            };
            other.extend(value.map(|v| (name, of.cloned(), v)));
        }
    }
    RECORD_DEPTH.with(|d| d.set(d.get() - 1));
    let given = given?;
    let known =
        |n: &String| given.iter().any(|(g, _)| g == n) || other.iter().any(|(g, ..)| g == n);
    // Parameters that are neither the same nor renamed.
    if !(envs.iter()).all(|e| required_parameters(*e, class).iter().all(known)) {
        return None;
    }
    let base: Vec<(String, Value)> = (given.iter())
        .map(|(n, v)| (n.clone(), v[0].clone()))
        .chain(other.iter().map(|(n, _, v)| (n.clone(), v.clone())))
        .collect();
    let mut out: Vec<Value> = (more.into_iter())
        .map(|one| make(base.iter().cloned().chain([one]).collect()))
        .collect();
    out.push(make(base.clone()));
    out.truncate(cap.max(1));
    for (i, (_, values)) in given.iter().enumerate() {
        for v in values.iter().skip(1) {
            if out.len() >= cap {
                return Some(out);
            }
            let mut args = base.clone();
            args[i].1 = v.clone();
            for (k, (_, of, _)) in other.iter().enumerate() {
                if of.as_ref() == Some(&given[i].0) {
                    args[given.len() + k].1 = v.clone();
                }
            }
            out.push(make(args));
        }
    }
    Some(out)
}

/// Whether objects of `class` have the attribute `name`, as far as the code
/// shows: defined in the class or a base, a field, set by a method, or the
/// class makes missing ones up.
pub(super) fn has_attribute(env: &dyn SimEnv, class: &str, name: &str) -> bool {
    let en = env.enums();
    let Some(line) = en.line_of(class) else {
        return true;
    };
    let line: Vec<&str> = line.into_iter().collect();
    let bodies = || line.iter().filter_map(|c| en.body_of(c));
    if ["__getattr__", "__getattribute__", name]
        .iter()
        .any(|n| en.find_method(class, n).is_some())
        || en.class_binds(class, name)
        || bodies().any(|r| r.opaque.is_some() || r.fields.iter().any(|f| f.name == name))
    {
        return true;
    }
    bodies()
        .flat_map(|r| r.methods.keys())
        .filter_map(|m| en.find_method(class, m))
        .filter_map(|(symbol, _)| env.function(&symbol))
        .filter_map(|(d, _, _)| receiver::field_accesses(d, ast::ExprContext::Store))
        .any(|set| set.contains_key(name))
}

/// The classes to give a function that takes objects of `class` and reads
/// `reads` from them, when `class` itself lacks some of those: the classes
/// derived from it that have them (`node.type` of an empty base class),
/// those with most of them first. Empty when `class` has all of them, or no
/// class has.
pub(super) fn derived_with(class: &str, reads: &[String], envs: &[&dyn SimEnv]) -> Vec<String> {
    const MOST: usize = 4;
    let lacks = |c: &str| -> Vec<&String> {
        let had = |a: &&String| !envs.iter().any(|e| has_attribute(*e, c, a));
        reads.iter().filter(had).collect()
    };
    let missing = lacks(class);
    if missing.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(usize, String)> = Vec::new();
    for env in envs {
        for c in env.enums().derived_from(class) {
            let made = |e: &&dyn SimEnv| {
                let en = e.enums();
                en.module_record(&c).is_some_and(|r| r.opaque.is_none())
                    && en.abstract_left(&c).is_empty()
            };
            if found.iter().any(|(_, f)| *f == c) || !envs.iter().all(made) {
                continue;
            }
            let left = lacks(&c).len();
            if left < missing.len() {
                found.push((left, c));
            }
        }
    }
    found.sort_by_key(|(left, _)| *left);
    found.into_iter().take(MOST).map(|(_, c)| c).collect()
}

/// The classes derived from `class` whose objects run its method `entry`
/// another way: they have methods or attributes the method reads that
/// `class` lacks or has otherwise, or it looks its attributes up by name.
pub(super) fn heirs(class: &str, entry: &str, envs: &[&dyn SimEnv]) -> Vec<String> {
    const MOST: usize = 3;
    const LOOKED_AT: usize = 200;
    let method = entry.rsplit('.').next().unwrap_or(entry);
    let defs = || (envs.iter()).filter_map(|e| Some(e.function(entry)?.0));
    let reads: std::collections::BTreeSet<String> = defs()
        .filter_map(|d| receiver::field_accesses(d, ast::ExprContext::Load))
        .flat_map(BTreeMap::into_keys)
        .collect();
    let by_name = defs().any(looks_up_names);
    let mut found: Vec<String> = Vec::new();
    let mut classes = vec![class.to_owned()];
    let mut at = 0;
    while at < classes.len() && at < LOOKED_AT && found.len() < MOST {
        let of = &classes[at];
        let below: Vec<String> = (envs.iter())
            .flat_map(|e| e.enums().derived_from(of))
            .collect();
        for heir in below {
            if classes.contains(&heir) {
                continue;
            }
            let fits = |e: &&dyn SimEnv| {
                let en = e.enums();
                en.module_record(&heir).is_some_and(|r| r.opaque.is_none())
                    && en.abstract_left(&heir).is_empty()
                    && en
                        .find_method(&heir, method)
                        .is_some_and(|(s, _)| s == entry)
            };
            let differs = |e: &&dyn SimEnv| {
                let en = e.enums();
                let symbol = |c: &str, n: &str| en.find_method(c, n).map(|(s, _)| s);
                reads.iter().any(|n| {
                    symbol(&heir, n) != symbol(class, n)
                        || en.body_of(&heir).is_some_and(|b| {
                            b.fields.iter().any(|f| f.name == *n)
                                || b.class_attrs.contains_key(n)
                                || b.class_exprs.contains_key(n)
                        })
                        || has_attribute(*e, &heir, n) && !has_attribute(*e, class, n)
                })
            };
            if envs.iter().all(fits) && (by_name || envs.iter().any(differs)) {
                found.push(heir.clone());
            }
            classes.push(heir);
        }
        at += 1;
    }
    found.truncate(MOST);
    found
}

/// Whether a function looks attributes up by names it computes
/// (`getattr(self, name)`, `self.__dir__()`).
fn looks_up_names(def: &StmtFunctionDef) -> bool {
    struct Looks(bool);
    impl Visitor<'_> for Looks {
        fn visit_expr(&mut self, expr: &Expr) {
            self.0 |= match expr {
                Expr::Call(c) => match c.func.as_ref() {
                    Expr::Name(n) => {
                        matches!(
                            n.id.as_str(),
                            "getattr" | "hasattr" | "dir" | "vars" | "type"
                        )
                    }
                    Expr::Attribute(a) => matches!(a.attr.as_str(), "__dir__" | "getmembers"),
                    _ => false,
                },
                Expr::Attribute(a) => a.attr.as_str() == "__class__",
                _ => false,
            };
            walk_expr(self, expr);
        }
    }
    let mut looks = Looks(false);
    looks.visit_body(&def.body);
    looks.0
}

/// A parameter a constructor takes, with the function that names it and the
/// module of that.
#[derive(Clone)]
pub(super) struct Taken<'e> {
    pub module: String,
    pub def: &'e StmtFunctionDef,
    pub parameter: &'e ast::ParameterWithDefault,
}

impl Taken<'_> {
    pub fn name(&self) -> &str {
        self.parameter.parameter.name.id.as_str()
    }
}

/// The call that hands on what a constructor is given with `**kwargs`.
struct HandingOn<'a> {
    kwargs: &'a str,
    calls: Vec<&'a ast::ExprCall>,
    /// Whether the name is used in another way too.
    read: bool,
}

impl<'a> Visitor<'a> for HandingOn<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        // Nested scopes do not run with the constructor.
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        let name = self.kwargs;
        let kwargs = |e: &Expr| matches!(e, Expr::Name(n) if n.id.as_str() == name);
        if kwargs(expr) {
            self.read = true;
            return;
        }
        if let Expr::Call(c) = expr
            && matches!(c.func.as_ref(), Expr::Attribute(a) if a.attr.id.as_str() == "__init__")
            && (c.arguments.keywords.iter()).any(|k| k.arg.is_none() && kwargs(&k.value))
        {
            self.calls.push(c);
            walk_expr(self, &c.func);
            c.arguments.args.iter().for_each(|a| self.visit_expr(a));
            for k in c.arguments.keywords.iter().filter(|k| !kwargs(&k.value)) {
                self.visit_expr(&k.value);
            }
            return;
        }
        walk_expr(self, expr);
    }
}

/// The constructor that gets what another one is given and does not name.
struct HandedOn<'e> {
    symbol: String,
    module: String,
    def: &'e StmtFunctionDef,
    /// How many of its first parameters, with `self`, and which others the
    /// call gives itself.
    first: usize,
    named: Vec<String>,
    /// Whether the one that hands them on reads them too.
    read: bool,
}

/// The constructor another one hands its `**kwargs` to, and how.
struct Handed {
    symbol: String,
    /// See [`HandedOn`].
    first: usize,
    named: Vec<String>,
    read: bool,
}

/// The constructor `def` (`symbol`, run for an object of `class`) hands its
/// `**kwargs` to: `super().__init__(*args, **kwargs)` or
/// `Base.__init__(self, **kwargs)`.
fn handed_on<'e>(
    env: &'e dyn SimEnv,
    class: &str,
    symbol: &str,
    def: &'e StmtFunctionDef,
) -> Option<HandedOn<'e>> {
    let to = handed_to(env, class, symbol, def)?;
    let (def, _, _) = env.function(&to.symbol)?;
    Some(HandedOn {
        module: env.module_of(&to.symbol).unwrap_or_default().to_owned(),
        symbol: to.symbol,
        def,
        first: to.first,
        named: to.named,
        read: to.read,
    })
}

/// Whether the constructor of the model `class` only takes fields and hands
/// them to the one of pydantic: `def __init__(self, **data)` with
/// `super().__init__(**data)`, or with some of the fields by name.
pub(super) fn hands_fields_on(
    env: &dyn SimEnv,
    class: &str,
    is_field: &dyn Fn(&str) -> bool,
) -> bool {
    let Some((mut symbol, _)) = env.enums().find_method(class, "__init__") else {
        return false;
    };
    for _ in 0..HANDS {
        if symbol == library::MODEL_INIT {
            return true;
        }
        let Some((def, _, _)) = env.function(&symbol) else {
            return false;
        };
        let p = &def.parameters;
        let fields = (p.args.iter().skip(1))
            .chain(&p.kwonlyargs)
            .all(|x| x.default.is_some() || is_field(x.parameter.name.id.as_str()));
        if !p.posonlyargs.is_empty() || !fields {
            return false;
        }
        match handed_to(env, class, &symbol, def) {
            Some(to) => symbol = to.symbol,
            None => return false,
        }
    }
    false
}

fn handed_to(env: &dyn SimEnv, class: &str, symbol: &str, def: &StmtFunctionDef) -> Option<Handed> {
    let p = &def.parameters;
    let mut on = HandingOn {
        kwargs: p.kwarg.as_deref()?.name.id.as_str(),
        calls: Vec::new(),
        read: false,
    };
    def.body.iter().for_each(|stmt| on.visit_stmt(stmt));
    let [call] = on.calls.as_slice() else {
        return None;
    };
    let Expr::Attribute(func) = call.func.as_ref() else {
        return None;
    };
    let owner = symbol.rsplit_once('.')?.0;
    let enums = env.enums();
    let of_super = |e: &Expr| {
        matches!(e, Expr::Call(s)
            if matches!(s.func.as_ref(), Expr::Name(n) if n.id.as_str() == "super"))
    };
    let (next, mut first) = match of_super(&func.value) {
        true => {
            let line = enums.line_of(class)?;
            let mut after = line.iter().skip_while(|c| **c != owner).skip(1);
            let shown = |c: &&&str| {
                enums.module_record(c).is_none() || {
                    let init = enums.find_method(c, "__init__");
                    init.is_some_and(|(s, _)| s.rsplit_once('.').is_some_and(|(o, _)| o == **c))
                }
            };
            (after.find(shown)?.to_string(), 1)
        }
        false => {
            let module = enums.module_record(owner)?.module.clone();
            (enums.resolve(&module, &dotted(&func.value)?)?, 0)
        }
    };
    for a in &call.arguments.args {
        match a {
            Expr::Starred(star) => {
                let own = p.vararg.as_deref().map(|v| v.name.id.as_str());
                let same =
                    matches!(star.value.as_ref(), Expr::Name(n) if Some(n.id.as_str()) == own);
                if !same {
                    return None;
                }
            }
            _ => first += 1,
        }
    }
    let named = (call.arguments.keywords.iter())
        .filter_map(|k| Some(k.arg.as_ref()?.id.to_string()))
        .collect();
    let (symbol, _) = enums.find_method(&next, "__init__")?;
    Some(Handed {
        symbol,
        first,
        named,
        read: on.read,
    })
}

/// Most constructors followed that hand their arguments on.
const HANDS: usize = 8;

/// The parameters the constructor of `class` takes: its own, and of the
/// constructor it hands the others to (`super().__init__(*args, **kwargs)`)
/// those that one cannot do without, or all when it has none of its own.
/// `None` without a constructor in the analyzed code.
pub(super) fn taken<'e>(env: &'e dyn SimEnv, class: &str) -> Option<Vec<Taken<'e>>> {
    let (mut symbol, _) = env.enums().find_method(class, "__init__")?;
    let (mut def, _, _) = env.function(&symbol)?;
    let p = &def.parameters;
    let module = env.module_of(&symbol).unwrap_or_default().to_owned();
    let mut out: Vec<Taken> = (p.posonlyargs.iter().chain(&p.args).skip(1))
        .chain(&p.kwonlyargs)
        .map(|parameter| Taken {
            module: module.clone(),
            def,
            parameter,
        })
        .collect();
    let mut names: BTreeSet<String> = out.iter().map(|x| x.name().to_owned()).collect();
    let none_of_its_own = out.is_empty();
    for _ in 0..HANDS {
        let Some(next) = handed_on(env, class, &symbol, def) else {
            break;
        };
        let p = &next.def.parameters;
        let by_place = p.posonlyargs.len();
        let all = (p.posonlyargs.iter().chain(&p.args).enumerate())
            .filter(|(i, _)| *i >= next.first && *i >= by_place)
            .map(|(_, x)| x)
            .chain(&p.kwonlyargs);
        for parameter in all {
            let name = parameter.parameter.name.id.to_string();
            let wanted = none_of_its_own || parameter.default.is_none();
            if !next.named.contains(&name) && names.insert(name) && wanted {
                out.push(Taken {
                    module: next.module.clone(),
                    def: next.def,
                    parameter,
                });
            }
        }
        (symbol, def) = (next.symbol, next.def);
    }
    Some(out)
}

/// Whether the constructor of `class` takes a keyword `name`, itself or
/// through the one it hands `**kwargs` to. No constructor of the analyzed
/// code: assumed to take it.
pub(super) fn accepts(env: &dyn SimEnv, class: &str, name: &str) -> bool {
    let Some((mut symbol, _)) = env.enums().find_method(class, "__init__") else {
        return true;
    };
    for _ in 0..HANDS {
        let Some((def, _, _)) = env.function(&symbol) else {
            return true;
        };
        let p = &def.parameters;
        let own = (p.posonlyargs.iter().chain(&p.args).chain(&p.kwonlyargs))
            .any(|x| x.parameter.name.id.as_str() == name);
        if own || p.kwarg.is_none() {
            return own;
        }
        match handed_on(env, class, &symbol, def) {
            Some(next) if !next.read => symbol = next.symbol,
            _ => return true,
        }
    }
    true
}

/// A parameter only the constructor of one version needs.
pub(super) struct OnlyThere<'e> {
    pub takes: Taken<'e>,
    /// The parameter of the other version it was before a renaming.
    pub stands_for: Option<String>,
}

/// The parameters the constructor of `class` in `other` cannot be called
/// without and the one in `first` does not take: none when `first` has such
/// ones too and they are not the same ones under other names.
pub(super) fn only_there<'e>(
    class: &str,
    first: &'e dyn SimEnv,
    other: &'e dyn SimEnv,
) -> Vec<OnlyThere<'e>> {
    let lone = |e: &'e dyn SimEnv, against: &dyn SimEnv| -> Vec<OnlyThere<'e>> {
        (taken(e, class).unwrap_or_default().into_iter())
            .filter(|x| x.parameter.default.is_none())
            .filter(|x| !constructor_accepts(against, class, x.name()))
            .map(|takes| OnlyThere {
                takes,
                stands_for: None,
            })
            .collect()
    };
    let mut there = lone(other, first);
    let here = lone(first, other);
    if here.is_empty() || there.is_empty() {
        return there;
    }
    let kind = |e: &dyn SimEnv, x: &OnlyThere| {
        let x = &x.takes;
        let annotation = x.parameter.parameter.annotation.as_deref();
        telling(annotation_type(e, &x.module, annotation))
            .or_else(|| infer_from_usage(x.def, x.name()))
            .or_else(|| ctor_param_usage(e, class, x.def, x.name()))
    };
    let alike = |(x, y): (&OnlyThere, &OnlyThere)| match (kind(other, x), kind(first, y)) {
        (Some(k), Some(l)) => k == l,
        _ => true,
    };
    if here.len() != there.len() || !there.iter().zip(&here).all(alike) {
        return Vec::new();
    }
    for (x, y) in there.iter_mut().zip(&here) {
        x.stands_for = Some(y.takes.name().to_owned());
    }
    there
}

/// The parameters the constructor of `class` cannot be called without.
pub(in crate::simulation) fn required_parameters(env: &dyn SimEnv, class: &str) -> Vec<String> {
    (taken(env, class).unwrap_or_default().iter())
        .filter(|x| x.parameter.default.is_none())
        .map(|x| x.name().to_owned())
        .collect()
}
