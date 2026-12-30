//! Values that only one version of the code has: the bound a change moves
//! (`size > 3` to `size > 4`), a text it adds to a dispatch. They are tried
//! for every input of their kind, whatever else its few values are.

use super::*;

/// Most values of one version, and in all.
const MOST: usize = 2;

/// Most items read of a constant container.
const MOST_ITEMS: usize = 200;

/// Most functions read for them.
const MOST_FUNCTIONS: usize = 300;

/// The values only one of the versions `envs` (before, after) has in `entry`
/// and the functions it calls.
pub(super) fn values(
    envs: [&dyn SimEnv; 2],
    entry: &str,
    changed: Option<&crate::simulation::funcs::ChangedMembers>,
) -> Vec<Value> {
    let mut sides = Sides::default();
    for (side, env) in envs.into_iter().enumerate() {
        let mut functions = closure(env, entry);
        // Methods too, those the change is in or below.
        let mut at = 0;
        while let Some(f) = functions.get(at).cloned()
            && functions.len() < MOST_FUNCTIONS
        {
            at += 1;
            for (id, n) in env.flow().nodes_of(&f) {
                if n.kind != NodeKind::Callsite {
                    continue;
                }
                for t in env.call_targets(id).into_iter().flatten() {
                    if changed.is_some_and(|c| c.reaches(t))
                        && env.function(t).is_some()
                        && !functions.iter().any(|f| t == f)
                    {
                        functions.push(t.to_string());
                    }
                }
            }
        }
        for f in &functions {
            for k in held(env, f).unwrap_or_default() {
                *sides.0[side].entry(k).or_default() += 1;
            }
        }
    }
    sides.values()
}

/// The values a function compares something with: literals, and the
/// constants of its module and class it reads there.
fn held(env: &dyn SimEnv, function: &str) -> Option<BTreeSet<Key>> {
    let (def, _, _) = env.function(function)?;
    let module = env.module_of(function).unwrap_or_default();
    let class = function.rsplit_once('.').map_or("", |(c, _)| c);
    let mut own = Bounds::default();
    own.visit_body(&def.body);
    let mut keys = own.keys;
    // What the models it names check their fields against.
    for model in models::named_in(env, function) {
        for v in models::checked_against(env, model) {
            keys_of(&v, &mut keys);
        }
    }
    for parts in own.names {
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let value = match parts.as_slice() {
            ["self" | "cls", name] => env.enums().class_attr(class, name),
            _ => (env.enums().resolve(module, &parts)).and_then(|full| env.enums().constant(&full)),
        };
        if let Some(v) = value {
            keys_of(&v, &mut keys);
        }
    }
    Some(keys)
}

/// The keys for a constant: itself, or what is in it (`mode in MODES`).
fn keys_of(v: &Value, keys: &mut BTreeSet<Key>) {
    let mut one = |v: &Value| match v {
        Value::Int(i) => _ = keys.insert(Key::Int(*i)),
        Value::Float(f) if f.is_finite() => _ = keys.insert(Key::Float(f.to_bits())),
        Value::Str(s) if s.len() <= 1_000 => _ = keys.insert(Key::Str(s.to_string())),
        _ => {}
    };
    match v {
        Value::Tuple(items) => items.iter().take(MOST_ITEMS).for_each(one),
        Value::List(l) => l.borrow().iter().take(MOST_ITEMS).for_each(one),
        Value::Set(items, ..) => items.quiet().iter().take(MOST_ITEMS).for_each(one),
        Value::Dict(d) => (d.borrow().iter().take(MOST_ITEMS)).for_each(|(k, _)| one(k)),
        v => one(v),
    }
}

/// What a body compares with: literals, and names to look up.
#[derive(Default)]
struct Bounds {
    keys: BTreeSet<Key>,
    names: Vec<Vec<String>>,
}

impl Bounds {
    /// An operand of a comparison.
    fn bound(&mut self, e: &Expr) {
        let mut own = Literals::default();
        own.visit_expr(e);
        self.keys.extend(own.ints.into_iter().map(Key::Int));
        (self.keys).extend(own.floats.into_iter().map(|f| Key::Float(f.to_bits())));
        self.keys.extend(own.strs.into_iter().map(Key::Str));
        let mut names = Names(Vec::new(), Vec::new());
        names.visit_expr(e);
        self.names.extend(names.0);
    }
}

impl Visitor<'_> for Bounds {
    fn visit_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Compare(c) => c.operands.iter().for_each(|e| self.bound(e)),
            Expr::Call(c)
                if matches!(c.func.as_ref(), Expr::Name(n)
                    if matches!(n.id.as_str(), "min" | "max" | "range")) =>
            {
                c.arguments.args.iter().for_each(|e| self.bound(e));
            }
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn visit_pattern(&mut self, pattern: &ast::Pattern) {
        if let ast::Pattern::MatchValue(v) = pattern {
            self.bound(&v.value);
        }
        ast::visitor::walk_pattern(self, pattern);
    }
}

/// What the functions of each version compare with (before, after): how
/// many of them each number and each text.
#[derive(Default)]
struct Sides([BTreeMap<Key, usize>; 2]);

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone)]
enum Key {
    Int(i64),
    /// The bits of a float.
    Float(u64),
    Str(String),
}

impl Key {
    fn value(&self) -> Value {
        match self {
            Key::Int(i) => Value::Int(*i),
            Key::Float(b) => Value::Float(f64::from_bits(*b)),
            Key::Str(s) => Value::str(s),
        }
    }
}

impl Sides {
    /// The values more functions of one version hold than of the other,
    /// those of the new version first. A number alone comes with its
    /// neighbours, one of which is on the other side of the bound.
    fn values(&self) -> Vec<Value> {
        let more = |side: usize| -> Vec<&Key> {
            let other = &self.0[1 - side];
            let more = |(k, n): &(&Key, &usize)| other.get(k).is_none_or(|m| m < n);
            let mut keys: Vec<&Key> = self.0[side].iter().filter(more).map(|(k, _)| k).collect();
            // Those the other version lacks first.
            keys.sort_by_key(|k| other.contains_key(k));
            keys
        };
        let sides = [more(1), more(0)];
        let mut out = Vec::new();
        for text in [false, true] {
            let of = |keys: &[&Key]| -> Vec<Value> {
                let kind = |k: &&&Key| matches!(k, Key::Str(_)) == text;
                keys.iter()
                    .filter(kind)
                    .take(MOST)
                    .map(|k| k.value())
                    .collect()
            };
            let (new, old) = (of(&sides[0]), of(&sides[1]));
            let alone = new.len() + old.len() == 1;
            for v in new.into_iter().chain(old) {
                let near = match v {
                    Value::Int(i) if alone => vec![i.checked_add(1), i.checked_sub(1)],
                    _ => Vec::new(),
                };
                push(&mut out, v);
                for n in near.into_iter().flatten() {
                    push(&mut out, Value::Int(n));
                }
            }
        }
        out
    }
}

/// Puts the values of one version among `values`, made for an input of type
/// `ty`, after its first.
pub(super) fn put(values: &mut Vec<Value>, ty: Option<&str>, sided: &[Value]) {
    let texts = values.iter().any(|v| matches!(v, Value::Str(_)));
    let fits = |v: &&Value| match (ty, v) {
        (None, Value::Str(_)) => texts,
        (Some("int"), Value::Int(_)) | (Some("str"), Value::Str(_)) => true,
        (Some("float" | "number") | None, Value::Int(_) | Value::Float(_)) => true,
        _ => false,
    };
    let mut at = values.len().min(1);
    for v in sided.iter().filter(fits) {
        let v = match (ty, v) {
            (Some("float"), Value::Int(i)) if i.unsigned_abs() < 1 << 53 => Value::Float(*i as f64),
            _ => v.clone(),
        };
        if let Some(there) = values.iter().position(|x| x.same(&v)) {
            // Already among the first, or moved there.
            if there >= at {
                let v = values.remove(there);
                values.insert(at, v);
                at += 1;
            }
            continue;
        }
        values.insert(at, v);
        at += 1;
    }
}
