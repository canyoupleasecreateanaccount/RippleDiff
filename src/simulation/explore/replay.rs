//! Turn concrete input witnesses into candidate inputs for their callers.

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::{Expr, Operator};

use crate::languages::python::eval::{SimEnv, literal_default};
use crate::languages::python::value::Value;
use crate::model::{EdgeKind, Exploration, Resolution, RunStatus, TypedValue};

use super::Inputs;

const MAX_REPLAY_INPUTS: usize = 8;

#[derive(Clone, PartialEq, Eq)]
struct Argument {
    callee_param: String,
    caller_param: String,
    /// The callee receives caller_param + offset. None means identity.
    offset: Option<i64>,
}

#[derive(Clone)]
struct Call {
    callee: String,
    caller: String,
    arguments: Vec<Argument>,
}

pub(crate) struct Replay {
    calls: Vec<Call>,
    inputs: BTreeMap<String, Vec<Inputs>>,
}

/// The calls among a group of entries (see [`Replay::groups`]), to build
/// the group's replay on another thread.
pub(crate) struct ReplayCalls(Vec<Call>);

impl Replay {
    /// Entries in `order` grouped by the calls between them: inputs pass
    /// only within a group, so groups can be explored apart. Each group
    /// keeps `order`'s order; groups come in the order of their first entry.
    pub(crate) fn groups(&self, order: &[String]) -> Vec<Vec<String>> {
        let index: BTreeMap<&str, usize> = order
            .iter()
            .enumerate()
            .map(|(i, e)| (e.as_str(), i))
            .collect();
        let mut parent: Vec<usize> = (0..order.len()).collect();
        fn root(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        for call in &self.calls {
            if let (Some(&a), Some(&b)) = (
                index.get(call.caller.as_str()),
                index.get(call.callee.as_str()),
            ) {
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                parent[ra.max(rb)] = ra.min(rb);
            }
        }
        let mut groups: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let mut first: BTreeMap<usize, usize> = BTreeMap::new();
        for (i, e) in order.iter().enumerate() {
            let r = root(&mut parent, i);
            first.entry(r).or_insert(i);
            groups.entry(r).or_default().push(e.clone());
        }
        let mut out: Vec<(usize, Vec<String>)> =
            groups.into_iter().map(|(r, g)| (first[&r], g)).collect();
        out.sort_by_key(|(f, _)| *f);
        out.into_iter().map(|(_, g)| g).collect()
    }

    /// The calls between entries of `group`.
    pub(crate) fn calls_among(&self, group: &[String]) -> ReplayCalls {
        let names: BTreeSet<&str> = group.iter().map(String::as_str).collect();
        ReplayCalls(
            self.calls
                .iter()
                .filter(|c| names.contains(c.caller.as_str()) && names.contains(c.callee.as_str()))
                .cloned()
                .collect(),
        )
    }

    /// A replay with the given calls and no inputs observed yet.
    pub(crate) fn from_calls(calls: ReplayCalls) -> Self {
        Self {
            calls: calls.0,
            inputs: BTreeMap::new(),
        }
    }

    pub(crate) fn new(before: &dyn SimEnv, after: &dyn SimEnv, entries: &[String]) -> Self {
        let selected: BTreeSet<&str> = entries.iter().map(String::as_str).collect();
        let mut calls = Vec::new();
        for env in [after, before] {
            let graph = env.flow();
            let mut sites: BTreeMap<&str, Call> = BTreeMap::new();
            let parameters: BTreeMap<_, BTreeSet<_>> = entries
                .iter()
                .filter_map(|name| {
                    let (def, _, _) = env.function(name)?;
                    let names = def
                        .parameters
                        .posonlyargs
                        .iter()
                        .chain(&def.parameters.args)
                        .chain(&def.parameters.kwonlyargs)
                        .map(|p| p.parameter.name.id.as_str())
                        .collect();
                    Some((name.as_str(), names))
                })
                .collect();
            for link in &graph.links {
                if link.kind != EdgeKind::ArgToParam || link.resolution != Resolution::Resolved {
                    continue;
                }
                let (Some(site), Some(param)) =
                    (graph.nodes.get(&link.from), graph.nodes.get(&link.to))
                else {
                    continue;
                };
                if !selected.contains(param.function.as_str())
                    || !selected.contains(site.function.as_str())
                    || site.function == param.function
                {
                    continue;
                }
                let site_id = link.from.as_str();
                if env
                    .call_targets(site_id)
                    .is_none_or(|targets| targets.len() != 1 || targets[0] != param.function)
                {
                    continue;
                }
                let Some(slot) = link.slot.as_deref() else {
                    continue;
                };
                if slot == "receiver" || slot == "args[*]" || slot == "kw:*" {
                    continue;
                }
                let Some((_, span)) = site.args.iter().find(|(name, _)| name == slot) else {
                    continue;
                };
                let Some((_, _, module)) = env.function(&site.function) else {
                    continue;
                };
                let Some(text) = module.source_at(span) else {
                    continue;
                };
                let Some(expr) = crate::languages::python::nesting::parse_expression(text.trim())
                else {
                    continue;
                };
                let Some((name, offset)) = affine(expr.expr()) else {
                    continue;
                };
                if !parameters
                    .get(site.function.as_str())
                    .is_some_and(|params| params.contains(name))
                {
                    continue;
                }
                let call = sites.entry(site_id).or_insert_with(|| Call {
                    callee: param.function.clone(),
                    caller: site.function.clone(),
                    arguments: Vec::new(),
                });
                call.arguments.push(Argument {
                    callee_param: param.label.clone(),
                    caller_param: name.to_owned(),
                    offset,
                });
            }
            calls.extend(sites.into_values());
        }
        Self {
            calls,
            inputs: BTreeMap::new(),
        }
    }

    /// Discover callees before their callers. A visited set keeps cycles bounded.
    /// The entries from `late` on come after all others, whoever calls them.
    pub(crate) fn order(&self, entries: &[String], late: usize) -> Vec<String> {
        let (first, late) = entries.split_at(late.min(entries.len()));
        let mut order = self.order_of(first, late);
        order.extend(self.order_of(late, first));
        order
    }

    fn order_of(&self, entries: &[String], others: &[String]) -> Vec<String> {
        fn visit(
            name: &str,
            dependencies: &BTreeMap<&str, BTreeSet<&str>>,
            visited: &mut BTreeSet<String>,
            order: &mut Vec<String>,
        ) {
            if !visited.insert(name.to_owned()) {
                return;
            }
            for &callee in dependencies.get(name).into_iter().flatten() {
                visit(callee, dependencies, visited, order);
            }
            order.push(name.to_owned());
        }
        let mut dependencies: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let others: BTreeSet<&String> = others.iter().collect();
        for call in self.calls.iter().filter(|c| !others.contains(&c.callee)) {
            dependencies
                .entry(&call.caller)
                .or_default()
                .insert(&call.callee);
        }
        let mut order = Vec::new();
        let mut visited = BTreeSet::new();
        for entry in entries {
            visit(entry, &dependencies, &mut visited, &mut order);
        }
        order
    }

    pub(crate) fn inputs_for(&self, entry: &str) -> &[Inputs] {
        self.inputs.get(entry).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn observe(&mut self, exploration: &Exploration) {
        for call in self.calls.iter().filter(|c| c.callee == exploration.entry) {
            let next = self.inputs.entry(call.caller.clone()).or_default();
            for case in &exploration.cases {
                if next.len() == MAX_REPLAY_INPUTS {
                    break;
                }
                if !case.output_changed
                    || case.before.status != RunStatus::Value
                    || case.after.status != RunStatus::Value
                {
                    continue;
                }
                let mut inputs = Inputs::new();
                let mut conflict = false;
                for argument in &call.arguments {
                    let Some(value) = case.inputs.get(&argument.callee_param).and_then(primitive)
                    else {
                        continue;
                    };
                    let value = match (argument.offset, value) {
                        (None, value) => value,
                        (Some(offset), Value::Int(value)) => {
                            let Some(value) = value.checked_sub(offset) else {
                                continue;
                            };
                            Value::Int(value)
                        }
                        _ => continue,
                    };
                    if let Some(old) = inputs.insert(argument.caller_param.clone(), value)
                        && !old.same(&inputs[&argument.caller_param])
                    {
                        conflict = true;
                        break;
                    }
                }
                if !conflict && !inputs.is_empty() && !next.iter().any(|old| same(old, &inputs)) {
                    next.push(inputs);
                }
            }
        }
    }
}

fn same(a: &Inputs, b: &Inputs) -> bool {
    a.len() == b.len()
        && a.iter().all(|(name, value)| {
            b.get(name)
                .is_some_and(|v| v.type_tag() == value.type_tag() && v.same(value))
        })
}

fn affine(expr: &Expr) -> Option<(&str, Option<i64>)> {
    match expr {
        Expr::Name(name) => Some((name.id.as_str(), None)),
        Expr::BinOp(bin) => match (&*bin.left, bin.op, &*bin.right) {
            (Expr::Name(name), Operator::Add | Operator::Sub, rhs) => {
                let Value::Int(offset) = literal_default(rhs)? else {
                    return None;
                };
                let offset = if bin.op == Operator::Sub {
                    offset.checked_neg()?
                } else {
                    offset
                };
                Some((name.id.as_str(), Some(offset)))
            }
            (lhs, Operator::Add, Expr::Name(name)) => {
                let Value::Int(offset) = literal_default(lhs)? else {
                    return None;
                };
                Some((name.id.as_str(), Some(offset)))
            }
            _ => None,
        },
        _ => None,
    }
}

fn primitive(value: &TypedValue) -> Option<Value> {
    match value.ty {
        "NoneType" => Some(Value::None),
        "bool" => match value.repr.as_str() {
            "True" => Some(Value::Bool(true)),
            "False" => Some(Value::Bool(false)),
            _ => None,
        },
        "int" => value.repr.parse().ok().map(Value::Int),
        "float" => value
            .repr
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(Value::Float),
        "str" => value.text.as_deref().map(Value::str),
        _ => None,
    }
}
