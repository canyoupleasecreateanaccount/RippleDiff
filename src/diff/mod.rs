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
