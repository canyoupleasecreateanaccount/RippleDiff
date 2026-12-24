//! Independent change sets: a pull request can touch unrelated code. Two
//! changed symbols belong to the same set when their impact scopes overlap:
//! the symbol itself, its callers, the functions its returned value reaches,
//! and those that read a value it sets at import. One changed function
//! calling another therefore joins them too.
//! Each set becomes its own page in report.html, named after its
//! widest-reaching change.

use std::collections::{BTreeMap, BTreeSet};

use crate::languages::python::level::Reached;
use crate::model::{
    ChangeSet, ChangedSymbol, Impact, ImpactKind, NodeKind, ScenarioRun, ValueFlow, ValueImpact,
};

fn find(parent: &mut [usize], i: usize) -> usize {
    let mut r = i;
    while parent[r] != r {
        r = parent[r];
    }
    let mut c = i;
    while parent[c] != r {
        let next = parent[c];
        parent[c] = r;
        c = next;
    }
    r
}

/// `at_import`: for each changed symbol, the functions it reaches through
/// values made at import.
pub fn group(
    changed: &[ChangedSymbol],
    impacts: &[Impact],
    values: &[ValueImpact],
    at_import: &[Reached],
    runs: &[ScenarioRun],
) -> Vec<ChangeSet> {
    let scope: Vec<BTreeSet<String>> = changed
        .iter()
        .zip(at_import)
        .map(|(c, reached)| {
            let mut s = BTreeSet::from([c.symbol.clone()]);
            s.extend(reached.readers.keys().cloned());
            s.extend(reached.of_calls.keys().cloned());
            if let Some(i) = impacts.iter().find(|i| i.changed_symbol == c.symbol) {
                s.extend(i.callers.iter().map(|x| x.symbol.clone()));
            }
            if let Some(v) = values.iter().find(|v| v.changed_symbol == c.symbol) {
                s.extend(v.before.iter().chain(&v.after).map(|n| n.function.clone()));
            }
            s
        })
        .collect();
    let mut parent: Vec<usize> = (0..changed.len()).collect();
    let mut owner: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, s) in scope.iter().enumerate() {
        for sym in s {
            match owner.get(sym.as_str()) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                    }
                }
                None => {
                    owner.insert(sym, i);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..changed.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut sets: Vec<ChangeSet> = groups
        .into_values()
        .map(|members| {
            let mut symbols: Vec<&ChangedSymbol> = members.iter().map(|&i| &changed[i]).collect();
            symbols.sort_by(|a, b| a.symbol.cmp(&b.symbol));
            // Name the set after its widest-reaching change (functions first, then
            // most callers, then name), so the title says what matters most.
            let reach = |s: &str| {
                impacts
                    .iter()
                    .find(|i| i.changed_symbol == s)
                    .map_or(0, |i| i.callers.len())
            };
            let primary = symbols
                .iter()
                .min_by(|a, b| {
                    (
                        a.kind != NodeKind::Function,
                        std::cmp::Reverse(reach(&a.symbol)),
                        &a.symbol,
                    )
                        .cmp(&(
                            b.kind != NodeKind::Function,
                            std::cmp::Reverse(reach(&b.symbol)),
                            &b.symbol,
                        ))
                })
                .map(|c| c.symbol.clone())
                .unwrap_or_default();
            let union: BTreeSet<String> = members
                .iter()
                .flat_map(|&i| scope[i].iter().cloned())
                .collect();
            let names: BTreeSet<&str> = symbols.iter().map(|c| c.symbol.as_str()).collect();
            // One entry per caller: its strongest relation to any member.
            let mut callers: BTreeMap<&str, (ImpactKind, ValueFlow)> = BTreeMap::new();
            for i in impacts
                .iter()
                .filter(|i| names.contains(i.changed_symbol.as_str()))
            {
                for c in &i.callers {
                    if names.contains(c.symbol.as_str()) {
                        continue;
                    }
                    let e = callers
                        .entry(c.symbol.as_str())
                        .or_insert((c.kind, c.value_flow));
                    if c.kind == ImpactKind::Direct {
                        e.0 = ImpactKind::Direct;
                    }
                    e.1 = match (e.1, c.value_flow) {
                        (ValueFlow::Proven, _) | (_, ValueFlow::Proven) => ValueFlow::Proven,
                        (ValueFlow::Unknown, _) | (_, ValueFlow::Unknown) => ValueFlow::Unknown,
                        _ => ValueFlow::None,
                    };
                }
            }
            let count = |f: &dyn Fn(&(ImpactKind, ValueFlow)) -> bool| {
                callers.values().filter(|v| f(v)).count() as u32
            };
            let mut conditions = BTreeSet::new();
            for v in values
                .iter()
                .filter(|v| names.contains(v.changed_symbol.as_str()))
            {
                let list = if v.after.is_empty() {
                    &v.before
                } else {
                    &v.after
                };
                conditions.extend(
                    list.iter()
                        .filter(|n| n.kind == NodeKind::Condition)
                        .map(|n| n.id.clone()),
                );
            }
            let scenarios = runs
                .iter()
                .filter(|r| union.contains(&r.entry))
                .map(|r| r.scenario_id.clone())
                .collect();
            let title = if symbols.len() == 1 {
                primary.clone()
            } else {
                format!("{primary} and {} more", symbols.len() - 1)
            };
            ChangeSet {
                id: primary,
                title,
                changed_symbols: symbols.iter().map(|c| c.symbol.clone()).collect(),
                scope_functions: union.into_iter().collect(),
                direct_callers: count(&|v| v.0 == ImpactKind::Direct),
                transitive_callers: count(&|v| v.0 == ImpactKind::Transitive),
                proven: count(&|v| v.1 == ValueFlow::Proven),
                none: count(&|v| v.1 == ValueFlow::None),
                unknown: count(&|v| v.1 == ValueFlow::Unknown),
                conditions: conditions.len() as u32,
                scenarios,
            }
        })
        .collect();
    // Largest impact first; ties by id, so the order is deterministic.
    sets.sort_by(|a, b| {
        (b.direct_callers + b.transitive_callers)
            .cmp(&(a.direct_callers + a.transitive_callers))
            .then(a.id.cmp(&b.id))
    });
    sets
}
