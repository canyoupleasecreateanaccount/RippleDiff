//! Inputs that are objects of plain classes the change is made in: built by
//! their constructors, so that what it sets differently shows.

use super::*;
use crate::languages::python::value::NewVal;

/// Most classes inside one another built for an input.
const DEPTH: usize = 2;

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
    let given: Option<Vec<(String, Vec<Value>)>> = (p.posonlyargs.iter().chain(&p.args).skip(1))
        .chain(&p.kwonlyargs)
        .filter(|x| x.default.is_none())
        .map(|x| {
            let name = x.parameter.name.id.to_string();
            let ty = telling(annotation_type(
                env,
                &module,
                x.parameter.annotation.as_deref(),
            ));
            let object = ty.is_none() && ctor_param_is_object(env, class, d, &name);
            let ty = ty
                .or_else(|| infer_from_usage(d, &name))
                .or_else(|| ctor_param_usage(env, class, d, &name));
            let values = match ty.as_deref() {
                _ if object => vec![external_input(&name)],
                Some(ty) => held_candidates(ty, lits, 3, envs)?,
                None => candidates(None, lits, 3, envs)?,
            };
            (!values.is_empty()).then_some((name, values))
        })
        .collect();
    RECORD_DEPTH.with(|d| d.set(d.get() - 1));
    let given = given?;
    // A parameter only one version needs or takes.
    let known = |n: &str| given.iter().any(|(g, _)| g == n);
    let accepted = envs.iter().all(|e| {
        given.iter().all(|(n, _)| constructor_accepts(*e, class, n))
            && required_parameters(*e, class).iter().all(|n| known(n))
    });
    if !accepted {
        return None;
    }
    let base: Vec<(String, Value)> = given
        .iter()
        .map(|(n, v)| (n.clone(), v[0].clone()))
        .collect();
    let mut out = vec![make(base.clone())];
    for (i, (_, values)) in given.iter().enumerate() {
        for v in values.iter().skip(1) {
            if out.len() >= cap {
                return Some(out);
            }
            let mut args = base.clone();
            args[i].1 = v.clone();
            out.push(make(args));
        }
    }
    Some(out)
}

/// The parameters the constructor of `class` cannot be called without.
fn required_parameters(env: &dyn SimEnv, class: &str) -> Vec<String> {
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
