//! Values the code compares with the members of an `Enum` class without
//! saying what they are (`def run(mode): if mode is Mode.FAST: ...`): the
//! members are the inputs that tell its branches apart.

use super::*;
use crate::languages::python::value::EnumKind;

struct Finder<'a> {
    param: &'a str,
    /// The attribute of the parameter that is looked at instead of itself.
    attr: Option<&'a str>,
    env: &'a dyn SimEnv,
    module: &'a str,
    /// What the imports inside the function bind.
    imported: BTreeMap<String, String>,
    classes: BTreeSet<String>,
    /// It is compared with a text or a number as well.
    others: bool,
}

impl Finder<'_> {
    fn is_it(&self, e: &Expr) -> bool {
        match (e, self.attr) {
            (Expr::Name(n), None) => n.id.as_str() == self.param,
            (Expr::Attribute(a), Some(attr)) => {
                a.attr.as_str() == attr
                    && matches!(a.value.as_ref(), Expr::Name(n) if n.id.as_str() == self.param)
            }
            _ => false,
        }
    }

    fn take(&mut self, e: &Expr) {
        match e {
            Expr::StringLiteral(_) | Expr::NumberLiteral(_) => self.others = true,
            Expr::Tuple(t) => t.elts.iter().for_each(|e| self.take(e)),
            Expr::List(t) => t.elts.iter().for_each(|e| self.take(e)),
            Expr::Set(t) => t.elts.iter().for_each(|e| self.take(e)),
            Expr::Attribute(_) => {
                let Some(parts) = dotted(e) else { return };
                let Some(full) = full_name(self.env, self.module, &self.imported, &parts) else {
                    return;
                };
                // Also one set after the class (`Gate.I = Gate(0)`).
                if let Some((class, _)) = full.rsplit_once('.')
                    && self.env.enums().classes.contains_key(class)
                {
                    self.classes.insert(class.to_owned());
                }
            }
            _ => {}
        }
    }
}

impl Visitor<'_> for Finder<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        if let Stmt::Match(m) = stmt
            && self.is_it(&m.subject)
        {
            for case in &m.cases {
                let mut todo = vec![&case.pattern];
                while let Some(p) = todo.pop() {
                    match p {
                        ast::Pattern::MatchValue(v) => self.take(&v.value),
                        ast::Pattern::MatchOr(o) => todo.extend(&o.patterns),
                        ast::Pattern::MatchAs(a) => todo.extend(a.pattern.as_deref()),
                        _ => {}
                    }
                }
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Compare(c) => {
                for (left, right) in c.operands.iter().zip(&c.operands[1..]) {
                    if self.is_it(left) {
                        self.take(right);
                    } else if self.is_it(right) {
                        self.take(left);
                    }
                }
            }
            // `{Mode.FAST: 1, Mode.SAFE: 2}[mode]`.
            Expr::Subscript(s) if self.is_it(&s.slice) => {
                if let Expr::Dict(d) = s.value.as_ref() {
                    d.iter_keys().flatten().for_each(|k| self.take(k));
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

/// What a dotted name stands for in a function of `module` whose imports
/// bind `imported`.
pub(super) fn full_name(
    env: &dyn SimEnv,
    module: &str,
    imported: &BTreeMap<String, String>,
    parts: &[&str],
) -> Option<String> {
    let Some(base) = imported.get(*parts.first()?) else {
        return env.enums().resolve(module, parts);
    };
    let mut names = vec![base.as_str()];
    names.extend(&parts[1..]);
    Some(env.enums().resolve_dotted(names.join(".")))
}

/// The `Enum` classes with whose members `function` compares its parameter,
/// or an attribute of it, and whether it compares it with something else too.
fn classes(
    env: &dyn SimEnv,
    function: &str,
    param: &str,
    attr: Option<&str>,
) -> Option<(BTreeSet<String>, bool)> {
    let (def, _, parsed) = env.function(function)?;
    let module = env.module_of(function)?;
    if env.enums().classes.is_empty() {
        return None;
    }
    let mut f = Finder {
        param,
        attr,
        env,
        module,
        imported: local_aliases(parsed, module, def),
        classes: BTreeSet::new(),
        others: false,
    };
    f.visit_body(&def.body);
    Some((f.classes, f.others))
}

/// The type tag of the one `Enum` class with whose members `function`
/// compares its parameter, or an attribute of it, when it compares it with
/// nothing else.
pub(super) fn compared(
    env: &dyn SimEnv,
    function: &str,
    param: &str,
    attr: Option<&str>,
) -> Option<String> {
    match classes(env, function, param, attr)? {
        (mut found, false) if found.len() == 1 => Some(format!("enum:{}", found.pop_first()?)),
        _ => None,
    }
}

/// Of the members the code names, those of the classes `entry` compares its
/// parameter with next to other values (`mode in ("all", Mode.FAST)`).
pub(super) fn beside_others(
    envs: &[&dyn SimEnv],
    entry: &str,
    param: &str,
    named: &[Value],
) -> Vec<Value> {
    let found = envs.iter().filter_map(|e| classes(*e, entry, param, None));
    let found: BTreeSet<String> = found.flat_map(|(classes, _)| classes).collect();
    let mut named = named.to_vec();
    named.retain(|v| matches!(v, Value::Enum(m) if found.contains(&m.class)));
    named
}

/// The same of a parameter of `entry`, there or in the functions that get
/// it from there.
pub(super) fn of_parameter(
    envs: &[&dyn SimEnv],
    entry: &str,
    param: &str,
    attr: Option<&str>,
) -> Option<String> {
    envs.iter().find_map(|env| {
        compared(*env, entry, param, attr).or_else(|| {
            let text = match attr {
                Some(attr) => format!("{param}.{attr}"),
                None => param.to_owned(),
            };
            let given = passed_to(*env, entry, &text).into_iter();
            let mut found = given.filter_map(|(f, _, p)| compared(*env, &f, &p, None));
            found.next()
        })
    })
}

/// The member a dotted name stands for (`Mode.FAST`, `Mode.FAST.value`), and
/// whether the name is that of its value.
pub(super) fn member(env: &dyn SimEnv, full: &str) -> Option<(Value, bool)> {
    let index = env.enums();
    if let Some(m) = index.member_by_symbol(full) {
        return Some((m, false));
    }
    let m = index.member_by_symbol(full.strip_suffix(".value")?)?;
    Some((m, true))
}

/// The text or number that compares equal to what the dotted name stands
/// for: a constant, the value of a member, or a member that is a `str` or an
/// `int` itself.
pub(super) fn plain_value(env: &dyn SimEnv, full: &str) -> Option<Value> {
    if let Some(v) = env.enums().constant(full) {
        return Some(v);
    }
    let (Value::Enum(m), of_value) = member(env, full)? else {
        return None;
    };
    (of_value || m.mixin || !matches!(m.kind, EnumKind::Plain | EnumKind::Other))
        .then(|| m.value.clone())
        .flatten()
}
