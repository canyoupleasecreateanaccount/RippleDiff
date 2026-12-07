//! What can make the analysis of one change incomplete, and what is only
//! information about the rest of the repository.
//!
//! An unresolved call or an unanalyzed file elsewhere in the repository
//! says nothing about a change unless it may reach it: a call that uses the
//! name of a changed function or of one of its callers may be a caller the
//! analysis does not know, a call PyCG lost track of inside a changed
//! function hides what the change calls, and a changed file that could not
//! be analyzed hides the change itself. Everything else is a note.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::git;
use crate::languages::python::PythonSnapshot;
use crate::model::{ChangedSymbol, Diagnostic, EdgeKind, Impact, NodeKind};

/// Why the analysis of a change is partial, and notes that do not affect it.
pub(super) struct Coverage {
    pub reasons: Vec<String>,
    pub notes: Vec<String>,
}

/// The causes PyCG gives for a call it followed but could not narrow down
/// (the value holds too many objects, a computed attribute name, or more
/// possible targets than RippleDiff follows). Calls on values from outside
/// the analyzed code or with no known value (a parameter a framework fills)
/// are not among them.
fn lost_track(cause: &str) -> bool {
    cause.starts_with("saturated")
        || cause.starts_with("computed name")
        || cause.starts_with("PyCG gave")
}

/// Whether PyCG knows the called value and all of it comes from outside the
/// analyzed code (`client.get()` with `client = httpx.Client()`): such a
/// call does not reach a function of the repository by its name.
fn outside(cause: &str) -> bool {
    cause.starts_with("outside value")
}

/// The names a call to `symbol` uses: the last part of the symbol, and the
/// class for a constructor.
fn call_names(symbol: &str, out: &mut BTreeSet<String>) {
    let bare = symbol.split('#').next().unwrap_or(symbol);
    let mut parts = bare.rsplit('.');
    if let Some(last) = parts.next() {
        out.insert(last.to_owned());
        if matches!(last, "__init__" | "__new__")
            && let Some(owner) = parts.next()
        {
            out.insert(owner.to_owned());
        }
    }
}

/// Up to five names in backticks.
fn listed(names: &BTreeSet<String>) -> String {
    let mut text: Vec<String> = names.iter().take(5).map(|n| format!("`{n}`")).collect();
    if names.len() > 5 {
        text.push(format!("{} more", names.len() - 5));
    }
    text.join(", ")
}

/// Identifiers in `text` that are in `names`.
fn mentioned(text: &str, names: &BTreeSet<String>) -> BTreeSet<String> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| names.contains(*w))
        .map(str::to_owned)
        .collect()
}

impl Coverage {
    pub(super) fn new(
        changed: &[ChangedSymbol],
        impacts: &[Impact],
        before: (&PythonSnapshot, &git::Snapshot),
        after: (&PythonSnapshot, &git::Snapshot),
        diagnostics: &[Diagnostic],
    ) -> Coverage {
        let mut reasons = Vec::new();
        let mut notes = Vec::new();

        // Names a call to a changed function or class, or to one of their
        // callers, would use. Module bodies are not called.
        let mut names = BTreeSet::new();
        for c in changed.iter().filter(|c| c.kind != NodeKind::Module) {
            call_names(&c.symbol, &mut names);
        }
        for i in impacts {
            for c in &i.callers {
                call_names(&c.symbol, &mut names);
            }
        }
        let changed_ids: BTreeSet<&str> = changed
            .iter()
            .flat_map(|c| [c.before_id.as_deref(), c.after_id.as_deref()])
            .flatten()
            .collect();

        // Unresolved calls, once per call site (ids without the snapshot
        // prefix, so a site of both snapshots counts once).
        let site = |id: &str| id.get(2..).unwrap_or(id).to_owned();
        let mut named: BTreeSet<String> = BTreeSet::new();
        let mut named_as: BTreeSet<String> = BTreeSet::new();
        let mut in_changed: BTreeSet<String> = BTreeSet::new();
        let mut outside_in_changed: BTreeSet<String> = BTreeSet::new();
        let mut other: BTreeSet<String> = BTreeSet::new();
        let mut resolved: HashSet<&str> = HashSet::new();
        for (snap, _) in [before, after] {
            for u in &snap.graph.unresolved_calls {
                let id = site(&u.callsite.id);
                let name = u
                    .name
                    .as_ref()
                    .filter(|n| names.contains(*n) && !outside(&u.cause));
                if let Some(n) = name {
                    named_as.insert(n.clone());
                    named.insert(id);
                } else if changed_ids.contains(u.caller.as_str()) {
                    if lost_track(&u.cause) {
                        in_changed.insert(id);
                    } else {
                        outside_in_changed.insert(id);
                    }
                } else {
                    other.insert(id);
                }
            }
            for e in snap
                .graph
                .edges
                .iter()
                .filter(|e| e.kind == EdgeKind::Calls)
            {
                if let Some(c) = &e.callsite {
                    resolved.insert(c.id.get(2..).unwrap_or(&c.id));
                }
            }
        }
        for set in [&mut in_changed, &mut outside_in_changed, &mut other] {
            set.retain(|id| !named.contains(id));
        }
        outside_in_changed.retain(|id| !in_changed.contains(id));
        other.retain(|id| !in_changed.contains(id) && !outside_in_changed.contains(id));
        if !named.is_empty() {
            reasons.push(format!(
                "{} call site(s) with unresolved targets use the name of a changed function or of one of its callers ({}): they may be callers the analysis does not know",
                named.len(),
                listed(&named_as)
            ));
        }
        if !in_changed.is_empty() {
            reasons.push(format!(
                "{} call site(s) in changed functions have targets PyCG could not narrow down: what they call is not known",
                in_changed.len()
            ));
        }
        if !outside_in_changed.is_empty() {
            notes.push(format!(
                "{} call site(s) in changed functions call values from outside the analyzed code or with no known value (such as parameters a framework fills); they are not followed",
                outside_in_changed.len()
            ));
        }
        if !other.is_empty() {
            let unresolved: HashSet<String> = before
                .0
                .graph
                .unresolved_calls
                .iter()
                .chain(&after.0.graph.unresolved_calls)
                .map(|u| site(&u.callsite.id))
                .collect();
            let total = resolved.len() + unresolved.len();
            let share = if total == 0 {
                100.0
            } else {
                100.0 * resolved.len() as f64 / total as f64
            };
            notes.push(format!(
                "{} other call site(s) have unresolved targets ({share:.0}% of call sites are resolved); none of them is in a changed function or uses the name of a changed function or of its callers",
                other.len()
            ));
        }

        // Files that could not be analyzed: changed ones hide the change,
        // unchanged ones may hold callers when they use one of the names.
        let mut unanalyzed: BTreeMap<String, Option<&'static str>> = BTreeMap::new();
        for d in diagnostics
            .iter()
            .filter(|d| matches!(d.code, "RD101" | "RD102" | "RD103"))
        {
            if let Some(path) = &d.path {
                unanalyzed.entry(path.clone()).or_insert(d.snapshot);
            }
        }
        for (side, (_, snap)) in [("before", before), ("after", after)] {
            for (path, _) in &snap.stats.skipped {
                unanalyzed.entry(path.clone()).or_insert(Some(side));
            }
        }
        let (mut changed_files, mut mentioning, mut unrelated) = (0usize, 0usize, 0usize);
        let mut mentioned_names: BTreeSet<String> = BTreeSet::new();
        for (path, side) in &unanalyzed {
            if before.1.stats.objects.get(path) != after.1.stats.objects.get(path) {
                changed_files += 1;
                continue;
            }
            let snap = if *side == Some("before") {
                before.1
            } else {
                after.1
            };
            let found = std::fs::read(snap.dir.path().join(path))
                .map(|b| mentioned(&String::from_utf8_lossy(&b), &names))
                .unwrap_or_default();
            if found.is_empty() {
                unrelated += 1;
            } else {
                mentioning += 1;
                mentioned_names.extend(found);
            }
        }
        if changed_files > 0 {
            reasons.push(format!(
                "{changed_files} Python file(s) changed by this comparison could not be analyzed (syntax error, encoding, nesting, link, submodule or size): changes in them are not known"
            ));
        }
        if mentioning > 0 {
            reasons.push(format!(
                "{mentioning} Python file(s) that could not be analyzed use the name of a changed function or of one of its callers ({}): callers in them are not known",
                listed(&mentioned_names)
            ));
        }
        if unrelated > 0 {
            notes.push(format!(
                "{unrelated} unchanged Python file(s) could not be analyzed; none of them uses the name of a changed function or of its callers"
            ));
        }
        Coverage { reasons, notes }
    }
}
