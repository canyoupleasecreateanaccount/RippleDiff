//! Change detection between two snapshots (SDD §7.1).
//!
//! Symbols are matched by canonical name (with redefinition ordinals). Code
//! status compares syntax trees without positions (`ComparableStmt`), so
//! whitespace and comment edits are UNCHANGED with `formatting_only`, while
//! docstrings, defaults and decorators count as changes.

use std::collections::BTreeSet;

use ruff_python_ast::comparable::ComparableStmt;

use crate::languages::python::{Callable, PythonSnapshot};
use crate::model::{ChangeStatus, ChangedSymbol, Match};

fn same_syntax(a: &Callable, b: &Callable) -> bool {
    a.fingerprint.len() == b.fingerprint.len()
        && a.fingerprint
            .iter()
            .zip(&b.fingerprint)
            .all(|(x, y)| ComparableStmt::from(x) == ComparableStmt::from(y))
}

pub fn compare(
    before: &PythonSnapshot,
    after: &PythonSnapshot,
) -> (Vec<Match>, Vec<ChangedSymbol>) {
    let symbols: BTreeSet<&String> = before
        .callables
        .keys()
        .chain(after.callables.keys())
        .collect();
    let mut matches = Vec::new();
    let mut changed = Vec::new();
    for symbol in symbols {
        let (b, a) = (before.callables.get(symbol), after.callables.get(symbol));
        let (status, formatting_only) = match (b, a) {
            (Some(b), Some(a)) if same_syntax(b, a) => (ChangeStatus::Unchanged, b.text != a.text),
            (Some(_), Some(_)) => (ChangeStatus::Modified, false),
            (Some(_), None) => (ChangeStatus::Removed, false),
            (None, Some(_)) => (ChangeStatus::Added, false),
            (None, None) => unreachable!("symbol comes from one of the maps"),
        };
        let kind = a.or(b).map(|c| c.kind).expect("present");
        matches.push(Match {
            symbol: symbol.clone(),
            before_id: b.map(|c| c.id.clone()),
            after_id: a.map(|c| c.id.clone()),
            status,
            method: "qualified_name",
            formatting_only,
        });
        if status != ChangeStatus::Unchanged {
            changed.push(ChangedSymbol {
                symbol: symbol.clone(),
                kind,
                status,
                before_id: b.map(|c| c.id.clone()),
                after_id: a.map(|c| c.id.clone()),
            });
        }
    }
    (matches, changed)
}

/// Align flow nodes of one function present in both snapshots (ADR 0003
/// rule 4): first by kind + syntax (in source order, so equal nodes pair by
/// occurrence), then by kind + AST path (same place, different syntax).
/// The rest are ADDED or REMOVED; nothing is force-matched.
pub fn align_flow(
    function: &str,
    before: &crate::analysis::value::FlowGraph,
    after: &crate::analysis::value::FlowGraph,
) -> Vec<crate::model::NodeMatch> {
    use crate::model::NodeMatch;
    fn in_order<'g>(
        g: &'g crate::analysis::value::FlowGraph,
        function: &str,
    ) -> Vec<(&'g String, &'g crate::analysis::value::FlowNodeInfo)> {
        let mut v: Vec<_> = g
            .nodes
            .iter()
            .filter(|(_, n)| n.function == function)
            .collect();
        v.sort_by(|a, b| {
            (a.1.span.start_line, a.1.span.start_column, a.1.kind, a.0).cmp(&(
                b.1.span.start_line,
                b.1.span.start_column,
                b.1.kind,
                b.0,
            ))
        });
        v
    }
    let (bs, as_) = (in_order(before, function), in_order(after, function));
    let mut used_b = vec![false; bs.len()];
    let mut pair: Vec<Option<(usize, &'static str)>> = vec![None; as_.len()];
    for (ai, (_, an)) in as_.iter().enumerate() {
        if let Some(bi) = (0..bs.len()).find(|&bi| {
            !used_b[bi]
                && bs[bi].1.kind == an.kind
                && bs[bi].1.key == an.key
                && bs[bi].1.label == an.label
        }) {
            used_b[bi] = true;
            pair[ai] = Some((bi, "syntax"));
        }
    }
    for (ai, (_, an)) in as_.iter().enumerate() {
        if pair[ai].is_some() {
            continue;
        }
        if let Some(bi) = (0..bs.len())
            .find(|&bi| !used_b[bi] && bs[bi].1.kind == an.kind && bs[bi].1.path == an.path)
        {
            used_b[bi] = true;
            pair[ai] = Some((bi, "path"));
        }
    }
    let mut out = Vec::new();
    for (ai, (aid, an)) in as_.iter().enumerate() {
        out.push(match pair[ai] {
            Some((bi, method)) => NodeMatch {
                function: function.to_owned(),
                kind: an.kind,
                before_id: Some(bs[bi].0.clone()),
                after_id: Some((*aid).clone()),
                status: if method == "syntax" {
                    ChangeStatus::Unchanged
                } else {
                    ChangeStatus::Modified
                },
                method,
            },
            None => NodeMatch {
                function: function.to_owned(),
                kind: an.kind,
                before_id: None,
                after_id: Some((*aid).clone()),
                status: ChangeStatus::Added,
                method: "none",
            },
        });
    }
    for (bi, (bid, bn)) in bs.iter().enumerate() {
        if !used_b[bi] {
            out.push(NodeMatch {
                function: function.to_owned(),
                kind: bn.kind,
                before_id: Some((*bid).clone()),
                after_id: None,
                status: ChangeStatus::Removed,
                method: "none",
            });
        }
    }
    out
}

/// Caller -> callee relations (by symbol) that exist in only one snapshot.
pub fn call_changes(
    before: &crate::model::SnapshotGraph,
    after: &crate::model::SnapshotGraph,
) -> Vec<crate::model::CallChange> {
    use crate::model::{CallChange, EdgeKind, SnapshotGraph};
    let relations = |g: &SnapshotGraph| -> BTreeSet<(String, String)> {
        let symbol: std::collections::HashMap<&str, &str> = g
            .nodes
            .iter()
            .map(|n| (n.id.as_str(), n.symbol.as_str()))
            .collect();
        g.edges
            .iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .filter_map(|e| {
                Some((
                    symbol.get(e.from.as_str())?.to_string(),
                    symbol.get(e.to.as_str())?.to_string(),
                ))
            })
            .collect()
    };
    let (b, a) = (relations(before), relations(after));
    let mut out: Vec<CallChange> = a
        .difference(&b)
        .map(|(c, d)| CallChange {
            caller: c.clone(),
            callee: d.clone(),
            status: ChangeStatus::Added,
        })
        .collect();
    out.extend(b.difference(&a).map(|(c, d)| CallChange {
        caller: c.clone(),
        callee: d.clone(),
        status: ChangeStatus::Removed,
    }));
    out.sort();
    out
}
