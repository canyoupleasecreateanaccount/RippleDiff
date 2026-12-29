//! Inputs that are objects of plain classes the change is made in: built by
//! their constructors, so that what it sets differently shows.

use super::*;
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
        let (d, _, _) = e.function(&symbol)?;
        Some((*e, symbol, d))
    });
    let Some((env, symbol, d)) = ctor else {
        return Some(vec![make(Vec::new())]);
    };
    let module = env.module_of(&symbol).unwrap_or_default().to_owned();
    let p = &d.parameters;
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
    let values_of = |x: &ast::ParameterWithDefault| values_in(env, &module, d, x);
    let given: Option<Vec<(String, Vec<Value>)>> = (p.posonlyargs.iter().chain(&p.args).skip(1))
        .chain(&p.kwonlyargs)
        .filter(|x| x.default.is_none())
        .map(values_of)
        .collect();
    // `Database(url=None)`, which some constructors turn away.
    let optional: Vec<&ast::ParameterWithDefault> = (p.posonlyargs.iter().chain(&p.args).skip(1))
        .chain(&p.kwonlyargs)
        .filter(|x| matches!(x.default.as_deref(), Some(Expr::NoneLiteral(_))))
        .filter(|x| {
            (envs.iter()).all(|e| constructor_accepts(*e, class, x.parameter.name.id.as_str()))
        })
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
            let name = one.parameter.parameter.name.id.to_string();
            let same = |all: &Vec<(String, Vec<Value>)>| {
                let (_, values) = all.iter().find(|(n, _)| Some(n) == of)?;
                values.first().cloned()
            };
            let value = match of {
                Some(_) => given.as_ref().and_then(same),
                None => values_in(*e, &one.module, one.def, one.parameter)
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

/// A parameter only the constructor of one version needs.
pub(super) struct OnlyThere<'e> {
    pub module: String,
    pub def: &'e StmtFunctionDef,
    pub parameter: &'e ast::ParameterWithDefault,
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
        let init = e.enums().find_method(class, "__init__");
        let Some((symbol, (def, _, _))) =
            init.and_then(|(symbol, _)| Some((symbol.clone(), e.function(&symbol)?)))
        else {
            return Vec::new();
        };
        let p = &def.parameters;
        (p.posonlyargs.iter().chain(&p.args).skip(1))
            .chain(&p.kwonlyargs)
            .filter(|x| x.default.is_none())
            .filter(|x| !constructor_accepts(against, class, x.parameter.name.id.as_str()))
            .map(|parameter| OnlyThere {
                module: e.module_of(&symbol).unwrap_or_default().to_owned(),
                def,
                parameter,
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
        let name = x.parameter.parameter.name.id.as_str();
        telling(annotation_type(
            e,
            &x.module,
            x.parameter.parameter.annotation.as_deref(),
        ))
        .or_else(|| infer_from_usage(x.def, name))
        .or_else(|| ctor_param_usage(e, class, x.def, name))
    };
    let alike = |(x, y): (&OnlyThere, &OnlyThere)| match (kind(other, x), kind(first, y)) {
        (Some(k), Some(l)) => k == l,
        _ => true,
    };
    if here.len() != there.len() || !there.iter().zip(&here).all(alike) {
        return Vec::new();
    }
    for (x, y) in there.iter_mut().zip(&here) {
        x.stands_for = Some(y.parameter.parameter.name.id.to_string());
    }
    there
}

/// The parameters the constructor of `class` cannot be called without.
pub(in crate::simulation) fn required_parameters(env: &dyn SimEnv, class: &str) -> Vec<String> {
    let init = env.enums().find_method(class, "__init__");
    let Some((def, _, _)) = init.and_then(|(symbol, _)| env.function(&symbol)) else {
        return Vec::new();
    };
    let p = &def.parameters;
    (p.posonlyargs.iter().chain(&p.args).skip(1))
        .chain(&p.kwonlyargs)
        .filter(|x| x.default.is_none())
        .map(|x| x.parameter.name.id.to_string())
        .collect()
}
