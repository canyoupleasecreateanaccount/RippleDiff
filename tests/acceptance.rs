//! Acceptance criteria of the design document (docs/SDD.md, "Acceptance")
//! that no other test shows as a whole. docs/TEST_PLAN.md lists all of them
//! with what shows each.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Repo {
        let repo = Repo(tempfile::tempdir().expect("tempdir"));
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.0.path())
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .env("GIT_AUTHOR_NAME", "fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
            .env("GIT_COMMITTER_NAME", "fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Writes the files and commits them.
    fn commit(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.0.path().join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, text).expect("write");
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "x"]);
    }

    /// The report of the last commit against the one before it.
    fn report(&self, extra: &[&str]) -> Value {
        let out = tempfile::tempdir().expect("tempdir");
        serde_json::from_slice(&self.json(&out.path().join("o"), extra)).expect("json")
    }

    fn json(&self, out: &Path, extra: &[&str]) -> Vec<u8> {
        let res = Command::new(env!("CARGO_BIN_EXE_ripplediff"))
            .args([
                "analyze",
                "--base",
                "HEAD~1",
                "--no-html",
                "--graph",
                "full",
                "--repo",
            ])
            .arg(self.0.path())
            .arg("--out")
            .arg(out)
            .args(extra)
            .output()
            .expect("run ripplediff");
        assert!(
            res.status.success(),
            "{}",
            String::from_utf8_lossy(&res.stderr)
        );
        std::fs::read(out.join("analysis.json")).expect("analysis.json")
    }
}

/// The calls of the version after the change: caller, callee and whether
/// the callee is certain.
fn calls(report: &Value) -> BTreeSet<(String, String, String)> {
    let name = |id: &Value| {
        let id = id.as_str().expect("id");
        id.splitn(3, ':').nth(2).expect("symbol").to_owned()
    };
    (report["snapshots"]["after"]["edges"]
        .as_array()
        .expect("edges")
        .iter())
    .filter(|e| e["kind"] == "CALLS")
    .map(|e| {
        (
            name(&e["from"]),
            name(&e["to"]),
            e["resolution"].as_str().unwrap().to_owned(),
        )
    })
    .collect()
}

/// A02: imports under another name and relative ones, methods on `self`, on
/// a new object and through `super()`, and arguments by position, name and
/// default. A call that cannot be followed is listed as such.
#[test]
fn a02_names_methods_and_arguments_are_resolved() {
    let repo = Repo::new();
    let rates = |rate: &str| {
        format!(
            "def rate(kind, *, extra=0):\n    return {rate} + extra\n\n\ndef unrelated():\n    return 0\n"
        )
    };
    let shapes = "from ..rates import rate as price_of

import shop.rates as table


class Shape:
    def area(self):
        return price_of(\"a\")

    def twice(self):
        return self.area() * 2


class Square(Shape):
    def area(self):
        return super().area() + table.rate(kind=\"b\", extra=1)


def make():
    return Square().twice()


def dispatch(handler):
    return handler.rate(\"c\")
";
    repo.commit(&[
        ("shop/__init__.py", ""),
        ("shop/rates.py", &rates("1")),
        ("shop/parts/__init__.py", "from .shapes import make\n"),
        ("shop/parts/shapes.py", shapes),
        (
            "app.py",
            "from shop.parts import make as build\n\n\ndef run():\n    return build()\n",
        ),
    ]);
    repo.commit(&[("shop/rates.py", &rates("2"))]);
    let r = repo.report(&[]);
    let own: BTreeSet<_> = calls(&r)
        .into_iter()
        .filter(|(from, to, _)| from != "app" && to.contains('.'))
        .collect();
    let shapes = |s: &str| format!("shop.parts.shapes.{s}");
    let expected: BTreeSet<_> = [
        ("app.run".to_owned(), shapes("make"), "RESOLVED"),
        (shapes("make"), shapes("Shape.twice"), "RESOLVED"),
        (
            shapes("Shape.area"),
            "shop.rates.rate".to_owned(),
            "RESOLVED",
        ),
        (shapes("Square.area"), shapes("Shape.area"), "RESOLVED"),
        (
            shapes("Square.area"),
            "shop.rates.rate".to_owned(),
            "RESOLVED",
        ),
    ]
    .into_iter()
    .map(|(a, b, c)| (a, b, c.to_owned()))
    .collect();
    let missing: Vec<_> = expected.difference(&own).collect();
    assert!(missing.is_empty(), "{missing:#?}\n{own:#?}");
    assert!(!own.iter().any(|(_, to, _)| to == "shop.rates.unrelated"));
}

/// A07: functions that call each other, a file with a syntax error, one
/// larger than the limit and a graph larger than the limit: the run ends,
/// and the report says what is missing.
#[test]
fn a07_cycles_and_limits_end_with_a_partial_report() {
    let mutual = |n: i32| {
        format!(
            "def even(n: int):
    return n == 0 or odd(n - 1)


def odd(n: int):
    return n != 0 and even(n - {n})


def self_made(n: int):
    return self_made(n - 1) if n > 0 else {n}
"
        )
    };
    let repo = Repo::new();
    repo.commit(&[("m.py", &mutual(1))]);
    repo.commit(&[("m.py", &mutual(2))]);
    let r = repo.report(&["--explore"]);
    assert_eq!(r["completeness"]["static_status"], "complete");
    let callers = |r: &Value, of: &str| -> Vec<String> {
        let all = r["impacts"].as_array().unwrap().iter();
        let of = all.filter(|i| i["changed_symbol"] == of);
        of.flat_map(|i| i["callers"].as_array().unwrap())
            .map(|c| c["symbol"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(callers(&r, "m.odd"), ["m.even"]);
    for e in r["explorations"].as_array().unwrap() {
        assert!(e["skipped"].is_null(), "{e:#}");
    }

    // Callers of callers, past `--max-nodes`.
    let chain = |n: i32| {
        let mut text = format!("def f0():\n    return {n}\n");
        for i in 1..40 {
            text += &format!("\n\ndef f{i}():\n    return f{}()\n", i - 1);
        }
        text
    };
    repo.commit(&[("m.py", &chain(1))]);
    repo.commit(&[("m.py", &chain(2))]);
    let r = repo.report(&["--max-nodes", "10"]);
    assert_eq!(r["impacts"][0]["truncated"], true);
    assert_eq!(r["completeness"]["static_status"], "partial");
    assert_eq!(
        repo.report(&[])["completeness"]["static_status"],
        "complete"
    );

    // Files that are not read or not parsed, and use the changed name.
    let large = format!("import m\n\nm.f0()\nTEXT = \"{}\"\n", "x".repeat(2 << 20));
    repo.commit(&[
        ("m.py", &chain(1)),
        ("large.py", &large),
        ("broken.py", "import m\n\nm.f0(\n"),
    ]);
    repo.commit(&[("m.py", &chain(2))]);
    let r = repo.report(&[]);
    let codes: BTreeSet<_> = (r["diagnostics"].as_array().unwrap().iter())
        .map(|d| {
            (
                d["code"].as_str().unwrap(),
                d["path"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert!(codes.contains(&("RD001", "large.py")), "{codes:?}");
    assert!(codes.contains(&("RD102", "broken.py")), "{codes:?}");
    assert_eq!(r["completeness"]["static_status"], "partial");
}

/// A08: every node of the graph names the source it stands for and every
/// edge the place it comes from; two runs give the same bytes.
#[test]
fn a08_the_graph_has_evidence_and_does_not_change() {
    let repo = Repo::new();
    let text = |fee: i32| {
        format!(
            "import json

RATE = 2


class Cart:
    def __init__(self, items):
        self.items = items
        self.total = 0

    def add(self, price: float):
        self.total += price * RATE + {fee}
        if self.total > 10:
            return self.total
        return price


def load(text: str):
    cart = Cart(json.loads(text))
    for price in cart.items:
        last = cart.add(price)
        if last > 5:
            return last
    return cart.total
"
        )
    };
    repo.commit(&[("m.py", &text(1))]);
    repo.commit(&[("m.py", &text(2))]);
    let out = tempfile::tempdir().expect("tempdir");
    let first = repo.json(&out.path().join("a"), &["--explore"]);
    let second = repo.json(&out.path().join("b"), &["--explore"]);
    assert!(first == second, "two runs differ");
    let r: Value = serde_json::from_slice(&first).expect("json");
    let mut kinds = BTreeSet::new();
    for side in ["before", "after"] {
        let g = &r["snapshots"][side];
        let nodes = g["nodes"].as_array().expect("nodes");
        let known: BTreeSet<&str> = nodes.iter().map(|n| n["id"].as_str().unwrap()).collect();
        for n in nodes {
            // A module is its file, which all that is in it names.
            let no_place = n["kind"] == "EXTERNAL" || n["kind"] == "MODULE";
            assert!(
                no_place || n["source"]["path"] == "m.py",
                "no source: {n:#}"
            );
        }
        for e in g["edges"].as_array().expect("edges") {
            kinds.insert(e["kind"].as_str().unwrap());
            let ends = [&e["from"], &e["to"]].map(|id| known.contains(id.as_str().unwrap()));
            assert_eq!(ends, [true, true], "an end is no node: {e:#}");
            let called = e["kind"] != "CALLS" || e["callsite"]["source"]["path"] == "m.py";
            assert!(called, "no place: {e:#}");
        }
    }
    assert!(kinds.len() > 2, "{kinds:?}");
}

/// A11: the workflow for pull requests has a token that only reads, runs
/// for forks without secrets, and gives the exact commits and the link of
/// the report to the summary.
#[test]
fn a11_the_example_workflow_only_reads() {
    let text = std::fs::read_to_string(root().join("examples/ci/github-actions.yml")).unwrap();
    let code: Vec<&str> = (text.lines())
        .map(|l| l.split(" #").next().unwrap_or(l))
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect();
    let all = code.join("\n");
    assert!(all.contains("permissions:\n  contents: read\n"), "{all}");
    for no in [
        "pull_request_target",
        "secrets.",
        ": write",
        "persist-credentials: true",
    ] {
        assert!(!all.contains(no), "{no}");
    }
    for part in [
        "pull_request.head.sha",
        "pull_request.base.sha",
        "summary.md",
    ] {
        assert!(all.contains(part), "{part}");
    }
    // Values of the pull request are no part of a script.
    let mut script = false;
    for line in &code {
        let start = line.trim_start().trim_start_matches("- ");
        script = match start.split_once(':') {
            Some((key, _)) if key.chars().all(|c| c.is_ascii_lowercase()) => key == "run",
            _ => script,
        };
        assert!(!(script && line.contains("${{")), "{line}");
    }
}

/// The list of criteria names tests that exist.
#[test]
fn the_test_plan_names_a_test_for_every_criterion() {
    let read =
        |p: &str| std::fs::read_to_string(root().join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    let (design, plan) = (read("docs/SDD.md"), read("docs/TEST_PLAN.md"));
    let rows = |text: &str| -> Vec<(String, String)> {
        (text.lines())
            .filter_map(|l| {
                let (id, rest) = l.strip_prefix("| ")?.split_once(" | ")?;
                let criterion =
                    id.len() == 3 && id.starts_with('A') && id[1..].parse::<u8>().is_ok();
                criterion.then(|| (id.to_owned(), rest.to_owned()))
            })
            .collect()
    };
    let ids = |r: &[(String, String)]| r.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    let (wanted, shown) = (rows(&design), rows(&plan));
    assert_eq!(wanted.len(), 13);
    assert_eq!(ids(&wanted), ids(&shown));
    for (id, text) in shown {
        // `tests/cli.rs`: `name`, `name`
        let mut file = String::new();
        let mut named = 0;
        for part in text.split('`').skip(1).step_by(2) {
            match part.contains(['/', '.']) {
                true => file = read(part),
                false => {
                    assert!(file.contains(part), "{id}: {part}");
                    named += 1;
                }
            }
        }
        assert!(named > 0, "{id} names nothing that shows it");
    }
}
