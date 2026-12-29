//! `summary.md`: a compact Markdown summary with small Mermaid diagrams,
//! for a pull request comment or a CI job summary (SDD §12).
//!
//! Everything taken from the repository is sanitized: symbols go into code
//! spans with backticks removed, Mermaid labels keep only a safe character
//! set, and the optional artifact link must be a plain `https://` URL.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::model::{AnalysisReport, ChangeSet, ImpactKind, StaticStatus, ValueFlow};
use crate::simulation::explore::{HIDDEN_CHANGE, SAME_CODE, ran};

/// Most callers named per list; the rest are counted.
const MAX_NAMES: usize = 6;
/// Notes shown per skipped exploration (all are in `analysis.json`).
const MAX_NOTES: usize = 3;
/// Most nodes per Mermaid diagram.
const MAX_DIAGRAM_NODES: usize = 12;
/// Most rows of the configuration and secrets lists.
const MAX_TABLE_ROWS: usize = 25;

fn code(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| *c != '`' && !c.is_control())
        .collect();
    format!("`{clean}`")
}

/// Mermaid label: letters, digits and a few punctuation marks only.
///
/// Mermaid reads a label as HTML, so angle brackets are left out (`<lambda>`
/// reads as `lambda`), as are `&` and `#`, which start its character
/// references.
fn label(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '<' | '>'))
        .map(|c| {
            if c.is_alphanumeric() || " ._-:+?*=".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect()
}

fn short(symbol: &str) -> String {
    let parts: Vec<&str> = symbol.split('.').collect();
    parts[parts.len().saturating_sub(2)..].join(".")
}

/// Accept only a plain https URL without characters that could break Markdown.
pub fn valid_artifact_url(url: &str) -> bool {
    url.starts_with("https://")
        && url.len() <= 2000
        && url
            .chars()
            .all(|c| c.is_ascii_graphic() && !"()[]<>\"'`\\ ".contains(c))
}

fn names(list: &[&str]) -> String {
    let mut out: Vec<String> = list.iter().take(MAX_NAMES).map(|s| code(s)).collect();
    if list.len() > MAX_NAMES {
        out.push(format!("and {} more", list.len() - MAX_NAMES));
    }
    out.join(", ")
}

fn diagram(report: &AnalysisReport, set: &ChangeSet) -> String {
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    let mut lines = vec!["```mermaid".to_owned(), "graph TD".to_owned()];
    let node = |ids: &mut BTreeMap<String, String>,
                lines: &mut Vec<String>,
                symbol: &str,
                text: String|
     -> Option<String> {
        if let Some(id) = ids.get(symbol) {
            return Some(id.clone());
        }
        if ids.len() >= MAX_DIAGRAM_NODES {
            return None;
        }
        let id = format!("n{}", ids.len());
        lines.push(format!("  {id}[\"{}\"]", label(&text)));
        ids.insert(symbol.to_owned(), id.clone());
        Some(id)
    };
    let mut hidden = 0;
    for changed in &set.changed_symbols {
        let Some(from) = node(
            &mut ids,
            &mut lines,
            changed,
            format!("{} *changed*", short(changed)),
        ) else {
            continue;
        };
        let Some(impact) = report.impacts.iter().find(|i| &i.changed_symbol == changed) else {
            continue;
        };
        for c in impact
            .callers
            .iter()
            .filter(|c| c.kind == ImpactKind::Direct)
        {
            let tag = match c.value_flow {
                ValueFlow::Proven => "uses value",
                ValueFlow::None => "call only",
                ValueFlow::Unknown => "unknown",
            };
            match node(
                &mut ids,
                &mut lines,
                &c.symbol,
                format!("{} - {tag}", short(&c.symbol)),
            ) {
                Some(to) => lines.push(format!("  {from} --> {to}")),
                None => hidden += 1,
            }
        }
    }
    let mut more = Vec::new();
    if hidden > 0 {
        more.push(format!("+{hidden} direct"));
    }
    if set.transitive_callers > 0 {
        more.push(format!("{} transitive", set.transitive_callers));
    }
    if !more.is_empty() {
        lines.push(format!(
            "  more[\"{} callers not shown\"]",
            label(&more.join(", "))
        ));
    }
    lines.push("```".to_owned());
    lines.join("\n")
}

/// Rows of a table: the value text in a code span, `|` escaped.
fn cell(text: &str) -> String {
    code(text).replace('|', "\\|")
}

/// Configuration the change makes different (`config_changes`).
fn configuration(out: &mut String, report: &AnalysisReport) {
    let list = &report.config_changes;
    if list.is_empty() {
        return;
    }
    let _ = writeln!(out, "#### Configuration changes\n");
    let _ = writeln!(out, "| Kind | Where | Key | Before | After | |");
    let _ = writeln!(out, "|---|---|---|---|---|---|");
    let show = |v: &Option<String>| v.as_deref().map_or("—".to_owned(), cell);
    for c in list.iter().take(MAX_TABLE_ROWS) {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} |",
            format!("{:?}", c.category).to_lowercase(),
            cell(&format!("{} ({})", c.resource, c.path)),
            cell(&c.key),
            show(&c.before),
            show(&c.after),
            c.change
        );
    }
    if list.len() > MAX_TABLE_ROWS {
        let _ = writeln!(
            out,
            "\n{} more in `analysis.json`.",
            list.len() - MAX_TABLE_ROWS
        );
    }
    out.push('\n');
}

/// Errors of the new version that no input avoids (`likely_errors`).
fn likely_errors(out: &mut String, report: &AnalysisReport) {
    let list = &report.likely_errors;
    if list.is_empty() {
        return;
    }
    let _ = writeln!(
        out,
        "#### Likely errors in the new version ({})\n\nCases end with these errors in the new version only, and the line itself is the cause, not the input.\n",
        list.len()
    );
    for e in list.iter().take(MAX_TABLE_ROWS) {
        let _ = writeln!(
            out,
            "- {}:{} in {}: {}",
            code(&e.path),
            e.line,
            code(&e.function),
            code(&e.error)
        );
    }
    if list.len() > MAX_TABLE_ROWS {
        let _ = writeln!(
            out,
            "- {} more in `analysis.json`.",
            list.len() - MAX_TABLE_ROWS
        );
    }
    out.push('\n');
}

/// Possible secrets on added lines (`secrets`), redacted.
fn secrets(out: &mut String, report: &AnalysisReport) {
    let list = &report.secrets;
    if list.is_empty() {
        return;
    }
    let low = list.iter().filter(|f| f.confidence == "low").count();
    let _ = writeln!(
        out,
        "#### Possible secrets added ({})\n\nValues are redacted. Remove them from the change and rotate them if they are real.{}\n",
        list.len(),
        if low > 0 {
            format!(
                " {low} of them are in tests, documentation or examples (`low` confidence, listed last), where values are more often made up."
            )
        } else {
            String::new()
        }
    );
    for f in list.iter().take(MAX_TABLE_ROWS) {
        let _ = writeln!(
            out,
            "- {}:{} {} ({} confidence): {}",
            code(&f.path),
            f.line,
            code(&f.kind),
            f.confidence,
            code(&f.redacted)
        );
    }
    if list.len() > MAX_TABLE_ROWS {
        let _ = writeln!(
            out,
            "- {} more in `analysis.json`.",
            list.len() - MAX_TABLE_ROWS
        );
    }
    out.push('\n');
}

pub fn render(report: &AnalysisReport, artifact_url: Option<&str>) -> String {
    let c = &report.comparison;
    let mut out = String::new();
    let _ = writeln!(out, "### RippleDiff — change impact\n");
    let _ = writeln!(
        out,
        "Base {} → head {} ({})  ",
        code(&c.base_sha[..c.base_sha.len().min(12)]),
        match &c.patch {
            Some(p) => format!(
                "{} (patch {})",
                code(&c.head_sha[..c.head_sha.len().min(12)]),
                code(p)
            ),
            None => code(&c.head_sha[..c.head_sha.len().min(12)]),
        },
        match c.mode {
            crate::model::ComparisonMode::MergeBase => "merge-base",
            crate::model::ComparisonMode::Direct => "direct",
        }
    );
    let sets = &report.change_sets;
    let _ = writeln!(
        out,
        "Changed symbols: {} in {} independent change set(s)  ",
        report.changed_symbols.len(),
        sets.len()
    );
    match report.completeness.static_status {
        StaticStatus::Complete => {
            let _ = writeln!(out, "Analysis: complete for the supported static model  ");
        }
        StaticStatus::Partial => {
            let _ = writeln!(
                out,
                "Analysis: **partial**{} ({})  ",
                crate::model::followed_text(&report.completeness.flow),
                report.completeness.reasons.join("; ")
            );
        }
    }
    if !report.completeness.notes.is_empty() {
        let _ = writeln!(
            out,
            "Elsewhere, not reaching this change: {}  ",
            report.completeness.notes.join("; ")
        );
    }
    out.push('\n');
    likely_errors(&mut out, report);
    let status: BTreeMap<&str, String> = report
        .changed_symbols
        .iter()
        .map(|c| {
            let mut status = format!("{:?}", c.status).to_lowercase();
            if c.same_code {
                status.push_str(" (docstrings or annotations only, the code is the same)");
            }
            (c.symbol.as_str(), status)
        })
        .collect();
    for (i, set) in sets.iter().enumerate() {
        let _ = writeln!(out, "#### {}. {}\n", i + 1, code(&set.title));
        for s in &set.changed_symbols {
            let _ = writeln!(
                out,
                "- {} {}",
                code(s),
                status.get(s.as_str()).map_or("", String::as_str)
            );
        }
        let _ = writeln!(
            out,
            "- Callers: {} direct, {} transitive. Returned value used by {}, not used by {}, unknown for {}. Conditions reached: {}.",
            set.direct_callers,
            set.transitive_callers,
            set.proven,
            set.none,
            set.unknown,
            set.conditions
        );
        let mut by_flow: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for impact in report
            .impacts
            .iter()
            .filter(|i| set.changed_symbols.contains(&i.changed_symbol))
        {
            for caller in &impact.callers {
                let key = match caller.value_flow {
                    ValueFlow::Proven => "uses the value",
                    ValueFlow::None => "call only (value not used; side effects not excluded)",
                    ValueFlow::Unknown => "not fully modeled",
                };
                let list = by_flow.entry(key).or_default();
                if !list.contains(&caller.symbol.as_str())
                    && !set.changed_symbols.contains(&caller.symbol)
                {
                    list.push(caller.symbol.as_str());
                }
            }
        }
        for (key, list) in &by_flow {
            if !list.is_empty() {
                let _ = writeln!(out, "  - {key}: {}", names(list));
            }
        }
        let runs: Vec<_> = report
            .scenario_runs
            .iter()
            .filter(|r| set.scenarios.contains(&r.scenario_id))
            .collect();
        if !runs.is_empty() {
            let _ = writeln!(out, "- Scenarios:");
            for r in runs {
                let show = |s: &crate::model::SideRun| match &s.result {
                    Some(v) => v.repr.clone(),
                    None => format!("{:?}", s.status).to_uppercase(),
                };
                let branch = r.comparisons.iter().any(|x| {
                    (x.kind == crate::model::NodeKind::Condition
                        && x.comparison == crate::model::Comparison3::Different)
                        || x.status_changed
                });
                let output = r.result.comparison == crate::model::Comparison3::Different
                    || r.result.status_changed;
                let mut flags = Vec::new();
                if branch {
                    flags.push("branch changed");
                }
                if output {
                    flags.push("output changed");
                }
                if flags.is_empty() {
                    flags.push("same path and result");
                }
                let _ = writeln!(
                    out,
                    "  - {}: {} → {} ({})",
                    code(&r.scenario_id),
                    code(&show(&r.before)),
                    code(&show(&r.after)),
                    flags.join(", ")
                );
            }
        }
        let (skipped, explored): (Vec<_>, Vec<_>) = report
            .explorations
            .iter()
            .filter(|e| {
                set.scope_functions.contains(&e.entry) || set.changed_symbols.contains(&e.entry)
            })
            .partition(|e| e.skipped.is_some());
        if !explored.is_empty() {
            // Functions whose findings are the most trusted first.
            let mut explored = explored;
            explored.sort_by_key(|e| std::cmp::Reverse(super::prompt::best_confidence(&e.cases)));
            let cases: usize = explored.iter().map(|e| e.cases.len()).sum();
            let _ = writeln!(
                out,
                "- Explored {} function(s) with {cases} generated case(s):",
                explored.len()
            );
            for e in explored {
                let c = &e.counts;
                if e.new_code {
                    let _ = writeln!(
                        out,
                        "  - {} (new code, run alone): returns a value in {}, raises in {}, unknown {} of {}",
                        code(&e.entry),
                        c.same,
                        c.same_error,
                        c.unknown,
                        e.cases.len()
                    );
                    for n in e.notes.iter().skip(1).take(MAX_NAMES) {
                        let _ = writeln!(out, "    - {}", code(n));
                    }
                    if let Some(lines) = ran::left_out(e) {
                        let _ = writeln!(out, "    - no case ran {lines}");
                    }
                    continue;
                }
                let _ = writeln!(
                    out,
                    "  - {}: output changed in {}, branch changed in {}, errors changed in {}, same exception type in {}, unchanged in {}, {}unknown {} of {}{}",
                    code(&e.entry),
                    c.output_changed,
                    c.branch_changed,
                    c.error_changed,
                    c.same_error,
                    c.same,
                    if c.outside_changed > 0 {
                        format!("outside code used differently in {}, ", c.outside_changed)
                    } else {
                        String::new()
                    },
                    c.unknown,
                    e.cases.len(),
                    if c.external > 0 {
                        format!(
                            "; {} of the known cases rely on code outside the repository",
                            c.external
                        )
                    } else {
                        String::new()
                    }
                );
                for (what, n) in super::prompt::outside_changes(&e.cases, MAX_NAMES) {
                    let _ = writeln!(out, "    - {} ({n} case(s))", code(&what));
                }
                for n in e.notes.iter().filter(|n| n.starts_with(HIDDEN_CHANGE)) {
                    let _ = writeln!(out, "    - {}", code(n));
                }
                if let Some(note) = ran::not_run_note(e) {
                    let _ = writeln!(out, "    - {}", code(note));
                } else if let Some(lines) = ran::left_out(e) {
                    let _ = writeln!(out, "    - changed lines no case ran: {lines}");
                }
                let levels = super::prompt::confidence_counts(&e.cases);
                if !levels.is_empty() {
                    let _ = writeln!(out, "    - changed output or error by confidence: {levels}");
                }
            }
        }
        let (same, skipped): (Vec<_>, Vec<_>) = skipped.into_iter().partition(|e| e.same_code);
        if !same.is_empty() {
            let names: Vec<String> = same
                .iter()
                .take(MAX_NAMES)
                .map(|e| code(&e.entry).to_string())
                .collect();
            let more = match same.len().saturating_sub(MAX_NAMES) {
                0 => String::new(),
                n => format!(", {n} more"),
            };
            let conditional = same
                .iter()
                .filter(|e| e.skipped.as_deref() != Some(SAME_CODE))
                .count();
            let _ = writeln!(
                out,
                "- {} function(s) not run, because the code they run is the same in both versions{}: {}{more}",
                same.len(),
                match conditional {
                    0 => String::new(),
                    n => format!(
                        " ({n} of them unless they are given an object with a changed member, named in `analysis.json`)"
                    ),
                },
                names.join(", ")
            );
        }
        if !skipped.is_empty() {
            let _ = writeln!(out, "- Explore skipped {} function(s).", skipped.len());
            for e in skipped.iter().take(MAX_NAMES) {
                if let Some(reason) = &e.skipped {
                    let _ = writeln!(out, "  - {} skipped ({})", code(&e.entry), code(reason));
                }
                for n in e.notes.iter().take(MAX_NOTES) {
                    let _ = writeln!(out, "    - {}", code(n));
                }
                if e.notes.len() > MAX_NOTES {
                    let _ = writeln!(
                        out,
                        "    - {} more in `analysis.json`",
                        e.notes.len() - MAX_NOTES
                    );
                }
            }
            if skipped.len() > MAX_NAMES {
                let _ = writeln!(
                    out,
                    "  - {} more listed in `analysis.json`.",
                    skipped.len() - MAX_NAMES
                );
            }
        }
        let _ = writeln!(out, "\n{}\n", diagram(report, set));
    }
    configuration(&mut out, report);
    secrets(&mut out, report);
    if !report.call_changes.is_empty() {
        let added = report
            .call_changes
            .iter()
            .filter(|c| c.status == crate::model::ChangeStatus::Added)
            .count();
        let _ = writeln!(
            out,
            "Call relations: {added} added, {} removed.\n",
            report.call_changes.len() - added
        );
    }
    if let Some(url) = artifact_url.filter(|u| valid_artifact_url(u)) {
        let _ = writeln!(
            out,
            "[Open the interactive report]({url}) (download the artifact and open `report.html`).\n"
        );
    }
    let _ = writeln!(
        out,
        "_Static impact is not a verification of runtime behavior. Generated by RippleDiff {} without an LLM._",
        env!("CARGO_PKG_VERSION")
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_code_spans_are_sanitized() {
        assert_eq!(
            label("a\"]; click n0 \"javascript:alert(1)\""),
            "a___ click n0 _javascript:alert_1__"
        );
        assert_eq!(code("x`y\n"), "`xy`");
    }

    #[test]
    fn labels_hold_no_markup() {
        assert_eq!(label("m.<lambda> *changed*"), "m.lambda *changed*");
        assert_eq!(
            label("<img src=x onerror=alert(1)>.f"),
            "img src=x onerror=alert_1_.f"
        );
        // Character references, in HTML's and in Mermaid's own form.
        assert_eq!(label("&lt;b&gt; #60;b#62;"), "_lt_b_gt_ _60_b_62_");
        // The cut to 60 characters counts what is kept.
        assert_eq!(label(&"<a>".repeat(100)), "a".repeat(60));
    }

    #[test]
    fn a_diagram_holds_no_angle_brackets_from_names() {
        use crate::model::{Caller, Impact, Resolution};
        // A module name is a file name, which can hold any character.
        let changed = "pkg.<img src=x onerror=alert(1)>.f".to_owned();
        let (mut report, _, _) = crate::report::html::tests::sample("plain");
        report.impacts = vec![Impact {
            changed_symbol: changed.clone(),
            callers: vec![Caller {
                symbol: "pkg.<b>.g".to_owned(),
                kind: ImpactKind::Direct,
                distance: 1,
                resolution: Resolution::Resolved,
                snapshots: vec!["after"],
                path: Vec::new(),
                value_flow: ValueFlow::Proven,
            }],
            callees: Vec::new(),
            truncated: false,
        }];
        let set = ChangeSet {
            id: changed.clone(),
            title: changed.clone(),
            changed_symbols: vec![changed],
            scope_functions: Vec::new(),
            direct_callers: 1,
            transitive_callers: 2,
            proven: 1,
            none: 0,
            unknown: 0,
            conditions: 0,
            scenarios: Vec::new(),
        };
        let text = diagram(&report, &set);
        assert!(text.contains("  n0 --> n1\n"), "{text}");
        assert!(text.contains("onerror=alert_1_.f *changed*"), "{text}");
        // The arrow is the only angle bracket left.
        assert_eq!(text.matches(['<', '>']).count(), 1, "{text}");
    }

    #[test]
    fn artifact_urls_must_be_plain_https() {
        assert!(valid_artifact_url(
            "https://github.com/o/r/actions/runs/1/artifacts/2"
        ));
        assert!(!valid_artifact_url("javascript:alert(1)"));
        assert!(!valid_artifact_url("http://example.com"));
        assert!(!valid_artifact_url("https://x.example/a)[b](c"));
    }
}
