//! Bounded object-state samples for methods whose constructor inputs or
//! environment cannot be modeled. Only use fields initialized in the same
//! constructor in both versions. The generated scenario records every field.

use crate::languages::python::watch::Tracked;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprContext, Stmt, StmtFunctionDef};
use ruff_text_size::Ranged;

use crate::languages::python::enums::{RecordKind, dotted};
use crate::languages::python::eval::{SimEnv, literal_default};
use crate::languages::python::value::{Object, ObjectKind, Value};

use super::{Literals, annotation_type, candidates};

const MAX_FIELDS: usize = 6;
const MAX_OBJECTS: usize = 10;

pub(super) fn field_samples(
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    class: &str,
    entry: &str,
    literals: &Literals,
) -> Option<Vec<Value>> {
    let envs = [before, after];
    for env in envs {
        let record = env.enums().record_def(class)?;
        if record.kind != RecordKind::Plain || record.opaque.is_some() {
            return None;
        }
    }

    let (before_ctor, _) = before.enums().find_method(class, "__init__")?;
    let (after_ctor, _) = after.enums().find_method(class, "__init__")?;
    let (old_def, _, old_module) = before.function(&before_ctor)?;
    let (new_def, _, new_module) = after.function(&after_ctor)?;
    if old_module.text[old_def.range()] != new_module.text[new_def.range()] {
        return None;
    }

    let mut fields = BTreeSet::new();
    for env in envs {
        let (def, _, _) = env.function(entry)?;
        fields.extend(field_accesses(def, ExprContext::Load)?.into_keys());
    }
    // Preserve the evaluator's method/property/class-attribute dispatch.
    fields.retain(|name| {
        envs.iter().all(|env| {
            env.enums().find_method(class, name).is_none()
                && env.enums().class_attr(class, name).is_none()
        })
    });
    if fields.is_empty() || fields.len() > MAX_FIELDS {
        return None;
    }

    // An assignment under a different path may overwrite an initial value.
    let writes = field_accesses(new_def, ExprContext::Store)?;
    if fields.iter().any(|name| writes.get(name) != Some(&1)) {
        return None;
    }

    let receiver = receiver_name(new_def)?;
    let module = after.module_of(&after_ctor)?;
    let mut reads = NameReads::default();
    reads.visit_body(&new_def.body);
    let mut dimensions = BTreeMap::new();
    for stmt in &new_def.body {
        let (target, annotation, value) = match stmt {
            Stmt::Assign(assign) => {
                let [target] = assign.targets.as_slice() else {
                    continue;
                };
                (target, None, assign.value.as_ref())
            }
            Stmt::AnnAssign(assign) => {
                let Some(value) = assign.value.as_deref() else {
                    continue;
                };
                (
                    assign.target.as_ref(),
                    Some(assign.annotation.as_ref()),
                    value,
                )
            }
            _ => continue,
        };
        let Some(name) = field(target, receiver) else {
            continue;
        };
        if fields.contains(name) {
            let values = field_values(
                after,
                module,
                annotation,
                value,
                (new_def, &reads),
                literals,
                &envs,
            )?;
            if dimensions.insert(name.to_owned(), values).is_some() {
                return None;
            }
        }
    }
    if dimensions.len() != fields.len() {
        return None;
    }

    let make = |values: Vec<Value>| {
        Value::Object(Rc::new(Object {
            class: class.to_owned(),
            kind: ObjectKind::Plain,
            frozen: false,
            hashed: false,
            eq: false,
            order: false,
            fields: Vec::new(),
            unshown: Vec::new(),
            uncompared: Vec::new(),
            attrs: Tracked::new(dimensions.keys().cloned().zip(values).collect()),
            unresolved: true,
            left: Default::default(),
            unknown: Default::default(),
            custom: false,
        }))
    };
    let base: Vec<Value> = dimensions
        .values()
        .map(|values| values[0].clone())
        .collect();
    let mut objects = vec![make(base.clone())];
    let combined: Vec<Value> = dimensions
        .values()
        .map(|values| values.get(1).unwrap_or(&values[0]).clone())
        .collect();
    if dimensions
        .values()
        .filter(|values| values.len() > 1)
        .count()
        > 1
    {
        objects.push(make(combined));
    }
    for (i, values) in dimensions.values().enumerate() {
        for value in values.iter().skip(1) {
            if objects.len() >= MAX_OBJECTS {
                return Some(objects);
            }
            let mut variant = base.clone();
            variant[i] = value.clone();
            objects.push(make(variant));
        }
    }
    Some(objects)
}

fn field_values(
    env: &dyn SimEnv,
    module: &str,
    annotation: Option<&Expr>,
    value: &Expr,
    (constructor, reads): (&StmtFunctionDef, &NameReads),
    literals: &Literals,
    envs: &[&dyn SimEnv],
) -> Option<Vec<Value>> {
    if let Some(value) = literal_default(value) {
        return Some(vec![value]);
    }
    let tag = match value {
        Expr::Name(name) => {
            let name = name.id.as_str();
            // A constructor parameter can determine several fields, even if
            // only one is directly read at the exploration entry. Varying
            // those fields independently could invent an impossible state.
            if reads.reads.get(name) != Some(&1) || reads.writes.contains(name) {
                return None;
            }
            let p = &constructor.parameters;
            let parameter = p
                .posonlyargs
                .iter()
                .chain(p.args.iter())
                .skip(1)
                .chain(p.kwonlyargs.iter())
                .find(|p| p.parameter.name.id.as_str() == name)?;
            annotation_type(env, module, parameter.parameter.annotation.as_deref())
                .or_else(|| annotation_type(env, module, annotation))
        }
        Expr::Call(call) => {
            let [arg] = call.arguments.args.as_ref() else {
                return None;
            };
            if !call.arguments.keywords.is_empty() {
                return None;
            }
            let callee = dotted(&call.func)?;
            let builtin = match env.enums().resolve(module, &callee).as_deref() {
                Some(name) => name == "builtins.bool",
                None => {
                    callee == ["bool"]
                        && !reads.writes.contains("bool")
                        && env.function(&format!("{module}.bool")).is_none()
                }
            };
            if builtin {
                if let Some(literal) = literal_default(arg) {
                    return Some(vec![Value::Bool(literal.truthy())]);
                }
                if env.enums().resolve(module, &dotted(arg)?).as_deref() == Some("time.daylight") {
                    return Some(vec![Value::Bool(false), Value::Bool(true)]);
                }
                return None;
            }
            None
        }
        _ => None,
    };
    if let Some(tag) = tag.filter(|tag| !matches!(tag.as_str(), "?" | "Any" | "object")) {
        let values = candidates(Some(&tag), literals, 4, envs)?;
        return (!values.is_empty()).then_some(values);
    }

    let source = match value {
        Expr::Call(call)
            if dotted(&call.func)
                .is_some_and(|name| name == ["tuple"] || name == ["builtins", "tuple"])
                && call.arguments.keywords.is_empty() =>
        {
            let [arg] = call.arguments.args.as_ref() else {
                return None;
            };
            arg
        }
        _ => value,
    };
    if env.enums().resolve(module, &dotted(source)?).as_deref() == Some("time.tzname") {
        // Valid environment examples with and without distinct DST names.
        return Some(vec![
            Value::tuple(vec![Value::str("UTC"), Value::str("UTC")]),
            Value::tuple(vec![Value::str("EST"), Value::str("EDT")]),
        ]);
    }
    None
}

fn receiver_name(def: &StmtFunctionDef) -> Option<&str> {
    let p = &def.parameters;
    p.posonlyargs
        .iter()
        .chain(p.args.iter())
        .next()
        .map(|p| p.parameter.name.id.as_str())
}

fn field<'a>(expr: &'a Expr, receiver: &str) -> Option<&'a str> {
    let Expr::Attribute(attr) = expr else {
        return None;
    };
    matches!(attr.value.as_ref(), Expr::Name(name) if name.id.as_str() == receiver)
        .then(|| attr.attr.id.as_str())
}

pub(super) fn field_accesses(
    def: &StmtFunctionDef,
    context: ExprContext,
) -> Option<BTreeMap<String, usize>> {
    let mut accesses = FieldAccesses {
        receiver: receiver_name(def)?,
        context,
        counts: BTreeMap::new(),
    };
    accesses.visit_body(&def.body);
    Some(accesses.counts)
}

struct FieldAccesses<'a> {
    receiver: &'a str,
    context: ExprContext,
    counts: BTreeMap<String, usize>,
}

impl Visitor<'_> for FieldAccesses<'_> {
    fn visit_stmt(&mut self, stmt: &Stmt) {
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Attribute(attr) = expr
            && attr.ctx == self.context
            && let Some(name) = field(expr, self.receiver)
        {
            *self.counts.entry(name.to_owned()).or_default() += 1;
        }
        walk_expr(self, expr);
    }
}

#[derive(Default)]
struct NameReads {
    reads: BTreeMap<String, usize>,
    writes: BTreeSet<String>,
}

impl Visitor<'_> for NameReads {
    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Name(name) = expr {
            if name.ctx == ExprContext::Load {
                *self.reads.entry(name.id.to_string()).or_default() += 1;
            } else {
                self.writes.insert(name.id.to_string());
            }
        }
        walk_expr(self, expr);
    }
}
