//! How much of the changed code the cases of an entry ran. "The same" in
//! every case says nothing about a change none of them came to.

use std::collections::{BTreeMap, BTreeSet};

use ruff_text_size::TextRange;

use crate::languages::python::changed_code::ChangedCode;
use crate::languages::python::eval::SimEnv;
use crate::languages::python::way::Way;
use crate::model::{CaseResult, ChangedLines, Exploration, ExploreCase, LinesNotRun, RunStatus};
use crate::simulation::funcs::ChangedMembers;

/// Starts the note of an entry no case of which ran a changed line.
pub const NOT_RUN: &str = "no case ran a changed line";

/// Places [`ChangedLines::not_run`] lists.
const LISTED: usize = 20;

/// The changed statements the cases of an entry are about: its own or, when
/// it has none, those of the functions it calls.
pub(super) struct Statements<'a> {
    own: bool,
    functions: BTreeSet<&'a str>,
    /// Their numbers, of the old version and of the new one.
    numbers: [BTreeSet<u32>; 2],
    code: [&'a ChangedCode; 2],
    /// The functions of one version the entry calls there, and what calls
    /// each (see [`Statements::with_moved`]).
    moved: [BTreeMap<&'a str, &'a str>; 2],
}

impl<'a> Statements<'a> {
    pub(super) fn of(
        entry: &'a str,
        before: &'a dyn SimEnv,
        after: &'a dyn SimEnv,
        changed: Option<&'a ChangedMembers>,
    ) -> Option<Statements<'a>> {
        let (old, new) = (before.changed_code()?, after.changed_code()?);
        let is_changed = |f: &str| old.of.contains_key(f) || new.of.contains_key(f);
        let own = is_changed(entry);
        let functions: BTreeSet<&str> = if own {
            BTreeSet::from([entry])
        } else {
            (changed?.called_by(entry).into_iter())
                .filter(|f| is_changed(f))
                .collect()
        };
        let of = |code: &'a ChangedCode, f: &str| code.of.get(f).into_iter().flatten().copied();
        // Another default or decorator is no line a case comes to.
        let elsewhere = |f: &&str| of(old, f).chain(of(new, f)).next().is_none();
        if functions.is_empty() || functions.iter().any(elsewhere) {
            return None;
        }
        let numbers = [old, new].map(|code| functions.iter().flat_map(|f| of(code, f)).collect());
        Some(Statements {
            own,
            functions,
            numbers,
            code: [old, new],
            moved: Default::default(),
        })
    }

    /// With the statements of functions the change added or removed and the
    /// entry calls, on its own or through others of them: code that moved
    /// there from the entry, or into it. Not what the other version has word
    /// for word, which only moved.
    pub(super) fn with_moved(
        mut self,
        entry: &'a str,
        envs: [&'a dyn SimEnv; 2],
        changed: &'a ChangedMembers,
    ) -> Statements<'a> {
        if !self.own || envs.iter().any(|env| env.function(entry).is_none()) {
            return self;
        }
        for (version, env) in envs.into_iter().enumerate() {
            let other = envs[1 - version];
            let of_one = |f: &str| env.function(f).is_some() && other.function(f).is_none();
            let mut todo = vec![entry];
            while let Some(caller) = todo.pop() {
                for f in changed.calls_of(caller).filter(|f| of_one(f)) {
                    if !self.moved[version].contains_key(f) {
                        self.moved[version].insert(f, caller);
                        todo.push(f);
                    }
                }
            }
        }
        if self.moved.iter().all(BTreeMap::is_empty) {
            return self;
        }
        // The text of each statement, by its number.
        let texts = [0, 1].map(|v: usize| {
            let mut out: BTreeMap<u32, String> = BTreeMap::new();
            for f in self.moved[v].keys().copied().chain([entry]) {
                let Some((_, _, module)) = envs[v].function(f) else {
                    continue;
                };
                for &n in self.code[v].of.get(f).into_iter().flatten() {
                    let text = &module.text[self.code[v].places[n as usize]];
                    out.insert(n, Vec::from_iter(text.split_whitespace()).join(" "));
                }
            }
            out
        });
        for (v, numbers) in self.numbers.iter_mut().enumerate() {
            let there: BTreeSet<&String> = texts[1 - v].values().collect();
            let differs = texts[v].iter().filter(|(_, text)| !there.contains(text));
            numbers.extend(differs.map(|(n, _)| *n));
        }
        self
    }

    /// The way from the start of the entry to statement `n` of a version:
    /// through it or, when the statement is in a function that moved, over
    /// the calls that lead there.
    pub(super) fn way_to(&self, entry: &str, env: &dyn SimEnv, v: usize, n: u32) -> Option<Way> {
        let (def, ..) = env.function(entry)?;
        let there = |node| self.is_at(v, n, node);
        if let Some(way) = Way::to(def, &there) {
            return Some(way);
        }
        let holds = |f: &&&str| self.code[v].of.get(**f).is_some_and(|all| all.contains(&n));
        let mut at = *self.moved[v].keys().find(holds)?;
        let mut way = Way::to(env.function(at)?.0, &there)?;
        // `moved` has no cycles: each was found from one found before.
        while let Some(&caller) = self.moved[v].get(at) {
            let (def, ..) = env.function(caller)?;
            let name = at.rsplit('.').next().unwrap_or(at);
            way = way.after(&Way::to_call_of(def, name)?)?;
            at = caller;
        }
        Some(way)
    }

    pub(super) fn len(&self) -> usize {
        self.numbers.iter().map(BTreeSet::len).sum()
    }

    /// Whether the statement with this address is number `n` of a version.
    pub(super) fn is_at(&self, version: usize, n: u32, address: usize) -> bool {
        self.code[version].number_at(address) == Some(n)
    }

    /// Those no case of `cases` with a known outcome came to. Of an entry
    /// that did not change itself, all or none: what it calls is explored
    /// on its own.
    pub(super) fn left_by(&self, cases: &[ExploreCase]) -> [BTreeSet<u32>; 2] {
        let mut left = self.numbers.clone();
        for case in cases.iter().filter(|c| is_known(c)) {
            for (left, ran) in left.iter_mut().zip(&case.changed_ran) {
                left.retain(|n| !ran.contains(n));
            }
        }
        if !self.own && left != self.numbers {
            return Default::default();
        }
        left
    }

    /// Those some cases came to that all fail there alike for an input the
    /// code does not take (`pos[edge][0]` with a number as `pos`): what the
    /// statement does is not shown.
    pub(super) fn failing_in(&self, cases: &[ExploreCase]) -> [BTreeSet<u32>; 2] {
        let mut out: [BTreeSet<u32>; 2] = Default::default();
        if !self.own {
            return out;
        }
        let known = || cases.iter().filter(|c| is_known(c));
        for case in known().filter(|c| fails_alike(c)) {
            for ((out, own), ran) in out.iter_mut().zip(&self.numbers).zip(&case.changed_ran) {
                out.extend(own.iter().filter(|n| ran.contains(n)));
            }
        }
        for case in known().filter(|c| !fails_alike(c)) {
            for (out, ran) in out.iter_mut().zip(&case.changed_ran) {
                out.retain(|n| !ran.contains(n));
            }
        }
        out
    }
}

/// Whether both versions of `case` end with an exception Python raises for
/// a value of the wrong kind or without what is read from it.
pub(super) fn fails_alike(case: &ExploreCase) -> bool {
    let kind = |r: &CaseResult| {
        let raised = r
            .reason
            .as_deref()
            .filter(|_| r.status == RunStatus::Error)?;
        let kind = raised.split(':').next()?;
        matches!(
            kind,
            "TypeError" | "AttributeError" | "KeyError" | "IndexError" | "ValueError"
        )
        .then(|| kind.to_owned())
    };
    let differs = case.output_changed || case.branch_changed || case.outside_changed;
    !differs
        && !case.error_changed
        && kind(&case.before).is_some_and(|b| kind(&case.after) == Some(b))
}

pub(super) fn is_known(case: &ExploreCase) -> bool {
    !case.unknown || case.outside_changed
}

/// Fills in [`Exploration::changed_lines`], and says so when no case with a
/// known outcome ran any of them.
pub(super) fn note(
    e: &mut Exploration,
    before: &dyn SimEnv,
    after: &dyn SimEnv,
    changed: Option<&ChangedMembers>,
) {
    let (Some(changed), Some(old), Some(new)) =
        (changed, before.changed_code(), after.changed_code())
    else {
        return;
    };
    if e.skipped.is_some() {
        return;
    }
    let Some(of_change) = Statements::of(&e.entry, before, after, Some(changed)) else {
        return;
    };
    let (own, functions) = (of_change.own, &of_change.functions);
    let of = |code: &'_ ChangedCode, f: &str| code.of.get(f).cloned().unwrap_or_default();
    let mut ran = [BTreeSet::new(), BTreeSet::new()];
    let known = e.cases.iter().filter(|c| !c.unknown);
    for case in known.clone() {
        // New code runs alone: both versions of the case are the new one.
        for (version, came_to) in case.changed_ran.iter().enumerate() {
            ran[if e.new_code { 1 } else { version }].extend(came_to.iter().copied());
        }
    }
    let mut out = ChangedLines::default();
    for (version, code, env) in [("after", new, after), ("before", old, before)] {
        let ran = &ran[usize::from(version == "after")];
        let mut counted = BTreeSet::new();
        for f in functions {
            let mut left = Vec::new();
            for n in of(code, f) {
                if !counted.insert(n) {
                    continue;
                }
                out.statements += 1;
                if ran.contains(&n) {
                    out.ran += 1;
                } else {
                    left.push(code.places[n as usize]);
                }
            }
            for (start, end) in lines(env, f, left) {
                if out.not_run.len() < LISTED {
                    out.not_run.push(LinesNotRun {
                        function: (*f).to_owned(),
                        version,
                        start,
                        end,
                    });
                }
            }
        }
    }
    let differs = |c: &crate::model::ExploreCase| {
        c.output_changed || c.branch_changed || c.error_changed || c.outside_changed
    };
    if out.ran == 0 && !e.new_code && known.clone().next().is_some() && !e.cases.iter().any(differs)
    {
        let which = if own {
            format!(" ({})", shown(&out.not_run))
        } else {
            const NAMED: usize = 3;
            let mut names = Vec::from_iter(functions.iter().take(NAMED).copied()).join(", ");
            if functions.len() > NAMED {
                names.push_str(&format!(" and {} more", functions.len() - NAMED));
            }
            format!(" of {names}")
        };
        e.notes.push(format!(
            "{NOT_RUN}{which}, so the cases do not show what the change does"
        ));
    }
    e.changed_lines = Some(out);
}

/// The note of [`note`], if `e` has it.
pub fn not_run_note(e: &Exploration) -> Option<&str> {
    let note = e.notes.iter().find(|n| n.starts_with(NOT_RUN))?;
    Some(note)
}

/// The changed lines no case of `e` ran when others ran, as text.
pub fn left_out(e: &Exploration) -> Option<String> {
    let lines = e.changed_lines.as_ref()?;
    (lines.ran > 0 && !lines.not_run.is_empty()).then(|| shown(&lines.not_run))
}

/// The lines of `places` in the module of `function`, neighbors together.
fn lines(env: &dyn SimEnv, function: &str, places: Vec<TextRange>) -> Vec<(u32, u32)> {
    let Some((_, _, module)) = env.function(function) else {
        return Vec::new();
    };
    let mut all: Vec<(u32, u32)> = places
        .into_iter()
        .map(|p| (module.line(p.start()), module.line(p.end())))
        .collect();
    all.sort_unstable();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (start, end) in all {
        match out.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// `lines 14-17 of the new version, line 12 of the old one`.
pub fn shown(places: &[LinesNotRun]) -> String {
    const RANGES: usize = 5;
    let mut by_version: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for p in places {
        by_version
            .entry(p.version)
            .or_default()
            .push(if p.start == p.end {
                p.start.to_string()
            } else {
                format!("{}-{}", p.start, p.end)
            });
    }
    let one = |version: &str, name: &str| {
        by_version.get(version).map(|all| {
            let more = match all.len().saturating_sub(RANGES) {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            let several = all.len() > 1 || all[0].contains('-');
            format!(
                "line{} {}{more} of the {name} version",
                if several { "s" } else { "" },
                all[..all.len().min(RANGES)].join(", ")
            )
        })
    };
    Vec::from_iter(
        [one("after", "new"), one("before", "old")]
            .into_iter()
            .flatten(),
    )
    .join("; ")
}
