//! Parameters that the decorators of a function give, not its callers
//! (`func(session, *args, **kwargs)`, `func(self, env=env, *args)`). With a
//! value from the caller as well, every call fails before the function runs.

use super::*;

/// The parameters of the function `e` is about that it got twice, or got too
/// many of, in a case of both versions.
pub(super) fn parameters(e: &Exploration, versions: [&dyn SimEnv; 2]) -> BTreeSet<String> {
    let [before, after] = versions;
    let decorated = |env: &dyn SimEnv| {
        env.function(&e.entry)
            .is_some_and(|(def, ..)| !def.decorator_list.is_empty())
    };
    let mut found = BTreeSet::new();
    if e.skipped.is_some() || !decorated(before) || !decorated(after) {
        return found;
    }
    for case in &e.cases {
        let names = given(before, &e.entry, &case.before);
        if !names.is_empty() && names == given(after, &e.entry, &case.after) {
            found.extend(names);
        }
    }
    found
}

fn given(env: &dyn SimEnv, entry: &str, result: &CaseResult) -> Vec<String> {
    let raised = (result.reason.as_deref()).filter(|_| result.status == RunStatus::Error);
    let Some(wrong) = raised.and_then(|r| r.strip_prefix("TypeError: ")) else {
        return Vec::new();
    };
    // `func(*args, now=now(), **kwargs)`: the call itself fails.
    let twice = "got multiple values for keyword argument '";
    if let Some((_, name)) = wrong.split_once(twice) {
        let name = name.trim_end_matches('\'');
        let takes = env.function(entry).is_some_and(|(def, ..)| {
            let mut all = def.parameters.iter_non_variadic_params();
            all.any(|p| p.name().id == name)
        });
        return takes.then(|| name.to_owned()).into_iter().collect();
    }
    let Some((function, wrong)) = wrong.split_once("() ") else {
        return Vec::new();
    };
    let own = |name: &str| name.rsplit('.').next().map(str::to_owned);
    if own(function) != own(entry) {
        return Vec::new();
    }
    if let Some(name) = wrong.strip_prefix("got multiple values for argument '") {
        return vec![name.trim_end_matches('\'').to_owned()];
    }
    // `takes 3 positional arguments but 4 were given`: the first ones.
    let number = |s: &str| s.rsplit(' ').next()?.parse::<usize>().ok();
    let more = wrong
        .split_once(" positional argument")
        .and_then(|(n, rest)| {
            let (_, given) = rest.split_once(" but ")?;
            number(given.split_once(" were")?.0)?.checked_sub(number(n)?)
        });
    let (Some(more), Some((def, ..))) = (more, env.function(entry)) else {
        return Vec::new();
    };
    let me = matches!(method_kind(env, entry), Some(MethodKind::Instance(_)));
    let p = &def.parameters;
    let names = (p.posonlyargs.iter().chain(&p.args)).map(|p| p.parameter.name.id.to_string());
    names.skip(usize::from(me)).take(more).collect()
}
