//! End-to-end tests of `ripplediff analyze` on temporary Git repositories.
//! Only trusted synthetic fixtures are analyzed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_ripplediff");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A throwaway repository with deterministic commits.
struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    fn new() -> Repo {
        let repo = Repo {
            dir: tempfile::tempdir().expect("tempdir"),
        };
        repo.git(&["init", "-q", "-b", "main"]);
        repo
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.path())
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
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .expect("utf8")
            .trim()
            .to_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn copy_tree(&self, from: &Path) {
        for entry in walk(from) {
            let rel = entry.strip_prefix(from).expect("prefix");
            let text = std::fs::read_to_string(&entry).expect("read");
            self.write(rel.to_str().expect("utf8"), &text);
        }
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn clear(&self) {
        for entry in std::fs::read_dir(self.path()).expect("read_dir") {
            let p = entry.expect("entry").path();
            if p.file_name().is_some_and(|n| n != ".git") {
                if p.is_dir() {
                    std::fs::remove_dir_all(p).expect("rm")
                } else {
                    std::fs::remove_file(p).expect("rm")
                }
            }
        }
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let p = entry.expect("entry").path();
        if p.is_dir() {
            out.extend(walk(&p))
        } else {
            out.push(p)
        }
    }
    out.sort();
    out
}

/// The checkout fixture as two commits: before (HEAD~1) and after (HEAD).
fn checkout_repo() -> Repo {
    let repo = Repo::new();
    repo.copy_tree(&root().join("fixtures/checkout/before"));
    repo.commit("before");
    repo.clear();
    repo.copy_tree(&root().join("fixtures/checkout/after"));
    repo.commit("after");
    repo
}

fn analyze(repo: &Repo, out: &Path, extra: &[&str]) -> Output {
    Command::new(BIN)
        .args(["analyze", "--repo"])
        .arg(repo.path())
        .args(["--out"])
        .arg(out)
        .args(extra)
        .output()
        .expect("run ripplediff")
}

fn report(out: &Path) -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(out.join("analysis.json")).expect("analysis.json"),
    )
    .expect("json")
}

fn callers(report: &Value, symbol: &str, kind: &str) -> Vec<String> {
    let impact = report["impacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["changed_symbol"] == symbol)
        .expect("impact");
    let mut v: Vec<String> = impact["callers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["kind"] == kind)
        .map(|c| c["symbol"].as_str().unwrap().to_owned())
        .collect();
    v.sort();
    v
}

fn changed(report: &Value) -> Vec<(String, String)> {
    report["changed_symbols"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["symbol"].as_str().unwrap().to_owned(),
                c["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn a01_checkout_callers_are_exact() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        &out.path().join("r"),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    assert_eq!(
        res.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let r = report(&out.path().join("r"));
    assert_eq!(
        changed(&r),
        vec![(
            "shop.pricing.calculate_discount".to_owned(),
            "MODIFIED".to_owned()
        )]
    );
    assert_eq!(
        callers(&r, "shop.pricing.calculate_discount", "DIRECT"),
        ["shop.audit.audit_discount", "shop.orders.calculate_total"]
    );
    assert_eq!(
        callers(&r, "shop.pricing.calculate_discount", "TRANSITIVE"),
        ["shop.api.checkout", "shop.orders.create_order"]
    );
    let text = serde_json::to_string(&r["impacts"]).unwrap();
    assert!(
        !text.contains("shop.other"),
        "same-name function in another module must not be linked"
    );
    // Evidence (A08): CALLS edges carry a callsite span; flow edges connect
    // nodes that each carry a source span.
    for side in ["before", "after"] {
        let nodes = r["snapshots"][side]["nodes"].as_array().unwrap();
        for e in r["snapshots"][side]["edges"].as_array().unwrap() {
            if e["kind"] == "CALLS" {
                assert!(
                    e["callsite"]["source"]["start_line"].as_u64().unwrap() >= 1,
                    "edge without evidence: {e}"
                );
            } else {
                for end in ["from", "to"] {
                    let n = nodes
                        .iter()
                        .find(|n| n["id"] == e[end])
                        .expect("edge endpoint is a node");
                    assert!(
                        n["source"]["start_line"].as_u64().unwrap() >= 1,
                        "node without evidence: {n}"
                    );
                }
            }
        }
    }
    assert_eq!(r["completeness"]["static_status"], "complete");
    let stdout = String::from_utf8_lossy(&res.stdout);
    assert!(
        stdout.contains("shop.pricing.calculate_discount [modified]: 2 direct, 2 transitive"),
        "{stdout}"
    );
}

#[test]
fn callsite_ids_follow_adr_0003() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    let edge = r["snapshots"]["after"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["to"] == "h:fn:shop.external.get_fee")
        .expect("get_fee edge");
    assert_eq!(
        edge["callsite"]["id"],
        "h:call:shop.api.checkout@body[0].value.right"
    );
    assert_eq!(edge["callsite"]["source"]["start_line"], 6);
    assert_eq!(
        edge["callsite"]["source"]["start_column"], 44,
        "1-based UTF-8 byte column"
    );
}

#[test]
fn output_is_deterministic_and_matches_schema() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let (a, b) = (out.path().join("a"), out.path().join("b"));
    let scen = root().join("fixtures/checkout/scenarios/discount-30.json");
    let flags = [
        "--base",
        "HEAD~1",
        "--comparison",
        "direct",
        "--scenario",
        scen.to_str().unwrap(),
    ];
    analyze(&repo, &a, &flags);
    analyze(&repo, &b, &flags);
    let (ta, tb) = (
        std::fs::read(a.join("analysis.json")).unwrap(),
        std::fs::read(b.join("analysis.json")).unwrap(),
    );
    assert_eq!(ta, tb, "identical inputs must give byte-identical output");
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/analysis.schema.json")).unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).expect("valid schema");
    let instance: Value = serde_json::from_slice(&ta).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&instance)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "schema errors: {errors:#?}");
    assert_eq!(instance["scenario_runs"].as_array().unwrap().len(), 1);
    // Scenario files in the repository match the scenario schema.
    let sschema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/scenario.schema.json")).unwrap(),
    )
    .unwrap();
    let sv = jsonschema::validator_for(&sschema).expect("valid scenario schema");
    for d in ["10", "25", "30", "40"] {
        let s: Value = serde_json::from_str(
            &std::fs::read_to_string(
                root().join(format!("fixtures/checkout/scenarios/discount-{d}.json")),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(sv.is_valid(&s), "discount-{d}.json");
    }
}

#[test]
fn merge_base_mode_ignores_changes_on_the_base_branch() {
    let repo = Repo::new();
    repo.copy_tree(&root().join("fixtures/checkout/before"));
    repo.commit("common ancestor");
    repo.git(&["checkout", "-q", "-b", "feature"]);
    repo.copy_tree(&root().join("fixtures/checkout/after"));
    repo.commit("feature: cap discount");
    repo.git(&["checkout", "-q", "main"]);
    repo.write("shop/other.py", "def calculate_discount(price, discount):\n    return price - discount\n\n\ndef unrelated(price, discount):\n    return calculate_discount(price, discount)\n");
    repo.commit("main: unrelated change");

    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        &out.path().join("mb"),
        &["--base", "main", "--head", "feature"],
    );
    assert_eq!(
        res.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let r = report(&out.path().join("mb"));
    assert_eq!(r["comparison"]["mode"], "merge-base");
    assert_ne!(
        r["comparison"]["base_sha"],
        r["comparison"]["requested_base_sha"]
    );
    assert_eq!(
        changed(&r),
        vec![(
            "shop.pricing.calculate_discount".to_owned(),
            "MODIFIED".to_owned()
        )]
    );

    let res = analyze(
        &repo,
        &out.path().join("direct"),
        &[
            "--base",
            "main",
            "--head",
            "feature",
            "--comparison",
            "direct",
        ],
    );
    assert_eq!(res.status.code(), Some(0));
    let symbols: Vec<String> = changed(&report(&out.path().join("direct")))
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert!(
        symbols.contains(&"shop.other.calculate_discount".to_owned()),
        "direct mode compares the two snapshots as given: {symbols:?}"
    );
}

#[test]
fn missing_merge_base_is_an_input_error_with_remediation() {
    let repo = Repo::new();
    repo.write("a.py", "def f():\n    return 1\n");
    repo.commit("one");
    repo.git(&["checkout", "-q", "--orphan", "other"]);
    repo.write("a.py", "def f():\n    return 2\n");
    repo.commit("unrelated root");
    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        &out.path().join("r"),
        &["--base", "main", "--head", "other"],
    );
    assert_eq!(res.status.code(), Some(2));
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(
        err.contains("no merge-base") && err.contains("--comparison direct"),
        "{err}"
    );
}

#[test]
fn invalid_refs_are_input_errors() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    for bad in ["does-not-exist", "--output=/tmp/x"] {
        let res = analyze(
            &repo,
            &out.path().join("r"),
            &["--base", bad, "--comparison", "direct"],
        );
        assert_eq!(
            res.status.code(),
            Some(2),
            "ref {bad}: {}",
            String::from_utf8_lossy(&res.stderr)
        );
    }
    let res = Command::new(BIN)
        .args(["analyze", "--repo"])
        .arg(out.path())
        .args(["--base", "HEAD", "--out"])
        .arg(out.path().join("r"))
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(2), "not a repository");
}

#[test]
fn refuses_to_write_into_a_directory_with_unrelated_files() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("notes.txt"), "keep me").unwrap();
    let res = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    assert_eq!(res.status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(out.path().join("notes.txt")).unwrap(),
        "keep me"
    );
    assert!(!out.path().join("analysis.json").exists());
}

#[test]
fn formatting_only_edits_are_not_changes() {
    let repo = Repo::new();
    repo.write(
        "m.py",
        "def f(x):\n    return x + 1\n\n\ndef g(x):\n    return f(x)\n",
    );
    repo.commit("before");
    repo.write(
        "m.py",
        "def f(x):\n    # a comment\n    return x+1\n\n\ndef g(x):\n    return f(x)\n",
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    assert!(changed(&r).is_empty(), "{:?}", changed(&r));
    let m = r["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["symbol"] == "m.f")
        .unwrap();
    assert_eq!(m["status"], "UNCHANGED");
    assert_eq!(m["formatting_only"], true);
}

#[test]
fn docstring_and_default_changes_count() {
    let repo = Repo::new();
    repo.write(
        "m.py",
        "def f(x, y=1):\n    \"\"\"Old.\"\"\"\n    return x\n\n\ndef h(x):\n    return x\n",
    );
    repo.commit("before");
    repo.write("m.py", "def f(x, y=2):\n    \"\"\"Old.\"\"\"\n    return x\n\n\ndef h(x):\n    \"\"\"New.\"\"\"\n    return x\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let names: Vec<String> = changed(&report(out.path()))
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(names, ["m.f", "m.h"]);
}

#[test]
fn redefinitions_become_possible_edges() {
    let repo = Repo::new();
    let src = "import sys\n\nif sys.version_info >= (3, 12):\n    def pick(x):\n        return x + 1\nelse:\n    def pick(x):\n        return x + 2\n\n\ndef use(y):\n    return pick(y)\n";
    repo.write("q.py", src);
    repo.commit("before");
    repo.write("q.py", &src.replace("x + 2", "x + 20"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    assert_eq!(
        changed(&r),
        vec![("q.pick#2".to_owned(), "MODIFIED".to_owned())]
    );
    let edges: Vec<&Value> = r["snapshots"]["after"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["from"] == "h:fn:q.use")
        .collect();
    let targets: Vec<&str> = edges.iter().map(|e| e["to"].as_str().unwrap()).collect();
    assert!(
        targets.contains(&"h:fn:q.pick") && targets.contains(&"h:fn:q.pick#2"),
        "{targets:?}"
    );
    assert!(edges.iter().all(|e| e["resolution"] == "POSSIBLE"));
    assert_eq!(callers(&r, "q.pick#2", "DIRECT"), ["q.use"]);
    let caller = &r["impacts"][0]["callers"][0];
    assert_eq!(caller["resolution"], "POSSIBLE");
    assert!(
        r["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "RD201")
    );
}

#[test]
fn module_level_changes_and_syntax_errors_are_reported() {
    let repo = Repo::new();
    repo.write("m.py", "RATE = 1\n\n\ndef f():\n    return RATE\n");
    repo.write("broken.py", "def ok():\n    return 1\n");
    repo.commit("before");
    repo.write("m.py", "RATE = 2\n\n\ndef f():\n    return RATE\n");
    repo.write("broken.py", "def ok(:\n    return 1\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    assert_eq!(
        res.status.code(),
        Some(0),
        "partial analysis still produces a report"
    );
    let r = report(out.path());
    let c = changed(&r);
    assert!(
        c.contains(&("m".to_owned(), "MODIFIED".to_owned())),
        "module-level change reported: {c:?}"
    );
    assert_eq!(r["completeness"]["static_status"], "partial");
    assert!(
        r["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "RD102" && d["path"] == "broken.py")
    );
}

#[cfg(unix)]
#[test]
fn symlinks_are_skipped_not_followed() {
    let repo = Repo::new();
    repo.write("real.py", "def f():\n    return 1\n");
    std::os::unix::fs::symlink("/etc/hostname", repo.path().join("link.py")).unwrap();
    repo.commit("before");
    repo.write("real.py", "def f():\n    return 2\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    assert_eq!(res.status.code(), Some(0));
    let r = report(out.path());
    assert!(
        r["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "RD001" && d["path"] == "link.py")
    );
    // The link is unchanged and holds no caller of `f`: a note, not a gap
    // in the analysis of this change.
    assert_eq!(r["completeness"]["static_status"], "complete");
    let notes = r["completeness"]["notes"].to_string();
    assert!(
        notes.contains("1 unchanged Python file(s) could not be analyzed"),
        "{notes}"
    );
}

#[test]
fn symbol_filter_and_unknown_symbol() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        &out.path().join("ok"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--symbol",
            "shop.pricing.calculate_discount",
        ],
    );
    assert_eq!(res.status.code(), Some(0));
    let res = analyze(
        &repo,
        &out.path().join("bad"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--symbol",
            "shop.api.checkout",
        ],
    );
    assert_eq!(res.status.code(), Some(2));
}

fn value_nodes(report: &Value, symbol: &str, side: &str) -> Vec<(String, String, String)> {
    let v = report["value_impacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["changed_symbol"] == symbol)
        .expect("value impact");
    v[side]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            (
                n["kind"].as_str().unwrap().to_owned(),
                n["function"].as_str().unwrap().to_owned(),
                n["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn value_flow(report: &Value, changed: &str, caller: &str) -> String {
    let impact = report["impacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["changed_symbol"] == changed)
        .unwrap();
    let c = impact["callers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["symbol"] == caller)
        .unwrap_or_else(|| panic!("caller {caller}"));
    c["value_flow"].as_str().unwrap().to_owned()
}

#[test]
fn a03_changed_return_reaches_total_shipping_branch_and_final_return() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    let ids: Vec<String> = value_nodes(&r, "shop.pricing.calculate_discount", "after")
        .into_iter()
        .map(|n| n.2)
        .collect();
    for want in [
        "h:expr:shop.orders.calculate_total@body[0].value", // amount = discount_amount(...)
        "h:ret:shop.orders.calculate_total@body[1]",        // return price - amount
        "h:expr:shop.orders.create_order@body[0].value",    // total = calculate_total(...)
        "h:cond:shop.orders.create_order@body[1].test",     // if total > 75
        "h:expr:shop.orders.create_order@body[1].body[0].value", // shipping = 0 (control dependent)
        "h:expr:shop.orders.create_order@body[1].elif_else_clauses[0].body[0].value", // shipping = 10
        "h:ret:shop.api.checkout@body[0]", // final output
    ] {
        assert!(ids.iter().any(|i| i == want), "missing {want} in {ids:#?}");
    }
    assert!(
        !ids.iter().any(|i| i.contains("shop.other")),
        "unrelated module reached"
    );
    // The audit caller ignores the return: call relation only, no proven value flow.
    assert_eq!(
        value_flow(
            &r,
            "shop.pricing.calculate_discount",
            "shop.audit.audit_discount"
        ),
        "NONE"
    );
    for c in [
        "shop.orders.calculate_total",
        "shop.orders.create_order",
        "shop.api.checkout",
    ] {
        assert_eq!(
            value_flow(&r, "shop.pricing.calculate_discount", c),
            "PROVEN",
            "{c}"
        );
    }
    // The same flow exists in the base snapshot.
    let before: Vec<String> = value_nodes(&r, "shop.pricing.calculate_discount", "before")
        .into_iter()
        .map(|n| n.2)
        .collect();
    assert!(before.contains(&"b:cond:shop.orders.create_order@body[1].test".to_owned()));
}

#[test]
fn a04_union_shows_added_and_removed_calls_and_conditions() {
    let repo = Repo::new();
    repo.write("m.py", "def helper(x):\n    return x\n\n\ndef legacy(x):\n    return x\n\n\ndef rate(x):\n    if x > 10:\n        return legacy(x)\n    return x\n\n\ndef caller(x):\n    total = rate(x)\n    return total\n");
    repo.commit("before");
    repo.write("m.py", "def helper(x):\n    return x\n\n\ndef legacy(x):\n    return x\n\n\ndef rate(x):\n    if x >= 10:\n        return helper(x)\n    return x\n\n\ndef caller(x):\n    total = rate(x)\n    return total\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let res = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    assert_eq!(
        res.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let r = report(out.path());
    assert_eq!(
        changed(&r),
        vec![("m.rate".to_owned(), "MODIFIED".to_owned())]
    );
    let calls: Vec<(String, String, String)> = r["call_changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["caller"].as_str().unwrap().into(),
                c["callee"].as_str().unwrap().into(),
                c["status"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert!(
        calls.contains(&("m.rate".into(), "m.helper".into(), "ADDED".into())),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("m.rate".into(), "m.legacy".into(), "REMOVED".into())),
        "{calls:?}"
    );
    let matches = r["node_matches"].as_array().unwrap();
    let cond = matches
        .iter()
        .find(|m| m["function"] == "m.rate" && m["kind"] == "CONDITION")
        .expect("condition match");
    assert_eq!(cond["status"], "MODIFIED");
    assert_eq!(cond["before_id"], "b:cond:m.rate@body[0].test");
    assert_eq!(cond["after_id"], "h:cond:m.rate@body[0].test");
    // The impacted but unchanged caller is not marked modified.
    assert!(
        matches
            .iter()
            .filter(|m| m["function"] == "m.caller")
            .all(|m| m["status"] == "UNCHANGED"),
        "{matches:#?}"
    );
    assert_eq!(value_flow(&r, "m.rate", "m.caller"), "PROVEN");
}

#[test]
fn removed_function_impact_comes_from_the_base_snapshot() {
    let repo = Repo::new();
    repo.write(
        "m.py",
        "def old(x):\n    return x * 2\n\n\ndef user(x):\n    y = old(x)\n    return y\n",
    );
    repo.commit("before");
    repo.write("m.py", "def user(x):\n    y = x * 2\n    return y\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    let c = changed(&r);
    assert!(
        c.contains(&("m.old".to_owned(), "REMOVED".to_owned())),
        "{c:?}"
    );
    let impact = r["impacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["changed_symbol"] == "m.old")
        .unwrap();
    assert_eq!(impact["callers"][0]["symbol"], "m.user");
    assert_eq!(
        impact["callers"][0]["snapshots"],
        serde_json::json!(["before"])
    );
    assert_eq!(impact["callers"][0]["value_flow"], "PROVEN");
    assert!(value_nodes(&r, "m.old", "after").is_empty());
    assert!(
        value_nodes(&r, "m.old", "before")
            .iter()
            .any(|n| n.2 == "b:ret:m.user@body[1]")
    );
    assert!(
        r["call_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["caller"] == "m.user" && c["callee"] == "m.old" && c["status"] == "REMOVED")
    );
}

#[test]
fn values_follow_the_bound_argument_only() {
    let repo = Repo::new();
    let src = "def price(x):\n    return x + 1\n\n\ndef combine(a, b):\n    if b > 0:\n        return a\n    return 0\n\n\ndef caller(x, y):\n    return combine(y, price(x))\n";
    repo.write("m.py", src);
    repo.commit("before");
    repo.write("m.py", &src.replace("x + 1", "x + 2"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    let ids: Vec<String> = value_nodes(&r, "m.price", "after")
        .into_iter()
        .map(|n| n.2)
        .collect();
    assert!(
        ids.contains(&"h:param:m.combine@args.b".to_owned()),
        "{ids:#?}"
    );
    assert!(
        !ids.contains(&"h:param:m.combine@args.a".to_owned()),
        "value must not flow into the other parameter: {ids:#?}"
    );
    assert!(ids.contains(&"h:cond:m.combine@body[0].test".to_owned()));
    // Through the condition, both returns of combine are control dependent, so the
    // final return of caller is reached.
    assert!(
        ids.contains(&"h:ret:m.caller@body[0]".to_owned()),
        "{ids:#?}"
    );
}

#[test]
fn methods_bind_self_and_unknown_flow_is_reported() {
    let repo = Repo::new();
    let src = "class Cart:\n    def subtotal(self, n):\n        return n * 10\n\n    def total(self, n):\n        s = self.subtotal(n)\n        return s + 1\n\n    def store(self, n):\n        globals()[self.key] = self.subtotal(n)\n\n\ndef ignore():\n    cart = Cart()\n    cart.subtotal(1)\n    return 0\n";
    repo.write("m.py", src);
    repo.write(
        "g.py",
        "from m import Cart\n\nCOUNT = 0\n\n\ndef ignore_global():\n    global COUNT\n    cart = Cart()\n    cart.subtotal(1)\n    COUNT = COUNT + 1\n",
    );
    repo.commit("before");
    repo.write("m.py", &src.replace("n * 10", "n * 20"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    assert_eq!(value_flow(&r, "m.Cart.subtotal", "m.Cart.total"), "PROVEN");
    // store writes the value to a global name: the value is used (PROVEN), and the
    // write itself is a possible effect that is not tracked further (RD401):
    // the name is computed.
    assert_eq!(value_flow(&r, "m.Cart.subtotal", "m.Cart.store"), "PROVEN");
    assert!(
        r["diagnostics"].as_array().unwrap().iter().any(
            |d| d["code"] == "RD401" && d["message"].as_str().unwrap().contains("m.Cart.store")
        )
    );
    // Fully modeled and the result is ignored: NONE. A write to a global
    // name is followed to its reads too: it does not carry the value.
    assert_eq!(value_flow(&r, "m.Cart.subtotal", "m.ignore"), "NONE");
    assert_eq!(value_flow(&r, "m.Cart.subtotal", "g.ignore_global"), "NONE");
    assert_eq!(r["completeness"]["static_status"], "partial");
}

#[test]
fn implicit_calls_carry_returned_values() {
    let repo = Repo::new();
    let src = "def label(x):\n    return x.upper()\n\n\nclass Item:\n    def __init__(self, name):\n        self.name = name\n\n    def __str__(self):\n        return label(self.name)\n\n\ndef describe(name):\n    item = Item(name)\n    text = f\"item {item}\"\n    return text\n\n\ndef log_only(name):\n    item = Item(name)\n    print(f\"item {item}\")\n    return 0\n";
    repo.write("m.py", src);
    repo.commit("before");
    repo.write("m.py", &src.replace("x.upper()", "x.lower()"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct"],
    );
    let r = report(out.path());
    // label -> Item.__str__ (explicit call) -> describe (implicit __str__ in an f-string).
    assert_eq!(value_flow(&r, "m.label", "m.Item.__str__"), "PROVEN");
    assert_eq!(value_flow(&r, "m.label", "m.describe"), "PROVEN");
    let ids: Vec<String> = value_nodes(&r, "m.label", "after")
        .into_iter()
        .map(|n| n.2)
        .collect();
    assert!(
        ids.contains(&"h:ret:m.describe@body[2]".to_owned()),
        "{ids:#?}"
    );
    // Inside print(...) the value is an argument of an external call: a boundary.
    assert_eq!(value_flow(&r, "m.label", "m.log_only"), "PROVEN");
    let v = r["value_impacts"][0]["after"].as_array().unwrap();
    let print = v
        .iter()
        .find(|n| n["id"] == "h:call:m.log_only@body[1].value")
        .expect("print call reached");
    assert_eq!(print["boundary"], true);
    assert_eq!(print["resolution"], "RESOLVED");
}

// ---------- v0.3: scenarios ----------

fn write_scenario(dir: &Path, name: &str, json: &Value) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, serde_json::to_string_pretty(json).unwrap()).unwrap();
    p
}

fn run_scenarios(repo: &Repo, out: &Path, scenarios: &[PathBuf]) -> (Output, Value) {
    let mut args: Vec<String> = vec![
        "--base".into(),
        "HEAD~1".into(),
        "--comparison".into(),
        "direct".into(),
    ];
    for s in scenarios {
        args.push("--scenario".into());
        args.push(s.to_str().unwrap().into());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let res = analyze(repo, out, &refs);
    assert_eq!(
        res.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let r = report(out);
    (res, r)
}

/// (status, repr) of the last occurrence of a cell.
fn cell(run: &Value, side: &str, id: &str) -> (String, Option<String>) {
    let c = run[side]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("cell {id} in {side}"));
    (
        c["status"].as_str().unwrap().to_owned(),
        c["value"]["repr"].as_str().map(str::to_owned),
    )
}

fn val(s: &str) -> (String, Option<String>) {
    ("VALUE".to_owned(), Some(s.to_owned()))
}

fn status(s: &str) -> (String, Option<String>) {
    (s.to_owned(), None)
}

#[test]
fn a05_checkout_scenarios_match_the_oracle() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let scen: Vec<PathBuf> = ["30", "40", "10", "25"]
        .iter()
        .map(|d| root().join(format!("fixtures/checkout/scenarios/discount-{d}.json")))
        .collect();
    let (res, r) = run_scenarios(&repo, &out.path().join("r"), &scen);
    // (discount amount, total, shipping, final) per version, from check_oracle.py.
    let oracle = [
        (
            "checkout-30",
            ["30.0", "70.0", "10", "82.0"],
            ["20.0", "80.0", "0", "82.0"],
        ),
        (
            "checkout-40",
            ["40.0", "60.0", "10", "72.0"],
            ["20.0", "80.0", "0", "82.0"],
        ),
        (
            "checkout-10",
            ["10.0", "90.0", "0", "92.0"],
            ["10.0", "90.0", "0", "92.0"],
        ),
        (
            "checkout-25",
            ["25.0", "75.0", "10", "87.0"],
            ["20.0", "80.0", "0", "82.0"],
        ),
    ];
    let runs = r["scenario_runs"].as_array().unwrap();
    for (id, before, after) in oracle {
        let run = runs.iter().find(|s| s["scenario_id"] == id).unwrap();
        for (side, p, want) in [("before", "b", before), ("after", "h", after)] {
            assert_eq!(
                cell(
                    run,
                    side,
                    &format!("{p}:ret:shop.pricing.calculate_discount@body[0]")
                ),
                val(want[0]),
                "{id} {side} discount"
            );
            assert_eq!(
                cell(
                    run,
                    side,
                    &format!("{p}:ret:shop.orders.calculate_total@body[1]")
                ),
                val(want[1]),
                "{id} {side} total"
            );
            let shipping_true = cell(
                run,
                side,
                &format!("{p}:expr:shop.orders.create_order@body[1].body[0].value"),
            );
            let shipping_false = cell(
                run,
                side,
                &format!(
                    "{p}:expr:shop.orders.create_order@body[1].elif_else_clauses[0].body[0].value"
                ),
            );
            let shipping = if shipping_true.0 == "VALUE" {
                (&shipping_true, &shipping_false)
            } else {
                (&shipping_false, &shipping_true)
            };
            assert_eq!(shipping.0, &val(want[2]), "{id} {side} shipping");
            assert_eq!(
                shipping.1,
                &status("NOT_EXECUTED"),
                "{id} {side} untaken branch"
            );
            assert_eq!(run[side]["status"], "VALUE");
            assert_eq!(run[side]["result"]["repr"], want[3], "{id} {side} final");
            assert_eq!(run[side]["result"]["type"], "float");
        }
    }
    // 30%: equal final output, different branch.
    let run30 = runs
        .iter()
        .find(|s| s["scenario_id"] == "checkout-30")
        .unwrap();
    assert_eq!(run30["result"]["comparison"], "SAME");
    let cond = run30["comparisons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "CONDITION")
        .unwrap();
    assert_eq!(cond["comparison"], "DIFFERENT");
    assert_eq!(cond["before"]["value"]["repr"], "False");
    assert_eq!(cond["after"]["value"]["repr"], "True");
    assert_eq!(
        run30["comparisons"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["status_changed"] == true)
            .count(),
        2
    );
    assert!(run30["assumptions"].as_array().unwrap().iter().any(|a| {
        a.as_str()
            .unwrap()
            .contains("shop.external.get_fee returns 2")
    }));
    assert_eq!(
        run30["before"]["stub_calls"][0]["callee"],
        "shop.external.get_fee"
    );
    assert!(
        String::from_utf8_lossy(&res.stdout)
            .contains("Scenario checkout-30: before 82.0 -> after 82.0 (result Same)")
    );
}

fn scenario_repo(before: &str, after: &str) -> Repo {
    let repo = Repo::new();
    repo.write("m.py", before);
    repo.commit("before");
    repo.write("m.py", after);
    repo.commit("after");
    repo
}

#[test]
fn a06_new_parameters_use_defaults_or_stay_unknown() {
    let repo = scenario_repo(
        "def f(x):\n    return x * 2\n\n\ndef g(x):\n    return x + 1\n",
        "def f(x, factor):\n    return x * factor\n\n\ndef g(x, step=5):\n    return x + step\n",
    );
    let out = tempfile::tempdir().unwrap();
    let sf = write_scenario(
        out.path(),
        "f.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "f", "entry": "m.f", "inputs": {"x": 3}}),
    );
    let sg = write_scenario(
        out.path(),
        "g.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "g", "entry": "m.g", "inputs": {"x": 3}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[sf, sg]);
    let f = &r["scenario_runs"][0];
    assert_eq!(f["before"]["result"]["repr"], "6");
    assert_eq!(
        f["after"]["status"], "UNKNOWN",
        "a new required parameter without input is never invented"
    );
    assert!(
        f["after"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d
                .as_str()
                .unwrap()
                .contains("no input for required parameter 'factor'"))
    );
    assert_eq!(
        cell(f, "after", "h:param:m.f@args.factor"),
        status("UNKNOWN")
    );
    assert_eq!(f["result"]["comparison"], "NOT_COMPARABLE");
    let g = &r["scenario_runs"][1];
    assert_eq!(g["after"]["result"]["repr"], "8");
    assert_eq!(g["after"]["bindings"][1]["provenance"], "DEFAULT");
    assert!(g["assumptions"].as_array().unwrap().iter().any(|a| {
        a.as_str()
            .unwrap()
            .contains("parameter 'step' uses its literal default 5")
    }));
}

#[test]
fn a06_missing_stub_keeps_independent_values() {
    let src = "import requests\n\n\ndef f(x):\n    a = x * 2\n    b = requests.get(x)\n    return a + b\n";
    let repo = scenario_repo(src, &src.replace("x * 2", "x * 3"));
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "s.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.f", "inputs": {"x": 2}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), std::slice::from_ref(&s));
    let run = &r["scenario_runs"][0];
    assert_eq!(
        cell(run, "after", "h:expr:m.f@body[0].value"),
        val("6"),
        "independent value stays valid"
    );
    // The call's result is a value from outside the analyzed code: it has
    // an identity, and adding to it gives another one, named by how it was
    // made. The versions add different numbers: whatever the call gives,
    // the results differ.
    assert_eq!(
        cell(run, "after", "h:expr:m.f@body[1].value"),
        val("<external requests.get(2)#1>")
    );
    assert_eq!(
        run["after"]["result"]["repr"],
        "<external (6 + <external requests.get(2)#1>)>"
    );
    assert_eq!(run["result"]["comparison"], "DIFFERENT");
    // With a stub, the result is computed and the stub is an assumption.
    let s2 = write_scenario(
        out.path(),
        "s2.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "s2", "entry": "m.f", "inputs": {"x": 2}, "stubs": {"requests.get": 10}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r2"), &[s2]);
    let run = &r["scenario_runs"][0];
    assert_eq!(run["before"]["result"]["repr"], "14");
    assert_eq!(run["after"]["result"]["repr"], "16");
    assert_eq!(cell(run, "after", "h:call:m.f@body[1].value"), val("10"));
}

#[test]
fn stub_of_an_awaited_call_is_the_awaited_result() {
    let src =
        "import aiofoo\n\n\nasync def f(x):\n    v = await aiofoo.fetch(x)\n    return v + x\n";
    let repo = scenario_repo(src, &src.replace("v + x", "v + 2 * x"));
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "s.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.f", "inputs": {"x": 2}, "stubs": {"aiofoo.fetch": 10}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    let run = &r["scenario_runs"][0];
    assert_eq!(run["before"]["result"]["repr"], "12", "{run}");
    assert_eq!(run["after"]["result"]["repr"], "14");
}

#[test]
fn a06_unknown_predicate_blocks_only_dependent_code() {
    let src = "import os\n\n\ndef f(x):\n    base = x + 1\n    flag = os.getenv(x)\n    if flag:\n        y = 1\n    else:\n        y = 2\n    return base + y\n";
    let repo = scenario_repo(src, &src.replace("x + 1", "x + 2"));
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "s.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.f", "inputs": {"x": 1}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    let run = &r["scenario_runs"][0];
    assert_eq!(cell(run, "after", "h:expr:m.f@body[0].value"), val("3"));
    assert_eq!(
        cell(run, "after", "h:cond:m.f@body[2].test"),
        status("UNKNOWN")
    );
    // Neither branch is claimed as not executed: both are unknown.
    assert_eq!(
        cell(run, "after", "h:expr:m.f@body[2].body[0].value"),
        status("UNKNOWN")
    );
    assert_eq!(
        cell(
            run,
            "after",
            "h:expr:m.f@body[2].elif_else_clauses[0].body[0].value"
        ),
        status("UNKNOWN")
    );
    assert_eq!(cell(run, "after", "h:ret:m.f@body[3]"), status("UNKNOWN"));
    let base = run["comparisons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["after_id"] == "h:expr:m.f@body[0].value")
        .unwrap();
    assert_eq!(base["comparison"], "DIFFERENT");
    let ret = run["comparisons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["after_id"] == "h:ret:m.f@body[3]")
        .unwrap();
    assert_eq!(ret["comparison"], "NOT_COMPARABLE");
}

#[test]
fn a06_short_circuit_and_exceptions() {
    let src = "def side(x):\n    return x\n\n\ndef f(a):\n    return a and side(a)\n\n\ndef g(a):\n    r = 10 / a\n    return r\n";
    let repo = scenario_repo(src, &src.replace("10 / a", "20 / a"));
    let out = tempfile::tempdir().unwrap();
    let s1 = write_scenario(
        out.path(),
        "s1.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "sc", "entry": "m.f", "inputs": {"a": 0}, "stubs": {"m.side": 5}}),
    );
    let s2 = write_scenario(
        out.path(),
        "s2.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "zero", "entry": "m.g", "inputs": {"a": 0}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[s1, s2]);
    let sc = &r["scenario_runs"][0];
    assert_eq!(sc["after"]["result"]["repr"], "0");
    assert_eq!(
        cell(sc, "after", "h:call:m.f@body[0].value.values[1]"),
        status("NOT_EXECUTED")
    );
    assert!(
        sc["after"]["stub_calls"].as_array().unwrap().is_empty(),
        "stub must not be called after a false operand"
    );
    let zero = &r["scenario_runs"][1];
    assert_eq!(zero["after"]["status"], "ERROR");
    assert!(
        zero["after"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("ZeroDivisionError")
    );
    assert_eq!(
        cell(zero, "after", "h:expr:m.g@body[0].value"),
        status("ERROR")
    );
    assert_eq!(
        cell(zero, "after", "h:ret:m.g@body[1]"),
        status("NOT_EXECUTED")
    );
    assert_eq!(zero["result"]["comparison"], "SAME", "both versions raise");
}

#[test]
fn a06_entry_missing_in_one_version_and_invalid_scenarios() {
    let repo = scenario_repo("def old(x):\n    return x\n", "def new(x):\n    return x\n");
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "s.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.old", "inputs": {"x": 1}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    assert_eq!(r["scenario_runs"][0]["before"]["result"]["repr"], "1");
    assert_eq!(r["scenario_runs"][0]["after"]["status"], "ABSENT");
    for (name, bad) in [
        (
            "fill.json",
            serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.old", "inputs": {"x": "FILL_ME"}}),
        ),
        (
            "field.json",
            serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.old", "surprise": 1}),
        ),
        (
            "version.json",
            serde_json::json!({"scenario_version": "9", "id": "s", "entry": "m.old"}),
        ),
        (
            "list.json",
            serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.old", "inputs": {"x": {"enum": 5}}}),
        ),
        (
            "enum.json",
            serde_json::json!({"scenario_version": "0.1", "id": "s", "entry": "m.old", "inputs": {"x": {"enum": "RED"}}}),
        ),
    ] {
        let p = write_scenario(out.path(), name, &bad);
        let res = analyze(
            &repo,
            &out.path().join(format!("o-{name}")),
            &[
                "--base",
                "HEAD~1",
                "--comparison",
                "direct",
                "--scenario",
                p.to_str().unwrap(),
            ],
        );
        assert_eq!(
            res.status.code(),
            Some(2),
            "{name}: {}",
            String::from_utf8_lossy(&res.stderr)
        );
    }
}

#[test]
fn scenario_template_lists_inputs_and_stubs() {
    let repo = checkout_repo();
    let out = Command::new(BIN)
        .args(["scenario-template", "--repo"])
        .arg(repo.path())
        .args([
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--entry",
            "shop.api.checkout",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let t: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        t["inputs"],
        serde_json::json!({"discount": "FILL_ME", "price": "FILL_ME"})
    );
    assert_eq!(
        t["stubs"],
        serde_json::json!({"shop.external.get_fee": "FILL_ME"})
    );
}

/// The production evaluator against CPython on trusted synthetic code.
#[test]
fn evaluator_matches_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = "def chained(x):\n    return 1 < x < 3\n\n\ndef div(a, b):\n    return a / b\n\n\ndef floor_mod(a, b):\n    return (a // b) * 10 + a % b\n\n\ndef bools(a):\n    return True + a\n\n\ndef floats(a):\n    return a + 0.2\n\n\ndef tie(a):\n    return min(a, 1.0)\n\n\ndef cond_expr(a):\n    return a if a > 0 else -a\n\n\ndef or_value(a, b):\n    return a or b\n\n\ndef elifs(x):\n    if x < 0:\n        k = -1\n    elif x == 0:\n        k = 0\n    else:\n        k = 1\n    return k * 2.5\n\n\ndef aug(x):\n    t = 0\n    t += x\n    t *= 3\n    return t\n\n\ndef helper(a, b=4):\n    return a - b\n\n\ndef calls(x):\n    return helper(x) + helper(b=1, a=x)\n";
    let cases: &[(&str, Value)] = &[
        ("chained", serde_json::json!([2])),
        ("chained", serde_json::json!([5])),
        ("div", serde_json::json!([7, 2])),
        ("floor_mod", serde_json::json!([-7, 2])),
        ("bools", serde_json::json!([1])),
        ("floats", serde_json::json!([0.1])),
        ("tie", serde_json::json!([1])),
        ("cond_expr", serde_json::json!([-3])),
        ("or_value", serde_json::json!([0, 2.5])),
        ("elifs", serde_json::json!([0])),
        ("elifs", serde_json::json!([-4])),
        ("aug", serde_json::json!([4])),
        ("calls", serde_json::json!([10])),
        ("div", serde_json::json!([1, 0])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "div" | "floor_mod" | "or_value" => vec!["a", "b"],
            "chained" | "elifs" | "aug" | "calls" => vec!["x"],
            _ => vec!["a"],
        }
    };
    differential(module, cases, &params);
}

/// Run `cases` (entry, positional args) through scenarios and through
/// CPython, and require the same type and repr, or the same exception.
fn differential(module: &str, cases: &[(&str, Value)], params: &dyn Fn(&str) -> Vec<&'static str>) {
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for (i, (entry, args)) in cases.iter().enumerate() {
        let inputs: serde_json::Map<String, Value> = params(entry)
            .iter()
            .zip(args.as_array().unwrap())
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        files.push(write_scenario(out.path(), &format!("c{i}.json"), &serde_json::json!({"scenario_version": "0.1", "id": format!("c{i}"), "entry": format!("m.{entry}"), "inputs": inputs})));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    std::fs::write(out.path().join("m.py"), module).unwrap();
    for (i, (entry, args)) in cases.iter().enumerate() {
        let script = format!(
            "import enum, json, m\nimport dataclasses, re\ndef mk(cls, fields):\n    if dataclasses.is_dataclass(cls):\n        o = object.__new__(cls)\n        for f in dataclasses.fields(cls):\n            object.__setattr__(o, f.name, fields[f.name] if f.name in fields else f.default)\n        return o\n    if issubclass(cls, tuple):\n        return cls(**fields)\n    o = object.__new__(cls)\n    for k, v in fields.items():\n        setattr(o, k, v)\n    return o\ndef conv(a):\n    if isinstance(a, dict):\n        if 'object' in a:\n            return mk(getattr(m, a['object'].split('.')[1]), {{k: conv(v) for k, v in a.get('fields', {{}}).items()}})\n        if list(a) == ['int']:\n            return int(a['int'])\n        if list(a) == ['decimal']:\n            import decimal\n            return decimal.Decimal(a['decimal'])\n        if list(a) == ['date']:\n            import datetime\n            return datetime.date.fromisoformat(a['date'])\n        if list(a) == ['datetime']:\n            import datetime\n            return datetime.datetime.fromisoformat(a['datetime'])\n        if list(a) == ['timedelta']:\n            import datetime\n            return datetime.timedelta(**a['timedelta'])\n        if list(a) == ['enum']:\n            _, c, n = a['enum'].split('.')\n            return getattr(getattr(m, c), n)\n        if list(a) == ['tuple']:\n            return tuple(conv(x) for x in a['tuple'])\n        if list(a) == ['dict']:\n            return {{conv(k): conv(v) for k, v in a['dict']}}\n        return {{k: conv(v) for k, v in a.items()}}\n    if isinstance(a, list):\n        return [conv(x) for x in a]\n    return a\ntry:\n    r = m.{entry}(*[conv(a) for a in json.loads({:?})])\n    t = 'enum' if isinstance(r, enum.Enum) else 'object' if type(r).__module__ == 'm' else 'decimal' if type(r).__name__ == 'Decimal' else type(r).__name__\n    print(json.dumps(['VALUE', t, re.sub(r' at 0x[0-9a-f]+', '', repr(r))]))\nexcept Exception as e:\n    print(json.dumps(['ERROR', type(e).__name__, '']))\n",
            args.to_string()
        );
        let py = Command::new("python3")
            .arg("-I")
            .arg("-c")
            .arg(format!(
                "import sys; sys.path.insert(0, {:?})\n{script}",
                out.path().to_str().unwrap()
            ))
            .output()
            .unwrap();
        let want: Vec<String> = serde_json::from_slice(&py.stdout).unwrap();
        let run = &r["scenario_runs"][i]["after"];
        match want[0].as_str() {
            "VALUE" => {
                assert_eq!(run["status"], "VALUE", "{entry}{args}: {run}");
                assert_eq!(
                    run["result"]["type"],
                    want[1].as_str(),
                    "{entry}{args} type"
                );
                assert_eq!(
                    run["result"]["repr"],
                    want[2].as_str(),
                    "{entry}{args} repr"
                );
            }
            _ => {
                assert_eq!(run["status"], "ERROR", "{entry}{args}");
                let reason = run["reason"].as_str().unwrap();
                assert!(
                    reason.starts_with(&want[1])
                        || ["m.", "json.decoder."]
                            .iter()
                            .any(|module| reason.starts_with(&format!("{module}{}", want[1]))),
                    "{entry}{args}: {}",
                    run["reason"]
                );
            }
        }
    }
}

/// str values and Enum members against CPython.
#[test]
fn str_and_enum_semantics_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"from enum import Enum, IntEnum, StrEnum, auto


class Color(Enum):
    RED = 1
    GREEN = 2
    CRIMSON = 1


class Level(IntEnum):
    LOW = auto()
    HIGH = auto()


class Mode(StrEnum):
    FAST = auto()
    SAFE = "safe"


def greet(name):
    return "Hello, " + name


def shout(s):
    return s.upper() + "!" * 3


def norm(s):
    return s.strip().lower()


def is_admin(role):
    return role in ("admin", "root")


def has_at(s):
    return "@" in s


def size(s):
    if len(s) > 3:
        return "long"
    return "short"


def cmp_str(a, b):
    return a < b


def concat_bad(s):
    return s + 1


def color_name(c):
    return c.name


def color_value(c):
    return c.value


def is_red(c):
    return c is Color.RED


def red_eq(c):
    return c == Color.RED


def eq_value(c):
    return c == 1


def warm(c):
    return c in (Color.RED, Color.GREEN)


def lookup(v):
    return Color(v)


def level_math(lv):
    return lv + 10


def level_cmp(lv):
    return lv > Level.LOW


def mode_eq(m):
    return m == "fast"


def mode_str(m):
    return str(m) + "/" + m.value


def alias():
    return Color.CRIMSON


def is_none(x):
    return x is None


def ordering(c):
    return c < Color.GREEN


def pick(c):
    if c == Color.GREEN:
        return "go"
    elif c is Color.RED:
        return "stop"
    return "?"
"#;
    let red = serde_json::json!({"enum": "m.Color.RED"});
    let green = serde_json::json!({"enum": "m.Color.GREEN"});
    let high = serde_json::json!({"enum": "m.Level.HIGH"});
    let fast = serde_json::json!({"enum": "m.Mode.FAST"});
    let cases: Vec<(&str, Value)> = vec![
        ("greet", serde_json::json!(["Ann"])),
        ("shout", serde_json::json!(["hi"])),
        ("norm", serde_json::json!(["  MiXed\t"])),
        ("is_admin", serde_json::json!(["root"])),
        ("is_admin", serde_json::json!(["user"])),
        ("has_at", serde_json::json!(["a@b"])),
        ("size", serde_json::json!(["abcd"])),
        ("size", serde_json::json!(["ab"])),
        ("cmp_str", serde_json::json!(["apple", "Banana"])),
        ("cmp_str", serde_json::json!(["a", 1])),
        ("concat_bad", serde_json::json!(["x"])),
        ("greet", serde_json::json!(["it's \"quoted\""])),
        ("color_name", serde_json::json!([green])),
        ("color_value", serde_json::json!([red])),
        ("is_red", serde_json::json!([red])),
        ("is_red", serde_json::json!([green])),
        ("red_eq", serde_json::json!([red])),
        ("eq_value", serde_json::json!([red])),
        ("warm", serde_json::json!([green])),
        ("lookup", serde_json::json!([2])),
        ("lookup", serde_json::json!([5])),
        ("level_math", serde_json::json!([high])),
        ("level_cmp", serde_json::json!([high])),
        ("mode_eq", serde_json::json!([fast])),
        ("mode_str", serde_json::json!([fast])),
        ("alias", serde_json::json!([])),
        ("is_none", serde_json::json!([null])),
        ("is_none", serde_json::json!([0])),
        ("ordering", serde_json::json!([red])),
        ("pick", serde_json::json!([green])),
        ("pick", serde_json::json!([red])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "greet" => vec!["name"],
            "cmp_str" => vec!["a", "b"],
            "is_admin" => vec!["role"],
            "level_math" | "level_cmp" => vec!["lv"],
            "mode_eq" | "mode_str" => vec!["m"],
            "lookup" => vec!["v"],
            "is_none" => vec!["x"],
            "alias" => vec![],
            "color_name" | "color_value" | "is_red" | "red_eq" | "eq_value" | "warm"
            | "ordering" | "pick" => vec!["c"],
            _ => vec!["s"],
        }
    };
    differential(module, &cases, &params);
}

/// Module constants against CPython, and names that are not constants.
#[test]
fn module_constants_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"LIMIT = 10
RATE: float = 0.1 * 2
NAME = "gold"
NEG = -LIMIT + 3
COUNTER = 0
TWICE = 1
TWICE = 2


def over(x):
    return x >= LIMIT


def fee(x):
    return x * RATE + NEG


def tier(name):
    if name == NAME:
        return LIMIT * 2
    return LIMIT


def bump():
    global COUNTER
    COUNTER += 1


def counter():
    return COUNTER


def twice():
    return TWICE


def shadow(x):
    if x:
        LIMIT = 5
    return LIMIT
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("over", serde_json::json!([10])),
        ("over", serde_json::json!([9])),
        ("fee", serde_json::json!([3])),
        ("tier", serde_json::json!(["gold"])),
        ("tier", serde_json::json!(["silver"])),
        ("shadow", serde_json::json!([1])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "tier" => vec!["name"],
            _ => vec!["x"],
        }
    };
    differential(module, &cases, &params);
    // Reassigned names are not constants; a local assigned later in the
    // function is not the module constant (reading it first raises). A `global` name starts at its
    // module-level value (each run is a fresh import).
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let files: Vec<PathBuf> = [("counter", serde_json::json!({})), ("twice", serde_json::json!({})), ("shadow", serde_json::json!({"x": 0}))]
        .iter()
        .map(|(e, inputs)| write_scenario(out.path(), &format!("{e}.json"), &serde_json::json!({"scenario_version": "0.1", "id": e, "entry": format!("m.{e}"), "inputs": inputs})))
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    for run in r["scenario_runs"].as_array().unwrap() {
        if run["scenario_id"] == "counter" {
            assert_eq!(run["after"]["result"]["repr"], "0", "{run}");
        } else if run["scenario_id"] == "shadow" {
            // As in Python: the local is read before it is assigned.
            assert_eq!(run["after"]["status"], "ERROR", "{run}");
            assert!(
                run["after"]["reason"]
                    .as_str()
                    .unwrap()
                    .starts_with("UnboundLocalError"),
                "{run}"
            );
        } else {
            // Bound twice at import time: a value from outside the run.
            assert_eq!(
                run["after"]["result"]["repr"], "<external m.TWICE>",
                "{run}"
            );
        }
    }
}

/// Conversions, rounding and f-strings against CPython.
#[test]
fn conversions_and_fstrings_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"from enum import Enum


class Color(Enum):
    RED = 1


def to_int(s):
    return int(s)


def to_float(s):
    return float(s)


def rnd(x):
    return round(x)


def rnd2(x):
    return round(x, 2)


def truth(x):
    return bool(x)


def money(x):
    return f"Total: {x:.2f} EUR"


def label(name, n):
    return f"{name!r} has {n:d} items, {n}"


def enum_fs(c):
    return f"{c} / {c!r} / {c.name}"


def bad_spec(s):
    return f"{s:d}"
"#;
    let red = serde_json::json!({"enum": "m.Color.RED"});
    let cases: Vec<(&str, Value)> = vec![
        ("to_int", serde_json::json!([" -1_000 "])),
        ("to_int", serde_json::json!(["1.5"])),
        ("to_int", serde_json::json!([-2.9])),
        ("to_int", serde_json::json!([true])),
        ("to_float", serde_json::json!(["1e3"])),
        ("to_float", serde_json::json!([" -.5 "])),
        ("to_float", serde_json::json!(["-Infinity"])),
        ("to_float", serde_json::json!(["abc"])),
        ("to_float", serde_json::json!([3])),
        ("rnd", serde_json::json!([2.5])),
        ("rnd", serde_json::json!([3.5])),
        ("rnd", serde_json::json!([-0.5])),
        ("rnd2", serde_json::json!([2.675])),
        ("rnd2", serde_json::json!([0.125])),
        ("rnd2", serde_json::json!([-0.001])),
        ("rnd2", serde_json::json!([7])),
        ("truth", serde_json::json!([""])),
        ("truth", serde_json::json!([0.0])),
        ("money", serde_json::json!([19.999])),
        ("money", serde_json::json!([5])),
        ("label", serde_json::json!(["it's", 3])),
        ("label", serde_json::json!(["x", 2.0])),
        ("enum_fs", serde_json::json!([red])),
        ("bad_spec", serde_json::json!(["a"])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "label" => vec!["name", "n"],
            "enum_fs" => vec!["c"],
            "to_int" | "to_float" | "bad_spec" => vec!["s"],
            _ => vec!["x"],
        }
    };
    differential(module, &cases, &params);
}

/// Lists, tuples, dicts, loops and comprehensions against CPython.
#[test]
fn containers_and_loops_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"RATES = {"gold": 0.2, "silver": 0.1}
TIERS = (100, 500, 1000)


def total(items):
    s = 0
    for price, qty in items:
        if qty <= 0:
            continue
        s += price * qty
    return s


def discount(tier, amount):
    return amount * (1 - RATES.get(tier, 0.0))


def tier_of(amount):
    for i, limit in enumerate(TIERS):
        if amount < limit:
            return i
    return len(TIERS)


def evens(xs):
    return [x * 2 for x in xs if x % 2 == 0]


def index_by(rows):
    return {r["id"]: r["name"] for r in rows}


def counts(words):
    c = {}
    for w in words:
        if w in c:
            c[w] += 1
        else:
            c[w] = 1
    return c


def pairs(a, b):
    return list(zip(a, b))


def compensated(xs):
    return sum(xs)


def stats(xs):
    return min(xs), max(xs), sorted(xs), any(x > 3 for x in xs), all(x > 0 for x in xs)


def first_big(xs):
    i = 0
    while i < len(xs):
        if xs[i] > 10:
            break
        i += 1
    else:
        return -1
    return i


def slices(s):
    return s[1:3], s[::-1], s[-2:]


def mutate(xs):
    ys = xs
    ys.append(99)
    xs[0] = -1
    return xs, len(ys)


def missing(d):
    return d["nope"]


def out_of_range(xs):
    return xs[10]


def unpack(t):
    a, b = t
    return b, a


def joined(words):
    return ", ".join(w.upper() for w in words)


def nested(d):
    return d == {"a": [1, 2.0], "b": (3,)}


def keys_list(d):
    return list(d.keys()), [v for v in d.values()], sorted(d.items())


def ranges(n):
    return list(range(n)), list(range(10, 0, -3)), 5 in range(0, 10, 5)


def lexi(a, b):
    return a < b


def splits(s):
    return s.split(), s.split(","), s.replace("a", "b")


def bad_key(d):
    d[[1]] = 2
    return d


def member(xs):
    return "a" in xs


def lookup(xs):
    return xs.get("a")


def zipped(a, b):
    return list(zip(a, b, strict=True))


def numbered(xs):
    return list(enumerate(xs, start=1))


def first_even(xs):
    return next((x for x in xs if x % 2 == 0), None)


def first_double(xs):
    return next(x * 2 for x in xs)


def _take_all(it):
    return [v for v in it]


def consumed(xs):
    return _take_all(x + 1 for x in xs)
"#;
    let cases: Vec<(&str, Value)> = vec![
        (
            "total",
            serde_json::json!([[[9.99, 2], [5.0, 0], [1.5, 3]]]),
        ),
        ("discount", serde_json::json!(["gold", 100])),
        ("discount", serde_json::json!(["bronze", 100])),
        ("tier_of", serde_json::json!([450])),
        ("tier_of", serde_json::json!([5000])),
        ("evens", serde_json::json!([[1, 2, 3, 4]])),
        (
            "index_by",
            serde_json::json!([[{"id": 2, "name": "b"}, {"id": 1, "name": "a"}]]),
        ),
        ("counts", serde_json::json!([["a", "b", "a"]])),
        ("pairs", serde_json::json!([[1, 2, 3], ["x", "y"]])),
        (
            "compensated",
            serde_json::json!([[0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1]]),
        ),
        (
            "compensated",
            serde_json::json!([[1, 0.1, 0.2, 1e100, -1e100]]),
        ),
        ("compensated", serde_json::json!([[0.1, 1e16, 1, -1e16]])),
        ("stats", serde_json::json!([[3, 1, 4, 1, 5]])),
        ("first_big", serde_json::json!([[1, 20, 3]])),
        ("first_big", serde_json::json!([[1, 2]])),
        ("slices", serde_json::json!(["hello"])),
        ("slices", serde_json::json!([{"tuple": [1, 2, 3, 4]}])),
        ("mutate", serde_json::json!([[1, 2]])),
        ("missing", serde_json::json!([{"a": 1}])),
        ("out_of_range", serde_json::json!([[1]])),
        ("unpack", serde_json::json!([{"tuple": [1, "x"]}])),
        ("unpack", serde_json::json!([[1, 2, 3]])),
        ("joined", serde_json::json!([["a", "bc"]])),
        (
            "nested",
            serde_json::json!([{"b": {"tuple": [3]}, "a": [1, 2]}]),
        ),
        ("keys_list", serde_json::json!([{"z": 1, "a": 2}])),
        ("ranges", serde_json::json!([4])),
        ("lexi", serde_json::json!([[1, 2, 3], [1, 2]])),
        (
            "lexi",
            serde_json::json!([{"tuple": [1, "a"]}, {"tuple": [1, 2]}]),
        ),
        ("splits", serde_json::json!([" a,b  c "])),
        ("bad_key", serde_json::json!([{}])),
        ("member", serde_json::json!([0])),
        ("member", serde_json::json!([1.5])),
        ("member", serde_json::json!([null])),
        ("member", serde_json::json!([true])),
        ("lookup", serde_json::json!(["abc"])),
        ("lookup", serde_json::json!([[1, 2]])),
        ("lookup", serde_json::json!([{"tuple": [1]}])),
        ("lookup", serde_json::json!([{"a": 3}])),
        ("zipped", serde_json::json!([[1, 2], [3]])),
        ("zipped", serde_json::json!([[1], [3, 4]])),
        ("zipped", serde_json::json!([[1, 2], [3, 4]])),
        ("numbered", serde_json::json!([["a", "b"]])),
        ("first_even", serde_json::json!([[1, 2, "a"]])),
        ("first_even", serde_json::json!([[1, 3]])),
        ("first_double", serde_json::json!([[4, 5]])),
        ("first_double", serde_json::json!([[]])),
        ("consumed", serde_json::json!([[1, 2]])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "discount" => vec!["tier", "amount"],
            "tier_of" => vec!["amount"],
            "index_by" => vec!["rows"],
            "counts" | "joined" => vec!["words"],
            "pairs" | "lexi" | "zipped" => vec!["a", "b"],
            "unpack" => vec!["t"],
            "slices" | "splits" => vec!["s"],
            "missing" | "nested" | "keys_list" | "bad_key" => vec!["d"],
            "ranges" => vec!["n"],
            _ => vec!["xs"],
        }
    };
    let params2 = move |entry: &str| -> Vec<&'static str> {
        if entry == "total" {
            vec!["items"]
        } else {
            params(entry)
        }
    };
    differential(module, &cases, &params2);
}

/// Dataclasses, NamedTuples, plain classes, methods and properties against CPython.
#[test]
fn objects_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"from dataclasses import dataclass
from typing import NamedTuple


@dataclass
class Item:
    price: float
    qty: int = 1

    def total(self) -> float:
        return self.price * self.qty


@dataclass(frozen=True, order=True)
class Money:
    amount: int
    currency: str = "EUR"


class Point(NamedTuple):
    x: int
    y: int = 0


class Cart:
    FEE = 2.5

    def __init__(self, items, vip=False):
        self.items = items
        self.vip = vip

    @property
    def subtotal(self):
        return sum(i.total() for i in self.items)

    def total(self):
        t = self.subtotal + self.FEE
        if self.vip:
            t = t * 0.9
        return round(t, 2)

    def add(self, item):
        self.items.append(item)
        return len(self.items)


@dataclass
class Order:
    items: list
    discount: float = 0.0

    def __post_init__(self):
        if self.discount < 0:
            raise ValueError("negative discount")


class Special(Item):
    pass


def item_total(it):
    return it.total()


def make_item(p, q):
    return Item(p, q)


def make_item_kw(p):
    return Item(qty=3, price=p)


def missing_arg():
    return Item()


def money_cmp(a, b):
    return a < b, a == b, a


def frozen_set(m):
    m.amount = 5
    return m


def point_ops(p):
    x, y = p
    return p == (x, y), p[1], len(p), p


def cart_total(items, vip):
    return Cart(items, vip).total()


def cart_add(items):
    c = Cart(items)
    n = c.add(Item(1.0))
    return n, len(items)


def order_bad():
    return Order([], -1.0)


def order_ok(d):
    return Order([1], d)


def identity(a):
    b = a
    return b is a, Item(1.0) == Item(1.0), Item(1.0) is Item(1.0)


def isinst(x):
    return isinstance(x, Item), isinstance(x, (int, str)), isinstance(x, tuple)


def unhashable(i):
    return {i: 1}


def class_attr():
    return Cart.FEE


def no_attr(it):
    return it.color


def bump(it):
    it.qty += 1
    return it


def special(p):
    s = Special(p, 2)
    return s.total(), isinstance(s, Item), s
"#;
    let item =
        |p: f64, q: i64| serde_json::json!({"object": "m.Item", "fields": {"price": p, "qty": q}});
    let cases: Vec<(&str, Value)> = vec![
        ("item_total", serde_json::json!([item(9.5, 2)])),
        ("make_item", serde_json::json!([1.5, 4])),
        ("make_item_kw", serde_json::json!([2.0])),
        ("missing_arg", serde_json::json!([])),
        (
            "money_cmp",
            serde_json::json!([{"object": "m.Money", "fields": {"amount": 3}}, {"object": "m.Money", "fields": {"amount": 3, "currency": "USD"}}]),
        ),
        (
            "frozen_set",
            serde_json::json!([{"object": "m.Money", "fields": {"amount": 3}}]),
        ),
        (
            "point_ops",
            serde_json::json!([{"object": "m.Point", "fields": {"x": 4}}]),
        ),
        (
            "cart_total",
            serde_json::json!([[item(10.0, 2), item(0.5, 3)], true]),
        ),
        ("cart_total", serde_json::json!([[], false])),
        ("cart_add", serde_json::json!([[item(1.0, 1)]])),
        ("order_bad", serde_json::json!([])),
        ("order_ok", serde_json::json!([0.5])),
        ("identity", serde_json::json!([item(1.0, 1)])),
        ("isinst", serde_json::json!([item(1.0, 1)])),
        (
            "isinst",
            serde_json::json!([{"object": "m.Point", "fields": {"x": 1, "y": 2}}]),
        ),
        ("isinst", serde_json::json!(["s"])),
        ("unhashable", serde_json::json!([item(1.0, 1)])),
        ("class_attr", serde_json::json!([])),
        ("no_attr", serde_json::json!([item(1.0, 1)])),
        ("bump", serde_json::json!([item(1.0, 1)])),
        ("special", serde_json::json!([3.0])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "make_item" => vec!["p", "q"],
            "money_cmp" => vec!["a", "b"],
            "cart_total" => vec!["items", "vip"],
            "missing_arg" | "order_bad" | "class_attr" => vec![],
            "item_total" | "no_attr" | "bump" => vec!["it"],
            "unhashable" => vec!["i"],
            "identity" => vec!["a"],
            "isinst" => vec!["x"],
            "frozen_set" => vec!["m"],
            "order_ok" => vec!["d"],
            "cart_add" => vec!["items"],
            _ => vec!["p"],
        }
    };
    differential(module, &cases, &params);
}

/// decimal.Decimal and datetime values against CPython.
#[test]
fn decimal_and_dates_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"from datetime import date, datetime, timedelta
from decimal import ROUND_HALF_UP, Decimal

VAT = Decimal("0.20")
GRACE = timedelta(days=14)
CUTOFF = date(2024, 3, 1)


def gross(net):
    return (net * (1 + VAT)).quantize(Decimal("0.01"), rounding=ROUND_HALF_UP)


def split(total, n):
    return total / n, total // n, total % n


def thirds():
    return Decimal(1) / Decimal(3)


def exact(x):
    return Decimal(x)


def mixed(a, b):
    return a + b


def compare(a):
    return a == 1, a > 0.5, a == Decimal("1.00"), str(a), float(a), int(a), round(a), round(a, 1)


def fmt(a):
    return f"{a:.2f} / {a}"


def bad(s):
    return Decimal(s)


def zero_div(a):
    return a / Decimal(0)


def money_sum(xs):
    return sum(xs, Decimal("0"))


def due(start):
    return start + GRACE


def late(paid):
    return paid > CUTOFF, (paid - CUTOFF).days


def stamp(t):
    return t + timedelta(hours=1, minutes=30), t.isoformat(), t.date(), t.strftime("%Y/%m/%d %H:%M")


def spans(a, b):
    d = b - a
    return d, d.total_seconds(), d / timedelta(hours=1), d // 2, -d, abs(-d), str(d)


def bad_date(m):
    return date(2023, m, 29)


def parts(d):
    return d.year, d.month, d.day, d.weekday(), d.isoweekday(), d.replace(day=1), str(d)


def month_end(d):
    first = d.replace(day=1)
    nxt = (first + timedelta(days=32)).replace(day=1)
    return nxt - timedelta(days=1)
"#;
    let dec = |s: &str| serde_json::json!({"decimal": s});
    let cases: Vec<(&str, Value)> = vec![
        ("gross", serde_json::json!([dec("10.125")])),
        ("gross", serde_json::json!([dec("99.99")])),
        ("split", serde_json::json!([dec("-7.5"), 2])),
        ("thirds", serde_json::json!([])),
        ("exact", serde_json::json!([0.1])),
        ("exact", serde_json::json!(["1.10"])),
        ("mixed", serde_json::json!([dec("1.10"), 2])),
        ("mixed", serde_json::json!([dec("1.10"), 0.5])),
        ("compare", serde_json::json!([dec("1.0")])),
        ("compare", serde_json::json!([dec("2.45")])),
        ("fmt", serde_json::json!([dec("2.675")])),
        ("fmt", serde_json::json!([dec("1E+3")])),
        ("bad", serde_json::json!(["1.2.3"])),
        ("zero_div", serde_json::json!([dec("1")])),
        (
            "money_sum",
            serde_json::json!([[dec("0.10"), dec("0.20"), dec("0.30")]]),
        ),
        ("due", serde_json::json!([{"date": "2024-02-20"}])),
        ("late", serde_json::json!([{"date": "2024-03-15"}])),
        (
            "stamp",
            serde_json::json!([{"datetime": "2024-12-31T23:00:00"}]),
        ),
        (
            "spans",
            serde_json::json!([{"datetime": "2024-01-01T08:00:00"}, {"datetime": "2024-01-02T09:30:15"}]),
        ),
        (
            "spans",
            serde_json::json!([{"datetime": "2024-01-02T00:00:00"}, {"datetime": "2024-01-01T00:00:00.000001"}]),
        ),
        ("bad_date", serde_json::json!([2])),
        ("bad_date", serde_json::json!([13])),
        ("parts", serde_json::json!([{"date": "2024-02-29"}])),
        ("month_end", serde_json::json!([{"date": "2024-02-10"}])),
        ("month_end", serde_json::json!([{"date": "2023-12-31"}])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "gross" => vec!["net"],
            "split" => vec!["total", "n"],
            "thirds" => vec![],
            "exact" => vec!["x"],
            "mixed" | "spans" => vec!["a", "b"],
            "bad" => vec!["s"],
            "money_sum" => vec!["xs"],
            "due" => vec!["start"],
            "late" => vec!["paid"],
            "stamp" => vec!["t"],
            "bad_date" => vec!["m"],
            "parts" | "month_end" => vec!["d"],
            _ => vec!["a"],
        }
    };
    differential(module, &cases, &params);
}

/// Constructs found missing on a real project, against CPython.
#[test]
fn real_world_constructs_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"import gettext
from enum import Enum
from functools import total_ordering


@total_ordering
class Unit(Enum):
    SECONDS = 2
    MINUTES = 3
    HOURS = 4

    def __lt__(self, other):
        if self.__class__ is other.__class__:
            return self.value < other.value
        return NotImplemented


def unit_of(name):
    u = Unit[name.upper()]
    return u, u > Unit.SECONDS, u <= Unit.MINUTES, u >= Unit.HOURS, u < Unit.HOURS


def local_import(n):
    import datetime as dt
    from decimal import Decimal

    return dt.timedelta(seconds=n), Decimal(n) / 4, isinstance(n, int)


def parse(value):
    try:
        x = int(value)
    except (ValueError, TypeError):
        return "bad"
    else:
        x = x * 2
    finally:
        pass
    return x


def nested(a, b):
    try:
        try:
            return a / b
        except ZeroDivisionError:
            raise
    except ArithmeticError:
        return "arith"


def lookup(d, k):
    try:
        return d[k]
    except LookupError:
        return None


def not_caught(a):
    try:
        return int(a)
    except KeyError:
        return "never"


def finally_wins(a):
    try:
        return a
    finally:
        return "finally"


def fdiv(a, b):
    return a // b, a % b


def months(days):
    return int(days // 30.5)


def fmt(n, x, s):
    return "%d item(s), %.2f, %s, %r, %5d|%-5s|%05.1f, 100%%" % (n, x, s, s, n, s, x)


def fmt_one(n):
    return "%d seconds" % n


def fmt_bad(n):
    return "%d %d" % (n,)


def fmt_extra(n):
    return "%d" % (n, n)


def tr(n):
    t = gettext.NullTranslations()
    return t.ngettext("%d hour", "%d hours", n) % n, t.gettext("a moment")
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("unit_of", serde_json::json!(["minutes"])),
        ("unit_of", serde_json::json!(["seconds"])),
        ("unit_of", serde_json::json!(["days"])),
        ("local_import", serde_json::json!([90])),
        ("parse", serde_json::json!(["21"])),
        ("parse", serde_json::json!(["x"])),
        ("nested", serde_json::json!([1, 0])),
        ("nested", serde_json::json!([1.0, 4])),
        ("lookup", serde_json::json!([{"a": 1}, "b"])),
        ("lookup", serde_json::json!([[1, 2], 5])),
        ("not_caught", serde_json::json!(["x"])),
        ("finally_wins", serde_json::json!([1])),
        ("fdiv", serde_json::json!([-7.5, 2])),
        ("fdiv", serde_json::json!([7.5, -2.0])),
        ("fdiv", serde_json::json!([1.0, 0.1])),
        ("fdiv", serde_json::json!([-0.0, 3.0])),
        ("fdiv", serde_json::json!([1.0, 0.0])),
        ("months", serde_json::json!([200])),
        ("fmt", serde_json::json!([3, 2.675, "it's"])),
        ("fmt", serde_json::json!([-42, -0.05, "x"])),
        ("fmt_one", serde_json::json!([5.9])),
        ("fmt_one", serde_json::json!(["5"])),
        ("fmt_bad", serde_json::json!([1])),
        ("fmt_extra", serde_json::json!([1])),
        ("tr", serde_json::json!([1])),
        ("tr", serde_json::json!([3])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "unit_of" => vec!["name"],
            "parse" | "finally_wins" | "not_caught" => vec!["a"],
            "nested" | "fdiv" => vec!["a", "b"],
            "lookup" => vec!["d", "k"],
            "months" => vec!["days"],
            "fmt" => vec!["n", "x", "s"],
            _ => vec!["n"],
        }
    };
    let params2 = move |entry: &str| -> Vec<&'static str> {
        if entry == "parse" {
            vec!["value"]
        } else {
            params(entry)
        }
    };
    differential(module, &cases, &params2);
}

/// Big ints, argument binding, more str methods and walrus, against CPython.
#[test]
fn second_pilot_constructs_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"LIMIT = 10 ** 30
POWERS = [10 ** x for x in (3, 6, 100)]


def big(n):
    x = n * 10 ** 20
    return x, x // 7, x % 7, -x, x > LIMIT, x == 10 ** 20 * n, str(x), abs(-x), x > 1.5e20, sum([x, x])


def huge_pow():
    return 2 ** 100, (-3) ** 41, 2 ** -1, len(str(10 ** 255))


def parse_int(s):
    return int(s) + 1


def fmt(n):
    return "%d|%s" % (n * 10 ** 25, n * 10 ** 25)


def kw(a, b=2, *rest, c, d=4, **extra):
    return a, b, rest, c, d, extra


def call_kw(xs, opts):
    return kw(*xs, c=3, **opts)


def call_missing():
    return kw(1)


def call_bad():
    return kw(1, c=1, c2=5, b=3, **{"b": 9})


def walrus(s):
    if (i := s.find("=")) != -1:
        return s[:i].strip(" '"), s[i + 1:].strip("\"' ")
    return s, i


def strs(s):
    return (s.partition(";"), s.rpartition(";"), s.count("a"), s.rfind("a"), s.zfill(8), s.center(9, "*"),
            s.ljust(7, "."), s.title(), s.capitalize(), s.isdigit(), s.split(";", 1), s.rsplit(";", 1),
            s.removeprefix("ab"), "1;2\r\n3".splitlines())


def index_err(s):
    return s.index("zz")
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("big", serde_json::json!([3])),
        ("big", serde_json::json!([-2])),
        ("huge_pow", serde_json::json!([])),
        (
            "parse_int",
            serde_json::json!(["123456789012345678901234567890"]),
        ),
        ("fmt", serde_json::json!([7])),
        ("call_kw", serde_json::json!([[1, 2, 5, 6], {"z": 1}])),
        ("call_kw", serde_json::json!([[1], {}])),
        ("call_missing", serde_json::json!([])),
        ("call_bad", serde_json::json!([])),
        ("walrus", serde_json::json!(["charset = 'utf-8'"])),
        ("walrus", serde_json::json!(["text/html"])),
        ("strs", serde_json::json!(["ab;cab;a"])),
        ("strs", serde_json::json!(["-42"])),
        ("index_err", serde_json::json!(["abc"])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "big" | "fmt" => vec!["n"],
            "call_kw" => vec!["xs", "opts"],
            "huge_pow" | "call_missing" | "call_bad" => vec![],
            _ => vec!["s"],
        }
    };
    differential(module, &cases, &params);
}

/// Decorators, closures, custom dunders and classmethods, against CPython.
#[test]
fn decorators_and_dunders_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"from functools import total_ordering, wraps


def checked(op):
    @wraps(op)
    def wrapper(self, other):
        if not isinstance(other, (type(self), tuple)):
            return NotImplemented
        if isinstance(other, tuple):
            other = type(self)(*other)
        return op(self, other)

    return wrapper


def twice(fn):
    def inner(x):
        return fn(fn(x))

    return inner


@twice
def inc(x):
    return x + 1


def adder(n):
    def add(x):
        return x + n

    return add


@total_ordering
class Ver:
    def __init__(self, major, minor=0):
        self.major = major
        self.minor = minor

    @classmethod
    def parse(cls, s):
        a, b = s.split(".")
        return cls(int(a), int(b))

    @staticmethod
    def zero():
        return Ver(0)

    def key(self):
        return (self.major, self.minor)

    @checked
    def __eq__(self, other):
        return self.key() == other.key()

    @checked
    def __lt__(self, other):
        return self.key() < other.key()

    def __hash__(self):
        return hash(self.key())

    def __str__(self):
        return f"{self.major}.{self.minor}"

    def __repr__(self):
        return f"Ver({self.major}, {self.minor})"

    def __getitem__(self, i):
        return self.key()[i]

    def __len__(self):
        return 2

    def __add__(self, other):
        if isinstance(other, int):
            return Ver(self.major, self.minor + other)
        return NotImplemented

    def __radd__(self, other):
        return self.__add__(other)


class Empty:
    def __bool__(self):
        return False


def compare(a, b):
    x, y = Ver.parse(a), Ver.parse(b)
    return x < y, x <= y, x > y, x >= y, x == y, x != y, x == (1, 2), str(x), repr(y), f"{x}!", x[1], len(x)


def bad_compare(a):
    return Ver.parse(a) < "1.2"


def arith(a):
    v = Ver.parse(a)
    return str(v + 3), str(5 + v), str(Ver.zero())


def bad_arith(a):
    return Ver.parse(a) + "x"


def closures(n):
    f = adder(n)
    return f(10), inc(n), getattr(Ver.parse("1.2"), "minor"), hasattr(Ver(1), "nope"), type(n).__name__


def truth():
    return bool(Empty()), "yes" if Empty() else "no", not Ver(1)
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("compare", serde_json::json!(["1.2", "1.10"])),
        ("compare", serde_json::json!(["2.0", "2.0"])),
        ("bad_compare", serde_json::json!(["1.2"])),
        ("arith", serde_json::json!(["1.2"])),
        ("bad_arith", serde_json::json!(["1.2"])),
        ("closures", serde_json::json!([5])),
        ("truth", serde_json::json!([])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "compare" => vec!["a", "b"],
            "closures" => vec!["n"],
            "truth" => vec![],
            _ => vec!["a"],
        }
    };
    differential(module, &cases, &params);
}

/// Lambdas, functools.partial, slices, filter/map and key functions, against CPython.
#[test]
fn lambdas_and_iteration_helpers_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"import operator
from functools import partial
from typing import Iterable, cast


def scale(x, factor=2, offset=0):
    return x * factor + offset


class P:
    def __init__(self, v):
        self._v = v

    @property
    def v(self):
        return self._v

    @v.setter
    def v(self, value):
        raise AttributeError("read only")


def helpers(xs):
    keep = tuple(filter(lambda p: p is not None, cast(Iterable, xs)))
    doubled = list(map(lambda p: p * 2, keep))
    s = slice(1, None)
    by_neg = sorted(keep, key=lambda p: -p)
    rev = sorted(keep, reverse=True)
    smallest = min(keep, key=lambda p: abs(p - 3), default=None)
    triple = partial(scale, factor=3)
    return keep, doubled, keep[s], s.start, by_neg, rev, smallest, triple(2), triple(2, offset=1), operator.index(5)


def prop(v):
    return P(v).v, getattr(P(v), "v")


def empty_min():
    return min([], key=lambda p: p)
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("helpers", serde_json::json!([[4, null, 1, 5, null, 3]])),
        ("prop", serde_json::json!([7])),
        ("empty_min", serde_json::json!([])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "helpers" => vec!["xs"],
            "prop" => vec!["v"],
            _ => vec![],
        }
    };
    differential(module, &cases, &params);
}

/// assert, del and with on context managers of the analyzed code, against CPython.
#[test]
fn assert_del_with_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"class Recorder:
    def __init__(self):
        self.log = []

    def __enter__(self):
        self.log.append("enter")
        return self

    def __exit__(self, exc_type, exc, tb):
        self.log.append("exit")
        return False


def checked(x):
    assert x > 0, "must be positive"
    return x


def drop(d, k):
    del d[k]
    items = [1, 2, 3]
    del items[-1]
    return d, items


def managed(n):
    r = Recorder()
    with r as rec:
        rec.log.append(n)
    return r.log
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("checked", serde_json::json!([3])),
        ("checked", serde_json::json!([-1])),
        ("drop", serde_json::json!([{"a": 1, "b": 2}, "a"])),
        ("drop", serde_json::json!([{"a": 1}, "z"])),
        ("managed", serde_json::json!([7])),
    ];
    let params = |entry: &str| -> Vec<&'static str> {
        match entry {
            "drop" => vec!["d", "k"],
            "managed" => vec!["n"],
            _ => vec!["x"],
        }
    };
    differential(module, &cases, &params);
}

#[test]
fn independent_changes_become_separate_change_sets() {
    let before = "def price(x):\n    return x + 1\n\n\ndef order(x):\n    p = price(x)\n    return p\n\n\ndef tax(x):\n    return x * 2\n\n\ndef invoice(x):\n    t = tax(x)\n    return t\n\n\ndef label(x):\n    return x\n\n\ndef page(x):\n    return price(x) + label(x)\n";
    // Two unrelated changes (price, tax) plus label, which shares the caller `page` with price.
    let after = before
        .replace("x + 1", "x + 2")
        .replace("x * 2", "x * 3")
        .replace(
            "    return x\n\n\ndef page",
            "    return x + 0\n\n\ndef page",
        );
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "s.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "inv", "entry": "m.invoice", "inputs": {"x": 2}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    let sets = r["change_sets"].as_array().unwrap();
    assert_eq!(sets.len(), 2, "{sets:#?}");
    let find = |sym: &str| {
        sets.iter()
            .find(|s| {
                s["changed_symbols"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c == sym)
            })
            .unwrap()
    };
    let a = find("m.price");
    assert_eq!(
        a["changed_symbols"],
        serde_json::json!(["m.label", "m.price"]),
        "price and label share the caller page"
    );
    assert_eq!(
        a["id"], "m.price",
        "named after the change with the most callers"
    );
    let b = find("m.tax");
    assert_eq!(b["changed_symbols"], serde_json::json!(["m.tax"]));
    assert_eq!(
        b["scenarios"],
        serde_json::json!(["inv"]),
        "the scenario belongs to the set of its entry"
    );
    assert!(a["scenarios"].as_array().unwrap().is_empty());
    assert_eq!(b["direct_callers"], 1);
    assert_eq!(b["proven"], 1);
}

#[test]
fn summary_markdown_strict_and_artifact_url() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let scen = root().join("fixtures/checkout/scenarios/discount-30.json");
    let res = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--scenario",
            scen.to_str().unwrap(),
            "--artifact-url",
            "https://example.org/run/1",
        ],
    );
    assert_eq!(
        res.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let md = std::fs::read_to_string(out.path().join("r/summary.md")).unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]);
    assert!(
        md.contains(&format!("`{}`", &head[..12])),
        "summary names the exact head"
    );
    assert!(md.contains("#### 1. `shop.pricing.calculate_discount`"));
    assert!(md.contains(
        "call only (value not used; side effects not excluded): `shop.audit.audit_discount`"
    ));
    assert!(md.contains("`checkout-30`: `82.0` → `82.0` (branch changed)"));
    assert!(md.contains("```mermaid\ngraph TD"));
    assert!(md.contains("[Open the interactive report](https://example.org/run/1)"));
    assert!(md.contains("Static impact is not a verification of runtime behavior"));
    // Only a plain https URL is accepted.
    let bad = analyze(
        &repo,
        &out.path().join("bad"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--artifact-url",
            "javascript:alert(1)",
        ],
    );
    assert_eq!(bad.status.code(), Some(2));
    // --strict: reports are written, exit code 5 when the analysis is partial.
    let partial = scenario_repo(
        "def f():\n    return 1\n",
        "def f():\n    return 2\n\n\ndef g(:\n    pass\n",
    );
    let res = analyze(
        &partial,
        &out.path().join("p"),
        &["--base", "HEAD~1", "--comparison", "direct", "--strict"],
    );
    assert_eq!(
        res.status.code(),
        Some(5),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    assert!(
        out.path().join("p/analysis.json").exists() && out.path().join("p/summary.md").exists()
    );
    let complete = analyze(
        &repo,
        &out.path().join("c"),
        &["--base", "HEAD~1", "--comparison", "direct", "--strict"],
    );
    assert_eq!(complete.status.code(), Some(0));
}

/// `ripplediff … | head`: the reader leaves before the last line. The reports
/// are written and the exit code is that of the analysis, without a panic.
#[test]
fn a_reader_that_leaves_early_ends_nothing() {
    let repo = scenario_repo(
        "def f():\n    return 1\n",
        "def f():\n    return 2\n\n\ndef g(:\n    pass\n",
    );
    let out = tempfile::tempdir().unwrap();
    let left = || std::process::Stdio::from(std::io::pipe().expect("pipe").1);
    let dir = out.path().join("r");
    let commits = ["--base", "HEAD~1", "--comparison", "direct"];
    let analyzed = Command::new(BIN)
        .args(["analyze", "--strict", "--repo"])
        .arg(repo.path())
        .arg("--out")
        .arg(&dir)
        .args(commits)
        .stdout(left())
        .stderr(left())
        .status()
        .expect("run ripplediff");
    assert_eq!(analyzed.code(), Some(5));
    for name in ["analysis.json", "report.html", "summary.md"] {
        assert!(dir.join(name).exists(), "{name}");
    }
    let template = Command::new(BIN)
        .args(["scenario-template", "--entry", "m.f", "--repo"])
        .arg(repo.path())
        .args(commits)
        .stdout(left())
        .output()
        .expect("run ripplediff");
    assert_eq!(template.status.code(), Some(0));
    assert!(template.stderr.is_empty());
}

/// fixtures/pipeline: place_order -> bulk_discount (changed, in the middle) -> cap.
fn pipeline_repo() -> Repo {
    let repo = Repo::new();
    repo.copy_tree(&root().join("fixtures/pipeline/before"));
    repo.commit("before");
    repo.clear();
    repo.copy_tree(&root().join("fixtures/pipeline/after"));
    repo.commit("after");
    repo
}

#[test]
fn intermediate_change_reaches_callers_and_callees() {
    let repo = pipeline_repo();
    let out = tempfile::tempdir().unwrap();
    let scen: Vec<PathBuf> = ["qty-10", "qty-11"]
        .iter()
        .map(|s| root().join(format!("fixtures/pipeline/scenarios/{s}.json")))
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &scen);
    assert_eq!(
        changed(&r),
        vec![(
            "shop2.discounts.bulk_discount".to_owned(),
            "MODIFIED".to_owned()
        )]
    );
    // Before it: its callers use the result.
    assert_eq!(
        callers(&r, "shop2.discounts.bulk_discount", "DIRECT"),
        ["shop2.api.place_order", "shop2.reports.preview"]
    );
    assert_eq!(
        value_flow(&r, "shop2.discounts.bulk_discount", "shop2.api.place_order"),
        "PROVEN"
    );
    // After it: the changed value is passed on to cap, into `amount` only.
    let impact = &r["impacts"][0];
    assert_eq!(
        impact["callees"],
        serde_json::json!([{"symbol": "shop2.limits.cap", "value_flow": "PROVEN"}])
    );
    let ids: Vec<String> = value_nodes(&r, "shop2.discounts.bulk_discount", "after")
        .into_iter()
        .map(|n| n.2)
        .collect();
    for want in [
        "h:param:shop2.limits.cap@args.amount",
        "h:cond:shop2.limits.cap@body[0].test",
        "h:cond:shop2.api.place_order@body[2].test",
        "h:ret:shop2.reports.preview@body[0]",
    ] {
        assert!(ids.iter().any(|i| i == want), "missing {want}: {ids:#?}");
    }
    assert!(
        !ids.iter()
            .any(|i| i == "h:param:shop2.limits.cap@args.limit"),
        "the unchanged argument must not be reached"
    );
    // The function before it (subtotal) is not affected by the change.
    assert!(!ids.iter().any(|i| i.contains("shop2.pricing")));
    // Scenarios match fixtures/pipeline/check_oracle.py.
    let runs = r["scenario_runs"].as_array().unwrap();
    let q10 = runs.iter().find(|s| s["scenario_id"] == "qty-10").unwrap();
    assert_eq!(
        (
            q10["before"]["result"]["repr"].as_str(),
            q10["after"]["result"]["repr"].as_str()
        ),
        (Some("205.0"), Some("225.0"))
    );
    assert_eq!(
        cell(
            q10,
            "before",
            "b:cond:shop2.discounts.bulk_discount@body[0].test"
        ),
        val("True")
    );
    assert_eq!(
        cell(
            q10,
            "after",
            "h:cond:shop2.discounts.bulk_discount@body[0].test"
        ),
        val("False")
    );
    let q11 = runs.iter().find(|s| s["scenario_id"] == "qty-11").unwrap();
    assert_eq!(
        (
            q11["before"]["result"]["repr"].as_str(),
            q11["after"]["result"]["repr"].as_str()
        ),
        (Some("520.0"), Some("492.5"))
    );
    assert_eq!(
        cell(q11, "after", "h:cond:shop2.api.place_order@body[2].test"),
        val("False"),
        "both totals stay below 500"
    );
}

#[test]
fn explore_generates_cases_for_every_function_in_scope() {
    let repo = pipeline_repo();
    let out = tempfile::tempdir().unwrap();
    let (a, b) = (out.path().join("a"), out.path().join("b"));
    let flags = [
        "--base",
        "HEAD~1",
        "--comparison",
        "direct",
        "--explore",
        "--no-html",
    ];
    let o = analyze(&repo, &a, &flags);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    analyze(&repo, &b, &flags);
    let ta = std::fs::read(a.join("analysis.json")).unwrap();
    assert_eq!(
        ta,
        std::fs::read(b.join("analysis.json")).unwrap(),
        "exploration is deterministic"
    );
    let r: Value = serde_json::from_slice(&ta).unwrap();
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/analysis.schema.json")).unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&r)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "schema errors: {errors:#?}");
    let ex = r["explorations"].as_array().unwrap();
    let entries: Vec<&str> = ex.iter().map(|e| e["entry"].as_str().unwrap()).collect();
    assert_eq!(
        entries,
        [
            "shop2.api.place_order",
            "shop2.discounts.bulk_discount",
            "shop2.limits.cap",
            "shop2.reports.preview"
        ]
    );
    let get = |name: &str| ex.iter().find(|e| e["entry"] == name).unwrap();
    // The boundary literal 10 and its neighbours are generated for qty.
    let bulk = get("shop2.discounts.bulk_discount");
    let qty = bulk["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "qty")
        .unwrap();
    let reprs: Vec<&str> = qty["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["repr"].as_str().unwrap())
        .collect();
    for want in ["9", "10", "11"] {
        assert!(reprs.contains(&want), "qty values {reprs:?}");
    }
    // qty == 10 takes another branch after the change; 9 does not.
    let cases = bulk["cases"].as_array().unwrap();
    let at = |q: &str, amount: &str| {
        cases
            .iter()
            .find(|c| c["inputs"]["qty"]["repr"] == q && c["inputs"]["amount"]["repr"] == amount)
    };
    let c10 = at("10", "100.0").expect("case qty=10 amount=100.0");
    assert_eq!(
        (
            c10["branch_changed"].as_bool(),
            c10["output_changed"].as_bool()
        ),
        (Some(true), Some(true))
    );
    assert_eq!(
        (
            c10["before"]["result"]["repr"].as_str(),
            c10["after"]["result"]["repr"].as_str()
        ),
        (Some("90.0"), Some("100.0"))
    );
    let c9 = at("9", "100.0").expect("case qty=9 amount=100.0");
    assert_eq!(
        (
            c9["branch_changed"].as_bool(),
            c9["output_changed"].as_bool()
        ),
        (Some(false), Some(false))
    );
    assert!(bulk["counts"]["branch_changed"].as_u64().unwrap() > 0);
    // The caller sees the change too; the unchanged callee never does.
    assert!(
        get("shop2.api.place_order")["counts"]["output_changed"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(get("shop2.limits.cap")["counts"]["output_changed"], 0);
    let summary = std::fs::read_to_string(a.join("summary.md")).unwrap();
    assert!(summary.contains("Explored"), "{summary}");
}

fn orders_repo() -> Repo {
    let repo = Repo::new();
    repo.copy_tree(&root().join("fixtures/orders/before"));
    repo.commit("before");
    repo.clear();
    repo.copy_tree(&root().join("fixtures/orders/after"));
    repo.commit("after");
    repo
}

#[test]
fn enum_members_and_strings_flow_through_scenarios_and_exploration() {
    let repo = orders_repo();
    let out = tempfile::tempdir().unwrap();
    let scen = root().join("fixtures/orders/scenarios/shipped-web.json");
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
            "--scenario",
            scen.to_str().unwrap(),
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/analysis.schema.json")).unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&r)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "schema errors: {errors:#?}");
    // Matches fixtures/orders/check_oracle.py.
    let run = &r["scenario_runs"][0];
    assert_eq!(
        run["before"]["result"],
        serde_json::json!({"type": "str", "repr": "'No refund'", "text": "No refund"})
    );
    assert_eq!(run["after"]["result"]["text"], "Refund WEB");
    assert_eq!(
        run["after"]["bindings"][0]["value"],
        serde_json::json!({"type": "enum", "repr": "<Status.SHIPPED: 3>", "symbol": "shop3.models.Status.SHIPPED"})
    );
    // Exploration tries every member (the annotation `models.Status` and the
    // re-export `from shop3 import Status` both resolve) and compared strings.
    let ex = r["explorations"].as_array().unwrap();
    for entry in ["shop3.api.refund_label", "shop3.rules.can_refund"] {
        let e = ex.iter().find(|e| e["entry"] == entry).unwrap();
        let dim = |n: &str| -> Vec<String> {
            e["dimensions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["name"] == n)
                .unwrap()["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["repr"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            dim("status"),
            [
                "<Status.NEW: 1>",
                "<Status.PAID: 2>",
                "<Status.SHIPPED: 3>",
                "<Status.CANCELLED: 4>"
            ]
        );
        // Values the repository passes (its scripts and scenarios) first,
        // then the code's own literals.
        assert!(
            dim("channel").contains(&"'partner'".to_owned()),
            "{:?}",
            dim("channel")
        );
        assert_eq!(
            e["dimensions"].as_array().unwrap().len(),
            2,
            "str methods are simulated, not stubbed"
        );
        for c in e["cases"].as_array().unwrap() {
            let changed = c["output_changed"].as_bool().unwrap();
            let shipped = c["inputs"]["status"]["repr"] == "<Status.SHIPPED: 3>";
            let partner = c["inputs"]["channel"]["repr"] == "'partner'";
            assert_eq!(changed, shipped && !partner, "{entry}: {c}");
        }
    }
    // Lists of members are generated, those the code names first; loops, dict
    // updates and sum() are simulated.
    let s = ex
        .iter()
        .find(|e| e["entry"] == "shop3.api.refund_summary")
        .unwrap();
    let names: Vec<&str> = s["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["statuses", "channel"]);
    let case = s["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| {
            c["inputs"]["statuses"]["repr"]
                == "[<Status.CANCELLED: 4>, <Status.SHIPPED: 3>, <Status.NEW: 1>]"
                && c["inputs"]["channel"]["repr"] == "''"
        })
        .unwrap();
    assert_eq!(
        case["before"]["result"]["repr"],
        "{'refund': 0, 'none': 3, 'total': 3}"
    );
    assert_eq!(
        case["after"]["result"]["repr"],
        "{'refund': 1, 'none': 2, 'total': 3}"
    );
    assert_eq!(
        case["after"]["result"]["json"],
        r#"{"refund":1,"none":2,"total":3}"#
    );
    // A dataclass parameter is explored field by field; its method runs.
    let a = ex
        .iter()
        .find(|e| e["entry"] == "shop3.api.refund_amount")
        .unwrap();
    let names: Vec<(&str, &str)> = a["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["name"].as_str().unwrap(), d["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        names,
        [
            ("order.status", "field"),
            ("order.total", "field"),
            ("order.channel", "field")
        ]
    );
    // 4 x 4 x 5 combinations (channel: its literal, "" and two generic
    // texts) are sampled down to the default budget of 64 cases.
    assert_eq!(a["cases"].as_array().unwrap().len(), 64);
    for c in a["cases"].as_array().unwrap() {
        let f = &c["fields"];
        let want = f["order.status"]["repr"] == "<Status.SHIPPED: 3>"
            && f["order.channel"]["repr"] != "'partner'"
            && matches!(f["order.total"]["repr"].as_str(), Some("1.0" | "0.5"));
        assert_eq!(c["output_changed"].as_bool(), Some(want), "{c}");
    }
    let shipped = a["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap();
    assert_eq!(shipped["inputs"]["order"]["type"], "object");
    assert_eq!(shipped["inputs"]["order"]["symbol"], "shop3.models.Order");
}

#[test]
fn exploration_uses_module_constants_as_boundaries() {
    let before = "LIMIT = 10\n\n\ndef bulk(qty: int) -> bool:\n    return qty >= LIMIT\n";
    let after = "LIMIT = 10\n\n\ndef bulk(qty: int) -> bool:\n    return qty > LIMIT\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = &r["explorations"][0];
    let qty: Vec<&str> = ex["dimensions"][0]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["repr"].as_str().unwrap())
        .collect();
    assert_eq!(&qty[..3], ["10", "9", "11"], "{qty:?}");
    let changed: Vec<&str> = ex["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["output_changed"] == true)
        .map(|c| c["inputs"]["qty"]["repr"].as_str().unwrap())
        .collect();
    assert_eq!(changed, ["10"]);
}

#[test]
fn exploration_distinguishes_matching_errors_from_matching_returns() {
    let before =
        "def f(ok: bool) -> int:\n    if ok:\n        return 1\n    raise TypeError('invalid')\n";
    let after = before.replace("'invalid'", "'changed message'");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        out.path(),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let report: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("analysis.json")).unwrap()).unwrap();
    let ex = &report["explorations"][0];
    assert_eq!(ex["counts"]["same"], 1);
    assert_eq!(ex["counts"]["same_error"], 1);
    assert_eq!(ex["counts"]["output_changed"], 0);
    assert_eq!(ex["counts"]["error_changed"], 0);
    let cases = ex["cases"].as_array().unwrap();
    let error_case = cases
        .iter()
        .find(|c| c["before"]["status"] == "ERROR")
        .unwrap();
    assert_eq!(error_case["same_error"], true);
    assert_eq!(error_case["after"]["status"], "ERROR");
    assert!(
        std::fs::read_to_string(out.path().join("summary.md"))
            .unwrap()
            .contains("same exception type in 1")
    );
}

#[test]
fn exploration_reports_an_unsupported_changed_method() {
    let before = "class Opaque:\n    def __getattribute__(self, name):\n        return 0\n\n    def changed(self, x: int) -> int:\n        return x + 1\n";
    let after = before.replace("return x + 1", "return x + 2");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        out.path(),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let report: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("analysis.json")).unwrap()).unwrap();
    let ex = report["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.Opaque.changed")
        .expect("changed method must have an explicit Explore entry");
    assert!(
        ex["skipped"].as_str().unwrap().contains("__getattribute__"),
        "{ex}"
    );
    assert_eq!(ex["cases"].as_array().unwrap().len(), 0);
    assert!(
        std::fs::read_to_string(out.path().join("summary.md"))
            .unwrap()
            .contains("`m.Opaque.changed` skipped")
    );
}

#[test]
fn exploration_prefers_direct_callers_and_reports_budget_omissions() {
    let mut before = String::from("def changed(x: int) -> int:\n    return x + 1\n");
    for i in 0..40 {
        before.push_str(&format!(
            "\ndef a{i:02}(x: int) -> int:\n    return z_near(x)\n"
        ));
    }
    before.push_str("\ndef z_near(x: int) -> int:\n    return changed(x)\n");
    let after = before.replace("return x + 1", "return x + 2");
    let repo = scenario_repo(&before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        out.path(),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--explore-cases",
            "2",
            "--explore-functions",
            "40",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let report: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("analysis.json")).unwrap()).unwrap();
    let entries = report["explorations"].as_array().unwrap();
    assert_eq!(entries.len(), 42, "{entries:?}");
    let entry = |name: &str| entries.iter().find(|e| e["entry"] == name).unwrap();
    assert!(entry("m.changed")["skipped"].is_null());
    assert!(entry("m.z_near")["skipped"].is_null());
    assert!(
        entry("m.a39")["skipped"]
            .as_str()
            .unwrap()
            .contains("40-function")
    );
    assert_eq!(
        entries.iter().filter(|e| e["skipped"].is_null()).count(),
        40
    );
}

#[test]
fn exploration_covers_decimal_dates_and_the_clock() {
    let before = "from datetime import date, timedelta\nfrom decimal import Decimal\n\nLIMIT = Decimal(\"100.00\")\n\n\ndef fee(amount: Decimal) -> Decimal:\n    if amount >= LIMIT:\n        return Decimal(\"0\")\n    return Decimal(\"4.99\")\n\n\ndef overdue(due: date) -> bool:\n    return date.today() > due + timedelta(days=14)\n";
    let after = before
        .replace("amount >= LIMIT", "amount > LIMIT")
        .replace("days=14", "days=7");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/analysis.schema.json")).unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&r)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "schema errors: {errors:#?}");
    let ex = r["explorations"].as_array().unwrap();
    let get = |n: &str| ex.iter().find(|e| e["entry"] == n).unwrap();
    let fee = get("m.fee");
    let amounts: Vec<&str> = fee["dimensions"][0]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["repr"].as_str().unwrap())
        .collect();
    assert_eq!(
        &amounts[..3],
        ["Decimal('100.00')", "Decimal('99.99')", "Decimal('100.01')"],
        "{amounts:?}"
    );
    let changed: Vec<&str> = fee["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["output_changed"] == true)
        .map(|c| c["inputs"]["amount"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(changed, ["100.00"]);
    // date.today() becomes a stub dimension with dates around the constants.
    let od = get("m.overdue");
    let dims: Vec<(&str, &str)> = od["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["name"].as_str().unwrap(), d["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(dims, [("due", "input"), ("datetime.date.today", "stub")]);
    assert!(od["counts"]["output_changed"].as_u64().unwrap() > 0);
    for c in od["cases"].as_array().unwrap() {
        assert_eq!(c["unknown"], false, "{c}");
    }
}

#[test]
fn exploration_tries_values_of_environment_calls() {
    // `os.path.exists` and `os.getcwd` query the machine: Explore tries
    // values of their result type, and the parameter passed to
    // `os.path.join` is explored as a str.
    let before = "import os\n\n\ndef config_path(name):\n    p = os.path.join(\"/etc\", name)\n    if os.path.exists(p):\n        return p\n    return os.path.join(os.getcwd(), name)\n";
    let after = before.replace("return p\n", "return p + \"!\"\n");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.config_path")
        .unwrap();
    let dims: Vec<&str> = ex["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(
        dims.contains(&"os.path.exists") && dims.contains(&"os.getcwd"),
        "{dims:?}"
    );
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn exploration_stubs_calls_whose_result_is_unknown() {
    // `fetch` talks to the network through an object the simulator cannot
    // build; its result becomes a stub dimension and the change behind it
    // is found. Error messages are not used as string inputs.
    let before = "class Client:\n    def __init__(self):\n        self.sock = open_socket()\n\n    def get(self, path):\n        return self.sock.recv(path)\n\n\ndef fetch(path):\n    with Client() as c:\n        return c.get(path)\n\n\ndef status(path):\n    code = fetch(path)\n    if code is None:\n        raise ValueError(\"no response from the server\")\n    return code >= 400\n";
    let after = before.replace("code >= 400", "code > 400");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.status")
        .unwrap();
    let dims: Vec<&str> = ex["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(
        dims.contains(&"m.Client.get") || dims.iter().any(|d| d.contains("m.fetch")),
        "{dims:?} {ex:#}"
    );
    let reprs: Vec<String> = ex["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["values"].as_array().unwrap().iter())
        .map(|v| v["repr"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        !reprs.iter().any(|s| s.contains("no response")),
        "{reprs:?}"
    );
    assert!(
        ex["cases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["output_changed"] == true),
        "{ex:#}"
    );
}

/// Defaults of a nested `def` are evaluated when the `def` runs.
#[test]
fn nested_def_defaults_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"def store(getter_func, data):
    return getter_func(data)


def collect(items, k):
    out = []
    for x in items:
        def getter(val, x=x, scale=k * 2):
            return val + x + scale

        out.append(store(getter_func=getter, data=1))
    return out
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("collect", serde_json::json!([[1, 2], 3])),
        ("collect", serde_json::json!([[], 3])),
    ];
    differential(module, &cases, &|_| vec!["items", "k"]);
}

/// A container changed with an unknown value, or passed to a function that
/// stops early, is not read afterwards as if it were complete.
#[test]
fn stale_containers_make_the_result_unknown() {
    let module = "def fill(out, v):\n    out.append(1)\n    if v.missing:\n        out.append(2)\n\n\ndef via_call(k):\n    out = []\n    fill(out, k)\n    return out\n\n\ndef via_append(k):\n    out = []\n    out.extend(unknown_source(k))\n    return out\n\n\ndef unaffected(k):\n    total = k + 1\n    return total\n";
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for (i, entry) in ["via_call", "via_append", "unaffected"].iter().enumerate() {
        files.push(write_scenario(
            out.path(),
            &format!("c{i}.json"),
            &serde_json::json!({"scenario_version": "0.1", "id": format!("c{i}"), "entry": format!("m.{entry}"), "inputs": {"k": 3}}),
        ));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let status = |i: usize| {
        r["scenario_runs"][i]["after"]["status"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_ne!(status(0), "VALUE", "{}", r["scenario_runs"][0]["after"]);
    assert_eq!(status(1), "UNKNOWN", "{}", r["scenario_runs"][1]["after"]);
    assert_eq!(status(2), "VALUE");
}

/// A broad battery of builtins, str/list/dict methods, number formatting,
/// big ints, floats, iteration helpers, loops, unpacking and exceptions.
#[test]
fn builtin_battery_matches_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"def s_methods(x):
    return [x.upper(), x.lower(), x.title(), x.capitalize(), x.swapcase(), x.strip(), x.lstrip(), x.rstrip(" a"),
            x.split(), x.split(",", 1), x.rsplit(",", 1), x.partition(","), x.rpartition(","), x.replace("a", "b", 1),
            x.find("a"), x.rfind("a"), x.count("a"), x.startswith(("a", "b")), x.endswith("c"), x.zfill(8),
            x.center(9, "*"), x.ljust(7, "."), x.rjust(7), x.isdigit(), x.isalpha(), x.isspace(), x.isalnum(),
            x.islower(), x.isupper(), "-".join(x.split(",")), x.splitlines(), x.casefold(), x.removeprefix("a"),
            x.removesuffix("c")]


def s_index(x):
    return [x[0], x[-1], x[1:3], x[::-1], x[::2], x[-3:], x[:100], len(x), x * 2, "a" in x, x + "!", x < "b", x == "abc"]


def s_errors(x):
    return x.index("zz")


def l_ops(x):
    y = list(x)
    y.append(9)
    y.insert(0, -1)
    y.extend([7, 7])
    y.remove(7)
    p = y.pop()
    q = y.pop(0)
    y.sort()
    z = sorted(y, reverse=True)
    y.reverse()
    return [y, z, p, q, y.index(9), y.count(9), y[1:4], y[::-2], len(y), min(y), max(y), sum(y), y + [1], y * 2, 9 in y, y.copy()]


def l_errors(x):
    return [][x]


def d_ops(x):
    d = dict(x)
    d["z"] = 26
    a = d.get("a", 0)
    b = d.pop("b", None)
    c = d.setdefault("c", 3)
    items = sorted(d.items())
    keys = list(d.keys())
    vals = list(d.values())
    d2 = d.copy()
    d2.update({"q": 1}, r=2)
    k = d2.popitem()
    return [a, b, c, items, keys, vals, sorted(d2), k, len(d), "z" in d, {k: v for k, v in d.items() if v}]


def d_errors(x):
    return {"a": 1}[x]


def num_ops(x):
    return [x + 1, x - 2.5, x * 3, x / 4, x // 3, x % 3, -x, abs(x), x ** 2, divmod(x, 3), round(x / 7, 2), int(x / 3),
            float(x), x > 2, x == 2.0, max(x, 3), min(x, 3, 1), bool(x), str(x), repr(x / 3), x & 6 if isinstance(x, int) else 0,
            x | 1 if isinstance(x, int) else 0, x ^ 3 if isinstance(x, int) else 0, x << 2 if isinstance(x, int) else 0,
            x >> 1 if isinstance(x, int) else 0, ~x if isinstance(x, int) else 0, round(2.5), round(3.5), round(-0.5), round(x, -1)]


def num_errors(x):
    return 10 // x


def conv(x):
    return [int(x), float(x), int(float(x)), str(int(x)) + "0", int(x, 16) if x.isdigit() else 0, bool(x), list(x), tuple(x)]


def conv_error(x):
    return int(x)


def fmt(x):
    return [f"{x:5d}", f"{x:<6}|", f"{x:^7}|", f"{x:08.3f}", f"{x:,}", f"{x:x}", f"{x:o}", f"{x:b}", f"{x:+d}", f"{x!r}",
            "%d items" % x, "%5.1f%%" % (x / 3), "%s-%s" % (x, x), "%x" % x, "%-4d|" % x, "{} and {}".format(x, x + 1),
            "{0:>4}".format(x), "{a}".format(a=x), format(x, "03d"), str(x).zfill(4)]


def big(x):
    y = 10 ** 30 + x
    return [y, y * y, y // 7, y % 97, -y, y > 10 ** 29, str(y)[:5], y - 10 ** 30, 2 ** 100 // 2 ** 99, abs(-y)]


def floats(x):
    return [x / 3, 0.1 + 0.2, 1e300 * 1e10, -1e300 * 1e10, float("inf") > x, round(x / 3, 3), x == x, 1 / 3 == 0.3333333333333333,
            float("nan") == float("nan"), int(2.9), int(-2.9), 7.0 // 2, -7.0 // 2, 7.5 % 2, -7.5 % 2, max(0.1, 0.2)]


def iters(x):
    return [list(enumerate(x)), list(zip(x, x[1:])), list(reversed(x)), any(v > 2 for v in x), all(v > 0 for v in x),
            [v * 2 for v in x if v % 2], sorted(v % 3 for v in x), sum(v for v in x), list(range(1, 10, 3)), list(range(5, 0, -2)),
            sorted(x, key=lambda v: -v), list(map(str, x)), list(filter(None, [0, 1, 2])), max(x, key=lambda v: v % 3), len(range(0, 100, 7))]


def flow(x):
    out = []
    i = 0
    while True:
        i += 1
        if i > x:
            break
        if i % 2 == 0:
            continue
        out.append(i)
    else:
        out.append(-1)
    for j in range(3):
        if j == x:
            break
    else:
        out.append("no-break")
    return out, i


def tuples(x):
    a, b, *rest = x
    (c, d), e = (1, 2), 3
    return [a, b, rest, c + d + e, x.count(1), x.index(2), x[1:], x + (9,), (1, 2) < (1, 3), len(x)]


def exc(x):
    try:
        if x == 0:
            raise ValueError("zero")
        r = 10 / x
    except ValueError as e:
        r = str(e)
    except ZeroDivisionError:
        r = "div"
    else:
        r = r * 2
    finally:
        x = -1
    return r, x


def nested_exc(x):
    try:
        try:
            if x > 1:
                raise IndexError("too far")
            return [1, 2][x]
        except KeyError:
            return "key"
    except IndexError as e:
        return type(e).__name__
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("s_methods", serde_json::json!(["a,bc, a "])),
        ("s_methods", serde_json::json!(["Hello World"])),
        ("s_index", serde_json::json!(["abcdef"])),
        ("s_errors", serde_json::json!(["abc"])),
        ("l_ops", serde_json::json!([[3, 1, 2]])),
        ("l_errors", serde_json::json!([0])),
        ("d_ops", serde_json::json!([{"a": 1, "b": 2}])),
        ("d_errors", serde_json::json!(["x"])),
        ("num_ops", serde_json::json!([7])),
        ("num_ops", serde_json::json!([-3])),
        ("num_errors", serde_json::json!([0])),
        ("conv", serde_json::json!(["42"])),
        ("conv_error", serde_json::json!(["4x"])),
        ("fmt", serde_json::json!([42])),
        ("fmt", serde_json::json!([-7])),
        ("big", serde_json::json!([5])),
        ("floats", serde_json::json!([2.0])),
        ("iters", serde_json::json!([[1, 2, 3, 4]])),
        ("flow", serde_json::json!([5])),
        ("flow", serde_json::json!([0])),
        ("tuples", serde_json::json!([{"tuple": [1, 2, 3, 4]}])),
        ("exc", serde_json::json!([0])),
        ("exc", serde_json::json!([2])),
        ("exc", serde_json::json!([{"int": "0"}])),
        ("nested_exc", serde_json::json!([5])),
        ("nested_exc", serde_json::json!([1])),
    ];
    differential(module, &cases, &|_| vec!["x"]);
}

#[test]
fn explore_replays_changed_inputs_through_two_callers() {
    let repo = Repo::new();
    let code = r#"def fee(amount: int) -> int:
    if amount >= 100:
        return amount // 10
    return 0

def total(amount: int) -> int:
    return amount + fee(amount)

def invoice(amount: int) -> int:
    return total(amount - 5) + 5
"#;
    repo.write("pricing.py", code);
    let base = repo.commit("before");
    repo.write("pricing.py", &code.replace(">= 100", ">= 120"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", &base, "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let invoice = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["entry"] == "pricing.invoice")
        .unwrap();
    let witness = invoice["cases"].as_array().unwrap().iter().find(|case| {
        case["inputs"]["amount"]["repr"] == "106"
            && case["before"]["result"]["repr"] == "116"
            && case["after"]["result"]["repr"] == "106"
    });
    assert!(
        witness.is_some(),
        "the fee(101) witness must reach invoice(106): {invoice}"
    );
}

#[test]
fn explore_models_fields_of_receivers_with_unavailable_constructors() {
    let repo = Repo::new();
    let before = r#"
from external import Backend

class Meter:
    def __init__(self, backend: Backend, amount: int):
        self.amount = amount

    def charge(self, included: int):
        if self.amount >= 10:
            return self.amount - included
        return 0
"#;
    repo.write("meter.py", before);
    repo.commit("before");
    repo.write("meter.py", &before.replace(">= 10", ">= 12"));
    repo.commit("after");
    let output = tempfile::tempdir().unwrap();
    let process = analyze(
        &repo,
        output.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        process.status.success(),
        "{}",
        String::from_utf8_lossy(&process.stderr)
    );
    let data = report(output.path());
    let charge = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entry"] == "meter.Meter.charge")
        .expect("charge was explored");
    assert!(charge["skipped"].is_null(), "{charge}");
    assert!(
        charge["cases"].as_array().unwrap().iter().any(|case| {
            case["output_changed"] == true
                && case["before"]["status"] == "VALUE"
                && case["after"]["status"] == "VALUE"
        }),
        "{charge}"
    );
}

#[test]
fn explore_models_fields_when_environment_blocks_a_no_arg_constructor() {
    let repo = Repo::new();
    let before = r#"
import time

class Clock:
    def __init__(self):
        self.names = tuple(time.tzname)
        self.adjusted = bool(time.daylight)

    def display(self, offset: int):
        if offset > 0 and self.adjusted:
            return self.names[1]
        return self.names[0]
"#;
    repo.write("clock.py", before);
    repo.commit("before");
    repo.write("clock.py", &before.replace("offset > 0", "offset > 1"));
    repo.commit("after");
    let output = tempfile::tempdir().unwrap();
    let process = analyze(
        &repo,
        output.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        process.status.success(),
        "{}",
        String::from_utf8_lossy(&process.stderr)
    );
    let data = report(output.path());
    let display = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entry"] == "clock.Clock.display")
        .expect("display was explored");
    assert!(
        display["cases"].as_array().unwrap().iter().any(|case| {
            case["output_changed"] == true
                && case["before"]["status"] == "VALUE"
                && case["after"]["status"] == "VALUE"
        }),
        "{display}"
    );
}

#[test]
fn explore_uses_explicit_stubs_for_modeled_and_unmodeled_external_calls() {
    let repo = Repo::new();
    let code = r#"import inspect
from gettext import gettext

def help_text(text: str, deprecated: bool = False) -> str:
    cleaned = inspect.cleandoc(text)
    if deprecated:
        return gettext(cleaned)
    return cleaned
"#;
    repo.write("help_text.py", code);
    let base = repo.commit("before");
    repo.write(
        "help_text.py",
        &code.replace("return gettext(cleaned)", "return cleaned"),
    );
    repo.commit("after");
    let scenario = repo.path().join("translation.json");
    std::fs::write(
        &scenario,
        r#"{
        "scenario_version":"0.1", "id":"translation", "entry":"help_text.help_text",
        "inputs":{"text":"sub help","deprecated":true},
        "stubs":{"inspect.cleandoc":"sub help","gettext.gettext":"SUB HELP"}
    }"#,
    )
    .unwrap();
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &[
            "--base",
            &base,
            "--explore",
            "--no-html",
            "--scenario",
            scenario.to_str().unwrap(),
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "help_text.help_text")
        .unwrap();
    assert!(
        entry["cases"].as_array().unwrap().iter().any(|case| {
            case["output_changed"] == true
                && case["before"]["result"]["text"] == "SUB HELP"
                && case["after"]["result"]["text"] == "sub help"
        }),
        "Explore must apply supplied external assumptions: {entry}"
    );
}

#[test]
fn explore_does_not_compare_stubs_of_different_external_calls() {
    // `zlib.decompress` before and `gzip.decompress` after get independent
    // stub values: their difference is not a behavior change.
    let repo = Repo::new();
    repo.write(
        "codec.py",
        "import zlib\n\ndef unpack(data):\n    return zlib.decompress(data, 31)\n",
    );
    let base = repo.commit("before");
    repo.write(
        "codec.py",
        "from gzip import decompress\n\ndef unpack(data):\n    return decompress(data)\n",
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", &base, "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "codec.unpack")
        .unwrap();
    let cases = entry["cases"].as_array().unwrap();
    assert!(!cases.is_empty(), "{entry}");
    assert!(
        cases
            .iter()
            .all(|c| c["output_changed"] == false && c["error_changed"] == false),
        "{entry}"
    );
}

#[test]
fn explore_replay_respects_literal_caller_inputs() {
    let repo = Repo::new();
    let code = r#"from typing import Literal

def fee(amount: int) -> int:
    if amount >= 100:
        return amount // 10
    return 0

def limited(amount: Literal[1]) -> int:
    return fee(amount)
"#;
    repo.write("pricing.py", code);
    let base = repo.commit("before");
    repo.write("pricing.py", &code.replace(">= 100", ">= 120"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", &base, "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let cases = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entry"] == "pricing.limited")
        .unwrap()["cases"]
        .as_array()
        .unwrap();
    assert_eq!(
        cases.len(),
        1,
        "only Literal[1] is in the caller's input domain"
    );
    assert_eq!(cases[0]["inputs"]["amount"]["repr"], "1");
    assert_eq!(cases[0]["output_changed"], false);
}

#[test]
fn receiver_fields_with_unproven_or_shared_sources_come_from_the_constructor() {
    let repo = Repo::new();
    let before = r#"
from external import Backend

class Coupled:
    def __init__(self, backend: Backend, amount: int):
        self.a = amount
        self.b = amount

    def charge(self):
        if self.a == self.b:
            return 10
        return 0

class Unproven:
    def __init__(self, backend: Backend):
        self.a: int = backend.read()

    def charge(self):
        if self.a >= 10:
            return 10
        return 0
"#;
    repo.write("meter.py", before);
    repo.commit("before");
    let after = before.replace("return 0", "return 1");
    repo.write("meter.py", &after);
    repo.commit("after");
    let output = tempfile::tempdir().unwrap();
    let process = analyze(
        &repo,
        output.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        process.status.success(),
        "{}",
        String::from_utf8_lossy(&process.stderr)
    );
    let data = report(output.path());
    let entry = |symbol: &str| {
        let found = (data["explorations"].as_array().unwrap().iter())
            .find(|entry| entry["entry"] == symbol);
        found.expect("entry is recorded").clone()
    };
    // Both attributes get one value: only the constructor may set them, so
    // the changed `return` is never reached.
    let coupled = entry("meter.Coupled.charge");
    assert!(coupled["counts"]["same"].as_u64().unwrap() > 0, "{coupled}");
    assert_eq!(coupled["counts"]["output_changed"], 0, "{coupled}");
    for case in coupled["cases"].as_array().unwrap() {
        let made = case["inputs"]["self"]["json"].as_str().unwrap();
        assert!(made.starts_with(r#"{"new":"meter.Coupled""#), "{case}");
    }
    // What `backend.read()` gives is asked for, never made up.
    let unproven = entry("meter.Unproven.charge");
    for case in unproven["cases"].as_array().into_iter().flatten() {
        let made = case["inputs"]["self"]["json"].as_str().unwrap();
        assert!(!made.contains("\"a\""), "{case}");
    }
}

#[test]
fn explore_keeps_observed_branches_when_returns_are_not_comparable() {
    let repo = Repo::new();
    // A lambda: Explore calls the defs a function returns, not lambdas.
    let code = r#"def chooser(flag: bool):
    if flag:
        n = 1
    else:
        n = 2
    return lambda: 0
"#;
    repo.write("m.py", code);
    let base = repo.commit("before");
    // The lambda changes too: the returned functions run different code.
    repo.write(
        "m.py",
        &code
            .replace("if flag:", "if not flag:")
            .replace("lambda: 0", "lambda: 1"),
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", &base, "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entry"] == "m.chooser")
        .unwrap();
    assert_eq!(
        entry["counts"]["outside_changed"], 2,
        "the returned functions run different code"
    );
    assert_eq!(
        entry["counts"]["branch_changed"], 2,
        "both branch changes were observed"
    );
}

#[test]
fn explore_preserves_literal_bool_construction_in_receiver_fields() {
    let repo = Repo::new();
    let before = r#"
class Fixed:
    def __init__(self):
        self.flag = bool(0)

    def charge(self):
        if self.flag:
            return 10
        return 0
"#;
    repo.write("meter.py", before);
    repo.commit("before");
    repo.write("meter.py", &before.replace("return 10", "return 11"));
    repo.commit("after");
    let output = tempfile::tempdir().unwrap();
    let process = analyze(
        &repo,
        output.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        process.status.success(),
        "{}",
        String::from_utf8_lossy(&process.stderr)
    );
    let data = report(output.path());
    let entry = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entry"] == "meter.Fixed.charge")
        .expect("entry is recorded");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
    assert_eq!(entry["cases"].as_array().unwrap().len(), 1, "{entry}");
}

#[test]
fn explore_does_not_stub_over_a_new_project_function() {
    let repo = Repo::new();
    repo.write(
        "m.py",
        "from inspect import cleandoc\n\ndef caller() -> str:\n    return cleandoc('hello')\n",
    );
    let base = repo.commit("before");
    repo.write(
        "inspect.py",
        "def cleandoc(s: str) -> str:\n    return 'local'\n",
    );
    repo.commit("after");
    let scenario = repo.path().join("translation.json");
    std::fs::write(
        &scenario,
        r#"{
        "scenario_version":"0.1", "id":"translation", "entry":"m.caller",
        "stubs":{"inspect.cleandoc":"stub"}
    }"#,
    )
    .unwrap();
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &[
            "--base",
            &base,
            "--explore",
            "--no-html",
            "--scenario",
            scenario.to_str().unwrap(),
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["entry"] == "m.caller")
        .unwrap();
    let cases = entry["cases"].as_array().unwrap();
    assert!(
        cases.iter().any(|case| {
            case["after"]["result"]["text"] == "local"
                && case["before"]["result"]["symbol"] == "<external>.inspect.cleandoc('hello')#1"
                && case["stubs"]["?inspect.cleandoc()#1 == 'local'"]["repr"] == "False"
                && case["output_changed"] == true
        }),
        "{entry}"
    );
}

/// Parameters used through their attributes get synthesized objects with
/// exactly those attributes, also when they are only passed on to a helper,
/// and `=None` parameters try None too. The change behind them is found.
#[test]
fn exploration_synthesizes_objects_for_attribute_parameters() {
    let before = "def render(config, value):\n    if config.verbose:\n        return f\"{config.prefix}{value}\"\n    if value > config.limit:\n        return \"big\"\n    return str(value)\n\n\ndef wrapper(cfg, n):\n    return render(cfg, n) + \"!\"\n\n\ndef optional(n, opts=None):\n    if opts is None:\n        return n\n    return n * opts.factor\n";
    let after = before
        .replace("value > config.limit", "value >= config.limit")
        .replace("n * opts.factor", "n + opts.factor");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"].as_array().unwrap();
    let get = |n: &str| {
        ex.iter()
            .find(|e| e["entry"] == n)
            .unwrap_or_else(|| panic!("{n}"))
    };
    for entry in ["m.render", "m.wrapper", "m.optional"] {
        let e = get(entry);
        assert!(e["skipped"].is_null(), "{e:#}");
        assert!(
            e["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}: {e:#}"
        );
    }
    let dims: Vec<&str> = get("m.wrapper")["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(
        dims.contains(&"cfg.limit") && dims.contains(&"cfg.verbose"),
        "{dims:?}"
    );
    let case = get("m.render")["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap();
    assert!(
        case["inputs"]["config"]["repr"]
            .as_str()
            .unwrap()
            .starts_with("<config: "),
        "{case:#}"
    );
}

/// A nested function is explored through its enclosing function, names from
/// `from x import *` resolve, and values that refer to themselves do not
/// overflow the stack.
#[test]
fn nested_functions_star_imports_and_cyclic_values() {
    let repo = Repo::new();
    repo.write(
        "consts.py",
        "__all__ = [\"LIMIT\"]\nLIMIT = 10\n_HIDDEN = 1\n",
    );
    let before = "from consts import *\n\n\ndef outer(x: int) -> int:\n    def inner(y):\n        return y + LIMIT\n    return inner(x)\n\n\ndef cycle(x: int):\n    a = [x]\n    a.append(a)\n    return a\n";
    repo.write("m.py", before);
    repo.commit("before");
    repo.write(
        "m.py",
        &before
            .replace("y + LIMIT", "y - LIMIT")
            .replace("a = [x]", "a = [x, 1]"),
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"].as_array().unwrap();
    let get = |n: &str| ex.iter().find(|e| e["entry"] == n);
    if let Some(inner) = get("m.outer.inner") {
        assert!(
            inner["skipped"]
                .as_str()
                .unwrap()
                .contains("explored through m.outer"),
            "{inner:#}"
        );
    }
    let outer = get("m.outer").unwrap();
    assert!(
        outer["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{outer:#}"
    );
    let cycle = get("m.cycle").unwrap();
    assert!(cycle["skipped"].is_null(), "{cycle:#}");
}

/// super(), explicit base calls, annotated attributes, ABCMeta, builtin
/// classes and aliases as values, and print, against CPython.
#[test]
fn classes_super_and_builtin_values_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"import abc
import sys

text_type = str


class Base(metaclass=abc.ABCMeta):
    def __init__(self, scale):
        self.scale: int = scale
        self.label: str
        self.items = []

    def describe(self, x):
        return f"{self.label}:{x * self.scale}"


class Child(Base):
    def __init__(self, scale, label):
        super().__init__(scale)
        self.label = label

    def describe(self, x):
        return "child " + super().describe(x + 1)


class Legacy(Base):
    def __init__(self, scale):
        Base.__init__(self, scale * 2)
        self.label = "legacy"


class Plain:
    def __init__(self):
        super().__init__()
        self.ok = True


def use_child(x):
    c = Child(3, "c")
    return c.describe(x), c.scale, c.items


def use_legacy(x):
    return Legacy(x).describe(1)


def use_plain(x):
    return Plain().ok and x


def builtin_values(x):
    kinds = (bytes, bytearray)
    print("debug", x, sep="-", file=sys.stderr)
    return isinstance(x, kinds), isinstance(x, text_type), isinstance(x, (ValueError, int))


def annotated(x):
    total: int
    d = {}
    d["k"]: int = x * 2
    return d
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("use_child", serde_json::json!([4])),
        ("use_legacy", serde_json::json!([5])),
        ("use_plain", serde_json::json!([7])),
        ("builtin_values", serde_json::json!(["s"])),
        ("builtin_values", serde_json::json!([3])),
        ("annotated", serde_json::json!([2])),
    ];
    differential(module, &cases, &|_| vec!["x"]);
}

/// Exception classes of the analyzed code: hierarchy in except clauses,
/// super().__init__(message) and args, against CPython.
#[test]
fn exception_classes_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("python3 not available; skipping");
        return;
    }
    let module = r#"class AppError(Exception):
    pass


class ParseError(AppError, ):
    def __init__(self, text, pos):
        super().__init__(f"bad {text} at {pos}")
        self.pos = pos


class LimitError(ValueError):
    pass


def parse(x):
    if x < 0:
        raise ParseError("neg", x)
    if x > 100:
        raise LimitError("too big")
    return x * 2


def safe(x):
    try:
        return parse(x)
    except AppError:
        return "app"
    except ValueError:
        return "value"


def make(x):
    e = ParseError("t", x)
    return e.pos, e.args, isinstance(e, ParseError)


def plain(x):
    e = LimitError("a", x)
    return e.args
"#;
    let cases: Vec<(&str, Value)> = vec![
        ("safe", serde_json::json!([-1])),
        ("safe", serde_json::json!([500])),
        ("safe", serde_json::json!([3])),
        ("make", serde_json::json!([7])),
        ("plain", serde_json::json!([2])),
    ];
    differential(module, &cases, &|_| vec!["x"]);
}

/// Every `tests/batteries/*.py` module lists `CASES = [(function, [args])]`;
/// each case must give the same value or exception as CPython.
#[test]
fn batteries_match_cpython() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/batteries");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "py"))
        .collect();
    files.sort();
    assert!(!files.is_empty());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let one = || {
        let mut wrong = Vec::new();
        while let Some(file) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            let name = file.file_stem().unwrap().to_string_lossy();
            wrong.extend(
                battery_file(file)
                    .into_iter()
                    .map(|w| format!("{name}: {w}")),
            );
        }
        wrong
    };
    let wrong: Vec<String> = std::thread::scope(|scope| {
        let all: Vec<_> = (0..4).map(|_| scope.spawn(one)).collect();
        all.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `tests/batteries/unfinished`: functions that call one the evaluator
/// cannot run to the end. What it still shows as known afterwards has to be
/// what CPython gives; the number of cases it leaves unknown may not grow.
#[test]
fn values_after_unfinished_calls_match_cpython() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/batteries/unfinished/state_after_stops.py");
    let (unknown, wrong): (Vec<String>, Vec<String>) = battery_file(&file)
        .into_iter()
        .partition(|w| w.contains(": \"UNKNOWN\" "));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(unknown.len() <= 407, "{} cases are unknown", unknown.len());
}

/// The cases of one file of `tests/batteries` whose outcome is not the one
/// CPython has.
fn battery_file(file: &Path) -> Vec<String> {
    let (module, params, cases) = read_battery(file);
    battery(&module, &cases, &|e| params[e].clone())
}

/// Methods of a class defined in a function run through that function.
#[test]
fn methods_without_a_case_of_their_own_say_what_runs_them() {
    let before = "def make(n):\n    class Handler:\n        def size(self):\n            return n\n\n    return Handler().size()\n\n\nclass Box:\n    @property\n    def side(self):\n        return self._side\n\n    @side.setter\n    def side(self, value):\n        self._side = value\n\n    @side.deleter\n    def side(self):\n        self._side = 0\n\n\ndef put(n):\n    b = Box()\n    b.side = n\n    del b.side\n    return b.side\n";
    let after = before
        .replace("return n\n\n    return", "return n + 1\n\n    return")
        .replace("self._side = 0", "self._side = 1");
    let out = explore_ok(before, &after);
    let why = |entry: &str| explored(out.path(), entry)["skipped"].to_string();
    assert!(
        why("m.make.Handler.size")
            .contains("a method of a class defined in a function: explored through m.make"),
        "{}",
        why("m.make.Handler.size")
    );
    for entry in ["m.make", "m.put"] {
        let changed = &explored(out.path(), entry)["counts"]["output_changed"];
        assert_ne!(changed, 0, "{entry}");
    }
}

/// `tests/batteries/third_party`: modules that need packages. The answers
/// of CPython are saved next to them, so that the packages are needed only
/// to write them again (`RIPPLEDIFF_SAVE_ANSWERS=1`).
#[test]
fn batteries_with_packages_match_saved_answers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/batteries/third_party");
    let mut wrong = Vec::new();
    for file in std::fs::read_dir(&dir).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_none_or(|e| e != "py") {
            continue;
        }
        let (module, params, cases) = read_battery(&file);
        let saved = file.with_extension("json");
        if std::env::var_os("RIPPLEDIFF_SAVE_ANSWERS").is_some() {
            let answers = cpython_answers(&module, &cases);
            let lines: Vec<String> = answers
                .iter()
                .map(|a| serde_json::to_string(a).unwrap())
                .collect();
            std::fs::write(&saved, format!("[\n{}\n]\n", lines.join(",\n"))).unwrap();
        }
        let wants = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        let name = file.file_stem().unwrap().to_string_lossy();
        wrong.extend(
            battery_with(&module, &cases, &|e| params[e].clone(), wants)
                .into_iter()
                .map(|w| format!("{name}: {w}")),
        );
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The parameters of each function.
type Params = std::collections::HashMap<String, Vec<&'static str>>;

/// The text of a battery, the parameters of its functions and its cases.
fn read_battery(file: &Path) -> (String, Params, Vec<(&'static str, Value)>) {
    let module = std::fs::read_to_string(file).unwrap();
    let meta = Command::new("python3")
            .args(["-I", "-c"])
            .arg("import ast, json, sys\nt = ast.parse(open(sys.argv[1]).read())\nparams = {f.name: [a.arg for a in f.args.args] for f in t.body if isinstance(f, (ast.FunctionDef, ast.AsyncFunctionDef))}\ncases = next(ast.literal_eval(s.value) for s in t.body if isinstance(s, ast.Assign) and getattr(s.targets[0], 'id', None) == 'CASES')\nprint(json.dumps([params, cases]))")
            .arg(file)
            .output()
            .unwrap();
    let meta: Value =
        serde_json::from_slice(&meta.stdout).unwrap_or_else(|_| panic!("{}", file.display()));
    let params: Params = meta[0]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            let names = v
                .as_array()
                .unwrap()
                .iter()
                .map(|n| &*String::leak(n.as_str().unwrap().to_owned()))
                .collect();
            (k.clone(), names)
        })
        .collect();
    let cases = meta[1]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                &*String::leak(c[0].as_str().unwrap().to_owned()),
                c[1].clone(),
            )
        })
        .collect();
    (module, params, cases)
}

/// What CPython gives for each case: `VALUE`, the type and the text of the
/// value, or `ERROR` and the type of the exception.
fn cpython_answers(module: &str, cases: &[(&str, Value)]) -> Vec<Vec<String>> {
    let out = tempfile::tempdir().unwrap();
    std::fs::write(out.path().join("m.py"), module).unwrap();
    let calls: Vec<Value> = cases
        .iter()
        .map(|(e, a)| serde_json::json!([e, a]))
        .collect();
    std::fs::write(
        out.path().join("cases.json"),
        serde_json::to_string(&calls).unwrap(),
    )
    .unwrap();
    let script = r#"
import asyncio, decimal, enum, inspect, json, re, sys, warnings
warnings.simplefilter("ignore")
sys.path.insert(0, sys.argv[1])
import m
def conv(a):
    if isinstance(a, dict):
        if list(a) == ['int']:
            return int(a['int'])
        if list(a) == ['decimal']:
            return decimal.Decimal(a['decimal'])
        if list(a) == ['tuple']:
            return tuple(conv(x) for x in a['tuple'])
        return {k: conv(v) for k, v in a.items()}
    if isinstance(a, list):
        return [conv(x) for x in a]
    return a
out = []
for entry, args in json.load(open(sys.argv[2])):
    try:
        r = getattr(m, entry)(*[conv(a) for a in args])
        # An async entry runs as an event loop would run it.
        if inspect.iscoroutine(r):
            r = asyncio.run(r)
        t = 'enum' if isinstance(r, enum.Enum) else 'object' if type(r).__module__ == 'm' else 'decimal' if type(r).__name__ == 'Decimal' else type(r).__name__
        out.append(['VALUE', t, re.sub(r' at 0x[0-9a-f]+', '', repr(r))])
    except Exception as e:
        out.append(['ERROR', type(e).__name__, ''])
print(json.dumps(out))
"#;
    let py = Command::new("python3")
        .arg("-I")
        .arg("-c")
        .arg(script)
        .arg(out.path())
        .arg(out.path().join("cases.json"))
        .output()
        .unwrap();
    serde_json::from_slice(&py.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&py.stderr)))
}

/// Like `differential`, with one CPython process for all cases.
fn battery(
    module: &str,
    cases: &[(&str, Value)],
    params: &dyn Fn(&str) -> Vec<&'static str>,
) -> Vec<String> {
    let wants = cpython_answers(module, cases);
    battery_with(module, cases, params, wants)
}

/// The cases whose outcome is not the wanted one.
fn battery_with(
    module: &str,
    cases: &[(&str, Value)],
    params: &dyn Fn(&str) -> Vec<&'static str>,
    wants: Vec<Vec<String>>,
) -> Vec<String> {
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for (i, (entry, args)) in cases.iter().enumerate() {
        let inputs: serde_json::Map<String, Value> = params(entry)
            .iter()
            .zip(args.as_array().unwrap())
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        files.push(write_scenario(out.path(), &format!("c{i}.json"), &serde_json::json!({"scenario_version": "0.1", "id": format!("c{i}"), "entry": format!("m.{entry}"), "inputs": inputs})));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    assert_eq!(wants.len(), cases.len());
    let mut wrong = Vec::new();
    for (i, ((entry, args), want)) in cases.iter().zip(wants).enumerate() {
        let run = &r["scenario_runs"][i]["after"];
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let (ty, repr) = (&run["result"]["type"], &run["result"]["repr"]);
        let reason = text(&run["reason"]);
        let matches = if want[0] == "VALUE" {
            run["status"] == "VALUE" && *ty == want[1].as_str() && *repr == want[2].as_str()
        } else {
            run["status"] == "ERROR"
                && ["", "m.", "json.decoder."]
                    .iter()
                    .any(|module| reason.starts_with(&format!("{module}{}", want[1])))
        };
        if !matches {
            let got = format!("{} {} {} {reason}", run["status"], ty, repr);
            wrong.push(format!("{entry}{args}: {got}\n    CPython: {want:?}"));
        }
    }
    wrong
}

/// Explore reads many annotation forms (Optional, unions, aliases,
/// containers, Literal, Enum, records, Decimal, dates, string annotations)
/// and finds the changed output of every function.
#[test]
fn exploration_covers_annotation_forms() {
    let before = include_str!("explore/annotations_before.py");
    let after = include_str!("explore/annotations_after.py");
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"].as_array().unwrap();
    assert_eq!(ex.len(), 12, "{ex:#?}");
    for e in ex {
        let entry = e["entry"].as_str().unwrap();
        assert!(e["skipped"].is_null(), "{e:#}");
        assert!(
            e["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}: {e:#}"
        );
        assert_eq!(e["counts"]["unknown"], 0, "{entry}: {e:#}");
    }
}

/// Explore enters dataclass methods (fields of `self`), static methods,
/// classmethods (`cls` is the class) and methods of plain classes (built by
/// the constructor), and says why it skips the others.
#[test]
fn exploration_covers_method_kinds() {
    let before = include_str!("explore/methods_before.py");
    let after = include_str!("explore/methods_after.py");
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"].as_array().unwrap();
    let get = |n: &str| {
        ex.iter()
            .find(|e| e["entry"] == n)
            .unwrap_or_else(|| panic!("{n}: {ex:#?}"))
    };
    for entry in [
        "m.Cart.price",
        "m.Order.empty",
        "m.Order.tax",
        "m.Order.unit",
        "m.Remote.fetch",
        "m.uses_legacy",
    ] {
        let e = get(entry);
        assert!(e["skipped"].is_null(), "{e:#}");
        assert!(
            e["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}: {e:#}"
        );
        assert_eq!(e["counts"]["unknown"], 0, "{entry}: {e:#}");
    }
    let dims: Vec<&str> = get("m.Cart.price")["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        dims,
        ["self.limit", "self.discount", "self.label", "amount"]
    );
    assert!(
        get("m.Count.up")["skipped"]
            .as_str()
            .unwrap()
            .contains("base class int")
    );
    assert!(
        get("m.legacy")["skipped"]
            .as_str()
            .unwrap()
            .starts_with("removed by this change")
    );
}

/// A callee that stops at an unknown value leaves the caller's objects known
/// when it cannot change them from where it stopped on, and unknown when it
/// may.
#[test]
fn callees_that_stop_keep_objects_they_cannot_change() {
    let module = r#"import os


def peek(d, key):
    if os.getcwd() == "/":
        return d.get(key)
    return len(d)


def fill(d):
    if os.getcwd() == "/":
        d["root"] = True
    d["done"] = True


class Box:
    def __init__(self, items):
        self.items = items

    def describe(self):
        if os.getcwd() == "/":
            return "root"
        return str(len(self.items))

    def add(self, x):
        if os.getcwd() == "/":
            self.items.append(x)


def reads(n):
    d = {"a": n}
    peek(d, "a")
    return d


def writes(n):
    d = {"a": n}
    fill(d)
    return d


def method_reads(n):
    b = Box([n])
    b.describe()
    return b.items


def method_writes(n):
    b = Box([n])
    b.add(5)
    return b.items


def prepare(d):
    d["seen"] = True
    if os.getcwd() == "/":
        return 1
    return 2


def fill_in_loop(d):
    for k in ["x", "y"]:
        if os.getcwd() == "/":
            break
        d[k] = 1


def writes_before_stop(n):
    d = {"a": n}
    prepare(d)
    return d


def writes_in_loop(n):
    d = {"a": n}
    fill_in_loop(d)
    return d


def writes_then_ignores(n):
    d = {"a": n}
    fill(d)
    b = Box([n])
    b.add(5)
    return n + 1


def writes_then_reads(n):
    d = {"a": n}
    fill(d)
    return len(d)


def writes_then_reads_other_name(n):
    items = [n]
    d = {"a": items}
    fill(d)
    return items


def writes_then_branches(n):
    d = {"a": n}
    fill(d)
    if d:
        return 1
    return 2


class Holder:
    def __init__(self, n):
        self.items = []
        self.cache = {}
        self.size = n
        if os.getcwd() == "/":
            self.items.append(n)

    def add(self, x):
        if os.getcwd() == "/":
            self.items.append(x)
        self.cache[x] = 1


def holder_size(n):
    h = Holder(n)
    h.add(2)
    return h.size


def holder_items(n):
    h = Holder(n)
    return h.items
"#;
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for (i, entry) in [
        "reads",
        "writes",
        "method_reads",
        "method_writes",
        "writes_before_stop",
        "writes_in_loop",
        "writes_then_ignores",
        "writes_then_reads",
        "writes_then_reads_other_name",
        "writes_then_branches",
        "holder_size",
        "holder_items",
    ]
    .iter()
    .enumerate()
    {
        files.push(write_scenario(
            out.path(),
            &format!("c{i}.json"),
            &serde_json::json!({"scenario_version": "0.1", "id": format!("c{i}"), "entry": format!("m.{entry}"), "inputs": {"n": 1}}),
        ));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let runs = r["scenario_runs"].as_array().unwrap();
    let status = |i: usize| runs[i]["after"]["status"].as_str().unwrap().to_owned();
    assert_eq!(status(0), "VALUE", "{:#}", runs[0]);
    assert_eq!(runs[0]["after"]["result"]["repr"], "{'a': 1}");
    assert_eq!(status(1), "UNKNOWN", "{:#}", runs[1]);
    assert_eq!(status(2), "VALUE", "{:#}", runs[2]);
    assert_eq!(runs[2]["after"]["result"]["repr"], "[1]");
    assert_eq!(status(3), "UNKNOWN", "{:#}", runs[3]);
    // Changes made before the stop are known; only later ones count, and a
    // loop around the stop runs again.
    assert_eq!(status(4), "VALUE", "{:#}", runs[4]);
    assert_eq!(runs[4]["after"]["result"]["repr"], "{'a': 1, 'seen': True}");
    assert_eq!(status(5), "UNKNOWN", "{:#}", runs[5]);
    // The caller goes on with them unknown, and stops only where it reads
    // one (through any name) or returns it.
    for i in [1, 5] {
        let reason = runs[i]["after"]["reason"].as_str().unwrap_or_default();
        assert!(
            reason.contains("after receiving a mutable object"),
            "{:#}",
            runs[i]
        );
    }
    assert_eq!(status(6), "VALUE", "{:#}", runs[6]);
    assert_eq!(runs[6]["after"]["result"]["repr"], "2");
    for (i, run) in runs.iter().enumerate().take(10).skip(7) {
        assert_eq!(status(i), "UNKNOWN", "{run:#}");
        let reason = run["after"]["reason"].as_str().unwrap_or_default();
        assert!(
            reason.contains("after receiving a mutable object"),
            "{run:#}"
        );
    }
    // A callee (or `__init__`) that may change only the objects attributes
    // hold (`self.items.append(x)`) leaves the object's other attributes
    // known; those objects are unknown.
    assert_eq!(status(10), "VALUE", "{:#}", runs[10]);
    assert_eq!(runs[10]["after"]["result"]["repr"], "1");
    assert_eq!(status(11), "UNKNOWN", "{:#}", runs[11]);
}

/// Explore takes inputs from the repository itself: literal arguments of
/// calls in tests (outside the source root too, with pytest parametrize
/// rows), types from defaults and samples, and dicts shaped like the code
/// reads them. Changes visible only at those inputs are found.
#[test]
fn exploration_uses_test_inputs_and_dict_shapes() {
    let repo = Repo::new();
    repo.write(
        "src/pkg/__init__.py",
        "from .core import slug, classify, describe\n",
    );
    let core = "def slug(text):\n    return \"-\".join(text.lower().split())\n\n\ndef classify(code, region=\"eu\"):\n    if code >= 500:\n        return \"server\"\n    if code >= 400:\n        return \"client\"\n    return \"ok\"\n\n\ndef describe(user):\n    name = user[\"name\"].title()\n    if user.get(\"age\", 0) >= 18:\n        return f\"{name} (adult)\"\n    return name\n";
    repo.write("src/pkg/core.py", core);
    repo.write(
        "tests/test_core.py",
        "import pytest\nfrom pkg import slug, classify\n\n\ndef test_slug():\n    assert slug(\"Hello  World\") == \"hello-world\"\n\n\n@pytest.mark.parametrize(\"code, expected\", [(404, \"client\"), pytest.param(503, \"server\", id=\"s\")])\ndef test_classify(code, expected):\n    assert classify(code) == expected\n\n\ndef test_region():\n    assert classify(200, region=\"us\") == \"ok\"\n",
    );
    repo.commit("before");
    repo.write(
        "src/pkg/core.py",
        &core
            .replace(".split())", ".split(\" \"))")
            .replace("code >= 400", "code > 404")
            .replace(">= 18", "> 18"),
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--source-root",
            "src",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"].as_array().unwrap();
    let get = |n: &str| {
        ex.iter()
            .find(|e| e["entry"] == n)
            .unwrap_or_else(|| panic!("{n}"))
    };
    let values = |e: &Value, dim: &str| -> Vec<String> {
        e["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == dim)
            .unwrap()["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["repr"].as_str().unwrap().to_owned())
            .collect()
    };
    let changed = |e: &Value| -> Vec<String> {
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["output_changed"] == true)
            .map(|c| c["inputs"].to_string())
            .collect()
    };
    // Test inputs come first; the str default makes region generate strs.
    let classify = get("pkg.core.classify");
    assert_eq!(values(classify, "code")[..2], ["404", "503"]);
    assert!(
        values(classify, "region")
            .iter()
            .all(|v| v.starts_with('\'')),
        "{classify:#}"
    );
    assert!(values(classify, "region").contains(&"'us'".to_owned()));
    assert!(
        changed(classify).iter().any(|c| c.contains("\"404\"")),
        "{classify:#}"
    );
    let slug = get("pkg.core.slug");
    assert_eq!(values(slug, "text")[0], "'Hello  World'");
    assert!(
        changed(slug).iter().any(|c| c.contains("Hello  World")),
        "{slug:#}"
    );
    // A dict read by key: those keys, with the compared boundary.
    let describe = get("pkg.core.describe");
    let users = values(describe, "user");
    assert!(
        users[0].contains("'name'") && users[0].contains("'age': 18"),
        "{users:?}"
    );
    assert!(users.contains(&"{}".to_owned()));
    assert!(!changed(describe).is_empty(), "{describe:#}");
}

/// Differential fuzzing smoke run (scripts/fuzz): random functions over
/// ints, floats, strs, lists and dicts give CPython's value or exception,
/// or UNKNOWN. Wider runs: see scripts/fuzz/gen.py.
#[test]
fn fuzzed_functions_match_cpython() {
    if Command::new("python3").arg("--version").output().is_err() {
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp = tempfile::tempdir().unwrap();
    for seed in ["11", "29"] {
        let generated = Command::new("python3")
            .arg("-I")
            .arg(root.join("scripts/fuzz/gen.py"))
            .args([seed, "60"])
            .output()
            .unwrap();
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        let module = tmp.path().join(format!("m{seed}.py"));
        std::fs::write(&module, &generated.stdout).unwrap();
        let run = Command::new("python3")
            .arg("-I")
            .arg(root.join("scripts/fuzz/run.py"))
            .arg(env!("CARGO_BIN_EXE_ripplediff"))
            .arg(&module)
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&run.stdout);
        let last: Value = serde_json::from_str(out.lines().last().unwrap_or("{}"))
            .unwrap_or_else(|_| panic!("{out}\n{}", String::from_utf8_lossy(&run.stderr)));
        assert_eq!(last["mismatch"], 0, "seed {seed}:\n{out}");
        assert!(last["same"].as_u64().unwrap() > 120, "seed {seed}: {out}");
    }
}

#[test]
fn exploration_tries_bytes_values() {
    // A parameter used with `.decode()` (or annotated `bytes`) is explored
    // with bytes: the code's own bytes literals, ASCII, UTF-8 and invalid
    // UTF-8; decode errors follow CPython, and a result that is bytes
    // round-trips through scenario JSON.
    let before = "BOM = b\"\\xef\\xbb\\xbf\"\n\n\ndef text_of(data):\n    if data.startswith(BOM):\n        data = data[3:]\n    try:\n        return data.decode(\"utf-8\")\n    except UnicodeDecodeError as e:\n        return e.reason\n\n\ndef body(raw: bytes):\n    return raw.strip()\n";
    let after = before
        .replace("return e.reason", "return data.decode(\"latin-1\")")
        .replace("raw.strip()", "raw.strip().lower()");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    for entry in ["m.text_of", "m.body"] {
        let ex = r["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == entry)
            .unwrap();
        assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
        assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
        assert!(
            ex["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{ex:#}"
        );
        let inputs: Vec<&str> = ex["cases"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["inputs"].as_object().unwrap().values())
            .map(|v| v["type"].as_str().unwrap())
            .collect();
        assert!(inputs.iter().all(|t| *t == "bytes"), "{inputs:?}");
    }
    let text = serde_json::to_string(&r).unwrap();
    assert!(text.contains("invalid start byte"), "decode error reason");
}

#[test]
fn exploration_varies_sys_argv() {
    // `sys.argv` is the command line: Explore tries a few lists as a stub,
    // one list for the whole run, so a function reading it is decided.
    let before = "import sys\n\n\ndef main(argv=None):\n    args = argv if argv is not None else sys.argv[1:]\n    if not args:\n        return 'usage'\n    return 'file ' + args[0]\n";
    let after = before.replace("'file '", "'path '");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.main")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
    assert!(
        ex["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "sys.argv"),
        "{ex:#}"
    );
}

#[test]
fn exploration_varies_working_directory_for_abspath() {
    // `os.path.abspath` of a relative path reads the working directory:
    // Explore stubs `os.getcwd`, so the function is decided.
    let before = "import os\n\n\ndef where(p):\n    full = os.path.abspath(p)\n    return full.split('/')[-1]\n";
    let after = before.replace("[-1]", "[-1].upper()");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.where")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn exploration_builds_abstract_receivers_from_a_subclass() {
    // A method of an abstract class runs on the nearest concrete subclass
    // that inherits it: CPython cannot build the abstract class.
    let before = "from abc import ABC, abstractmethod\n\n\nclass Base(ABC):\n    def __init__(self, n):\n        self.n = n\n\n    @abstractmethod\n    def unit(self):\n        pass\n\n    def label(self, k):\n        return str(self.n * k) + self.unit()\n\n\nclass Meters(Base):\n    def unit(self):\n        return 'm'\n";
    let after = before.replace("self.n * k", "self.n + k");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.Base.label")
        .unwrap();
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn exploration_types_constructor_parameters_from_attribute_use() {
    // `self.opts = opts` in `__init__` and `self.opts.get(...)` in a method:
    // Explore builds `opts` as a dict, not a str.
    let before = "class Conf:\n    def __init__(self, opts):\n        self.opts = opts\n\n    def width(self):\n        return self.opts.get('width', 80)\n";
    let after = before.replace("80", "100");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.Conf.width")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn exploration_follows_constructor_parameters_handed_on() {
    // `resolver` goes to `super().__init__`, which calls `resolver.resolve`;
    // `log` defaults to `Options()` and goes to `Logger`, which reads
    // `options.align`. Numbers for either would only make the constructor
    // raise: Explore passes an outside object and keeps the default.
    let before = "class Options:\n    def __init__(self, align=1):\n        self.align = align\n\n\nclass Logger:\n    def __init__(self, options):\n        self.width = options.align\n\n\nclass Base:\n    def __init__(self, resolver):\n        self.target = resolver.resolve(self)\n\n\nclass Op(Base):\n    def __init__(self, resolver, log=Options()):\n        super().__init__(resolver)\n        self.log = Logger(log)\n\n    def pad(self, n):\n        return n + self.log.width\n";
    let after = before.replace("n + self.log.width", "n * self.log.width");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.Op.pad")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert_eq!(ex["counts"]["same_error"], 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn module_name_and_file_are_known() {
    // `__name__` is the module's name, `__file__` its path under
    // `/checkout`, and `__package__` its package ("" at the top).
    let before = "import os\n\n\ndef where(k):\n    return __name__, os.path.basename(__file__), __package__, k\n";
    let after = before.replace(", k\n", ", k + 1\n");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.where")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(text.contains("('m', 'm.py', '', "), "{ex:#}");
}

#[test]
fn exploration_compares_returned_functions_by_code() {
    // A returned closure is never `==` across versions, but it behaves the
    // same when the code it can run is unchanged and what it captured is
    // equal; one that calls changed code is named as different.
    let before = "def helper(x):\n    return x * 2\n\n\ndef label(p):\n    return 'n' if p > 0 else 'z'\n\n\ndef make(p):\n    tag = label(p)\n    return tag, (lambda x: helper(x) + p)\n\n\ndef make2(p):\n    return lambda x: label(x) + str(p)\n";
    let after = before.replace("p > 0", "p >= 0");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let find = |entry: &str| {
        r["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == entry)
            .unwrap()
            .clone()
    };
    let ex = find("m.make");
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
    let ex = find("m.make2");
    assert_eq!(ex["counts"]["same"], 0, "{ex:#}");
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert_eq!(
        ex["cases"][0]["difference"], "returns code that changed: label",
        "{ex:#}"
    );
}

#[test]
fn returned_functions_are_called_with_generated_inputs() {
    // A factory or decorator whose returned function changed: each case
    // calls what it returned with the returned function's own generated
    // inputs (two levels for a decorator factory), and the case compares
    // what that call gives.
    let before = "def make_scaler(factor, offset=0):\n    def scale(x):\n        return x * factor + offset\n    return scale\n\n\ndef retry(times):\n    def deco(func):\n        def wrapper(n):\n            return n * times\n        return wrapper\n    return deco\n";
    let after = before
        .replace(
            "        return x * factor + offset",
            "        if x < 0:\n            return 0\n        return x * factor + offset",
        )
        .replace("return n * times", "return n * times * 2");
    let out = explore_ok(before, &after);
    let ex = explored(out.path(), "m.make_scaler");
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
    let cases = ex["cases"].as_array().unwrap();
    let changed = cases
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap_or_else(|| panic!("a changed case: {ex:#}"));
    let x = &changed["then_call"][0]["x"]["repr"];
    assert!(x.as_str().unwrap().starts_with('-'), "{changed:#}");
    assert_eq!(changed["after"]["result"]["repr"], "0", "{changed:#}");
    let ex = explored(out.path(), "m.retry");
    let calls = ex["cases"][0]["then_call"].as_array().unwrap();
    assert_eq!(calls.len(), 2, "{ex:#}");
    assert!(calls[1].get("n").is_some(), "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
    // The returned functions are explored through their makers.
    for nested in [
        "m.make_scaler.scale",
        "m.retry.deco",
        "m.retry.deco.wrapper",
    ] {
        let ex = explored(out.path(), nested);
        assert!(
            ex["skipped"]
                .as_str()
                .is_some_and(|s| s.starts_with("a nested function: explored through")),
            "{ex:#}"
        );
    }
}

#[test]
fn scenarios_call_what_the_entry_returns() {
    let before = "def make_sum(k):\n    def add(first, *nums, **kw):\n        return first + sum(nums) + k + kw.get('extra', 0)\n    return add\n";
    let after = before.replace("+ k +", "+ 2 * k +");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "s.json",
        &serde_json::json!({
            "scenario_version": "0.1",
            "id": "s",
            "entry": "m.make_sum",
            "inputs": {"k": 10},
            "then_call": [{"inputs": {"first": 1, "nums": [2, 3], "kw": {"extra": 100}}}]
        }),
    );
    let (o, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let run = &r["scenario_runs"][0];
    assert_eq!(run["before"]["result"]["repr"], "116", "{run:#}");
    assert_eq!(run["after"]["result"]["repr"], "126", "{run:#}");
    // A missing input raises the TypeError the call would.
    let s = write_scenario(
        out.path(),
        "t.json",
        &serde_json::json!({
            "scenario_version": "0.1",
            "id": "t",
            "entry": "m.make_sum",
            "inputs": {"k": 10},
            "then_call": [{"inputs": {}}]
        }),
    );
    let (o, r) = run_scenarios(&repo, &out.path().join("t"), &[s]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let run = &r["scenario_runs"][0];
    assert_eq!(run["after"]["status"], "ERROR", "{run:#}");
    assert!(
        run["after"]["reason"]
            .as_str()
            .unwrap()
            .starts_with("TypeError"),
        "{run:#}"
    );
}

#[test]
fn six_compat_calls_are_computed() {
    // Expected value from CPython with six 1.17 (the full battery is
    // tests/batteries/third_party/six_compat.py).
    let module = "import six\n\n\ndef run(i):\n    d = {'a': i}\n    return [six.ensure_binary('h\\xe9'), six.ensure_str(b'x'), isinstance('s', six.string_types), six.PY3, sorted(six.iteritems(d))]\n";
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "c.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "c", "entry": "m.run", "inputs": {"i": 3}}),
    );
    let (o, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let run = &r["scenario_runs"][0]["after"];
    assert_eq!(run["status"], "VALUE", "{run}");
    assert_eq!(
        run["result"]["repr"], r#"[b'h\xc3\xa9', 'x', True, True, [('a', 3)]]"#,
        "{run}"
    );
}

#[test]
fn attrs_classes_are_records() {
    // Expected values from CPython with attrs 26.1 (the full batteries are
    // tests/batteries/third_party/attrs_*.py).
    let module = r#"import attr
from attrs import define, field, frozen


@define
class Point:
    x: int
    y: int = 0


@frozen
class Pair:
    a: str
    b: str = "z"


@attr.s
class Old:
    name = attr.ib()
    tags = attr.ib(factory=list)


@define
class Post:
    _n: int
    double: int = field(default=0)

    def __attrs_post_init__(self):
        self.double = self._n * 2


def run(i):
    o = Old("a")
    o.tags.append(i)
    return [repr(Point(i)), Point(i) == Point(i, 0), repr(Pair(str(i))), {Pair("q"): 1}[Pair("q")],
            repr(o), Old("a") < Old("b"), repr(Post(n=i)), Post(i).double]

"#;
    let repo = scenario_repo(module, &format!("{module}\n# head\n"));
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "c.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "c", "entry": "m.run", "inputs": {"i": 3}}),
    );
    let (o, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let run = &r["scenario_runs"][0]["after"];
    assert_eq!(run["status"], "VALUE", "{run}");
    assert_eq!(
        run["result"]["repr"],
        r#"['Point(x=3, y=0)', True, "Pair(a='3', b='z')", 1, "Old(name='a', tags=[3])", True, 'Post(_n=3, double=6)', 6]"#,
        "{run}"
    );
}

#[test]
fn exploration_runs_contextmanager_entries_as_with() {
    // A `@contextmanager` function explored on its own runs as
    // `with entry(...) as value: pass`: the value it yields, or the
    // exception raised entering or leaving.
    let before = "from contextlib import contextmanager\n\n\n@contextmanager\ndef scaled(k: int):\n    if k < 0:\n        raise ValueError('negative')\n    yield k * 2\n    if k == 3:\n        raise KeyError('x')\n";
    let after = before.replace("k * 2", "k * 3");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.scaled")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
    assert!(ex["counts"]["same_error"].as_u64().unwrap() > 0, "{ex:#}");
    let text = ex.to_string();
    assert!(text.contains("KeyError"), "{ex:#}");
    assert!(text.contains("ValueError"), "{ex:#}");
}

#[test]
fn exploration_stub_used_as_context_manager_is_unknown_manager() {
    // Explore's made-up value for an external call used in `with` is an
    // unknown manager (exceptions pass through), not `with on a int`.
    let before = "import extlib\n\n\ndef bump(x: int):\n    with extlib.session() as s:\n        y = x + 1\n    return y\n";
    let after = before.replace("x + 1", "x + 2");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    assert!(!text.contains("with on a"), "{text}");
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.bump")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn module_docstring_is_known() {
    // `__doc__` in a function is the module's docstring.
    let before = "\"\"\"Tool that greets.\n\nUsage: greet NAME\n\"\"\"\n\n\ndef usage(k):\n    return __doc__.splitlines()[0] + str(k)\n";
    let after = before.replace("str(k)", "str(k + 1)");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    assert!(text.contains("Tool that greets."), "{text}");
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.usage")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
}

#[test]
fn exploration_varies_stdout_isatty() {
    // `sys.stdout.isatty()` queries the terminal: Explore tries False and
    // True, as for `os.path.exists`.
    let before = "import sys\n\n\ndef color(x: int):\n    if sys.stdout.isatty():\n        return x + 1\n    return x\n";
    let after = before.replace("x + 1", "x + 2");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r: Value =
        serde_json::from_slice(&std::fs::read(out.path().join("r/analysis.json")).unwrap())
            .unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.color")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn exploration_keeps_new_constructor_parameters_at_their_default() {
    // The change adds `verbose=False` to `__init__`: Explore leaves it at
    // its default, so the old version can build `self` too.
    let before = "class Job:\n    def __init__(self, n: int):\n        self.n = n\n\n    def total(self):\n        return self.n * 2\n";
    let after = "class Job:\n    def __init__(self, n: int, verbose: bool = False):\n        self.n = n\n        self.verbose = verbose\n\n    def total(self):\n        return self.n * 3\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    assert!(!text.contains("cannot be built"), "{text}");
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.Job.total")
        .unwrap();
    assert_eq!(ex["counts"]["unknown"], 0, "{ex:#}");
    assert!(
        ex["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{ex:#}"
    );
}

#[test]
fn exploration_does_not_count_an_assumed_error_as_changed() {
    // Before, an unknown `struct.unpack(...)` result only reaches `print`,
    // so the run finishes on an assumption; after, `format` raises. The
    // unknown call may raise before too: not an error change.
    let before = "import struct\n\n\ndef dump(data: str):\n    for x in data:\n        print(\"{:02X}\".format(struct.unpack(\"!B\", x)[0]))\n    return None\n";
    let after = "import struct\n\n\ndef dump(data: str):\n    for x in data:\n        print(\"{:02X}\".format(x))\n    return None\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.dump")
        .unwrap();
    assert_eq!(ex["counts"]["error_changed"], 0, "{ex:#}");
}

#[test]
fn exploration_passes_other_inputs_to_kwargs() {
    // The old version takes `**interface`; the new one names the
    // parameters. Inputs no named parameter takes go into `**interface`,
    // as a call by keyword would.
    let before = "def wrap(**interface) -> str:\n    if not interface[\"imports\"]:\n        return \"\"\n    return interface[\"statement\"] + \"(\"\n";
    let after = "def wrap(statement: str, imports: list[str]) -> str:\n    if not imports:\n        return \"\"\n    return statement + \"(\"\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.wrap")
        .unwrap();
    assert_eq!(ex["counts"]["error_changed"], 0, "{ex:#}");
    assert_eq!(ex["counts"]["output_changed"], 0, "{ex:#}");
    assert!(ex["counts"]["same"].as_u64().unwrap() > 0, "{ex:#}");
}

#[test]
fn exploration_keeps_new_parameters_at_their_default() {
    // `strict=False` is new: the old version cannot receive it, so Explore
    // leaves it at its default instead of reporting what `strict=True` does.
    let before = "def parse(text: str):\n    return text.strip()\n";
    let after = "def parse(text: str, strict: bool = False):\n    if strict and not text:\n        raise ValueError(\"empty\")\n    return text.strip()\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("r"),
        &[
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).unwrap();
    assert!(!text.contains("does not match a parameter"), "{text}");
    let r: Value = serde_json::from_str(&text).unwrap();
    let ex = r["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.parse")
        .unwrap();
    assert_eq!(ex["counts"]["error_changed"], 0, "{ex:#}");
}

const OUTSIDE_MODULE: &str = r#"import os
import peewee
import requests


def f(url, n):
    resp = requests.get(url)
    data = resp.json()
    return {"n": n * 2, "code": resp.status_code, "first": data["items"][0]}


def g(url):
    return requests.get(url)


def h(url):
    return requests.get(url, timeout=5)


def ok(url, n):
    resp = requests.get(url)
    if resp.ok:
        return n + 1
    return 0


def total(url):
    try:
        return len(requests.get(url)) + 1
    except TypeError:
        return -1


def push(x):
    out = []
    os.readv(x, out)
    return out


def count(url):
    items = requests.get(url).json()
    seen = 0
    for item in items:
        seen += 1
    return seen


def resolve(db, limit):
    if isinstance(db, peewee.Proxy):
        db = db.obj
    if db is None:
        return 0
    return limit + 1


def plain(n):
    return n + 1
"#;

fn outside_repo() -> Repo {
    let after = OUTSIDE_MODULE
        .replace("n * 2", "n * 3")
        .replace(
            "    return requests.get(url)\n",
            "    return requests.get(url + \"/v2\")\n",
        )
        .replace("n + 1", "n + 2")
        .replace("seen += 1", "seen += 2")
        .replace("limit + 1", "limit + 2");
    scenario_repo(OUTSIDE_MODULE, &after)
}

const OUTSIDE_CODE_ARGS: &str = r#"import pool


class Job:
    def __init__(self, n):
        self.n = n

    def cost(self):
        return self.n + 1


def changed(x):
    return x + 1


def kept(x):
    return x * 3


def by_changed(n):
    return [n, pool.submit(changed, n).value]


def by_kept(n):
    return [n, pool.submit(kept, n).value]


def by_lambda(n):
    return [n, pool.submit(lambda x: x + 1, n).value]


def by_object(n):
    return [n, pool.add(Job(n)).value]
"#;

/// A function or an object of the analyzed code passed to a call outside
/// it: the text of the argument is the same in both versions, the code
/// behind it may not be. The results are the same only when it is.
#[test]
fn external_values_follow_the_code_passed_to_outside_calls() {
    let after = OUTSIDE_CODE_ARGS
        .replace("return x + 1", "return x + 2")
        .replace("lambda x: x + 1", "lambda x: x + 2")
        .replace("return self.n + 1", "return self.n + 2");
    let repo = scenario_repo(OUTSIDE_CODE_ARGS, &after);
    let out = tempfile::tempdir().unwrap();
    let entries = ["by_changed", "by_kept", "by_lambda", "by_object"];
    let files: Vec<PathBuf> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let spec = serde_json::json!({
                "scenario_version": "0.1",
                "id": format!("s{i}"),
                "entry": format!("m.{entry}"),
                "inputs": {"n": 2},
            });
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    for side in ["before", "after"] {
        assert_eq!(
            run(0)[side]["result"]["repr"],
            "[2, <external pool.submit(<function m.changed>, 2)#1.value>]",
            "{}",
            run(0)
        );
    }
    let comparisons: Vec<&str> = (0..entries.len())
        .map(|i| run(i)["result"]["comparison"].as_str().unwrap())
        .collect();
    assert_eq!(
        comparisons,
        ["NOT_COMPARABLE", "SAME", "NOT_COMPARABLE", "NOT_COMPARABLE"],
        "{}",
        r["scenario_runs"]
    );
}

const OUTSIDE_STATE: &str = r#"import queuelib


def put_then_return(n):
    q = queuelib.Queue()
    q.put(1)
    return [n, q]


def read_order(n):
    s = queuelib.Session()
    s.incr()
    c = s.count
    return [n, c]


def same_calls(n):
    q = queuelib.Queue()
    q.put(n)
    return [n + 1 - 1, q.get().value]


def known_result(n):
    q = queuelib.Queue()
    q.put(1)
    return n + 1 - 1
"#;

/// An object outside the analyzed code has state: what it gives depends
/// on the calls made on it before. Results that hold external values are
/// the same only when both versions made the same outside calls and reads
/// in the same order.
#[test]
fn external_values_depend_on_the_outside_calls_before_them() {
    let after = OUTSIDE_STATE
        .replace("q.put(1)\n    return [n, q]", "q.put(2)\n    return [n, q]")
        .replace(
            "    s.incr()\n    c = s.count\n",
            "    c = s.count\n    s.incr()\n",
        )
        .replace("n + 1 - 1", "n + 0")
        .replace("q.put(1)\n    return n", "q.put(2)\n    return n");
    assert_ne!(after, OUTSIDE_STATE);
    let repo = scenario_repo(OUTSIDE_STATE, &after);
    let out = tempfile::tempdir().unwrap();
    let entries = [
        "put_then_return",
        "read_order",
        "same_calls",
        "known_result",
    ];
    let files: Vec<PathBuf> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let spec = serde_json::json!({
                "scenario_version": "0.1",
                "id": format!("s{i}"),
                "entry": format!("m.{entry}"),
                "inputs": {"n": 2},
            });
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    // The same text on both sides, after different calls on the queue.
    for side in ["before", "after"] {
        assert_eq!(
            run(0)[side]["result"]["repr"],
            "[2, <external queuelib.Queue()#1>]",
            "{}",
            run(0)
        );
    }
    let comparisons: Vec<&str> = (0..entries.len())
        .map(|i| run(i)["result"]["comparison"].as_str().unwrap())
        .collect();
    assert_eq!(
        comparisons,
        ["NOT_COMPARABLE", "NOT_COMPARABLE", "SAME", "SAME"],
        "{}",
        r["scenario_runs"]
    );
}

const OUTSIDE_BASE: &str = r#"import webkit


class Panel(webkit.BaseView):
    def __init__(self, name, n):
        super().__init__(name)
        self.n = n

    def total(self):
        return self.n + 1


class Plain(webkit.BaseView):
    def size(self, n):
        return n + 1


class Other(webkit.BaseView):
    def __init__(self, n):
        self.n = n


def built_through_super(n):
    return Panel("p", n).total()


def built_by_the_base(n):
    return Plain("p").size(n)


def inherited_attribute(n):
    return [n + 1, Other(n).endpoint]


def inherited_method(n):
    return [n + 1, Other(n).render("x.html")]


def inherited_protocol(n):
    return [n + 1, len(Other(n)), Other(n)["title"]]


def inherited_operator(n):
    return [n + 1, Other(n) + 1]


def base_arguments(n):
    return Panel("p", 1)


def same_object(n):
    v = Other(n)
    return [n + 1, v == v]


def other_object(n):
    return Other(n) == Other(n)


def has_inherited(n):
    return hasattr(Other(n), "endpoint")


def truth(n):
    if Other(n):
        return n + 1
    return 0
"#;

const DESCRIPTORS: &str = r#"
import functools

from extlib import Column


class lazy:
    def __init__(self, func):
        self.func = func

    def __get__(self, obj, cls):
        if obj is None:
            return self
        value = obj.__dict__[self.func.__name__] = self.func(obj)
        return value


class binder:
    def __init__(self, func):
        self.func = func

    def __get__(self, obj, cls):
        return functools.partial(self.func, obj)


class Upload:
    def __init__(self, raw):
        self.raw = raw

    @lazy
    def filename(self):
        return self.raw + 1

    @binder
    def run(self):
        return self.raw


class Row:
    ident = Column(int)

    def __init__(self, raw):
        self.raw = raw


def row_same(n):
    return Row(n).ident


def row_state(n):
    return Row(n + 1).ident


def row_store(n):
    r = Row(n)
    r.ident = n
    return r.ident
"#;

/// A method that a class of the analyzed code decorates is read through
/// `__get__`, also as the entry of a run; a class attribute that holds a
/// value from outside may be a descriptor, so what an object reads there
/// depends on the object.
#[test]
fn descriptors_are_read_through_their_protocol() {
    let after = DESCRIPTORS
        .replace("self.raw + 1", "self.raw + 2")
        .replace("Row(n + 1)", "Row(n + 3)");
    assert_ne!(after, DESCRIPTORS);
    let repo = scenario_repo(DESCRIPTORS, &after);
    let out = tempfile::tempdir().unwrap();
    let object = serde_json::json!({"new": "m.Upload", "args": {"raw": 2}});
    let specs = [
        ("Upload.filename", serde_json::json!({"self": object})),
        ("Upload.run", serde_json::json!({"self": object})),
        ("row_same", serde_json::json!({"n": 2})),
        ("row_state", serde_json::json!({"n": 2})),
        ("row_store", serde_json::json!({"n": 2})),
    ];
    let files: Vec<PathBuf> = specs
        .iter()
        .enumerate()
        .map(|(i, (entry, inputs))| {
            let spec = serde_json::json!({
                "scenario_version": "0.1",
                "id": format!("s{i}"),
                "entry": format!("m.{entry}"),
                "inputs": inputs,
            });
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    let repr = |i: usize, side: &str| run(i)[side]["result"]["repr"].as_str().unwrap().to_owned();

    // The entry is the decorated method: its value, not a `TypeError`
    // about an object that is not callable.
    assert_eq!(
        (repr(0, "before"), repr(0, "after")),
        ("3".into(), "4".into()),
        "{}",
        run(0)
    );
    // Reading it gives a callable: a call is not certain.
    assert_eq!(run(1)["after"]["status"], "UNKNOWN", "{}", run(1));
    assert!(
        run(1)["after"]["reason"]
            .as_str()
            .unwrap()
            .contains("whether it is then called is not known"),
        "{}",
        run(1)
    );

    // An outside value held by the class: read on an object, it is a value
    // that depends on that object.
    assert_eq!(repr(2, "after"), "<external m.Row object.ident>");
    assert_eq!(run(2)["result"]["comparison"], "SAME", "{}", run(2));
    assert_eq!(repr(3, "after"), "<external m.Row object.ident>");
    assert_eq!(
        run(3)["result"]["comparison"],
        "NOT_COMPARABLE",
        "{}",
        run(3)
    );
    // Assigning it is assumed to store the value, and the run says so.
    assert_eq!(repr(4, "after"), "2");
    assert!(
        run(4)["after"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d
                .as_str()
                .unwrap()
                .contains("is assumed to store the value")),
        "{}",
        run(4)["after"]
    );
}

const FAILING_CONSTRUCTOR: &str = r#"
class Report:
    def __init__(self, rows):
        self.count = len(rows)
        self.kind = "daily"

    def label(self):
        return self.kind + "!"

    def total(self):
        return self.count
"#;

/// `"unfinished": true` gives what the rest of a constructor makes when one
/// of its statements raises; without it the entry never runs.
#[test]
fn an_input_can_be_what_a_failing_constructor_makes() {
    let after = FAILING_CONSTRUCTOR.replace("\"!\"", "\"?\"");
    assert_ne!(after, FAILING_CONSTRUCTOR);
    let repo = scenario_repo(FAILING_CONSTRUCTOR, &after);
    let out = tempfile::tempdir().unwrap();
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/scenario.schema.json")).unwrap(),
    )
    .unwrap();
    let schema = jsonschema::validator_for(&schema).unwrap();
    let files: Vec<PathBuf> = [("label", false), ("label", true), ("total", true)]
        .into_iter()
        .enumerate()
        .map(|(i, (method, unfinished))| {
            let object =
                serde_json::json!({"new": "m.Report", "args": {"rows": 2}, "unfinished": unfinished});
            let spec = serde_json::json!({
                "scenario_version": "0.1",
                "id": format!("s{i}"),
                "entry": format!("m.Report.{method}"),
                "inputs": {"self": object},
            });
            assert!(schema.is_valid(&spec), "{spec}");
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    let repr = |i: usize, side: &str| run(i)[side]["result"]["repr"].as_str().map(str::to_owned);

    assert_eq!(repr(0, "after"), None, "{}", run(0));
    let why = run(0)["after"]["reason"].as_str().unwrap();
    assert!(
        why.contains("cannot be built") && why.contains("object of type 'int' has no len()"),
        "{why}"
    );
    // The statement after the one that raised ran.
    assert_eq!(repr(1, "before").as_deref(), Some("'daily!'"), "{}", run(1));
    assert_eq!(repr(1, "after").as_deref(), Some("'daily?'"), "{}", run(1));
    // The attribute that got no value is one from outside, not an error.
    assert_eq!(
        repr(2, "after").as_deref(),
        Some("<external self.count>"),
        "{}",
        run(2)
    );
    assert_eq!(run(2)["result"]["comparison"], "SAME", "{}", run(2));
}

const OWN_HASH: &str = r#"
from extlib import Base


class Eq:
    def __init__(self, n):
        self.n = n

    def __eq__(self, other):
        return self.n == other.n

    def __hash__(self):
        return hash(self.n)


class Thing(Base):
    def __init__(self, n):
        super().__init__(n)
        self.n = n


def display(n):
    d = {Eq(n): 1, Eq(n): 2}
    return [len(d), n + 1]


def store(n):
    d = {}
    d[Eq(n)] = 1
    return [len(d), n + 1]


def outside_key(n):
    d = {}
    d[Thing(n)] = 1
    return [len(d), n + 1]


def outside_member(n):
    return Thing(n) in [Thing(n), 3]


def outside_instance(n):
    return isinstance(Thing(n), str)


def outside_base_instance(n):
    return isinstance(Thing(n), Base)


def outside_index(n):
    return [1, 2, 3][Thing(n)]
"#;

/// A dict key with its own `__hash__` is found by it (the store was once
/// skipped, which left the dict empty and the result "known"). An object
/// whose class has a base class outside the analyzed code has a hash that
/// is not known, and what else that base may define (`__eq__`,
/// `__index__`, other base classes) is not known either.
#[test]
fn keys_with_their_own_hash_do_not_vanish() {
    let after = OWN_HASH.replace("n + 1", "n + 2");
    let repo = scenario_repo(OWN_HASH, &after);
    let out = tempfile::tempdir().unwrap();
    let entries = [
        ("outside_key", "hashing an object"),
        (
            "outside_member",
            "a stub named '?m.Thing object == m.Thing object' with true or false answers it",
        ),
        (
            "outside_instance",
            "a stub named '?issubclass(extlib.Base, str)' with true or false answers it",
        ),
        ("outside_index", "list indices must be integers"),
    ];
    let mut files: Vec<PathBuf> = Vec::new();
    for (i, entry) in entries
        .iter()
        .map(|(e, _)| *e)
        .chain(["outside_base_instance", "display", "store"])
        .enumerate()
    {
        let spec = serde_json::json!({
            "scenario_version": "0.1",
            "id": format!("s{i}"),
            "entry": format!("m.{entry}"),
            "inputs": {"n": 2},
        });
        files.push(write_scenario(out.path(), &format!("s{i}.json"), &spec));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    for (i, (entry, part)) in entries.iter().enumerate() {
        let side = &r["scenario_runs"][i]["after"];
        assert_eq!(side["status"], "UNKNOWN", "{entry}: {side}");
        assert!(
            side["reason"].as_str().unwrap().contains(part),
            "{entry}: {side}"
        );
    }
    // The base class the object is built from is known.
    let direct = &r["scenario_runs"][entries.len()]["after"];
    assert_eq!(direct["result"]["repr"], "True", "{direct}");
    for i in 1..=2 {
        let own = &r["scenario_runs"][entries.len() + i]["after"];
        assert_eq!(own["result"]["repr"], "[1, 4]", "{own}");
    }
}

const OVERLOADS: &str = r#"
import typing
from typing import overload


class Loader:
    @overload
    @classmethod
    def open(cls, name: str, paths=..., *, transformer: int, **options) -> int: ...

    @overload
    @classmethod
    def open(cls, name: str, paths=..., **options) -> str: ...

    @classmethod
    def open(cls, name, paths="", **options):
        if not name:
            raise IOError("Cannot find grammar in given paths")
        return (name, len(paths), sorted(options))


@typing.overload
def pick(value: int) -> int: ...


@typing.overload
def pick(value: int, flag: bool) -> str: ...


def pick(value, flag=False):
    if flag:
        return str(value)
    return value + 1


def use(n):
    return (pick(n), Loader.open("g", n=n))
"#;

/// `@typing.overload` stubs are declarations for type checkers: the
/// definition after them is the function. Adding the stubs does not
/// change what the function does, and the function is one definition,
/// not several possible ones.
#[test]
fn overload_stubs_are_not_definitions() {
    let stubs = regex_lite_strip_overloads(OVERLOADS);
    assert!(!stubs.contains("@overload") && !stubs.contains("@typing.overload"));
    let after = OVERLOADS.replace("value + 1", "value + 2");
    let repo = scenario_repo(&stubs, &after);
    let out = tempfile::tempdir().unwrap();
    let specs = [
        ("m.pick", serde_json::json!({"value": 2})),
        ("m.Loader.open", serde_json::json!({"name": "g"})),
        ("m.Loader.open", serde_json::json!({"name": ""})),
        ("m.use", serde_json::json!({"n": 2})),
    ];
    let mut files: Vec<PathBuf> = Vec::new();
    for (i, (entry, inputs)) in specs.iter().enumerate() {
        let spec = serde_json::json!({
            "scenario_version": "0.1",
            "id": format!("s{i}"),
            "entry": entry,
            "inputs": inputs,
        });
        files.push(write_scenario(out.path(), &format!("s{i}.json"), &spec));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let runs = &r["scenario_runs"];
    assert_eq!(runs[0]["before"]["result"]["repr"], "3", "{}", runs[0]);
    assert_eq!(runs[0]["after"]["result"]["repr"], "4", "{}", runs[0]);
    for side in ["before", "after"] {
        assert_eq!(
            runs[1][side]["result"]["repr"], "('g', 0, [])",
            "{}",
            runs[1]
        );
        assert!(
            runs[2][side]["reason"]
                .as_str()
                .unwrap()
                .contains("Cannot find grammar"),
            "{}",
            runs[2]
        );
    }
    assert_eq!(
        runs[3]["after"]["result"]["repr"], "(4, ('g', 0, ['n']))",
        "{}",
        runs[3]
    );
    assert!(
        !r["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "RD201"),
        "{}",
        r["diagnostics"]
    );
}

/// The module without its `@overload` stubs (a stub is a decorated `def`
/// whose body is `...` on the same line).
fn regex_lite_strip_overloads(source: &str) -> String {
    let mut out = Vec::new();
    let mut skip = false;
    for line in source.lines() {
        let t = line.trim_start();
        if t == "@overload" || t == "@typing.overload" {
            skip = true;
            continue;
        }
        if skip {
            if t.starts_with("def ") {
                skip = false;
            }
            continue;
        }
        out.push(line);
    }
    out.join("\n") + "\n"
}

const REGISTERING: &str = r#"
_modes = {}


def wrap_mode(function):
    _modes[function.__name__.upper()] = function
    function.__dict__["mode"] = True
    return function


def named(name, kind=None):
    def deco(f):
        _modes[name] = (f, kind)
        f.__dict__["kind"] = kind
        return f
    return deco


def sometimes(f):
    if _modes:
        return None
    return f


def rebinds(f):
    _modes["x"] = f
    f.__dict__["x"] = 1
    f = len
    return f


@wrap_mode
def grid(n):
    return n + 1


@named("vertical", kind=dict)
def vertical(n):
    return n + 1


@sometimes
def maybe(n):
    return n + 1


@rebinds
def other(n):
    return n + 1


def passes(f):
    def inner(*args, **kwargs):
        return f(*args, **kwargs)
    return inner


@wrap_mode
def keyed(n, **options):
    return (n + 1, options["k"])


@passes
def passed(n, **options):
    return (n + 1, options["k"])


def name_of(n):
    return (grid.__name__, n + 1)


def has_flag(n):
    return (hasattr(vertical, "flag"), n + 1)
"#;

/// A decorator of the analyzed code that gives back the function it is
/// given on every path (`return f`), or a call that returns such a
/// decorator, does not stop a run when the rest of its body cannot be
/// followed: the function is the same one. Its attributes are then not
/// known, and a decorator that may return something else still stops
/// the run.
#[test]
fn decorators_that_give_back_the_function_do_not_stop_a_run() {
    let after = REGISTERING.replace("n + 1", "n + 2");
    let repo = scenario_repo(REGISTERING, &after);
    let out = tempfile::tempdir().unwrap();
    let entries = [
        ("grid", Ok("4")),
        ("vertical", Ok("4")),
        ("maybe", Err("decorator @sometimes could not be applied")),
        ("other", Err("decorator @rebinds could not be applied")),
        ("name_of", Err("the attributes of a function are not known")),
        (
            "has_flag",
            Err("the attributes of a function are not known"),
        ),
    ];
    let mut files: Vec<PathBuf> = Vec::new();
    for (i, (entry, _)) in entries.iter().enumerate() {
        let spec = serde_json::json!({
            "scenario_version": "0.1",
            "id": format!("s{i}"),
            "entry": format!("m.{entry}"),
            "inputs": {"n": 2},
        });
        files.push(write_scenario(out.path(), &format!("s{i}.json"), &spec));
    }
    // The items of `**options` are keyword arguments of their own, also
    // when the function is called through what its decorators made.
    for entry in ["keyed", "passed"] {
        let spec = serde_json::json!({
            "scenario_version": "0.1",
            "id": entry,
            "entry": format!("m.{entry}"),
            "inputs": {"n": 2, "options": {"k": 5}},
        });
        files.push(write_scenario(out.path(), &format!("{entry}.json"), &spec));
    }
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    for i in [entries.len(), entries.len() + 1] {
        let side = &r["scenario_runs"][i]["after"];
        assert_eq!(side["result"]["repr"], "(4, 5)", "{side}");
    }
    for (i, (entry, expected)) in entries.iter().enumerate() {
        let side = &r["scenario_runs"][i]["after"];
        match expected {
            Ok(repr) => {
                assert_eq!(side["result"]["repr"], *repr, "{entry}: {side}");
                // The run says what it did not follow.
                assert!(
                    side["diagnostics"].as_array().unwrap().iter().any(|d| d
                        .as_str()
                        .unwrap()
                        .contains("gives back the function it is given")),
                    "{entry}: {side}"
                );
            }
            Err(part) => {
                assert_eq!(side["status"], "UNKNOWN", "{entry}: {side}");
                assert!(
                    side["reason"].as_str().unwrap().contains(part),
                    "{entry}: {side}"
                );
            }
        }
    }
}

/// A class of the analyzed code with a base class outside it: the base's
/// constructor does not stop the run, and what the object inherits is a
/// value from outside, never an `AttributeError` the evaluator made up.
#[test]
fn objects_inherit_from_a_base_class_outside_the_code() {
    let after = OUTSIDE_BASE
        .replace("n + 1", "n + 2")
        .replace("return Panel(\"p\", 1)", "return Panel(\"q\", 1)");
    assert_ne!(after, OUTSIDE_BASE);
    let repo = scenario_repo(OUTSIDE_BASE, &after);
    let out = tempfile::tempdir().unwrap();
    let entries = [
        "built_through_super",
        "built_by_the_base",
        "inherited_attribute",
        "inherited_method",
        "inherited_operator",
        "base_arguments",
        "same_object",
        "other_object",
        "has_inherited",
        "truth",
        "inherited_protocol",
    ];
    let files: Vec<PathBuf> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let spec = serde_json::json!({
                "scenario_version": "0.1",
                "id": format!("s{i}"),
                "entry": format!("m.{entry}"),
                "inputs": {"n": 2},
            });
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    let repr = |i: usize, side: &str| run(i)[side]["result"]["repr"].as_str().unwrap().to_owned();

    // The constructor of the base class is outside: the object is built.
    assert_eq!(
        (repr(0, "before"), repr(0, "after")),
        ("3".into(), "4".into())
    );
    assert_eq!(
        (repr(1, "before"), repr(1, "after")),
        ("3".into(), "4".into())
    );
    assert!(
        run(0)["after"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d
                .as_str()
                .unwrap()
                .starts_with("a call outside the analyzed code")),
        "{}",
        run(0)["after"]
    );

    // Inherited from the base: a value from outside. The known part of
    // the result differs, so the results differ.
    assert_eq!(repr(2, "before"), "[3, <external m.Other object.endpoint>]");
    assert_eq!(run(2)["result"]["comparison"], "DIFFERENT");
    assert_eq!(
        repr(3, "after"),
        "[4, <external m.Other object.render('x.html')#1>]"
    );

    // Its length and items are the base's.
    assert_eq!(
        repr(10, "after"),
        "[4, <external len(<external m.Other object>)>, <external m.Other object['title']>]"
    );

    // An operation the analyzed class does not define may come from the
    // base: unknown, not a TypeError.
    assert_eq!(run(4)["after"]["status"], "UNKNOWN");
    assert!(
        run(4)["after"]["reason"]
            .as_str()
            .unwrap()
            .contains("a base class outside the analyzed code"),
        "{}",
        run(4)["after"]
    );

    // The arguments of the base's constructor are part of the object.
    assert_eq!(repr(5, "before"), repr(5, "after"));
    assert_eq!(run(5)["result"]["comparison"], "DIFFERENT");

    // The base may define `__eq__`, attributes and `__bool__`: only the
    // object compared with itself is known.
    assert_eq!(repr(6, "before"), "[3, True]");
    for (i, part) in [
        (7, "a stub named '?m.Other object == m.Other object'"),
        (8, "a stub named '?hasattr(webkit.BaseView(), 'endpoint')'"),
        (9, "a stub named '?bool(m.Other object)'"),
    ] {
        assert_eq!(run(i)["after"]["status"], "UNKNOWN", "{}", run(i)["after"]);
        assert!(
            run(i)["after"]["reason"].as_str().unwrap().contains(part),
            "{}",
            run(i)["after"]
        );
    }
}

const OUTSIDE_TEXT: &str = r#"import requests


def line(url):
    r = requests.get(url)
    return f"{r.status_code} {url}"


def lines(url, n):
    r = requests.get(url)
    seen = []
    seen.append(f"{r.status_code}: ok")
    seen.append(str(r.reason) + "!")
    seen.append(repr(r.headers))
    return [n * 2, seen, isinstance(seen[0], str)]


def message(url):
    r = requests.get(url)
    return f"{r.status_code} A"


def fails(url):
    r = requests.get(url)
    raise ValueError(f"bad status {r.status_code}")
"#;

/// The text of a value from outside the analyzed code is not known, but it
/// is the same text whenever it is made the same way from the same value:
/// formatting a status code into a log line no longer makes the run
/// unknown.
#[test]
fn text_of_external_values_keeps_its_identity() {
    let after = OUTSIDE_TEXT
        .replace("n * 2", "n * 3")
        .replace("{r.status_code} A", "{r.status_code} B");
    let repo = scenario_repo(OUTSIDE_TEXT, &after);
    let out = tempfile::tempdir().unwrap();
    let specs = [
        serde_json::json!({"entry": "m.line", "inputs": {"url": "u"}}),
        serde_json::json!({"entry": "m.lines", "inputs": {"url": "u", "n": 1}}),
        serde_json::json!({"entry": "m.message", "inputs": {"url": "u"}}),
        serde_json::json!({"entry": "m.fails", "inputs": {"url": "u"}}),
    ];
    let files: Vec<PathBuf> = specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let mut spec = spec.clone();
            spec["scenario_version"] = "0.1".into();
            spec["id"] = format!("s{i}").into();
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    let repr = |i: usize, side: &str| run(i)[side]["result"]["repr"].as_str().unwrap().to_owned();

    assert_eq!(
        repr(0, "before"),
        "<external str(<external requests.get('u')#1.status_code>, ' u')>"
    );
    assert_eq!(run(0)["result"]["comparison"], "SAME", "{}", run(0));

    // Known parts next to texts are compared; a text is a str.
    assert_eq!(
        repr(1, "before"),
        "[2, [<external str(<external requests.get('u')#1.status_code>, ': ok')>, \
         <external str(<external requests.get('u')#1.reason>, '!')>, \
         <external repr(<external requests.get('u')#1.headers>)>], True]"
    );
    assert!(repr(1, "after").starts_with("[3, "), "{}", run(1)["after"]);
    assert_eq!(run(1)["result"]["comparison"], "DIFFERENT");

    // Other text around the same value: another text, whatever it is.
    assert_eq!(run(2)["result"]["comparison"], "DIFFERENT");

    // An exception with such a message is still raised.
    assert_eq!(run(3)["before"]["status"], "ERROR", "{}", run(3)["before"]);
}

const ENVIRONMENT_NAMES: &str = r#"import os
from supa import create_client

URL = os.environ.get("URL")
client = None
if URL:
    client = create_client(URL)

try:
    import redis
    HAS_REDIS = True
except ImportError:
    HAS_REDIS = False

LEVEL = 1
LEVEL = 2


def flags(n):
    return [n * 2, HAS_REDIS]


def same(n):
    return [n, client]


def level():
    return LEVEL
"#;

/// A module name bound more than once at import time to literals or to
/// values from outside (`client = None` / `if URL: client = ...`) depends on
/// the environment: it is a value from outside named by the module name,
/// the same in both versions while its binding code is the same.
#[test]
fn names_bound_by_the_environment_are_values_from_outside() {
    let after = ENVIRONMENT_NAMES
        .replace("n * 2", "n * 3")
        .replace("    HAS_REDIS = False", "    HAS_REDIS = None");
    let repo = scenario_repo(ENVIRONMENT_NAMES, &after);
    let out = tempfile::tempdir().unwrap();
    let specs = [
        serde_json::json!({"entry": "m.flags", "inputs": {"n": 1}}),
        serde_json::json!({"entry": "m.same", "inputs": {"n": 1}}),
        serde_json::json!({"entry": "m.level", "inputs": {}}),
    ];
    let files: Vec<PathBuf> = specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let mut spec = spec.clone();
            spec["scenario_version"] = "0.1".into();
            spec["id"] = format!("s{i}").into();
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    let repr = |i: usize, side: &str| run(i)[side]["result"]["repr"].as_str().unwrap().to_owned();

    assert_eq!(
        repr(0, "before"),
        "[2, <external m.HAS_REDIS>]",
        "{}",
        run(0)
    );
    assert_eq!(
        repr(0, "after"),
        "[3, <external m.HAS_REDIS>]",
        "{}",
        run(0)
    );
    // The binding code differs: not known to be the same value.
    assert_ne!(run(0)["result"]["comparison"], "SAME", "{}", run(0));

    assert_eq!(repr(1, "before"), "[1, <external m.client>]", "{}", run(1));
    assert_eq!(run(1)["result"]["comparison"], "SAME", "{}", run(1));

    // Rebound to literals only: a value from outside the run too, the same
    // in both versions while its binding code is the same.
    assert_eq!(repr(2, "before"), "<external m.LEVEL>", "{}", run(2));
    assert_eq!(run(2)["result"]["comparison"], "SAME", "{}", run(2));
}

/// `json.dump(data, f)`, `os.replace(a, b)` and the like do not change the
/// containers they are given: the run goes on after them.
#[test]
fn standard_calls_that_keep_their_arguments_do_not_stop_runs() {
    let before = r#"import json
import os


def save(n, path):
    data = {"n": n, "items": [n]}
    tmp = path + ".tmp"
    with open(tmp, "w") as f:
        json.dump(data, f)
    os.replace(tmp, path)
    return data["n"] * 2
"#;
    let after = before.replace("* 2", "* 3");
    let dir = explore_ok(before, &after);
    let entry = explored(dir.path(), "m.save");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

const BOUND_ELSEWHERE: &str = r#"import json
from colorama import *

ROOT = "/data"


def configure(p):
    global ROOT
    ROOT = p


QAS, DOCS = json.loads("[[1], [2]]")


def path(name):
    if ROOT.endswith("/"):
        return ROOT + name
    return ROOT + "/" + name


def pick(i):
    if i < len(QAS):
        return QAS[i]
    return None


def color(text):
    return Fore.RED + text


def verbose(n):
    if args.verbose:
        return n * 2
    return n


if __name__ == "__main__":
    args = json.loads("{}")
"#;

/// `bytes % args` is outside the subset (unknown); with a tuple of
/// arguments it raised a made-up `TypeError` about the tuple.
#[test]
fn bytes_percent_formatting_is_not_an_error() {
    let before = "def line(method: bytes, target: bytes):
    return b'%s %s HTTP/1.1' % (method, target)
";
    let after = before.replace("HTTP/1.1", "HTTP/1.0");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.line");
    let c = &entry["counts"];
    assert_eq!(c["same_error"], 0, "{entry}");
    assert_eq!(c["error_changed"], 0, "{entry}");
    assert!(
        !entry.to_string().contains("unsupported operand"),
        "{entry}"
    );
}

/// `itertools.islice` with a value from outside as an index or step is
/// not known: it may be an int. It raised a made-up `ValueError` for an
/// MPI communicator's size bound by a function through `global`.
#[test]
fn islice_of_values_from_outside_is_not_an_error() {
    let before = "import itertools


def setup(mpi):
    global MPI
    MPI = mpi


def balanced(it):
    P, p = MPI.COMM_WORLD.size, MPI.COMM_WORLD.rank
    return itertools.islice(it, p, None, P)


def first(files: list):
    return list(balanced(files))
";
    let after = before.replace("list(balanced(files))", "list(balanced(files)) + []");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.first");
    let c = &entry["counts"];
    assert_eq!(c["same_error"], 0, "{entry}");
    assert_eq!(c["error_changed"], 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        assert!(!k.to_string().contains("islice()"), "{k}");
    }
}

/// Module names bound by code a run does not cover (a function through
/// `global`, a tuple target, the `__main__` block) and names from an
/// `import *` of a package outside are values from outside, the same in
/// both versions while the code binding them is the same.
#[test]
fn names_bound_elsewhere_are_values_from_outside() {
    let after = BOUND_ELSEWHERE
        .replace("ROOT + \"/\" + name", "ROOT + \"/\" + name.strip()")
        .replace("Fore.RED + text", "Fore.RED + text.upper()")
        .replace("n * 2", "n * 3")
        .replace("[[1], [2]]", "[[3], [4]]")
        .replace("return QAS[i]", "return QAS[i] or 0");
    let dir = explore_ok(BOUND_ELSEWHERE, &after);
    let statuses = |entry: &str| -> Vec<String> {
        explored(dir.path(), entry)["cases"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| [&c["before"]["status"], &c["after"]["status"]])
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    };
    for entry in ["m.path", "m.color", "m.verbose"] {
        let s = statuses(entry);
        assert!(
            !s.is_empty() && s.iter().all(|s| s == "VALUE"),
            "{entry}: {s:?}"
        );
    }
    let cases = explored(dir.path(), "m.verbose")["cases"].clone();
    assert!(
        cases
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["output_changed"] == true),
        "{cases}"
    );
    // The binding of QAS differs: a value read from it is not known to
    // be the same in both versions.
    let cases = explored(dir.path(), "m.pick")["cases"].clone();
    assert!(
        cases
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["before"]["result"]["repr"]
                .as_str()
                .is_some_and(|r| r.starts_with("<external m.QAS["))
                && c["unknown"] == true),
        "{cases}"
    );
}

/// A call into a package outside the repository gives a placeholder with
/// an identity: the run goes on, known parts are compared, and the same
/// call with other arguments is another value.
#[test]
fn external_values_keep_calls_outside_the_code_apart() {
    let repo = outside_repo();
    let out = tempfile::tempdir().unwrap();
    let specs = [
        serde_json::json!({"entry": "m.f", "inputs": {"url": "u", "n": 2}}),
        serde_json::json!({"entry": "m.g", "inputs": {"url": "u"}}),
        serde_json::json!({"entry": "m.h", "inputs": {"url": "u"}}),
        serde_json::json!({"entry": "m.ok", "inputs": {"url": "u", "n": 2}}),
        serde_json::json!({"entry": "m.ok", "inputs": {"url": "u", "n": 2},
            "stubs": {"?bool(requests.get()#1.ok)": true}}),
        serde_json::json!({"entry": "m.ok", "inputs": {"url": "u", "n": 2},
            "stubs": {"?bool(requests.get()#1.ok)": false}}),
        serde_json::json!({"entry": "m.total", "inputs": {"url": "u"}}),
        serde_json::json!({"entry": "m.push", "inputs": {"x": 1}}),
    ];
    let files: Vec<PathBuf> = specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let mut spec = spec.clone();
            spec["scenario_version"] = "0.1".into();
            spec["id"] = format!("s{i}").into();
            write_scenario(out.path(), &format!("s{i}.json"), &spec)
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    let repr = |i: usize, side: &str| run(i)[side]["result"]["repr"].as_str().unwrap().to_owned();

    // Known parts next to external ones: the known part decides.
    assert_eq!(
        repr(0, "before"),
        "{'n': 4, 'code': <external requests.get('u')#1.status_code>, 'first': <external requests.get('u')#1.json()#1['items'][0]>}"
    );
    assert!(
        repr(0, "after").starts_with("{'n': 6, "),
        "{}",
        run(0)["after"]
    );
    assert_eq!(run(0)["result"]["comparison"], "DIFFERENT");
    assert!(
        run(0)["after"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d
                .as_str()
                .unwrap()
                .starts_with("a call outside the analyzed code")),
        "{}",
        run(0)["after"]
    );

    // Other arguments: another value, so the results cannot be compared.
    assert_eq!(repr(1, "before"), "<external requests.get('u')#1>");
    assert_eq!(repr(1, "after"), "<external requests.get('u/v2')#1>");
    assert_eq!(run(1)["result"]["comparison"], "NOT_COMPARABLE");

    // The same call in both versions: the same value.
    assert_eq!(
        repr(2, "after"),
        "<external requests.get('u', timeout=5)#1>"
    );
    assert_eq!(run(2)["result"]["comparison"], "SAME");

    // A decision about an external value is a question a stub answers.
    assert_eq!(run(3)["after"]["status"], "UNKNOWN");
    assert!(
        run(3)["after"]["reason"]
            .as_str()
            .unwrap()
            .contains("a stub named '?bool(requests.get()#1.ok)'"),
        "{}",
        run(3)["after"]
    );
    assert_eq!(repr(4, "before"), "3");
    assert_eq!(repr(4, "after"), "4");
    assert_eq!(repr(5, "before"), "0");
    assert_eq!(run(5)["result"]["comparison"], "SAME");

    // `len()` of an external value and arithmetic on it: external values
    // named by how they were made, the same in both versions. No TypeError
    // about the placeholder is raised (or caught).
    assert_eq!(
        repr(6, "after"),
        "<external (<external len(<external requests.get('u')#1>)> + 1)>"
    );
    assert_eq!(run(6)["result"]["comparison"], "SAME");

    // A standard-library call without a model that receives a list may
    // change it: no placeholder, the run stops.
    assert_eq!(run(7)["after"]["status"], "UNKNOWN");
    assert!(
        run(7)["after"]["reason"]
            .as_str()
            .unwrap()
            .contains("boundary call to os.readv has no stub"),
        "{}",
        run(7)["after"]
    );
}

const REWORDED_QUESTION: &str = r#"
import re
from urlkit import urlparse

import requests


def is_url(string):
    result = urlparse(string)
    return result.scheme != "" and result.netloc != ""


def checked(url):
    import requests
    r = requests.get(url)
    if r.ok:
        return 1
    return 2


def enabled(url):
    r = requests.get(url)
    value = r.headers.get("x")
    return "true" in value


def status(url):
    r = requests.get(url)
    if r.ok:
        return 1
    return 5


def alive(url):
    meta = requests.get(url).headers
    if meta.get("pid"):
        return 1
    return 0


_PEMS = {b"CERTIFICATE", b"PRIVATE KEY"}
_PEM_RE = re.compile(b"----[- ]BEGIN (" + b"|".join(_PEMS) + b")[- ]----")
_MARK_RE = re.compile(b"(?=(----[- ](BEGIN|END) (" + b"|".join(_PEMS) + b")[- ]----))")


def is_pem(key):
    return bool(_PEM_RE.search(key))
"#;

/// Explore answers each question about an outside value on its own, so
/// two questions about one value can get answers that do not fit together
/// (`x != ""` false and `bool(x)` true). When the versions ask different
/// questions about the same value, a difference between them is evidence
/// only where the answers fit one value of the literal's type; other cases
/// are UNKNOWN. The same question in both versions keeps its cases.
#[test]
fn reworded_questions_about_one_value_are_not_a_change() {
    let after = REWORDED_QUESTION
        .replace(
            r#"return result.scheme != "" and result.netloc != """#,
            "return bool(result.scheme and result.netloc)",
        )
        .replace("return 2", "return 3")
        .replace(
            r#"return "true" in value"#,
            r#"return value.strip().lower() == "true""#,
        )
        .replace(
            "    if r.ok:\n        return 1\n    return 5\n\n\ndef alive",
            "    if r.ok:\n        if r.status_code == 200:\n            return 1\n        return 4\n    return 5\n\n\ndef alive",
        )
        .replace(
            r#"    if meta.get("pid"):"#,
            r#"    if meta.get("url") and meta.get("pid"):"#,
        )
        .replace(
            "    return bool(_PEM_RE.search(key))",
            "    for marker in _MARK_RE.finditer(key):\n        return True\n    return False",
        );
    assert!(after.contains("return 4") && after.contains("finditer"));
    let repo = scenario_repo(REWORDED_QUESTION, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored"))
            .clone()
    };
    let is_url = entry("m.is_url");
    assert_eq!(is_url["counts"]["output_changed"], 0, "{is_url}");
    // Answers that fit one string (`x == ""` and `not x`) are compared;
    // a false value that is not `""` would need another type: UNKNOWN.
    for case in is_url["cases"].as_array().unwrap() {
        if case["before"]["result"] != case["after"]["result"] {
            assert!(
                case["unknown"] == true || case["outside_changed"] == true,
                "{case}"
            );
        }
    }
    assert!(is_url["counts"]["same"].as_u64().unwrap() > 0, "{is_url}");
    // A question about a value read from the outside value is about it
    // too: `"true" in v` and `v.strip().lower() == "true"`.
    let enabled = entry("m.enabled");
    assert!(
        !enabled["cases"].as_array().unwrap().is_empty(),
        "{enabled}"
    );
    assert_eq!(enabled["counts"]["output_changed"], 0, "{enabled}");
    // Where the two answers give the same result, the versions agree on
    // the value the case assumes; where they do not, they decide on
    // different outside values.
    for case in enabled["cases"].as_array().unwrap() {
        let differ = case["before"]["result"] != case["after"]["result"];
        assert_eq!(
            case["unknown"] == true || case["outside_changed"] == true,
            differ,
            "{case}"
        );
    }
    // One outside dependency in place of another (`search` before,
    // `finditer` after): how their answers relate is not known, so no case
    // counts as changed or as the same.
    let is_pem = entry("m.is_pem");
    assert!(!is_pem["cases"].as_array().unwrap().is_empty(), "{is_pem}");
    for case in is_pem["cases"].as_array().unwrap() {
        assert!(
            case["unknown"] == true || case["outside_changed"] == true,
            "{case}"
        );
    }
    // One question names another call in each version: `bool(get()#1)`
    // is about `get("pid")` before and about `get("url")` after.
    let alive = entry("m.alive");
    assert!(!alive["cases"].as_array().unwrap().is_empty(), "{alive}");
    assert_eq!(alive["counts"]["output_changed"], 0, "{alive}");
    // A case whose answers give both versions the same result and path
    // fits one world (both values truthy): the same. In others the
    // versions decide on different outside values.
    for case in alive["cases"].as_array().unwrap() {
        if case["before"]["result"] != case["after"]["result"] {
            assert!(
                case["unknown"] == true || case["outside_changed"] == true,
                "{case}"
            );
        }
    }
    assert!(
        alive["counts"]["outside_changed"].as_u64().unwrap() > 0,
        "{alive}"
    );
    // A check only the new version makes is a change.
    let status = entry("m.status");
    assert_eq!(status["counts"]["unknown"], 0, "{status}");
    assert!(
        status["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{status}"
    );
    let checked = entry("m.checked");
    assert_eq!(checked["counts"]["unknown"], 0, "{checked}");
    assert!(
        checked["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{checked}"
    );
}

/// Explore answers the questions about external values both ways, marks
/// the cases that rely on outside code, and makes up no value for an
/// outside result the code uses as an object or a collection.
#[test]
fn explore_follows_external_values_with_questions() {
    let repo = outside_repo();
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored"))
            .clone()
    };
    let dims = |e: &Value| -> Vec<String> {
        e["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_owned())
            .collect()
    };

    let ok = entry("m.ok");
    assert!(
        dims(&ok).contains(&"?bool(requests.get()#1.ok)".to_owned()),
        "{ok}"
    );
    assert_eq!(ok["counts"]["unknown"], 0, "{ok}");
    assert!(ok["counts"]["output_changed"].as_u64().unwrap() > 0, "{ok}");
    assert!(ok["counts"]["same"].as_u64().unwrap() > 0, "{ok}");
    // Every case went past the outside call.
    assert_eq!(
        ok["counts"]["external"].as_u64().unwrap() as usize,
        ok["cases"].as_array().unwrap().len(),
        "{ok}"
    );
    assert!(
        ok["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["external"] == true)
    );

    // A loop over an outside result: no item or one item, no made-up number.
    let count = entry("m.count");
    assert_eq!(
        dims(&count),
        ["url", "?requests.get()#1.json()#1 has items"],
        "{count}"
    );
    assert_eq!(count["counts"]["same_error"], 0, "{count}");
    assert_eq!(count["counts"]["unknown"], 0, "{count}");
    assert!(
        count["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{count}"
    );

    // A class from a third-party package in isinstance(): a question.
    let resolve = entry("m.resolve");
    assert!(
        dims(&resolve)
            .iter()
            .any(|d| d.starts_with("?isinstance(") && d.ends_with("peewee.Proxy)")),
        "{resolve}"
    );
    assert_eq!(resolve["counts"]["unknown"], 0, "{resolve}");
    assert!(
        resolve["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{resolve}"
    );

    // Without an outside call nothing is marked.
    let plain = entry("m.plain");
    assert_eq!(plain["counts"]["external"], 0, "{plain}");
    assert!(
        plain["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["external"] == false)
    );

    let summary = std::fs::read_to_string(out.path().join("summary.md")).unwrap();
    assert!(
        summary.contains("of the known cases rely on code outside the repository"),
        "{summary}"
    );
}

/// `object()` in a function body is a local sentinel with its own identity.
#[test]
fn object_call_gives_a_local_sentinel() {
    let src = "def pick(d, key, n):\n    missing = object()\n    v = d.get(key, missing)\n    if v is missing:\n        return n + 1\n    return v\n";
    let repo = scenario_repo(src, &src.replace("n + 1", "n + 2"));
    let out = tempfile::tempdir().unwrap();
    let files = [
        write_scenario(
            out.path(),
            "absent.json",
            &serde_json::json!({"scenario_version": "0.1", "id": "absent", "entry": "m.pick",
                "inputs": {"d": {"a": 5}, "key": "b", "n": 1}}),
        ),
        write_scenario(
            out.path(),
            "present.json",
            &serde_json::json!({"scenario_version": "0.1", "id": "present", "entry": "m.pick",
                "inputs": {"d": {"a": 5}, "key": "a", "n": 1}}),
        ),
    ];
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let run = |i: usize| &r["scenario_runs"][i];
    assert_eq!(
        run(0)["before"]["result"]["repr"],
        "2",
        "{}",
        run(0)["before"]
    );
    assert_eq!(run(0)["after"]["result"]["repr"], "3");
    assert_eq!(run(1)["after"]["result"]["repr"], "5");
    assert_eq!(run(1)["result"]["comparison"], "SAME");
}

/// A module constant longer than the evaluator's string limit (an embedded
/// template) is no Explore sample: it once ended the whole analysis with
/// "strings longer than 10000 bytes are not supported".
#[test]
fn long_constants_are_not_explore_samples() {
    let before = format!(
        "BODY = \"{}\"\n\n\ndef same(body):\n    if body == BODY:\n        return 1\n    return 2\n",
        "a".repeat(10_050)
    );
    let after = before.replace("return 2", "return 3");
    let repo = scenario_repo(&before, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.same")
        .expect("m.same is explored")
        .clone();
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

const CLASS_DECORATORS: &str = r#"
REGISTRY = {}


def guard(f):
    def wrapper(*args):
        return None
    return wrapper


def wrap_all(decorator):
    def apply(cls):
        for k, v in list(cls.__dict__.items()):
            if callable(v):
                setattr(cls, k, decorator(v))
        return cls
    return apply


def register(cls):
    REGISTRY[cls.__name__] = cls
    return cls


@wrap_all(guard)
class Wrapped:
    @staticmethod
    def get(x):
        return x + 1


@register
class Registered:
    @staticmethod
    def get(x):
        return x + 1


def wrapped(x: int):
    return Wrapped.get(x)


def registered(x: int):
    return Registered.get(x)
"#;

/// A class decorator may replace the methods of its class (`setattr(cls,
/// k, wrap(v))` for each of them): a call runs what it set, not the
/// undecorated body. A decorator that only registers the class leaves its
/// methods alone.
#[test]
fn class_decorators_that_replace_methods_are_followed() {
    let after = CLASS_DECORATORS.replace("return x + 1", "return x + 2");
    let repo = scenario_repo(CLASS_DECORATORS, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored"))
            .clone()
    };
    let wrapped = entry("m.wrapped");
    assert!(
        !wrapped["cases"].as_array().unwrap().is_empty(),
        "{wrapped}"
    );
    assert_eq!(
        wrapped["counts"]["same"].as_u64().unwrap() as usize,
        wrapped["cases"].as_array().unwrap().len(),
        "{wrapped}"
    );
    assert_eq!(
        wrapped["cases"][0]["after"]["result"]["type"], "NoneType",
        "{wrapped}"
    );
    let registered = entry("m.registered");
    assert_eq!(registered["counts"]["unknown"], 0, "{registered}");
    assert!(
        registered["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{registered}"
    );
}

const PILOT_FALSE_CHANGES: &str = r#"
from typing import Generic, TypeVar

T = TypeVar("T")


class InputError(Exception):
    pass


class Box(Generic[T]):
    def __init__(self, v):
        self.v = v


class Point:
    pass


def renamed(uid: str, n: int):
    return uid + str(n)


def table(i: int):
    t = {}
    return t[i]


def raising(d: int):
    if d > 0:
        raise InputError("t")
    return 1


def boxed(x: int):
    return Box(x).v


def _key(d):
    return d.split(".")


def unused(d: int):
    k = _key(d)
    return 1


def point(x: int):
    p = Point()
    p.a = x
    p.b = 1
    return p
"#;

/// False changes the pilot on 500 new repositories found: parameters
/// renamed or given in place of a table the old version built; the class
/// held in `error_type` named as the exception; `Box[int]` of a
/// `Generic[T]` class raising; a str method called on an int going on;
/// attributes set in another order counting as another object.
#[test]
fn pilot_false_changes_are_gone() {
    let after = PILOT_FALSE_CHANGES
        .replace(
            "def renamed(uid: str, n: int):\n    return uid + str(n)",
            "def renamed(output_file: str, n: int):\n    return output_file + str(n)",
        )
        .replace(
            "def table(i: int):\n    t = {}\n    return t[i]",
            "def table(i: int, t: dict):\n    return t[i]",
        )
        .replace(
            "def raising(d: int):\n    if d > 0:\n        raise InputError(\"t\")",
            "def raising(d: int, *, error_type=InputError):\n    if d > 0:\n        raise error_type(\"t\")",
        )
        .replace("return Box(x).v", "return Box[int](x).v")
        .replace("    k = _key(d)\n    return 1", "    k = _key(d)\n    return 2")
        .replace(
            "    p.a = x\n    p.b = 1",
            "    p.b = 1\n    p.a = x",
        );
    assert!(after.contains("output_file") && after.contains("p.b = 1\n    p.a = x"));
    let repo = scenario_repo(PILOT_FALSE_CHANGES, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored"))
            .clone()
    };
    for name in ["m.renamed", "m.table"] {
        let e = entry(name);
        assert!(
            e["skipped"]
                .as_str()
                .is_some_and(|s| s.contains("taken by one version only")),
            "{e}"
        );
    }
    for name in ["m.raising", "m.boxed", "m.point"] {
        let e = entry(name);
        assert_eq!(e["counts"]["output_changed"], 0, "{e}");
        assert_eq!(e["counts"]["error_changed"], 0, "{e}");
    }
    // `1 .split(".")` raises in both versions; only an input that stands for
    // any value comes to the changed `return`.
    let unused = entry("m.unused");
    for case in unused["cases"].as_array().unwrap() {
        let of_the_type = case["inputs"]["d"]["type"] == "int";
        assert_eq!(case["output_changed"], !of_the_type, "{case}");
        assert!(of_the_type || case["confidence"] == "medium", "{case}");
    }
    assert!(
        unused["counts"]["same_error"].as_u64().unwrap() > 0,
        "{unused}"
    );
    assert!(
        unused
            .to_string()
            .contains("AttributeError: 'int' object has no attribute 'split'"),
        "{unused}"
    );
    let point = entry("m.point");
    assert!(point["counts"]["same"].as_u64().unwrap() > 0, "{point}");
}

/// A made-up stub value of the wrong kind (a number for a call whose
/// result the code uses as an object) makes a method lookup raise
/// `AttributeError`; that error says nothing about the code, so the case
/// runs again with an object placeholder for the stub, and is never an
/// error change or a shared error on the made-up value.
#[test]
fn attribute_errors_on_stub_values_are_unknown() {
    let before = "class Client:\n    def __init__(self):\n        self.sock = open_socket()\n\n    def get(self, path):\n        return self.sock.recv(path)\n\n\ndef fetch(path):\n    with Client() as c:\n        return c.get(path)\n\n\ndef label(path):\n    code = fetch(path)\n    if code is None:\n        return None[0]\n    return code.upper()\n";
    let after = before.replace("return None[0]", "return \"none\"");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let ex = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.label")
        .expect("m.label is explored")
        .clone();
    let cases = ex["cases"].as_array().unwrap();
    let on_stub: Vec<&serde_json::Value> = cases
        .iter()
        .filter(|c| {
            ["before", "after"].iter().any(|s| {
                c[s]["reason"]
                    .as_str()
                    .is_some_and(|r| r.starts_with("AttributeError: 'int' object"))
            })
        })
        .collect();
    assert!(on_stub.iter().all(|c| c["unknown"] == true), "{ex:#}");
    // The retried cases (object placeholder for `fetch`) are UNKNOWN, not
    // errors about the made-up number.
    assert!(ex["counts"]["unknown"].as_u64().unwrap() > 0, "{ex:#}");
    assert_eq!(ex["counts"]["same_error"], 0, "{ex:#}");
}

#[test]
fn the_verify_prompt_lists_findings_and_code_of_both_versions() {
    let before = "import requests\n\n\ndef ratio(a, b):\n    if b == 0:\n        return 0\n    return a / b\n\n\ndef label(s):\n    return s.strip()\n\n\ndef rate(country):\n    resp = requests.get('https://rates.example/' + country)\n    if resp.status_code != 200:\n        return 15.0\n    return resp.json()['rate']\n";
    let after = "import requests\n\n\ndef ratio(a, b):\n    return a / b\n\n\ndef label(s):\n    return s.strip() + ' ```'\n\n\ndef rate(country):\n    resp = requests.get('https://rates.example/' + country.lower())\n    if resp.status_code != 200:\n        return 15.0\n    return resp.json()['rate']\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("verify-prompt.md"));
    let prompt = std::fs::read_to_string(out.path().join("verify-prompt.md")).unwrap();
    for part in [
        "## Your task",
        "- `m.ratio` (function, modified)",
        // Highest confidence first: an output changed with nothing made
        // up for outside code, then errors changed for made-up inputs.
        "### 1. `m.label`: output changed in 5 of 5 cases (confidence: 5 high)",
        "### 2. `m.ratio`: errors changed in",
        "inputs: a=`0`, b=`0`",
        "   - before: returns `0`",
        "   - after: raises `ZeroDivisionError: division by zero`",
        "### `m.ratio` — before (`m.py`, line 4)",
        "    if b == 0:",
        "### `m.ratio` — after (`m.py`, line 4)",
        // Outside calls with different arguments: how they differ.
        "### `m.rate`:",
        "- `uses requests.get(",
        // A backtick fence in the code gets a longer fence around it.
        "````python\ndef label(s):\n    return s.strip() + ' ```'\n````",
    ] {
        assert!(prompt.contains(part), "missing {part:?} in\n{prompt}");
    }
    // The output directory can be reused: the prompt is one of its files.
    let again = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(again.status.success());
}

fn explored(dir: &std::path::Path, entry: &str) -> serde_json::Value {
    let data = report(dir);
    data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == entry)
        .unwrap_or_else(|| panic!("{entry} is explored"))
        .clone()
}

fn explore_ok(before: &str, after: &str) -> tempfile::TempDir {
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    out
}

#[test]
fn parameters_of_framework_classes_are_values_from_outside() {
    let before = "from pathlib import Path\n\nfrom fastapi import Request\nfrom sqlalchemy.ext.asyncio import AsyncSession\n\n\ndef audit(request, db, path):\n    return None\n\n\ndef route(request: Request, db: AsyncSession, path: Path, n: int):\n    audit(request, db, path)\n    return n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.route");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    let names: Vec<&str> = entry["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"request") && names.contains(&"db"),
        "{names:?}"
    );
}

#[test]
fn routes_registered_inside_a_factory_run_with_its_variables() {
    let before = "from fastapi import FastAPI\n\n\ndef create_app(title='svc'):\n    app = FastAPI()\n    name = title.upper()\n\n    @app.get('/')\n    def index(n: int):\n        return {'name': name, 'n': n * 2}\n\n    return app\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.create_app.index");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap();
    assert!(
        case["after"]["result"]["repr"]
            .as_str()
            .unwrap()
            .contains("'SVC'"),
        "{case}"
    );
}

/// A factory parameter annotated with a class of the analyzed code gets an
/// object of that class made with no arguments, so methods called on it
/// run instead of needing a stub.
#[test]
fn factory_parameters_of_analyzed_classes_are_built_with_no_arguments() {
    let before = "class Ctx:\n    def __init__(self, name: str = 'synthetic'):\n        self.name = name\n\n    def provider(self):\n        return self.name.upper()\n\n\ndef build(ctx: Ctx):\n    def tool(n: int):\n        return ctx.provider() + str(n * 2)\n\n    return [tool]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.build.tool");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap_or_else(|| panic!("{entry}"));
    assert!(
        case["after"]["result"]["repr"]
            .as_str()
            .unwrap()
            .starts_with("'SYNTHETIC"),
        "{case}"
    );
}

/// A synthesized input named after an analyzed class (`game: Game` whose
/// other fields Explore cannot build) runs that class's methods on itself,
/// and its fields get the kinds the dataclass declares (Enum members).
#[test]
fn methods_of_synthesized_inputs_run_on_declared_field_kinds() {
    let before = "from dataclasses import dataclass\nfrom enum import Enum\n\n\nclass Status(Enum):\n    started = 'started'\n    complete = 'complete'\n\n\nclass Player:\n    def __init__(self, conn, name):\n        self.conn = conn\n        self.name = name\n\n\n@dataclass\nclass Game:\n    id: int\n    author: Player\n    status: Status\n\n    def is_complete(self):\n        return self.status == Status.complete\n\n\ndef results(game: Game, n: int):\n    if not game.is_complete():\n        raise ValueError('not finished')\n    return n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.results");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let dims = entry["dimensions"].as_array().unwrap();
    let status = dims
        .iter()
        .find(|d| d["name"] == "game.status")
        .unwrap_or_else(|| panic!("{entry}"));
    let reprs: Vec<&str> = status["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["repr"].as_str().unwrap())
        .collect();
    assert_eq!(
        reprs,
        [
            "<Status.started: 'started'>",
            "<Status.complete: 'complete'>"
        ],
        "{entry}"
    );
    // The method runs: no stub stands in for it.
    assert!(
        !dims.iter().any(|d| d["name"] == "m.Game.is_complete"),
        "{entry}"
    );
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert!(
        entry["counts"]["same_error"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// Unpacking a value from outside into call arguments makes a number of
/// arguments not known: `zip(*np.where(m))` is another value from outside,
/// other calls are unknown instead of getting one argument. A display takes
/// no item or one, as `list(...)` does.
#[test]
fn values_from_outside_unpacked_into_arguments_have_no_made_up_length() {
    let before = "import numpy as np\n\n\ndef edges(adj, k):\n    out = []\n    for a, b in zip(*np.where(adj)):\n        out.append((a, b))\n    return [k * 2, len(out)]\n\n\ndef spread(adj, k):\n    return [k * 2, max(*np.where(adj))]\n\n\ndef listed(adj, k):\n    return [k * 2, [*np.where(adj)]]\n";
    let after = before.replace("k * 2", "k * 3");
    let out = explore_ok(before, &after);
    let edges = explored(out.path(), "m.edges");
    assert_eq!(edges["counts"]["unknown"], 0, "{edges}");
    assert!(
        edges["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{edges}"
    );
    let spread = explored(out.path(), "m.spread");
    assert_eq!(spread["counts"]["output_changed"], 0, "{spread}");
    let reason = spread["cases"][0]["before"]["reason"].to_string();
    assert!(
        reason.contains("unpacked from a value from outside"),
        "{spread}"
    );
    let listed = explored(out.path(), "m.listed");
    assert_eq!(listed["counts"]["unknown"], 0, "{listed}");
    assert!(
        listed["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{listed}"
    );
    assert!(
        listed["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "?numpy.where()#1 has items"),
        "{listed}"
    );
}

/// A wrong-kind error is put down to a stub only when a used stub's value
/// has that kind: an `int` input used as an object, with only the clock
/// stubbed with a float, is an error of the code for that input.
#[test]
fn wrong_kind_errors_of_inputs_are_not_put_down_to_stubs() {
    let before = "import time\n\n\ndef elapsed(count: int, n: int):\n    start = time.monotonic()\n    if n > 1:\n        return count.total\n    return [n * 2, start]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.elapsed");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["same_error"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// `min`/`max` of a value from outside the analyzed code and a plain value
/// ask the same question `<`/`>` would, instead of stopping the run.
#[test]
fn min_and_max_with_a_value_from_outside_ask_a_question() {
    let before = "import requests\n\n\ndef capped(url, n: int):\n    r = requests.get(url)\n    return [n * 2, min(r.status_code, 300), max(0, r.status_code)]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.capped");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let names: Vec<&str> = entry["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    // `min(a, b)` is `b if b < a else a`; `max(a, b)` is `b if b > a else a`.
    assert!(
        names.contains(&"?requests.get()#1.status_code < 300")
            || names.contains(&"?requests.get()#1.status_code > 300"),
        "{names:?}"
    );
    assert!(
        names.contains(&"?requests.get()#1.status_code > 0"),
        "{names:?}"
    );
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// A file is outside the analyzed code: `open()` gives a value from outside,
/// read through its methods, so the run goes on.
#[test]
fn files_opened_by_the_code_are_values_from_outside() {
    let before = "def load(path, n: int):\n    with open(path, encoding='utf-8') as f:\n        text = f.read()\n    return [n * 2, text]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.load");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap_or_else(|| panic!("{entry}"));
    let repr = case["after"]["result"]["repr"].as_str().unwrap();
    assert!(repr.contains("<external open("), "{repr}");
}

fn explore_repo(repo: &Repo) -> tempfile::TempDir {
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    out
}

/// A compatibility flag set in `try: ... except ImportError:` to a literal
/// or to another module constant (`_FLAVOR = _VERSION_1`) depends on what
/// is installed: Explore asks about it instead of stopping.
#[test]
fn compat_flags_bound_to_module_constants_are_questions() {
    let repo = Repo::new();
    repo.write("pkg/__init__.py", "");
    repo.write(
        "pkg/compat.py",
        "_VERSION_1 = \"1\"\ntry:\n    from aioredis import BlockingConnectionPool\n\n    _FLAVOR = \"2\"\nexcept ImportError:\n    from aioredis import create_pool as BlockingConnectionPool\n\n    _FLAVOR = _VERSION_1\n\nIS_VERSION_1 = _FLAVOR == _VERSION_1\n",
    );
    let before = "from .compat import IS_VERSION_1\n\n\ndef options(n: int):\n    kwargs = {}\n    if IS_VERSION_1:\n        kwargs[\"maxsize\"] = n\n    else:\n        kwargs[\"max_connections\"] = n\n    return kwargs\n";
    repo.write("pkg/backend.py", before);
    repo.commit("before");
    repo.write(
        "pkg/backend.py",
        &before.replace("= n\n    return", "= n + 1\n    return"),
    );
    repo.commit("after");
    let out = explore_repo(&repo);
    let entry = explored(out.path(), "pkg.backend.options");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// A dataclass field whose default is a tuple of literals takes it.
#[test]
fn tuple_defaults_of_dataclass_fields_are_values() {
    let before = "from dataclasses import dataclass\nfrom typing import Tuple\n\n\n@dataclass\nclass Policy:\n    allow: Tuple[str, ...] = (\"a\", \"b\")\n    limit: int = 5\n\n\ndef allowed(vendor: str):\n    return vendor in Policy().allow\n";
    let after = before.replace("return vendor in", "return vendor not in");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.allowed");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `field(default_factory=f)` calls `f` for each object: a function of the
/// analyzed code runs, and `time.time` reads the clock.
#[test]
fn dataclass_default_factories_are_called() {
    let before = "import time\nfrom dataclasses import dataclass, field\n\n\ndef _new_id():\n    return \"id-1\"\n\n\n@dataclass\nclass Entry:\n    amount: int\n    ts: float = field(default_factory=time.time)\n    ident: str = field(default_factory=_new_id)\n\n\ndef make(amount: int):\n    e = Entry(amount)\n    return e.amount * 2, e.ident\n";
    let after = before.replace("e.amount * 2", "e.amount * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.make");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["inputs"]["amount"]["repr"] == "1")
        .unwrap_or_else(|| panic!("a case with amount=1: {entry}"));
    assert_eq!(case["before"]["result"]["repr"], "(2, 'id-1')", "{case}");
    assert_eq!(case["after"]["result"]["repr"], "(3, 'id-1')", "{case}");
}

/// `dict(row)` of a value from outside the analyzed code is a value from
/// outside, the same in both versions when made from the same row.
#[test]
fn dict_of_an_outside_value_is_an_outside_value() {
    let before = "import sqlite3\n\n\ndef get_job(path: str, job_id: str):\n    con = sqlite3.connect(path)\n    row = con.execute(\"SELECT * FROM jobs WHERE id = ?\", (job_id,)).fetchone()\n    if not row:\n        return None\n    return dict(row)\n";
    let after = before.replace("return None", "return {}");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.get_job");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// A method a `str` Enum defines is that method, not a `str` method
/// (`action.is_form()` of starlette-admin's `RequestAction`).
#[test]
fn methods_of_str_enums_are_their_own() {
    let before = "from enum import Enum\n\n\nclass Action(str, Enum):\n    LIST = \"LIST\"\n    CREATE = \"CREATE\"\n    EDIT = \"EDIT\"\n\n    def is_form(self) -> bool:\n        return self.value in [self.CREATE, self.EDIT]\n\n\ndef links(action: Action, n: int):\n    if action.is_form():\n        return [\"form\", n]\n    return [n]\n";
    let after = before.replace("return [n]\n", "return [n, 0]\n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.links");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// An exception class from outside imported in a factory (`from fastapi
/// import HTTPException` in `create_app`) is raised and caught by its name.
#[test]
fn outside_exception_classes_imported_in_a_function_are_raised() {
    let before = "def create_app():\n    from fastapi import FastAPI, HTTPException\n\n    app = FastAPI()\n\n    @app.get(\"/items/{n}\")\n    def item(n: int):\n        if n < 0:\n            raise HTTPException(status_code=404, detail=\"missing\")\n        try:\n            if n > 5:\n                raise HTTPException(status_code=400, detail=\"big\")\n        except HTTPException:\n            return \"caught\"\n        return n * 2\n\n    return app\n";
    let after = before.replace("return n * 2", "return n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.create_app.item");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same_error"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `field(default_factory=lambda: ...)` runs the lambda for each object,
/// in its module's scope; `default_factory=time.time` reads the clock.
#[test]
fn default_factory_lambdas_run_for_each_object() {
    let before = "import time\nimport uuid\nfrom collections import deque\nfrom dataclasses import dataclass, field\n\n\n@dataclass\nclass Entry:\n    amount: int\n    ts: float = field(default_factory=time.time)\n    id: str = field(default_factory=lambda: \"le_\" + uuid.uuid4().hex[:12])\n    window: deque = field(default_factory=lambda: deque(maxlen=3))\n\n\ndef make(amount: int):\n    e = Entry(amount)\n    e.window.append(amount)\n    return [e.amount * 2, len(e.window)]\n";
    let after = before.replace("e.amount * 2", "e.amount * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.make");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// A parameter default computed from constants (`referer=BASE + "/"`) is
/// that value, `dt.astimezone()` is a value from outside (the machine's
/// time zone), and `isinstance(v, (datetime, date, time))` is decided.
#[test]
fn constant_defaults_astimezone_and_datetime_classes() {
    let before = "from datetime import date, datetime, time, timezone\n\nBASE = \"https://x.org\"\n\n\ndef today(n: int, referer: str = BASE + \"/\"):\n    day = datetime.now(timezone.utc).astimezone().date().isoformat()\n    if isinstance(n, (datetime, date, time)):\n        return None\n    if n > 2:\n        return [day, referer]\n    return [n * 2, referer]\n\n\ndef caller(n: int):\n    return today(n)\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.today", "m.caller"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
    let entry = explored(out.path(), "m.caller");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["inputs"]["n"]["repr"] == "1")
        .unwrap();
    assert_eq!(
        case["before"]["result"]["repr"], "[2, 'https://x.org/']",
        "{case}"
    );
}

/// Other defaults of module-level functions and methods are computed in the
/// module's scope once per run, as the `def` does at import time: the calls
/// that use a mutable default share it (`seen=[]` grows from one call to
/// the next), `1 << 4`, a list of classes and `{}` are values. A method's
/// default that reads a name of its class body is not computed.
#[test]
fn defaults_are_computed_once_in_the_module_scope() {
    let before = "def remember(n, seen=[]):\n    seen.append(n)\n    return len(seen)\n\n\ndef settings(size=1 << 4, errors=[ValueError, KeyError], cfg={}, sep=\", \".join([\"a\", \"b\"])):\n    cfg[\"k\"] = cfg.get(\"k\", 0) + 1\n    return [size, len(errors), cfg[\"k\"], sep]\n\n\ndef caller(n: int):\n    first = remember(n)\n    second = remember(n)\n    return [first, second] + settings() + settings()[2:3] + [n * 2]\n\n\nclass Box:\n    LIMIT = [1]\n\n    def count(self, n: int, cap=len(LIMIT)):\n        return n * cap\n\n\ndef boxed(n: int):\n    return Box().count(n) + n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.caller");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["inputs"]["n"]["repr"] == "1")
        .unwrap();
    assert_eq!(
        case["before"]["result"]["repr"], "[1, 2, 16, 2, 1, 'a, b', 2, 2]",
        "{case}"
    );
    // `count` is the same in both versions: what it gives is a value from
    // outside, for a default that is not computed.
    let entry = explored(out.path(), "m.boxed");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    assert!(
        entry.to_string().contains("<external m.Box.count("),
        "{entry}"
    );
}

/// A class method a class of the analyzed code inherits from a base outside
/// it (`Out.model_validate(data)` of a pydantic model) is a value from
/// outside named by the call.
#[test]
fn inherited_class_methods_of_outside_bases_are_outside_calls() {
    let before = "from pydantic import BaseModel\n\n\nclass Out(BaseModel):\n    id: int\n    name: str\n\n\ndef respond(n: int):\n    out = Out.model_validate({\"id\": n, \"name\": \"x\"})\n    if n > 3:\n        return out\n    return n * 2\n";
    let after = before.replace("return n * 2", "return n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.respond");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `__import__("threading")` with a literal name of a stdlib module is that
/// module, as `import threading` binds it (`__import__("threading").Lock()`).
#[test]
fn dunder_import_of_a_stdlib_module_is_the_module() {
    let before = "_lock = __import__(\"threading\").Lock()\n_count = {\"n\": 0}\n\n\ndef bump(k: int):\n    with _lock:\n        _count[\"n\"] += k\n        return _count[\"n\"]\n";
    let after = before.replace("+= k\n", "+= k * 2\n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.bump");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `json.dumps(v, default=str)` writes what the encoder cannot with
/// `str()`, the object's own `__str__` included, as CPython does.
#[test]
fn json_dumps_default_is_called_for_what_the_encoder_cannot_write() {
    let before = "import json\nfrom datetime import date\n\n\nclass Job:\n    def __init__(self, n):\n        self.n = n\n\n    def __str__(self):\n        return f\"Job#{self.n}\"\n\n\ndef dump(n: int):\n    data = {\"n\": n, \"when\": date(2024, 1, 2), \"job\": Job(n), \"tags\": {\"a\"}}\n    return json.dumps(data, indent=2, default=str)\n";
    let after = before.replace("\"n\": n,", "\"n\": n + 1,");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.dump");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["inputs"]["n"]["repr"] == "1")
        .unwrap();
    assert_eq!(
        case["before"]["result"]["repr"],
        "'{\\n  \"n\": 1,\\n  \"when\": \"2024-01-02\",\\n  \"job\": \"Job#1\",\\n  \"tags\": \"{\\'a\\'}\"\\n}'",
        "{case}"
    );
}

/// `input()` is outside text that Explore asks about; tools registered on
/// a `fastmcp.FastMCP` or `mcp.server.mcpserver.MCPServer` are the
/// functions themselves.
#[test]
fn input_and_mcp_tool_decorators() {
    let before = "from fastmcp import FastMCP\nfrom mcp.server.mcpserver import MCPServer\n\nmcp = FastMCP(\"x\")\nsrv = MCPServer(\"y\")\n\n\n@mcp.tool(title=\"Search\", annotations={\"readOnlyHint\": True})\ndef search(n: int):\n    return n * 2\n\n\n@srv.tool(annotations=None)\ndef plan(n: int):\n    return search(n) + 1\n\n\ndef ask(n: int):\n    choice = input(\"> \")\n    if choice == \"y\":\n        return search(n)\n    return [choice.strip(), n]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.search", "m.plan", "m.ask"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
    let entry = explored(out.path(), "m.ask");
    assert!(
        entry["dimensions"].to_string().contains("input()"),
        "{entry}"
    );
}

/// Defaults `frozenset()`, `tuple()` and a name imported from outside
/// (`auth=USE_CLIENT_DEFAULT`) are known; parameters annotated with a set
/// type or a bare `list` or `tuple` get containers.
#[test]
fn empty_and_outside_defaults_and_container_inputs() {
    let before = "from typing import AbstractSet\nfrom httpx import USE_CLIENT_DEFAULT\n\n\ndef keys(fields: list, persist: AbstractSet[str] = frozenset(), empty: tuple = tuple(), tags: set[str] = None):\n    return [f for f in fields if f not in persist] + list(empty) + [len(fields) * 2, len(tags or ())]\n\n\ndef call(n: int, auth=USE_CLIENT_DEFAULT):\n    if auth is USE_CLIENT_DEFAULT:\n        return n * 2\n    return None\n";
    let after = before.replace("* 2", "* 3");
    let out = explore_ok(before, &after);
    for name in ["m.keys", "m.call"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
    let entry = explored(out.path(), "m.keys");
    let cases = entry["cases"].to_string();
    assert!(cases.contains("frozenset({''})"), "{cases}");
    assert!(cases.contains("{'"), "{cases}");
}

/// A pydantic model of the analyzed code holds what pydantic makes of the
/// values it is given (types, `Literal`, Enum, a nested model, `Field`
/// bounds, validators) and its defaults. A value out of bounds and a
/// required field not given raise pydantic's error.
#[test]
fn pydantic_model_fields_kept_by_validation_are_set() {
    let before = "from enum import Enum\nfrom typing import Literal, Optional\nfrom pydantic import BaseModel, Field, field_validator\n\nMAX = 48\n\n\nclass Kind(str, Enum):\n    TRAIN = \"train\"\n    BUS = \"bus\"\n\n\nclass Leg(BaseModel):\n    stop: str\n\n\nclass Req(BaseModel):\n    origin: str = Field(min_length=1, description=\"Start\")\n    mode: Literal[\"all\", \"train\"] = \"all\"\n    kind: Kind = Kind.TRAIN\n    leg: Optional[Leg] = None\n    max_results: int = Field(default=24, ge=1, le=MAX)\n\n\nclass Checked(BaseModel):\n    n: int\n\n    @field_validator(\"n\")\n    @classmethod\n    def double(cls, v):\n        return v * 2\n\n\ndef trip(origin: str, n: int):\n    req = Req(origin=origin, max_results=n, leg=Leg(stop=\"x\"))\n    return [req.max_results * 2, req.mode, req.kind.value, req.leg.stop, len(req.origin)]\n\n\ndef missing(n: int):\n    req = Req(max_results=n)\n    return req.max_results * 2\n\n\ndef checked(n: int):\n    return Checked(n=n).n * 2\n";
    let after = before.replace("* 2", "* 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.trip");
    let cases = entry["cases"].as_array().unwrap();
    for k in cases {
        let origin = k["inputs"]["origin"]["repr"].as_str().unwrap();
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let valid = origin != "''" && (1..=48).contains(&n);
        if valid {
            assert_eq!(k["output_changed"], true, "{k}");
            let repr = k["before"]["result"]["repr"].as_str().unwrap();
            let want = format!("[{}, 'all', 'train', 'x', {}]", n * 2, origin.len() - 2);
            assert_eq!(repr, want, "{k}");
        } else {
            let refused = |side: &str| {
                let reason = k[side]["reason"].as_str().unwrap_or_default();
                reason.starts_with("pydantic.ValidationError: ")
            };
            assert!(refused("before") && refused("after"), "{k}");
        }
    }
    assert!(cases.iter().any(|k| k["output_changed"] == true), "{entry}");
    let entry = explored(out.path(), "m.missing");
    for k in entry["cases"].as_array().unwrap() {
        let reason = k["before"]["reason"].as_str().unwrap();
        assert!(reason.contains("origin: Field required"), "{k}");
        assert_eq!(k["before"]["reason"], k["after"]["reason"], "{k}");
    }
    // The validator doubles too, in each version by its own number.
    let entry = explored(out.path(), "m.checked");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        for (side, by) in [("before", 2), ("after", 3)] {
            let repr = k[side]["result"]["repr"].as_str().unwrap();
            assert_eq!(repr, (n * by * by).to_string(), "{k}");
        }
    }
}

/// Outside text (`str(v)`, a slice of it) given to a `str` field is kept by
/// the model; that it was checked against a length shows as a call outside
/// the code, and the other fields are what they are given.
#[test]
fn pydantic_str_fields_keep_outside_text() {
    let before = "import requests\nfrom pydantic import BaseModel, Field\n\n\nclass Trip(BaseModel):\n    origin: str = Field(max_length=40)\n    date: str = Field(description=\"day\")\n    nights: int = 7\n\n\ndef plan(url: str, n: int):\n    when = str(requests.get(url).json()[\"departure\"])\n    trip = Trip(origin=\"Kyiv\", date=when[:10])\n    return trip.date, trip.origin, trip.nights, n * 2\n\n\ndef bounded(url: str, n: int):\n    name = str(requests.get(url).json()[\"origin\"])\n    trip = Trip(origin=name, date=\"x\", nights=n)\n    return trip.nights, n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.plan");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let entry = explored(out.path(), "m.bounded");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(entry.to_string().contains("(2, 4)"), "{entry}");
}

/// `with a(), b as x, c() as y:` runs as nested `with` statements, so a
/// `@contextmanager` method among several items runs the rest where it
/// yields; an exception passes through each manager in reverse order.
#[test]
fn with_several_items_including_contextmanagers() {
    let before = "from contextlib import contextmanager\n\n\nclass Plain:\n    def __init__(self, log):\n        self.log = log\n\n    def __enter__(self):\n        self.log.append(\"enter\")\n        return 7\n\n    def __exit__(self, *a):\n        self.log.append(\"exit\")\n        return False\n\n\nclass Store:\n    def __init__(self):\n        self.depth = 0\n        self.log = []\n\n    @contextmanager\n    def lock(self):\n        self.depth += 1\n        try:\n            yield\n        finally:\n            self.depth -= 1\n\n    @contextmanager\n    def conn(self, n):\n        self.log.append(\"open\")\n        try:\n            yield n * 10\n        finally:\n            self.log.append(\"close\")\n\n\ndef run(n: int):\n    s = Store()\n    try:\n        with s.lock(), Plain(s.log) as p, s.conn(n) as c:\n            inside = s.depth\n            if n > 3:\n                raise ValueError(\"big\")\n            out = c + p * 2 + inside\n    except ValueError:\n        out = -1\n    return [out, s.depth, s.log]\n";
    let after = before.replace("p * 2", "p * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.run");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let out = if n > 3 { -1 } else { n * 10 + 14 + 1 };
        let want = format!("[{out}, 0, ['enter', 'open', 'close', 'exit']]");
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// Calling a `@contextmanager` function outside a `with` statement gives
/// the manager: a later `with` (on a variable, or on what a helper
/// returned) runs its generator; entering it twice raises, as in Python.
#[test]
fn contextmanager_called_before_the_with_statement() {
    let before = "from contextlib import contextmanager, nullcontext\n\n\nclass Locks:\n    def __init__(self):\n        self.held = []\n\n    @contextmanager\n    def hold(self, key):\n        self.held.append(key)\n        try:\n            yield len(self.held)\n        finally:\n            self.held.remove(key)\n\n\nLOCKS = Locks()\n\n\ndef _lock_for(key):\n    return LOCKS.hold(\"k\" + key)\n\n\n@contextmanager\ndef bind(n):\n    if n < 0:\n        raise ValueError(\"negative\")\n    yield n * 2\n\n\ndef place(n: int, off: bool):\n    placement = nullcontext(\"none\") if off else bind(n)\n    with placement as binding:\n        got = binding\n    with _lock_for(str(n)) as depth:\n        inside = list(LOCKS.held)\n    return [got, depth * 2, inside, list(LOCKS.held)]\n\n\ndef twice(n: int):\n    cm = bind(n)\n    with cm as a:\n        pass\n    with cm as b:\n        pass\n    return a * 2\n";
    let after = before.replace("* 2", "* 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.place");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let off = k["inputs"]["off"]["repr"] == "True";
        if !off && n < 0 {
            assert_eq!(k["before"]["status"], "ERROR", "{k}");
            assert!(k["before"].to_string().contains("negative"), "{k}");
            continue;
        }
        let got = if off {
            "'none'".to_string()
        } else {
            (n * 2).to_string()
        };
        let want = format!("[{got}, 2, ['k{n}'], []]");
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
    let entry = explored(out.path(), "m.twice");
    let k = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["inputs"]["n"]["repr"] == "1")
        .unwrap();
    assert!(k["before"].to_string().contains("AttributeError"), "{k}");
}

/// A value from outside compared by identity with an object of the
/// analyzed code (`ctx.original is self`), with a long text or with a
/// small list is a question; `a[:, 0]` and `a[..., None]` of one, and an
/// item under a long key, are outside values named by the index.
#[test]
fn outside_identity_long_text_and_array_index_questions() {
    let before = "from starlette.types import Scope\nimport requests\n\n\nclass Router:\n    def matches(self, scope: Scope, n: int):\n        ctx = scope.get(\"ctx\")\n        if ctx is not None and ctx.original is self:\n            return n * 2\n        return -n\n\n\ndef pick(url: str, n: int):\n    data = requests.get(url).json()\n    if data == \"a text that is longer than forty characters, by far\":\n        return n * 2\n    if data == [1, 2]:\n        return -n\n    return [data[:, 0], data[..., None, 1:3], data[\"a key that is longer than forty characters, by far\"], n * 2]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.Router.matches", "m.pick"] {
        let entry = explored(out.path(), name);
        assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
        assert!(
            entry["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}"
        );
    }
    let dims = explored(out.path(), "m.Router.matches")["dimensions"].to_string();
    assert!(dims.contains("is <m.Router object>"), "{dims}");
    let cases = explored(out.path(), "m.pick")["cases"].to_string();
    assert!(cases.contains("[:, 0]"), "{cases}");
    assert!(cases.contains("[..., None, 1:3]"), "{cases}");
}

/// An input Explore made up for a class it cannot build (`adj:
/// np.ndarray`) compared with a value is a question about that input, as
/// for a value from outside; its identity is known.
#[test]
fn comparisons_of_made_up_inputs_are_questions() {
    let before = "import numpy as np\n\n\ndef level(adj: np.ndarray, n: int):\n    if adj is None:\n        return None\n    if adj > 0:\n        return n * 2\n    if adj == [1, 2]:\n        return -n\n    return n\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.level");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    let dims = entry["dimensions"].to_string();
    assert!(dims.contains("ndarray > 0"), "{dims}");
    assert!(!dims.contains("is None"), "{dims}");
}

/// A method called on an attribute of an input Explore made up runs when
/// the input's class declares that attribute as one class of the analyzed
/// code (`origin: Station | None` in a pydantic model).
#[test]
fn methods_of_declared_attributes_of_made_up_inputs_run() {
    let before = "from models import BaseModel\n\n\nclass Station(BaseModel):\n    ids: dict\n\n    def id_for(self, provider: str):\n        return self.ids.get(provider)\n\n\nclass Request(BaseModel):\n    origin: Station | None = None\n\n\ndef pick(request: Request, n: int):\n    sid = request.origin.id_for(\"db\") if request.origin else None\n    if sid == \"x\":\n        return n * 2\n    return -n\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.pick");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    // The method's body ran on the attribute.
    let dims = entry["dimensions"].to_string();
    assert!(dims.contains("Request.origin.ids.get()#1 == 'x'"), "{dims}");
}

/// The text of an `AttributeError` for a method a builtin type lacks is
/// CPython's (a number, then `data.get(...)`), also when the code catches it and
/// keeps `str(e)`.
#[test]
fn caught_attribute_errors_of_builtin_types_have_their_text() {
    let before = "def fetch(data: dict | int, n: int):\n    result = {\"error\": None}\n    try:\n        result[\"v\"] = data.get(\"v\")\n    except Exception as e:\n        result[\"error\"] = str(e)\n    return result, n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.fetch");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let cases = entry["cases"].to_string();
    assert!(cases.contains("object has no attribute 'get'"), "{cases}");
}

/// Items written into a dict made from an outside value (`dict(row)`)
/// are kept and read back as written; what both versions wrote under one
/// key compares as known.
#[test]
fn items_written_into_outside_dicts_are_kept() {
    let before = "import sqlite3\n\n\ndef hydrate(path: str, n: int):\n    row = sqlite3.connect(path).execute(\"SELECT * FROM p\").fetchone()\n    profile = dict(row)\n    profile[\"tags\"] = [n * 2]\n    profile[\"first\"] = profile[\"tags\"][0] + 1\n    return profile\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.hydrate");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// An item written into another outside value (`df["k"] = v`) is kept
/// with what is computed from it later, and reading it back is not known:
/// the object may convert it.
#[test]
fn items_written_into_outside_objects_are_kept() {
    let before = "import pandas as pd\n\n\ndef frame(path: str, n: int):\n    df = pd.read_csv(path)\n    df[\"k\"] = n * 2\n    total = df.sum()\n    return total, n > 3\n\n\ndef column(path: str, n: int):\n    df = pd.read_csv(path)\n    df[\"k\"] = [n]\n    return df[\"k\"], n > 3\n";
    let after = before.replace("n > 3", "n >= 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.frame");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    // What it gives back for the item is up to it, not what was written.
    let entry = explored(out.path(), "m.column");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(entry.to_string().contains("['k'] (as written)>"), "{entry}");
    // What two versions wrote differently into an outside object that
    // is not a dict, even into one it gave (`s.headers`), is not the
    // same object: the versions use the outside code differently.
    let before = "import requests\n\n\ndef session(token: str, n: int):\n    s = requests.Session()\n    s.headers[\"Authorization\"] = token\n    s.headers[\"X-N\"] = str(n)\n    return s\n";
    let after = before.replace("str(n)", "str(n + 1)");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.session");
    assert_eq!(entry["counts"]["same"], 0, "{entry}");
    assert!(
        entry["counts"]["outside_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// A dict of the analyzed code looked up with a value from outside it
/// (`{"premarket": "A"}[snap.phase]`, `.get`, `in`): one `==` question per
/// key, answered as the same questions elsewhere.
#[test]
fn dict_lookups_of_outside_keys_are_questions() {
    let before = "import requests\n\n\ndef phase_label(url: str, zh: bool):\n    snap = requests.get(url).json()\n    phase = snap[\"phase\"]\n    n = 1 if phase == \"premarket\" else 2\n    label = {\"premarket\": \"A\", \"intraday\": \"B\"}[phase] if zh else phase\n    extra = {\"x\": 1}.get(phase, 0)\n    return label, n, extra, phase in {\"intraday\": 1}\n";
    let after = before.replace("\"B\"}", "\"C\"}");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.phase_label");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["same_error"].as_u64().unwrap() > 0, "{entry}");
    let cases = entry["cases"].as_array().unwrap();
    assert!(
        cases
            .iter()
            .any(|k| k["before"]["result"]["repr"] == "('B', 2, 0, True)"
                && k["after"]["result"]["repr"] == "('C', 2, 0, True)"),
        "{entry}"
    );
}

/// A module-level object that only gets attributes stored on it at import
/// time (`settings.KEY = ...`) is built; only those attributes are values
/// from outside.
#[test]
fn attributes_stored_at_import_time_are_values_of_their_own() {
    let repo = Repo::new();
    repo.write("pkg/__init__.py", "");
    repo.write("pkg/config.py", "class Settings:\n    def __init__(self):\n        self.KEY = \"\"\n        self.ENABLED = True\n\n\nsettings = Settings()\nif not settings.KEY:\n    settings.KEY = \"generated\"\n");
    let before = "from .config import settings\n\n\ndef scale(n: int):\n    if settings.ENABLED:\n        return n * 2\n    return 0\n\n\ndef key(n: int):\n    return settings.KEY, n * 2\n";
    repo.write("pkg/app.py", before);
    repo.commit("before");
    repo.write("pkg/app.py", &before.replace("n * 2", "n * 3"));
    repo.commit("after");
    let out = explore_repo(&repo);
    let entry = explored(out.path(), "pkg.app.scale");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    let entry = explored(out.path(), "pkg.app.key");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert!(
        entry
            .to_string()
            .contains("(<external pkg.config.settings.KEY>, 4)"),
        "{entry}"
    );
}

/// An item of an input the run made up (`adj[0]` of an `np.ndarray`) is
/// an external value, as its attributes are; an item written into it is
/// kept with it, and reading it back is not known.
#[test]
fn items_of_made_up_inputs_are_external_values() {
    let before = "import numpy as np\n\n\ndef first(adj: np.ndarray, n: int):\n    row = adj[0]\n    adj[1] = n\n    adj[2:4] = 0\n    return row, adj[0, :], n * 2\n\n\ndef back(adj: np.ndarray, n: int):\n    adj[1] = n\n    return adj[1], n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.first");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let entry = explored(out.path(), "m.back");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry
            .to_string()
            .contains("(<external ndarray[1] (as written)>, 2)"),
        "{entry}"
    );
    // What an array gives after the versions wrote different items into
    // it (`adj[:, 0]` shares `adj[1]`) is not the same.
    let before = "import numpy as np\n\n\ndef column(adj: np.ndarray, n: int):\n    head = adj[0]\n    adj[1] = n\n    return head, adj[:, 0], adj[0], adj.T\n";
    let after = before.replace("adj[1] = n", "adj[1] = n + 1");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.column");
    assert_eq!(entry["counts"]["same"], 0, "{entry}");
}

/// `id(x)` as an identity key (`_REG[(id(config), id(other))]`): the same
/// number for the same object, different ones for different objects.
/// Not for an int above 256, which the interpreter may share.
#[test]
fn ids_of_objects_are_identity_keys() {
    let before = "class Config:\n    def __init__(self, name: str = \"a\"):\n        self.name = name\n\n\n_REG = {}\n\n\ndef lookup(config: Config, n: int):\n    other = Config()\n    _REG[(id(config), id(other))] = n * 2\n    return _REG.get((id(config), id(other))), _REG.get((id(other), id(config))), id(config) == id(config)\n\n\ndef raw(n: int):\n    return id(n + 1000) == id(n + 1000), n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.lookup");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let cases = entry["cases"].as_array().unwrap();
    assert!(
        cases.iter().any(|k| k["before"]["result"]["repr"]
            .as_str()
            .is_some_and(|r| r.ends_with(", None, True)"))),
        "{entry}"
    );
    // Whether the two are one object is a question.
    let entry = explored(out.path(), "m.raw");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let of = |answer: &str| {
        let cases = entry["cases"].as_array().unwrap();
        cases.iter().any(|k| {
            k["stubs"]["?id()#1 == id()#2"]["repr"] == answer
                && k["before"]["result"]["repr"] == format!("({answer}, 4)")
        })
    };
    assert!(of("True") && of("False"), "{entry}");
}

/// `isinstance(v, Awaitable)`: known for a coroutine object and builtin
/// values, a question for a value from outside the analyzed code.
#[test]
fn awaitable_is_a_known_abc() {
    let before = "from typing import Awaitable\nimport redis\n\n\nasync def job(n):\n    return n\n\n\ndef check(key: str, n: int):\n    counter = redis.Redis().get(key)\n    assert not isinstance(counter, Awaitable)\n    return n * 2\n\n\ndef kind(n: int):\n    c = job(n)\n    return isinstance(c, Awaitable), isinstance(n, Awaitable), n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.check", "m.kind"] {
        let entry = explored(out.path(), name);
        assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
        assert!(
            entry["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}"
        );
    }
    let entry = explored(out.path(), "m.kind");
    let repr = entry["cases"][0]["before"]["result"]["repr"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(repr.starts_with("(True, False, "), "{entry}");
}

/// A lock class reached through `__import__("threading")` is built as
/// `threading.Lock()` is, and entering it has no effect.
#[test]
fn locks_made_through_import_are_locks() {
    let before = "_lock = __import__(\"threading\").Lock()\n\n\ndef save(n: int):\n    with _lock:\n        return n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.save");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// Whether a value from outside the analyzed code has an attribute
/// (`hasattr`) is a question with both answers; `getattr(v, "x")` and
/// `getattr(v, "x", default)` read it as `v.x` does.
#[test]
fn hasattr_of_outside_values_is_a_question() {
    let before = "from starlette.requests import Request\n\n\ndef has(scope: dict, n: int):\n    r = Request(scope)\n    if hasattr(r.app, \"state\"):\n        return getattr(r.app, \"state\").x, n * 2\n    return getattr(r.app, \"limit\", 5), n * 2\n\n\ndef plain(scope: dict, n: int):\n    r = Request(scope)\n    return getattr(r.app, \"x\"), n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.has", "m.plain"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
    let entry = explored(out.path(), "m.has");
    let results: Vec<String> = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            k["before"]["result"]["repr"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    assert!(results.iter().any(|r| r.contains(".app.limit>")), "{entry}");
    assert!(
        results.iter().any(|r| r.contains(".app.state.x>")),
        "{entry}"
    );
}

/// An item stored under a key from outside the analyzed code, or a plain
/// key stored next to one, finds its slot by `==` questions, as a lookup
/// does: `counts[kind] = v` replaces the item equal to `kind`.
#[test]
fn items_stored_under_outside_keys() {
    let before = "import requests\n\n\ndef tally(url: str, n: int):\n    kind = requests.get(url).json()[\"kind\"]\n    counts = {\"a\": 0, \"b\": 0}\n    counts[kind] = n * 2\n    counts[\"c\"] = 1\n    return counts\n\n\ndef keyed(url: str, n: int):\n    kind = requests.get(url).json()[\"kind\"]\n    d = {}\n    d[kind] = n * 2\n    d[\"a\"] = 1\n    d[\"a\"] += n * 2\n    return d\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.tally", "m.keyed"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
    let entry = explored(out.path(), "m.tally");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let is_a = k["stubs"]["?requests.get()#1.json()#1['kind'] == 'a'"]["repr"] == "True";
        if is_a {
            let want = format!("{{'a': {}, 'b': 0, 'c': 1}}", n * 2);
            assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
        }
    }
}

/// A method called on `self` whose constructor stopped names why the
/// constructor stopped, not the method.
#[test]
fn methods_of_an_unbuilt_self_name_the_constructor_cause() {
    let before = "import logging\n\n\nclass Limiter:\n    def __init__(self, key: str):\n        self.key = key\n\n        class Quiet(logging.Handler):\n            for level in (1, 2):\n                pass\n\n            def emit(self, record):\n                return None\n\n        self.setup(Quiet)\n\n    def setup(self, handler):\n        self.handler = handler\n        self.key = self.key.strip()\n\n    def _deco(self, value: str):\n        return self.key + value\n\n    def limit(self, value: str):\n        return self._deco(value + \"!\")\n";
    let after = before.replace("value + \"!\"", "value + \"?\"");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Limiter.limit");
    let text = entry.to_string();
    assert!(!text.contains("needs an object"), "{entry}");
    // The constructor is the same in both versions: what it left in the
    // attribute is a value from outside named after it.
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        text.contains("(m.Limiter.key after m.Limiter.__init__("),
        "{entry}"
    );
}

/// A method of the analyzed code that the call graph found as the one
/// target of a call on a value from outside (`cpu.mb.setitem(i, v)` with
/// `cpu` an input and `mb` set from a `Board`) runs on that value.
#[test]
fn methods_resolved_on_outside_values_run() {
    let before = "class Board:\n    def __init__(self):\n        self.cpu = Cpu(self)\n\n    def setitem(self, i, v):\n        if i > 10:\n            return v * 2\n        return v\n\n\nclass Cpu:\n    def __init__(self, mb):\n        self.mb = mb\n\n    def step(self, i: int, v: int):\n        return op(self, i, v)\n\n\ndef op(cpu, i: int, v: int):\n    return cpu.mb.setitem(i, v) + 1\n";
    let after = before.replace("v * 2", "v * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.op");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
}

/// The same for an input Explore made up (`packer`, a parameter with no
/// annotation that callers give a `Packer`): the one method the call
/// graph found runs on it.
#[test]
fn methods_resolved_on_made_up_inputs_run() {
    let before = "class Packer:\n    def __init__(self):\n        self.base = 1\n\n    def make(self, n):\n        if n > 10:\n            return n * 2\n        return n\n\n\ndef build(packer, n: int):\n    return packer.make(n) + 1\n\n\ndef main():\n    return build(Packer(), 3)\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.build");
    let text = entry.to_string();
    assert!(!text.contains("needs an object"), "{entry}");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    // A method a subclass from elsewhere fills in (it only raises) does
    // not run on such an input: real callers never reach its error.
    let before = "class Validator:\n    def check(self, n):\n        \"\"\"Subclasses implement this.\"\"\"\n        raise NotImplementedError('implement check')\n\n\ndef build(validator, n: int):\n    return validator.check(n) + 1\n\n\ndef main():\n    return build(Validator(), 3)\n";
    let after = before.replace("'implement check'", "'Validator.check is missing'");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.build");
    let c = &entry["counts"];
    assert_eq!(c["error_changed"], 0, "{entry}");
    assert!(entry.to_string().contains("needs an object"), "{entry}");
}

/// `os.O_*` flags and `errno` codes are the ints of CPython on Linux; a
/// constant-style name of the standard library without a model is a value
/// from outside, not a class (`int | <class>` made up a `TypeError`).
#[test]
fn stdlib_constants_are_ints_not_classes() {
    let before = "import errno\nimport os\n\n\ndef flags(n: int):\n    return os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, n * 2\n\n\ndef kind():\n    return errno.ELOOP == 40, errno.ENAMETOOLONG, 'loop'\n\n\ndef other(n: int):\n    return os.O_SOMETHING_NEW | n\n";
    let after = before
        .replace("n * 2", "n * 3")
        .replace("'loop'", "'too deep'")
        .replace("O_SOMETHING_NEW | n", "O_SOMETHING_NEW | n | 1");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.flags");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = &entry["cases"][0];
    let n: i64 = case["inputs"]["n"]["repr"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        case["before"]["result"]["repr"],
        format!("({}, {})", 65536 | 131072 | 524288, n * 2).as_str(),
        "{case}"
    );
    let entry = explored(out.path(), "m.kind");
    assert_eq!(
        entry["cases"][0]["before"]["result"]["repr"], "(True, 36, 'loop')",
        "{entry}"
    );
    let entry = explored(out.path(), "m.other");
    let text = entry.to_string();
    assert!(!text.contains("'type'"), "{entry}");
    assert_eq!(entry["counts"]["error_changed"], 0, "{entry}");
}

/// Code that splits a URL gets URL inputs: the ones its docstring shows,
/// else a plain `https://` one, so that the split has a scheme and a host.
#[test]
fn url_inputs_for_code_that_splits_urls() {
    let before = "from urllib.parse import urlparse\n\n\ndef parse(url: str):\n    \"\"\"Parse a client URL.\n\n    Formats:\n    - qbittorrent+http://user:pw@127.0.0.1:8080\n    - deluge://127.0.0.1:58664\n    \"\"\"\n    p = urlparse(url)\n    if not p.scheme:\n        raise ValueError('URL must have a scheme')\n    client = p.scheme.split('+')[0]\n    if client not in ('qbittorrent', 'deluge'):\n        raise ValueError('unsupported')\n    return client, p.hostname, p.port\n\n\ndef base(url: str):\n    p = urlparse(url)\n    if p.scheme not in ('http', 'https'):\n        raise SystemExit('must be http(s)')\n    return p.netloc\n";
    let after = before
        .replace(
            "return client, p.hostname, p.port",
            "return client, p.hostname, p.port, p.path",
        )
        .replace("return p.netloc", "return p.netloc + p.path");
    let out = explore_ok(before, &after);
    for name in ["m.parse", "m.base"] {
        let entry = explored(out.path(), name);
        assert!(
            entry["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}"
        );
    }
}

/// What a method or `__init__` leaves in `self` is compared: a method that
/// changes what it sets is a change even when it returns `None`. Attributes
/// the two versions' constructors already set differently are not the
/// method's change.
#[test]
fn what_methods_leave_in_self_is_compared() {
    let before = "class C:\n    def __init__(self, n: int, mode: bool = True):\n        self.n = n\n        self.mode = mode\n\n    def bump(self, v: int):\n        self.n = self.n + v\n\n    def keep(self, v: int):\n        self.last = v\n\n\nclass D:\n    def __init__(self, n: int):\n        self.n = n\n";
    let after = before
        .replace("mode: bool = True", "kind: str = \"train\"")
        .replace("self.mode = mode", "self.kind = kind")
        .replace("self.n + v\n", "self.n + v + 1\n")
        .replace("self.last = v", "last = v\n        self.last = last")
        .replace("self.n = n\n", "self.n = n * 2\n");
    let out = explore_ok(before, &after);
    for (name, attr) in [
        ("m.C.bump", "self.n "),
        ("m.D.__init__", "self.n "),
        ("m.C.__init__", "self.mode "),
    ] {
        let entry = explored(out.path(), name);
        assert!(
            entry["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}"
        );
        let case = entry["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["output_changed"] == true)
            .unwrap();
        let text = case["difference"].as_str().unwrap();
        assert!(
            text.contains("leaves its argument 'self' different") && text.contains(attr),
            "{case}"
        );
    }
    let keep = explored(out.path(), "m.C.keep");
    assert_eq!(keep["counts"]["output_changed"], 0, "{keep}");
}

/// An attribute that holds an object prints alike in both versions
/// (`<m.Proxy object>`): the finding names the attribute inside it that
/// differs (parallel-ssh `_connect_proxy`).
#[test]
fn a_difference_inside_an_attribute_object_is_named() {
    let before = "class Proxy:\n    def __init__(self, port: int):\n        self.port = port\n\n\nclass Client:\n    def __init__(self):\n        self.proxy = None\n\n    def connect(self, n: int):\n        self.proxy = Proxy(n + 1)\n";
    let after = before.replace("Proxy(n + 1)", "Proxy(n + 2)");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Client.connect");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["output_changed"] == true)
        .unwrap_or_else(|| panic!("{entry}"));
    let text = case["difference"].as_str().unwrap();
    assert!(text.contains("self.proxy.port "), "{case}");
}

/// An attribute the new class gives as a property (tenacity's `self.stop`
/// became a `cached_property`) is not "not set", and a private attribute
/// renamed with the same value (urllib3's `self._data`) is no change of
/// the object. A public attribute that becomes private still is.
#[test]
fn attributes_moved_to_a_property_or_renamed_privately_are_no_state_change() {
    let before = "class Retry:\n    def __init__(self, stop: int):\n        self.stop = stop\n\n\nclass Decoder:\n    def __init__(self):\n        self._data = b''\n        self.n = 0\n\n\nclass Plugins:\n    def __init__(self):\n        self.plugins = {}\n";
    let after = before
        .replace(
            "        self.stop = stop\n",
            "        self._stop = stop\n\n    @property\n    def stop(self):\n        return self._stop\n",
        )
        .replace("self._data = b''", "self._first_data = b''")
        .replace("self.plugins = {}", "self._plugins = {}");
    let out = explore_ok(before, &after);
    for name in ["m.Retry.__init__", "m.Decoder.__init__"] {
        let entry = explored(out.path(), name);
        assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
    }
    let entry = explored(out.path(), "m.Plugins.__init__");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["output_changed"] == true)
        .unwrap_or_else(|| panic!("{entry}"));
    assert!(
        case["difference"]
            .as_str()
            .unwrap()
            .contains("self.plugins {} vs (not set)"),
        "{case}"
    );
}

/// A name the enclosing function imports itself is bound in the closure
/// that reads it (django-extensions' `run_jupyterlab` raised `NameError`
/// on `LabApp` in every case).
#[test]
fn closures_read_names_their_enclosing_function_imports() {
    let before = "def make(options: int):\n    try:\n        from jupyterlab.labapp import LabApp\n    except ImportError:\n        return None\n\n    def run():\n        app = LabApp\n        return options + 1\n\n    return run\n";
    let after = before.replace("options + 1", "options + 2");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.make");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert!(!entry.to_string().contains("free variable"), "{entry}");
}

/// A private attribute renamed in an object held by another is no change
/// of either (artifacts' registry, held by its validator).
#[test]
fn private_attributes_renamed_in_held_objects_are_no_state_change() {
    let before = "class Registry:\n    def __init__(self):\n        self._defs = {}\n        self.names = set()\n\n\nclass Validator:\n    def __init__(self):\n        self._registry = Registry()\n        self.n = 0\n";
    let after = before.replace("self._defs = {}", "self._defs_by_name = {}");
    let out = explore_ok(before, &after);
    for name in ["m.Registry.__init__", "m.Validator.__init__"] {
        let entry = explored(out.path(), name);
        assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
    }
    let changed = before.replace("self.names = set()", "self.names = {'x'}");
    let out = explore_ok(before, &changed);
    let entry = explored(out.path(), "m.Validator.__init__");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// A property the base class in another module now has stands for the
/// attribute it set (ParallelSSH's `hosts` moved behind a property of
/// `BaseParallelSSHClient`).
#[test]
fn attributes_moved_to_a_property_of_a_base_class_in_another_module_are_no_state_change() {
    let base = "class Base:\n    def __init__(self, hosts):\n        self.hosts = hosts\n        self.n = 0\n";
    let moved = base.replace(
        "        self.hosts = hosts\n        self.n = 0\n",
        "        self._hosts = hosts\n        self.n = 0\n\n    @property\n    def hosts(self):\n        return self._hosts\n",
    );
    let client = "from .base import Base\n\n\nclass Client(Base):\n    def __init__(self, hosts, port: int = 22):\n        Base.__init__(self, hosts)\n        self.port = port\n";
    let data = explore_files(&[
        ("pkg/__init__.py", "", ""),
        ("pkg/base.py", base, &moved),
        ("pkg/client.py", client, client),
    ]);
    for name in ["pkg.base.Base.__init__", "pkg.client.Client.__init__"] {
        let e = exploration(&data, name);
        assert_eq!(e["counts"]["output_changed"], 0, "{e}");
    }
}

/// An input each version makes differently (a dataclass field renamed)
/// differs before the method runs: only what the method changes in it
/// counts (deptry's `pep621_dev_dependency_groups` was reported for every
/// method that reads it).
#[test]
fn attributes_that_differed_before_the_method_ran_are_not_its_change() {
    let before = "from dataclasses import dataclass\n\n\n@dataclass\nclass Getter:\n    dev_groups: tuple = ()\n    n: int = 0\n\n    def get(self, k: int):\n        if self.dev_groups:\n            return 0\n        return k\n\n    def bump(self, k: int):\n        self.n = k + 1\n        return len(self.dev_groups)\n";
    let after = before
        .replace("dev_groups", "optional_dev_groups")
        .replace("k + 1", "k + 2");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Getter.get");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
    let entry = explored(out.path(), "m.Getter.bump");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["output_changed"] == true)
        .unwrap_or_else(|| panic!("{entry}"));
    let text = case["difference"].as_str().unwrap_or_default();
    assert!(
        text.contains("self.n") && !text.contains("dev_groups"),
        "{case}"
    );
}

/// A value from outside with other items written into it prints alike in
/// both versions (`<external json.load(...)>`): the difference names the
/// items (cfnb's `load_config` changed the defaults it sets).
#[test]
fn values_that_print_alike_name_the_items_that_differ() {
    let before = "import json\n\n\ndef load_config(path: str):\n    cfg = json.load(open(path))\n    cfg.setdefault('TCP_PROBES', 3)\n    cfg['MAX_WORKERS'] = 200\n    return cfg\n";
    let after = before.replace("200", "300");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.load_config");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["output_changed"] == true)
        .unwrap_or_else(|| panic!("{entry}"));
    let text = case["difference"].as_str().unwrap_or_default();
    assert!(
        text.starts_with("the returned values print alike and differ in")
            && text.contains("['MAX_WORKERS'] 200 vs 300"),
        "{case}"
    );
}

/// Objects that refer to each other are compared once per pair: two
/// objects that hold each other twice have 2^32 paths 32 levels deep, which
/// the comparison of values holding values from outside walked one by one
/// (BlackSheep's and Memento-Skills' runs took more than 300 s).
#[test]
fn objects_that_refer_to_each_other_are_compared_once_per_pair() {
    let before = "import time\n\n\nclass Node:\n    def __init__(self):\n        self.t = time.time()\n        self.a = None\n        self.b = None\n\n\nclass Holder:\n    def __init__(self):\n        self.n = None\n        self.k = 0\n\n    def fill(self, k: int):\n        x = Node()\n        y = Node()\n        x.a = y\n        x.b = y\n        y.a = x\n        y.b = x\n        self.n = x\n        self.k = k + 1\n";
    let after = before.replace("k + 1", "k + 2");
    let start = std::time::Instant::now();
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Holder.fill");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// An object that keeps the one being built (`Feat(self)`) is not
/// different for an attribute only the new version sets: only what else
/// differs counts.
#[test]
fn objects_that_refer_back_compare_by_what_else_differs() {
    let before = "class Feat:\n    def __init__(self, controller):\n        self._controller = controller\n        self._x = None\n\n\nclass Plain:\n    def __init__(self):\n        self.v = 1\n\n\nclass Ctl:\n    def __init__(self):\n        self.a = Plain()\n        self.feat = Feat(self)\n        self._all = [self.a, self.feat]\n";
    let after = before.replace(
        "        self.a = Plain()\n        self.feat = Feat(self)\n",
        "        self.feat = Feat(self)\n        self.c = Plain()\n        self.a = Plain()\n",
    );
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Ctl.__init__");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
    let listed = after.replace("[self.a, self.feat]", "[self.feat, self.a, self.c]");
    let out = explore_ok(before, &listed);
    let entry = explored(out.path(), "m.Ctl.__init__");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
    let text = entry["cases"][0]["difference"].as_str().unwrap();
    assert!(
        text.contains("self._all ") && !text.contains("self.feat "),
        "{text}"
    );
}

/// A method on an object whose `__init__` stopped after giving one of its
/// lists away runs as before: keeping `self` as it was for the comparison
/// does not read that list, whose state is not known.
#[test]
fn methods_on_objects_with_unknown_state_stay_known() {
    let before = "class Store:\n    def __init__(self, path: str):\n        self.rows = []\n        _load(path, self.rows)\n\n    def double(self, n: int):\n        return n * 2\n\n\ndef _load(path, rows):\n    for name in dir(path):\n        rows.append(name)\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Store.double");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// `isinstance(x, IntEnum)` is true for a member of a class built on
/// `IntEnum` only, not for an int or a member of an `(int, Enum)` class.
#[test]
fn isinstance_of_int_enum() {
    let before = "from enum import Enum, IntEnum\n\n\nclass Code(IntEnum):\n    OK = 200\n    NOT_FOUND = 404\n\n\nclass Color(int, Enum):\n    RED = 1\n\n\ndef status(code: Code, n: int):\n    return isinstance(code, IntEnum), isinstance(n, IntEnum), isinstance(Color.RED, IntEnum), n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.status");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("(True, False, False, {})", n * 2);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// A value from outside the analyzed code given to a pydantic field of a
/// plain type (`status: str` from a JSON row) is taken to be of that type:
/// the field holds it.
#[test]
fn pydantic_fields_keep_outside_values() {
    let before = "import requests\nfrom pydantic import BaseModel\n\n\nclass Job(BaseModel):\n    id: int\n    status: str\n    done: bool = False\n\n\ndef job(url: str, n: int):\n    row = requests.get(url).json()\n    j = Job(id=row[\"id\"], status=row[\"status\"])\n    return j.status, j.done, n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.job");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    assert!(
        entry.to_string().contains("['status']>, False, "),
        "{entry}"
    );
}

/// A pydantic model's `@model_validator(mode="after")` runs on the object
/// once its fields are set, and `default_factory=list` gives each object
/// a fresh list; when a validator raises `ValueError`, the call raises
/// pydantic's `ValidationError`.
#[test]
fn pydantic_after_validators_run() {
    let before = "from pydantic import BaseModel, Field, model_validator\n\n\ndef tag(name: str) -> str:\n    return name if \":\" in name else name + \":latest\"\n\n\nclass Req(BaseModel):\n    model: str\n    fallbacks: list[str] = Field(default_factory=list)\n    stream: bool = True\n\n    @model_validator(mode=\"after\")\n    def _norm(self) -> \"Req\":\n        self.model = tag(self.model)\n        if self.model == \"bad:latest\":\n            raise ValueError(\"bad model\")\n        self.fallbacks = [tag(m) for m in self.fallbacks]\n        return self\n\n\ndef route(n: int):\n    r = Req(model=\"qwen\")\n    r.fallbacks.append(\"llama\")\n    other = Req(model=\"x:1\", stream=False)\n    return r.model, r.fallbacks, other.fallbacks, other.stream, n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.route");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let case = &entry["cases"][0];
    assert!(
        case["before"]["result"]["repr"]
            .as_str()
            .unwrap()
            .starts_with("('qwen:latest', ['llama'], [], False, "),
        "{case}"
    );
    let raising = before.replace("Req(model=\"x:1\"", "Req(model=\"bad\"");
    let after = raising.replace("n * 2", "n * 3");
    let out = explore_ok(&raising, &after);
    let entry = explored(out.path(), "m.route");
    assert!(
        entry
            .to_string()
            .contains("pydantic.ValidationError: Value error, bad model"),
        "{entry}"
    );
}

/// An item written into a value from outside the analyzed code under a
/// numpy-style index (`mask[:, -1, :] = False`) is kept, as one under a
/// plain key is.
#[test]
fn numpy_index_stores_into_outside_values() {
    let before = "import torch\n\n\ndef masks(m: int, n: int):\n    mask = torch.ones(m, 3, m)\n    for i in range(2):\n        mask[i, -1, i] = False\n    mask[:, -1, :] = False\n    mask[..., 0] = True\n    return n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.masks");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// An item of a value from outside the analyzed code under a key from
/// outside is an outside value named by the key, the same one for the same
/// key; a set operator with an outside value (`{"a"} & data.keys()`) is an
/// outside value too.
#[test]
fn outside_items_under_outside_keys() {
    let before = "import requests\n\n\ndef pick(url: str, n: int):\n    data = requests.get(url).json()\n    name = requests.get(url + \"/k\").text\n    stale = bool({\"a\", \"b\"} & data.keys())\n    return n * 2, data[name], data[name] == data[name], stale\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.pick");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `getattr` with a name from outside the analyzed code of a module or an
/// outside value is an outside value; `hasattr` asks whether it is there.
#[test]
fn getattr_with_an_outside_name() {
    let before = "import logging\nimport requests\n\n\ndef level(url: str, n: int):\n    name = requests.get(url).json()[\"level\"]\n    lvl = getattr(logging, name, logging.ERROR)\n    return n * 2, lvl, hasattr(logging, name), getattr(requests.get(url), name)\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.level");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let text = entry.to_string();
    assert!(text.contains(">, True, <external"), "{entry}");
    assert!(text.contains(">, False, <external"), "{entry}");
    assert!(text.contains("getattr("), "{entry}");
}

/// `__getattr__` of a class of the analyzed code answers the attributes
/// and methods the usual lookup does not find; `hasattr`, `getattr` with a
/// default and `except AttributeError` catch what it raises. `self.x += n`
/// reads a class attribute.
#[test]
fn getattr_hooks_answer_missing_attributes() {
    let before = "class Router:\n    def __init__(self, vendors: dict):\n        self.vendors = vendors\n\n    def get(self, method, *args):\n        fn = self.vendors.get(method)\n        if fn is None:\n            return None\n        return fn(*args)\n\n    def __getattr__(self, attr):\n        if attr.startswith(\"_\"):\n            raise AttributeError(attr)\n        return lambda *args: self.get(attr, *args)\n\n\nclass Cached:\n    def __init__(self, inner):\n        self._inner = inner\n        self.hits = 0\n\n    def __getattr__(self, attr):\n        self.hits += 1\n        return getattr(self._inner, attr)\n\n\nclass Counter:\n    total = 0\n\n    def bump(self, n):\n        self.total += n\n        return self.total\n\n\ndef double(x):\n    return x * 2\n\n\ndef quote(n: int):\n    r = Router({\"double\": double})\n    c = Cached(r)\n    try:\n        r._hidden\n        err = None\n    except AttributeError as e:\n        err = str(e)\n    return (r.double(n), r.missing(n), hasattr(r, \"_x\"), getattr(r, \"_y\", 7),\n            c.double(n), c.hits, Counter().bump(n), err)\n";
    let after = before.replace("x * 2", "x * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.quote");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("({}, None, False, 7, {}, 1, {n}, '_hidden')", n * 2, n * 2);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// A dataclass field that only the new version has, with a default, is
/// left at that default in the inputs Explore builds, so both versions
/// get the same object; it made every case UNKNOWN ("Spec has no field
/// 'out'").
#[test]
fn record_fields_only_one_version_has_keep_their_default() {
    let before = "from dataclasses import dataclass\n\n\n@dataclass\nclass Spec:\n    name: str\n    n: int = 1\n\n\ndef size(spec: Spec, k: int):\n    return spec.n * k\n";
    let after = "from dataclasses import dataclass\n\n\n@dataclass\nclass Spec:\n    name: str\n    n: int = 1\n    out: bool = False\n\n\ndef size(spec: Spec, k: int):\n    return 0 if spec.out else spec.n * k + 1\n";
    let out = explore_ok(before, after);
    let entry = explored(out.path(), "m.size");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// A module-level dict, list or object changed by top-level statements
/// of its module after it is bound (`SPECS.update({...})`, `SPECS[k] =
/// v`, `limiter.reset()` in a `try`) is computed, then changed by them in
/// order, as the import does.
#[test]
fn module_names_changed_at_import_time_are_run() {
    let before = "class Limiter:\n    def __init__(self):\n        self.calls = 3\n\n    def reset(self):\n        self.calls = 0\n\n\nSPECS = {f\"m{i}\": i * 10 for i in range(2)}\nSPECS.update({\"big\": 100})\nSPECS[\"huge\"] = 1000\nORDER = []\nORDER.append(\"a\")\nORDER.extend([\"b\", \"c\"])\nlimiter = Limiter()\n\ntry:\n    limiter.reset()\nexcept Exception:\n    pass\n\n\ndef size(n: int):\n    return [SPECS[k] * n for k in SPECS], \", \".join(SPECS), ORDER, limiter.calls\n";
    let after = before.replace("SPECS[k] * n", "SPECS[k] + n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.size");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!(
            "([0, {}, {}, {}], 'm0, m1, big, huge', ['a', 'b', 'c'], 0)",
            10 * n,
            100 * n,
            1000 * n
        );
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// An object a class of the standard library makes from a function of the
/// analyzed code (`threading.Thread(target=self._run)`) is still an object
/// from outside: `.start()` on it is an outside call, not a method of the
/// analyzed code the call graph guessed by its name.
#[test]
fn objects_standard_library_classes_make_from_functions_are_outside() {
    let before = "import threading\n\n\nclass Prep:\n    def _run(self, check):\n        self.ok = check\n\n    def start(self, check: int):\n        threading.Thread(target=self._run, args=(check,), daemon=True).start()\n        return check * 2\n";
    let after = before.replace("check * 2", "check * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Prep.start");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `logging.INFO` and the other levels, and common `errno` codes, are
/// the ints CPython has on Linux, also as defaults.
#[test]
fn logging_levels_and_errno_codes_are_ints() {
    let before = "import errno\nimport logging\n\n\ndef log(message: str, level: int = logging.INFO):\n    if level >= logging.WARNING:\n        return \"warn: \" + message\n    return message\n\n\ndef run(n: int):\n    return log(str(n * 2)), log(\"x\", logging.ERROR), errno.ENOENT\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.run");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("('{}', 'warn: x', 2)", n * 2);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// A default that calls a class of the analyzed code
/// (`highlighter=Highlighter()`) is one object made when the `def` runs,
/// shared by every call that uses it.
#[test]
fn defaults_that_call_a_class_are_one_shared_object() {
    let before = "class Highlighter:\n    def __init__(self, prefix=\"<\"):\n        self.prefix = prefix\n        self.calls = 0\n\n    def mark(self, text):\n        self.calls += 1\n        return self.prefix + text\n\n\ndef show(text: str, n: int, highlighter=Highlighter()):\n    return highlighter.mark(text * n), highlighter.calls\n\n\ndef twice(n: int):\n    return show(\"a\", n), show(\"b\", n)\n\n\nclass Config:\n    def __init__(self):\n        self.size = 3\n\n\ndef sized(n: int, cfg=Config()):\n    return cfg.size * n\n";
    let after = before
        .replace("text * n", "text * (n + 1)")
        .replace("cfg.size * n", "cfg.size + n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.sized");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let entry = explored(out.path(), "m.twice");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let rep = |t: &str| t.repeat(n.max(0) as usize);
        let want = format!("(('<{}', 1), ('<{}', 2))", rep("a"), rep("b"));
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// An object built at import time runs its constructor methods only:
/// another method that changes a module name (`CONFIG.redirects.update`)
/// does not make that name unknown, also when it is called at import
/// time: the change is made then.
#[test]
fn objects_built_at_import_time_run_their_constructors_only() {
    let before = "class Config:\n    def __init__(self):\n        self.size = 4\n        self.redirects = {2: \"a\"}\n\n\nCONFIG = Config()\n\n\nclass Pool:\n    def __init__(self):\n        self.items = []\n        self._setup()\n\n    def _setup(self):\n        self.items.append(1)\n\n    def get(self, k):\n        CONFIG.redirects.update({k: \"b\"})\n        return CONFIG.redirects.get(k)\n\n\npool = Pool()\n\n\ndef size(n: int):\n    return CONFIG.size * n, len(pool.items)\n";
    let after = before.replace("CONFIG.size * n", "CONFIG.size + n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.size");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("({}, 1)", 4 * n);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
    // `pool.get(3)` at import time changes `CONFIG`, and so does a
    // function `pool` is passed to then.
    for (line, redirects) in [
        ("pool.get(3)\n", "{2: 'a', 3: 'b'}"),
        (
            "\n\ndef register(p):\n    return p.get(4)\n\n\nregister(pool)\n",
            "{2: 'a', 4: 'b'}",
        ),
    ] {
        let called = before
            .replace("pool = Pool()\n", &format!("pool = Pool()\n{line}"))
            .replace("len(pool.items)", "CONFIG.redirects");
        let after = called.replace("CONFIG.size * n", "CONFIG.size + n");
        let out = explore_ok(&called, &after);
        let entry = explored(out.path(), "m.size");
        for k in entry["cases"].as_array().unwrap() {
            let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
            let want = format!("({}, {redirects})", 4 * n);
            assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
        }
    }
}

/// Version checks through a module alias (`py = sys.version_info`,
/// `from sys import version_info as vi`), with the version on the right or
/// in a chain, are decided for Python 3: the names they bind are values and
/// Explore asks nothing about the Python version.
#[test]
fn version_checks_through_aliases_are_decided() {
    let before = "import sys
from sys import version_info as vi

py = sys.version_info
py3k = py.major > 2
PY2 = vi < (3,)

if py3k:
    unicode = str
else:
    unicode = unicode


def tob(s: str):
    if isinstance(s, unicode):
        return s.encode('utf8')
    return bytes(s)


def old(v: int):
    if (2, 6) <= sys.version_info < (3, 0):
        return 'py2'
    if (3,) > sys.version_info or PY2:
        return 'py2 too'
    return v


def flag(v: int):
    if py3k:
        return v
    return -v
";
    let after = before
        .replace("s.encode('utf8')", "s.encode('utf-8')")
        .replace(
            "    return v\n\n\ndef flag",
            "    return v * 1\n\n\ndef flag",
        )
        .replace(
            "        return v\n    return -v",
            "        return v + 0\n    return -v",
        );
    assert_ne!(before, after);
    let out = explore_ok(before, &after);
    for name in ["m.tob", "m.old", "m.flag"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert_eq!(c["output_changed"], 0, "{entry}");
        assert_eq!(c["error_changed"], 0, "{entry}");
        assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
        for k in entry["cases"].as_array().unwrap() {
            assert!(k["stubs"].as_object().unwrap().is_empty(), "{k}");
        }
    }
}

/// Module names bound by the handler of `try: name` / `except NameError:`
/// when nothing binds `name` before, or by a version-guarded standard
/// library import in `try: ... except ImportError:`, are module values;
/// `iter` is a builtin function value.
#[test]
fn module_names_bound_by_name_error_probes_and_guarded_imports() {
    let before = "import sys

try:
    if sys.version_info >= (3, 11):
        import tomllib
    else:
        import tomli as tomllib
except ImportError:
    tomllib = None

try:
    socket_map
except NameError:
    socket_map = {}


def pick(kind):
    if kind == 1:
        return iter
    return len


def run(n: int):
    f = pick(1)
    return len(socket_map), tomllib is None, list(f([n, n * 2]))
";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.run");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    // Which `tomllib` loads depends on the Python version, so `tomllib is
    // None` is a question about the environment.
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let got = k["before"]["result"]["repr"].as_str().unwrap();
        assert!(got.starts_with("(0, "), "{k}");
        assert!(got.ends_with(&format!(", [{}, {}])", n, n * 2)), "{k}");
    }
    // A function that may bind the name (`global socket_map`) makes it a
    // value from outside the run.
    let bound = before.replace(
        "def pick(kind):",
        "def reset():\n    global socket_map\n    socket_map = {1: 2}\n\n\ndef pick(kind):",
    );
    let after = bound.replace("n * 2", "n * 3");
    let out = explore_ok(&bound, &after);
    let entry = explored(out.path(), "m.run");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let first = &entry["cases"][0]["before"]["result"]["repr"];
    assert!(
        first
            .as_str()
            .unwrap()
            .starts_with("(<external len(<external m.socket_map>)>, "),
        "{first}"
    );
}

/// A default that names a function or a class (`key=len`,
/// `factory=dict`, `parser=parse_line`, `lock=threading.Lock`) is what the
/// name holds when the `def` runs.
#[test]
fn defaults_that_name_functions_and_classes_are_known() {
    let before = "import threading\n\n\ndef parse_line(s):\n    return s.strip()\n\n\nclass Store:\n    def __init__(self, factory=dict, lock=threading.Lock):\n        self.data = factory()\n        self.lock = lock\n\n    def put(self, k, v):\n        self.data[k] = v\n        return len(self.data)\n\n\ndef apply(items, key=len, parser=parse_line):\n    return sorted((parser(x) for x in items), key=key)\n\n\ndef run(n: int):\n    s = Store()\n    return s.put(\"a\", n * 2), apply([\" bb \", \"a \", \" ccc\"]), n * 2\n";
    let after = before.replace("n * 2\n", "n * 3\n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.run");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("(1, ['a', 'bb', 'ccc'], {})", n * 2);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// A call the call graph gives two targets for, because the module
/// imports the name in `try:` and again in `except ImportError:`
/// (`urllib.parse.urlparse` or Python 2's `urlparse.urlparse`), calls the
/// one the import that runs binds: `urllib.parse.urlparse`, which the run
/// computes.
#[test]
fn calls_through_guarded_imports_take_the_import_that_runs() {
    let before = "try:\n    from urllib.parse import urlparse\n    from urllib.request import Request\nexcept ImportError:\n    from urlparse import urlparse\n    from urllib2 import Request\n\n\ndef host(url: str, n: int):\n    Request(\"http://example.com/a\")\n    return urlparse(\"http://example.com/a\").netloc, n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.host");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("('example.com', {})", n * 2);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// `obj[a:b]` on an object of the analyzed code passes a `slice` to its
/// `__getitem__`.
#[test]
fn slices_reach_getitem_of_analyzed_classes() {
    let before = "class Buf:\n    def __init__(self, data):\n        self.data = data\n\n    def __getitem__(self, key):\n        if isinstance(key, slice):\n            return Buf(self.data[key])\n        return self.data[key]\n\n    def __len__(self):\n        return len(self.data)\n\n\ndef run(n: int):\n    b = Buf([1, 2, 3, 4, 5])\n    return len(b[1:n]), b[0] * n\n";
    let after = before.replace("b[0] * n", "b[0] + n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.run");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let stop = if n < 0 { (n + 5).max(0) } else { n.min(5) };
        let want = format!("({}, {})", (stop - 1).max(0), n);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// `getattr` on a module: a name of a module of the analyzed code, its
/// default for a name the module does not bind, and no `sys.frozen` or
/// `sys._MEIPASS` (runs are not a frozen executable).
#[test]
fn getattr_on_modules_reads_their_names() {
    let repo = Repo::new();
    repo.write("settings.py", "DEBUG = True\nLIMIT = 3\n");
    let before = "import sys\n\nimport settings\n\n\ndef run(n: int):\n    frozen = getattr(sys, \"frozen\", False)\n    bundle = getattr(sys, \"_MEIPASS\", None)\n    limit = getattr(settings, \"LIMIT\", 10)\n    port = getattr(settings, \"PORT\", 8080)\n    return frozen, bundle, hasattr(sys, \"frozen\"), limit * n, port\n";
    repo.write("m.py", before);
    repo.commit("before");
    repo.write("m.py", &before.replace("limit * n", "limit + n"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let entry = explored(out.path(), "m.run");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    for k in entry["cases"].as_array().unwrap() {
        let n: i64 = k["inputs"]["n"]["repr"].as_str().unwrap().parse().unwrap();
        let want = format!("(False, None, False, {}, 8080)", 3 * n);
        assert_eq!(k["before"]["result"]["repr"], want.as_str(), "{k}");
    }
}

/// `kernel[grid](...)` of a function a decorator from outside replaced
/// (`@triton.jit`) indexes what the decorator made, not the function: no
/// made-up `TypeError: 'function' object is not subscriptable`.
#[test]
fn functions_replaced_by_outside_decorators_are_not_plain_functions() {
    let before = "import triton\n\n\n@triton.jit\ndef kernel(x):\n    return x\n\n\ndef launch(n: int):\n    kernel[(n,)](n)\n    return n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.launch");
    let text = entry.to_string();
    assert!(!text.contains("not subscriptable"), "{entry}");
    assert_eq!(entry["counts"]["same_error"], 0, "{entry}");
}

/// Outside text (`str(task_id)`) is a str: never None, never equal to a
/// number, and without the attributes a str lacks.
#[test]
fn outside_text_is_a_str() {
    let before = "from uuid import UUID\n\n\ndef label(task_id: UUID, n: int):\n    s = str(task_id)\n    if s is None or s == 0:\n        return None\n    if n > 5:\n        return s.device_id\n    return [n * 2, s.upper() is not None]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.label");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same_error"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let dims = entry["dimensions"].to_string();
    assert!(!dims.contains("is None"), "{dims}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["before"]["status"] == "ERROR")
        .unwrap();
    assert!(
        case["before"].to_string().contains("AttributeError"),
        "{case}"
    );
}

/// `status.HTTP_404_NOT_FOUND` of FastAPI and Starlette is the number its
/// name starts with, so a `responses={...}` table keyed by them is built.
#[test]
fn http_status_constants_are_their_codes() {
    let before = "from fastapi import status\nfrom starlette.status import WS_1008_POLICY_VIOLATION\n\n\ndef responses(n: int):\n    r = {\n        status.HTTP_400_BAD_REQUEST: {\"description\": \"bad\"},\n        status.HTTP_404_NOT_FOUND: {\"model\": n},\n    }\n    return sorted(r), WS_1008_POLICY_VIOLATION\n";
    let after = before.replace("return sorted(r),", "return sorted(r, reverse=True),");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.responses");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = &entry["cases"][0];
    assert_eq!(
        case["before"]["result"]["repr"], "([400, 404], 1008)",
        "{case}"
    );
    assert_eq!(
        case["after"]["result"]["repr"], "([404, 400], 1008)",
        "{case}"
    );
}

/// A module constant imported inside the function (`from .timing import
/// STRONG`) is the constant, also in a comprehension.
#[test]
fn constants_imported_inside_a_function_are_their_values() {
    let repo = Repo::new();
    repo.write("pkg/__init__.py", "");
    repo.write("pkg/timing.py", "STRONG = 0.5\n");
    let before = "def select(tilts: dict):\n    from .timing import STRONG\n    liked = [c for c, t in tilts.items() if t >= STRONG]\n    if STRONG > 0.1:\n        return liked\n    return []\n";
    repo.write("pkg/advisor.py", before);
    repo.commit("before");
    repo.write("pkg/advisor.py", &before.replace("return []", "return [0]"));
    repo.commit("after");
    let out = explore_repo(&repo);
    let entry = explored(out.path(), "pkg.advisor.select");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
}

/// A made-up stub value that still explains a wrong-kind error (a clock
/// reading, when the input is a float too) is left out and the case runs
/// again: an error that stays came from the input.
#[test]
fn wrong_kind_errors_are_rerun_without_the_stubs_they_name() {
    let before = "import time\n\n\ndef elapsed(job: float, n: int):\n    start = time.monotonic()\n    if n > 1:\n        return job.begin\n    return [n * 2, start]\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.elapsed");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["same_error"].as_u64().unwrap() > 0,
        "{entry}"
    );
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// `await asyncio.gather(...)`, `asyncio.wait_for(...)` and
/// `asyncio.shield(...)` run the analyzed coroutines they are given.
#[test]
fn awaited_asyncio_combinators_run_the_coroutines() {
    let before = "import asyncio\n\n\nasync def fetch(x):\n    return x + 1\n\n\nasync def collect(n: int):\n    pair = await asyncio.gather(fetch(n), fetch(2))\n    one = await asyncio.wait_for(fetch(n), timeout=5)\n    two = await asyncio.shield(fetch(3))\n    return [pair, one, two]\n";
    let after = before.replace("return x + 1", "return x + 2");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.collect");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["inputs"]["n"]["repr"] == "1")
        .unwrap_or_else(|| panic!("{entry}"));
    assert_eq!(case["before"]["result"]["repr"], "[[2, 3], 2, 4]", "{case}");
    assert_eq!(case["after"]["result"]["repr"], "[[3, 4], 3, 5]", "{case}");
}

/// What decides whether two results holding outside values are the same
/// is the calls that may change outside state: reading an attribute of an
/// outside value or computing a path does not, and a coroutine of
/// unchanged code passed outside is the same argument.
#[test]
fn reads_and_pure_calls_outside_do_not_make_results_incomparable() {
    let before = "import asyncio\nimport pathlib\nimport requests\n\n\nasync def ping(x):\n    return x\n\n\nasync def fetch(url: str, n: int):\n    r = requests.get(url)\n    r.raise_for_status()\n    t = asyncio.create_task(ping(url))\n    t.cancel()\n    return [n * 2, r]\n";
    let after = "import asyncio\nimport pathlib\nimport requests\n\n\nasync def ping(x):\n    return x\n\n\nasync def fetch(url: str, n: int):\n    stem = pathlib.Path(url).stem\n    r = requests.get(url)\n    r.raise_for_status()\n    code = r.status_code\n    t = asyncio.create_task(ping(url))\n    t.cancel()\n    return [n * 2 if n < 5 else n * 3, r]\n";
    let out = explore_ok(before, after);
    let entry = explored(out.path(), "m.fetch");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// A method passed outside (`run_in_executor(None, self._set, key)`) is the
/// same in both versions when its code and its object's data are: a call
/// on an attribute of the object that holds an outside value goes outside,
/// whatever the call graph guessed for its name (`self._cache.set` and a
/// changed `Redis.set`), and the object's other methods (the changed
/// `put` itself) are not what is passed.
#[test]
fn methods_passed_outside_call_outside_through_their_object() {
    let before = "import asyncio\nimport diskcache\n\n\nclass Redis:\n    def set(self, key):\n        return key + 1\n\n\nclass Disk:\n    def __init__(self):\n        self._cache = diskcache.Cache()\n\n    def _set(self, key):\n        return self._cache.set(key)\n\n    async def put(self, key: int):\n        loop = asyncio.get_running_loop()\n        out = await loop.run_in_executor(None, self._set, key)\n        return [key * 2, out]\n\n\ndef swap():\n    d = Disk()\n    d._cache = Redis()\n    return d\n";
    let after = "import asyncio\nimport diskcache\n\n\nclass Redis:\n    def set(self, key):\n        return key + 2\n\n\nclass Disk:\n    def __init__(self):\n        self._cache = diskcache.Cache()\n\n    def _set(self, key):\n        return self._cache.set(key)\n\n    async def put(self, key: int):\n        loop = asyncio.get_running_loop()\n        out = await loop.run_in_executor(None, self._set, key)\n        return [key * 2 if key < 5 else key * 3, out]\n\n\ndef swap():\n    d = Disk()\n    d._cache = Redis()\n    return d\n";
    let out = explore_ok(before, after);
    let entry = explored(out.path(), "m.Disk.put");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
    // A changed method passed outside may behave differently.
    let changed = "import asyncio\nimport diskcache\n\n\nclass Redis:\n    def set(self, key):\n        return key + 1\n\n\nclass Disk:\n    def __init__(self):\n        self._cache = diskcache.Cache()\n\n    def _set(self, key):\n        return self._cache.set(key + 1)\n\n    async def put(self, key: int):\n        loop = asyncio.get_running_loop()\n        out = await loop.run_in_executor(None, self._set, key)\n        return [key * 2 if key < 5 else key * 3, out]\n\n\ndef swap():\n    d = Disk()\n    d._cache = Redis()\n    return d\n";
    let out = explore_ok(before, changed);
    let entry = explored(out.path(), "m.Disk.put");
    assert_eq!(entry["counts"]["same"], 0, "{entry}");
    assert!(
        entry["counts"]["outside_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// An unchanged helper of the analyzed code that stops on an outside
/// value it was given (`exec(seg)` of a version string read from a reply)
/// is a place a stub fills, even when it may have changed what it got.
#[test]
fn helpers_stopped_by_outside_values_are_stubbed() {
    let before = "import json\nimport urllib.request\n\n\ndef _parse(v: str) -> tuple:\n    parts = []\n    for seg in v.strip().split('.'):\n        try:\n            parts.append(exec(seg))\n        except ValueError:\n            parts.append(0)\n    return tuple(parts)\n\n\ndef latest():\n    with urllib.request.urlopen('https://example.org/x.json') as r:\n        return json.loads(r.read())['version']\n\n\ndef check(quiet: bool):\n    new = latest()\n    ok = _parse('0.1.0') >= _parse(new)\n    if not quiet:\n        print(f'up to date: {ok}')\n    return ok\n";
    let after = before.replace("print(f'up to date: {ok}')", "print('up to date:', ok)");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.check");
    let stubbed = entry["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["name"] == "m._parse");
    assert!(stubbed, "{entry}");
    assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
}

/// A registry that class decorators of other modules fill (through a local
/// name and a nested function) is not the empty dict its class body writes:
/// what the imports leave in it is one value, the same while their code is.
/// Conditions of the import that only raise or write a message do not stop
/// the classes from being made; one that changes the registry leaves its
/// value open.
#[test]
fn registries_filled_by_other_modules_are_not_read_as_empty() {
    let repo = Repo::new();
    repo.write("k/__init__.py", "from k.csv import Csv\n");
    repo.write(
        "k/registry.py",
        r#"import logging
import zlib
from collections import defaultdict

logger = logging.getLogger(__name__)
EXTRA = []


class Registry:
    _registry = defaultdict(dict)

    @classmethod
    def register(cls, name, exist_ok=False):
        registry = Registry._registry[cls]

        def add(subclass):
            if name in registry:
                if exist_ok:
                    logger.info("%s again", name)
                else:
                    raise ValueError(name)
            registry[name] = (subclass, None)
            return subclass

        return add

    @classmethod
    def make(cls, name):
        found, _ = Registry._registry[cls][name]
        return found()


def extra(cls):
    if zlib.crc32(cls.__name__.encode()) % 2:
        EXTRA.append(cls.__name__)
    return cls
"#,
    );
    repo.write(
        "k/base.py",
        "from k.registry import Registry\n\n\nclass Reader(Registry):\n    pass\n",
    );
    repo.write(
        "k/csv.py",
        "from k.base import Reader\nfrom k.registry import extra\n\n\n@extra\n@Reader.register(\"csv\")\nclass Csv(Reader):\n    def __init__(self, sep=2):\n        self.sep = sep\n\n    def width(self):\n        return self.sep + 1\n",
    );
    let uses = r#"from k.base import Reader
from k.csv import Csv
from k.registry import EXTRA


def names(n: int):
    if n > 100:
        return n
    return sorted(Reader._registry[Reader])


def made(n: int):
    if n > 100:
        return n
    return Reader.make("csv").width()


def width(n: int):
    if n > 100:
        return n
    return Csv(n).width()


def extras(n: int):
    if n > 100:
        return n
    return list(EXTRA)
"#;
    repo.write("k/uses.py", uses);
    repo.commit("before");
    repo.write("k/uses.py", &uses.replace("n > 100", "n >= 101"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let results = |name: &str| {
        let entry = explored(out.path(), name);
        assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
        assert_eq!(entry["counts"]["same_error"], 0, "{entry}");
        assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
        entry["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["after"]["result"]["repr"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(results("k.uses.width").contains(&"2".to_owned()));
    for name in ["k.uses.names", "k.uses.made", "k.uses.extras"] {
        let given = results(name);
        assert!(
            given.iter().any(|r| r.contains("<external k.")),
            "{given:?}"
        );
    }
}

/// What one module changes at import time is its own name, or the name it
/// imports: `config.set_option()` in `env.py` (an Alembic-style script)
/// does not change `config` of `settings.py`. Reading methods of a dict
/// (`LIMITS.items()` in a script) and any method of a compiled pattern
/// change nothing, and `if __name__ == "__main__":` does not run on import.
#[test]
fn import_time_changes_belong_to_their_module() {
    let repo = Repo::new();
    repo.write("m/__init__.py", "");
    let settings = "import re\n\nLIMITS = {\"a\": len(\"x\"), \"b\": 2}\nconfig = dict(debug=False)\nID_RE = re.compile(r\"^[0-9]+$\")\nITEMS = [1, 2]\n\n\ndef debug_level():\n    return 2 if config.get(\"debug\") else 1\n\n\ndef valid(s):\n    return 2 if ID_RE.match(s) else 1\n\n\ndef total():\n    return sum(ITEMS) + LIMITS[\"b\"]\n\n\ndef main():\n    ITEMS.append(3)\n\n\nif __name__ == \"__main__\":\n    main()\n";
    repo.write("m/settings.py", settings);
    repo.write(
        "m/report.py",
        "from m.settings import LIMITS, ID_RE\n\nfor k, v in LIMITS.items():\n    print(k, v)\nprint(ID_RE.match(\"1\"))\n",
    );
    repo.write(
        "m/env.py",
        "class Ctx:\n    def set_option(self, k):\n        self.k = k\n\n\nconfig = Ctx()\nconfig.set_option(\"x\")\n",
    );
    repo.commit("before");
    repo.write(
        "m/settings.py",
        &settings
            .replace("return 2 if config", "return 3 if config")
            .replace("return 2 if ID_RE", "return 3 if ID_RE")
            .replace("+ LIMITS[\"b\"]", "+ LIMITS[\"b\"] * 2"),
    );
    repo.commit("after");
    let out = explore_repo(&repo);
    for name in ["debug_level", "valid", "total"] {
        let entry = explored(out.path(), &format!("m.settings.{name}"));
        assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    }
    // `config.get("debug")` is False: both versions return 1.
    let entry = explored(out.path(), "m.settings.debug_level");
    assert_eq!(entry["counts"]["same"], 1, "{entry}");
    // `ITEMS` is [1, 2]: 3 + 2 before, 3 + 4 after.
    let entry = explored(out.path(), "m.settings.total");
    assert_eq!(entry["counts"]["output_changed"], 1, "{entry}");
    // `ID_RE.match(s)` takes text, and digits match.
    let entry = explored(out.path(), "m.settings.valid");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

/// Operators, `int()` and `len()` on values from outside the analyzed code
/// give values from outside named by how they were made: the same in both
/// versions when made alike (`ROOT / "data" / name`), so what depends on
/// them is compared.
#[test]
fn operators_on_outside_values_make_named_outside_values() {
    let before = "from pathlib import Path\n\nimport requests\n\nROOT = Path(__file__).resolve().parent\n\n\ndef data_file(name):\n    p = ROOT / \"data\" / name\n    if p.exists():\n        return str(p)\n    return None\n\n\ndef size(url: str):\n    blob = requests.get(url)\n    n = len(blob.content) + int(blob.headers[\"n\"]) * 2\n    return n\n";
    let after = before
        .replace("return None", "return \"\"")
        .replace("[\"n\"]) * 2", "[\"n\"]) * 3");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.data_file");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    // `* 2` and `* 3` of the same outside value: other results (but for a
    // zero), which rely on what the code outside gives.
    let entry = explored(out.path(), "m.size");
    let c = &entry["counts"];
    assert_eq!(c["same"], 0, "{entry}");
    assert_eq!(c["output_changed"], entry["combinations"], "{entry}");
    for case in entry["cases"].as_array().unwrap() {
        assert_eq!(case["confidence"], "medium", "{case}");
    }
}

/// `sep.join()`, `os.path` functions and `re` matching of text from
/// outside the analyzed code give values named by the call, and a
/// question about one is answered both ways.
#[test]
fn joins_paths_and_matches_of_outside_text_are_named_outside_values() {
    let before = "import os\nimport re\n\nimport requests\n\nTAG = re.compile(r\"v(\\d+)\")\n\n\ndef label(url: str):\n    resp = requests.get(url)\n    name = \"-\".join([resp.text, \"x\"])\n    path = os.path.join(\"/tmp\", resp.headers[\"f\"])\n    if TAG.search(name):\n        return os.path.basename(path)\n    return None\n";
    let after = before.replace("return None", "return \"\"");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.label");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// Results that hold functions: a closure over names its maker binds only
/// before the `def` is compared by what it captured, a function is never
/// equal to None, and an outside value made from an input the run made up
/// is the same when the input is.
#[test]
fn functions_and_made_up_inputs_in_results_are_compared() {
    let before = "import numpy as np\n\n\ndef deco(backend, size=None, rate=1):\n    if size is None:\n        size = rate * 10\n\n    def _decor(func):\n        return (func, size, backend)\n\n    return _decor\n\n\ndef make(n: int):\n    if n > 100:\n        return None\n    return deco(\"b\", None, n)\n\n\ndef norm(w: np.ndarray, n: int):\n    if n > 5:\n        return None\n    return np.asarray(w, dtype=float).copy()\n";
    let after = before
        .replace("n > 100:", "n > 1000:")
        .replace("n > 5:", "n > 50:");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.make");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    let entry = explored(out.path(), "m.norm");
    assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
}

/// A closure whose code reaches a module-level registry through a helper
/// (`_REG = {}` filled by `register`): the registry's source is checked
/// once for both versions' code.
#[test]
fn closures_reaching_a_module_registry_are_compared() {
    let before = "_REG = {}\n\n\ndef register(name):\n    _REG.setdefault(name, 0)\n\n\ndef deco(prefix: str, n: int):\n    if n > 5:\n        return None\n\n    def _decor(func):\n        register(prefix)\n        return func\n\n    return _decor\n";
    let after = before.replace("n > 5:", "n > 50:");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.deco");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// A closure made an object of a class with `__call__` behaves the same
/// when called: not a changed output.
#[test]
fn a_closure_made_a_callable_object_is_not_a_changed_output() {
    let before = "from dataclasses import dataclass\n\n\ndef _tuples(cols):\n    def tuples(row):\n        return [row[c] for c in cols]\n\n    return tuples\n\n\ndef reader(cols: tuple):\n    return cols, _tuples(cols)\n";
    let after = "from dataclasses import dataclass\n\n\n@dataclass(frozen=True)\nclass _Tuples:\n    cols: tuple\n\n    def __call__(self, row):\n        return [row[c] for c in self.cols]\n\n\ndef reader(cols: tuple):\n    return cols, _Tuples(cols)\n";
    let out = explore_ok(before, after);
    let entry = explored(out.path(), "m.reader");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
}

/// Standard-library reads that were UNKNOWN: `Path.home()`, a list given
/// to `subprocess.run`, a module behind a guarded import, the text of an
/// input made up for `uuid.UUID`, and a second call at the same place
/// that gets the first one's answer.
#[test]
fn standard_library_reads_give_outside_values() {
    let before = "import subprocess\nimport uuid\nfrom pathlib import Path\n\nimport requests\n\ntry:\n    import fcntl\nexcept ImportError:\n    fcntl = None\n\n\ndef home_conf(name: str):\n    if not name:\n        return None\n    return str(Path.home() / \".conf\" / name)\n\n\ndef run(cmd: str):\n    if not cmd:\n        return -1\n    return subprocess.run([\"sh\", \"-c\", cmd], capture_output=True).returncode\n\n\ndef can_lock(n: int):\n    if n > 5:\n        return None\n    return fcntl is not None\n\n\ndef key(task_id: uuid.UUID, n: int):\n    if n > 5:\n        return None\n    return \"task:\" + str(task_id)\n\n\ndef polled(url: str):\n    s = requests.Session()\n    first = s.get(url)\n    second = s.get(url)\n    if first and second:\n        return 1\n    return 0\n";
    let after = before
        .replace(
            "return None\n    return str(",
            "return \"\"\n    return str(",
        )
        .replace("return -1", "return -2")
        .replace("n > 5:", "n > 50:")
        .replace("return 1\n", "return 2\n");
    let out = explore_ok(before, &after);
    for name in ["home_conf", "run", "can_lock", "key", "polled"] {
        let entry = explored(out.path(), &format!("m.{name}"));
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
}

/// Values from outside the analyzed code in more places: `"a" in columns`
/// with a set of them asks one equality question per item, a date read
/// from their text is one of them, a method's default can be a constant
/// of its class body, and `asyncio.to_thread(f, n)`,
/// `anyio.to_thread.run_sync(f, n)` and `loop.run_in_executor(None, f, n)`
/// run `f(n)` when awaited.
#[test]
fn outside_values_in_membership_dates_defaults_and_threads() {
    let before = "import asyncio\nfrom datetime import datetime\n\nimport anyio\nimport duckdb\n\n\nclass Cache:\n    default_prefix = \"c\"\n\n    def key(self, name: str, prefix=default_prefix):\n        return prefix + \":\" + name\n\n\ndef column(path: str, n: int):\n    con = duckdb.connect(path)\n    columns = {row[0] for row in con.execute(\"DESCRIBE x\").fetchall()}\n    if n > 5:\n        return \"late\"\n    return \"a\" if \"a\" in columns else \"b\"\n\n\ndef when(path: str, n: int):\n    d = datetime.fromisoformat(duckdb.connect(path).execute(\"x\").fetchone()[0])\n    if n > 5:\n        return \"late\"\n    return d\n\n\ndef keyed(name: str, n: int):\n    if n > 5:\n        return \"late\"\n    return Cache().key(name)\n\n\ndef _work(n):\n    return n * 2\n\n\nasync def threaded(n: int):\n    a = await asyncio.to_thread(_work, n)\n    b = await anyio.to_thread.run_sync(_work, n, abandon_on_cancel=True)\n    loop = asyncio.get_running_loop()\n    c = await loop.run_in_executor(None, _work, n)\n    return a + b + c\n";
    let after = before
        .replace("return \"late\"", "return \"later\"")
        .replace("return a + b + c", "return a + b + c + n");
    let out = explore_ok(before, &after);
    for name in ["column", "when", "keyed"] {
        let entry = explored(out.path(), &format!("m.{name}"));
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["same"].as_u64().unwrap() > 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
    let entry = explored(out.path(), "m.threaded");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["inputs"]["n"]["repr"] == "2")
        .unwrap_or_else(|| panic!("a case with n=2: {entry}"));
    assert_eq!(case["before"]["result"]["repr"], "12", "{case}");
    assert_eq!(case["after"]["result"]["repr"], "14", "{case}");
}

/// Answering `"verified" in cols` true skips a call in `__init__`, so the
/// `execute()` that `record` makes gets another number and its own
/// question: the round that raised it gets one more round with it answered.
#[test]
fn a_round_gets_another_for_the_questions_its_answers_raise() {
    let before = "import sqlite3\n\n\nclass Log:\n    def __init__(self, path: str):\n        self._conn = sqlite3.connect(path)\n        self._conn.execute(\"CREATE TABLE IF NOT EXISTS t (id TEXT)\")\n        cols = {r[\"name\"] for r in self._conn.execute(\"PRAGMA table_info(t)\")}\n        if \"verified\" not in cols:\n            self._conn.execute(\"ALTER TABLE t ADD COLUMN verified INTEGER\")\n        self._conn.commit()\n\n    def record(self, event_id: str):\n        cur = self._conn.execute(\"INSERT OR IGNORE INTO t VALUES (?)\", (event_id,))\n        self._conn.commit()\n        return None\n";
    let after = before.replace("        return None", "        return cur.rowcount == 1");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Log.record");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// A method under a decorator factory (`@call_hook("EXPIRE")`) whose
/// wrapper reads `args[0]`: the receiver and the inputs are passed by
/// position, and the coroutine the wrapper awaits is the method itself,
/// not the decorated one again.
#[test]
fn decorated_async_methods_run_through_their_wrapper() {
    let before = "from functools import wraps\n\n\ndef call_hook(command):\n    def decor(func):\n        @wraps(func)\n        async def _func(*args, **kwargs):\n            self = args[0]\n            if self.disable:\n                return None\n            return await func(*args, **kwargs)\n\n        return _func\n\n    return decor\n\n\nclass Cache:\n    def __init__(self):\n        self.disable = False\n        self.store = {}\n\n    @call_hook(\"EXPIRE\")\n    async def expire(self, key: str, timeout: int):\n        self.store[key] = timeout\n        return timeout\n";
    let after = before.replace("        return timeout\n", "        return timeout * 2\n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.Cache.expire");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert_eq!(c["same_error"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["inputs"]["timeout"]["repr"] == "2")
        .unwrap_or_else(|| panic!("a case with timeout=2: {entry}"));
    // As CPython gives: asyncio.run(Cache().expire(key, 2)) is 2, then 4.
    assert_eq!(case["before"]["result"]["repr"], "2", "{case}");
    assert_eq!(case["after"]["result"]["repr"], "4", "{case}");
}

/// `super()` follows the method resolution order of the object's class:
/// in `class Store(Mixin, Base)`, `super()` in `Mixin` reaches `Base`.
#[test]
fn super_follows_the_method_resolution_order_of_the_object() {
    let before = "class Base:\n    def __init__(self, n):\n        self.log = [\"base\"]\n        self.n = n\n\n    def describe(self):\n        return f\"base:{self.n}\"\n\n\nclass Mixin:\n    def __init__(self, *args, **kwargs):\n        super().__init__(*args, **kwargs)\n        self.log.append(\"mixin\")\n\n    def describe(self):\n        return \"mixin+\" + super().describe()\n\n\nclass Store(Mixin, Base):\n    pass\n\n\nclass Index(Store):\n    def __init__(self, n):\n        super().__init__(n)\n        self.log.append(\"index\")\n\n    def describe(self):\n        return \"index+\" + super().describe()\n\n\ndef build(n: int):\n    s = Index(n)\n    return s.log, s.describe()\n";
    let after = before.replace("\"index+\" +", "\"idx+\" +");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.build");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let case = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["inputs"]["n"]["repr"] == "0")
        .unwrap_or_else(|| panic!("a case with n=0: {entry}"));
    // As CPython gives: (['base', 'mixin', 'index'], 'idx+mixin+base:0').
    assert_eq!(
        case["after"]["result"]["repr"], "(['base', 'mixin', 'index'], 'idx+mixin+base:0')",
        "{case}"
    );
}

#[test]
fn new_functions_run_alone_and_say_what_they_raise() {
    let before = "def total(items):\n    return sum(items)\n";
    let after = "def total(items):\n    return sum(items)\n\n\ndef load(meta: dict):\n    kind = meta['model']['type']\n    if kind != 'w2v':\n        raise ValueError(kind)\n    return kind\n";
    let out = explore_ok(before, after);
    let entry = explored(out.path(), "m.load");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert_eq!(entry["new_code"], true, "{entry}");
    let c = &entry["counts"];
    assert_eq!(c["output_changed"], 0, "{entry}");
    assert_eq!(c["error_changed"], 0, "{entry}");
    assert!(c["same_error"].as_u64().unwrap() > 0, "{entry}");
    let notes = entry["notes"].to_string();
    assert!(notes.contains("new code, run alone"), "{notes}");
    assert!(notes.contains("raises KeyError"), "{notes}");
    // Not a finding: summary.md says it is new code.
    let summary = std::fs::read_to_string(out.path().join("summary.md")).unwrap();
    assert!(summary.contains("(new code, run alone)"), "{summary}");
}

#[test]
fn membership_of_an_outside_value_asks_one_equality_per_item() {
    let before = "import requests\n\n\ndef status(url):\n    resp = requests.get(url)\n    if resp.status_code == 200:\n        return 'ok'\n    return 'down'\n";
    let after = before.replace("== 200", "in (200, 204)");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.status");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    let names: Vec<&str> = entry["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"?requests.get()#1.status_code == 204"),
        "{names:?}"
    );
    // 204 is the one status the change lets through.
    let changed: Vec<&serde_json::Value> = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["output_changed"] == true)
        .collect();
    assert!(!changed.is_empty(), "{entry}");
    for c in changed {
        assert_eq!(
            c["stubs"]["?requests.get()#1.status_code == 200"]["repr"],
            "False"
        );
        assert_eq!(
            c["stubs"]["?requests.get()#1.status_code == 204"]["repr"],
            "True"
        );
        assert_eq!(c["before"]["result"]["repr"], "'down'");
        assert_eq!(c["after"]["result"]["repr"], "'ok'");
    }
}

#[test]
fn answers_about_one_outside_value_fit_together() {
    // The same checks in another order: no input changes the result. Both
    // answers true (`mode == 'dev'` and `mode == 'prod'`) is no input, nor
    // `bool(mode)` false with `mode == 'dev'` true.
    let before = "import somelib\n\n\ndef mode():\n    m = somelib.load().mode\n    if m == 'dev':\n        return 1\n    if m == 'prod':\n        return 2\n    if not m:\n        return 0\n    return 3\n";
    let after = "import somelib\n\n\ndef mode():\n    m = somelib.load().mode\n    if not m:\n        return 0\n    if m == 'prod':\n        return 2\n    if m == 'dev':\n        return 1\n    return 3\n";
    let out = explore_ok(before, after);
    let entry = explored(out.path(), "m.mode");
    let counts = &entry["counts"];
    assert_eq!(counts["output_changed"], 0, "{entry}");
    assert_eq!(counts["error_changed"], 0, "{entry}");
    assert_eq!(counts["unknown"], 0, "{entry}");
    let results: std::collections::BTreeSet<String> = entry["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["after"]["result"]["repr"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        results,
        ["0", "1", "2", "3"].map(String::from).into(),
        "{entry}"
    );
}

#[test]
fn stubs_of_analyzed_functions_have_the_kinds_they_return() {
    // `_page_count` returns `int(...)` only: never a float or None. It
    // stops in the loop over the lines of the output, at `globals()`.
    let before = "from subprocess import PIPE, Popen\n\n\ndef _page_count(path):\n    proc = Popen(['pdfinfo', path], stdout=PIPE)\n    out, err = proc.communicate()\n    for line in out.decode().splitlines():\n        if globals()[line]:\n            return int(line.split()[1])\n    return int(err)\n\n\ndef pages(path, first, last):\n    count = _page_count(path)\n    threads = min(4, count - first + 1)\n    return list(range(threads))\n";
    let after = before.replace(
        "    count = _page_count(path)",
        "    if first > last:\n        return []\n    count = _page_count(path)",
    );
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.pages");
    let dim = entry["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "m._page_count")
        .unwrap_or_else(|| panic!("a stub for _page_count: {entry}"));
    let values = dim["values"].as_array().unwrap();
    // The last value runs the real call.
    for v in &values[..values.len() - 1] {
        assert_eq!(v["type"], "int", "{dim}");
    }
    assert_eq!(entry["counts"]["error_changed"], 0, "{entry}");
}

const PILOT8_FIXES: &str = r#"class Ctx:
    def __init__(self, name):
        self.name = name
        self.token = None

    def enter(self):
        self.token = self.name
        return self


class Gone:
    def __init__(self, a):
        self.a = a
        self.b = 1

    def get(self):
        return self


class Validator:
    def _missing(self, fn):
        return NotImplementedError("Missing implementation: " + fn)

    def secret(self, key):
        raise NotImplementedError("Subclasses must implement this function.")
"#;

/// Found by the eighth pilot: attributes only a new `__init__` sets are
/// not a change of a returned object (one the new version drops is), and
/// `raise self._missing(...)` raises the exception the helper returns.
#[test]
fn added_attributes_and_raised_helpers_are_compared_by_value() {
    let after = PILOT8_FIXES
        .replace(
            "        self.token = None\n",
            "        self.token = None\n        self._exited = False\n",
        )
        .replace("        self.b = 1\n", "")
        .replace(
            "        self.token = self.name\n",
            "        token = self.name\n        self.token = token\n",
        )
        .replace(
            "    def get(self):\n        return self\n",
            "    def get(self):\n        found = self\n        return found\n",
        )
        .replace(
            r#"        raise NotImplementedError("Subclasses must implement this function.")"#,
            r#"        raise self._missing("secret")"#,
        );
    assert!(after.contains("_exited") && after.contains("raise self._missing"));
    assert!(after.contains("self.token = token") && after.contains("return found"));
    let repo = scenario_repo(PILOT8_FIXES, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored: {}", data["explorations"]))
            .clone()
    };
    let enter = entry("m.Ctx.enter");
    assert_eq!(enter["counts"]["output_changed"], 0, "{enter}");
    assert!(enter["counts"]["same"].as_u64().unwrap() > 0, "{enter}");
    let get = entry("m.Gone.get");
    assert!(
        get["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{get}"
    );
    let secret = entry("m.Validator.secret");
    assert_eq!(secret["counts"]["error_changed"], 0, "{secret}");
    assert!(
        secret["counts"]["same_error"].as_u64().unwrap() > 0,
        "{secret}"
    );
}

const WRONG_KIND_STUB: &str = r#"import thirdparty
import zlib
import gzip


def area(p):
    return p.x()


def compute(name):
    pt = thirdparty.make_point(name)
    return area(pt)


def unpack(data):
    return zlib.adler32(data) + 1
"#;

/// A made-up number for a call whose result another function uses as an
/// object raises AttributeError: the case runs again with the call left
/// as a value from outside. A case still unknown by a rule says which.
#[test]
fn wrong_kind_stubs_run_again_and_unknown_cases_say_why() {
    let after = WRONG_KIND_STUB
        .replace("    return area(pt)\n", "    a = area(pt)\n    return a\n")
        .replace("zlib.adler32(data)", "zlib.crc32(data)");
    assert!(after.contains("a = area(pt)") && after.contains("zlib.crc32"));
    let repo = scenario_repo(WRONG_KIND_STUB, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored: {}", data["explorations"]))
            .clone()
    };
    let compute = entry("m.compute");
    let cases = compute["cases"].as_array().unwrap();
    assert!(!cases.is_empty(), "{compute}");
    for case in cases {
        let side = |s: &str| case[s]["reason"].as_str().unwrap_or("").to_owned();
        assert!(
            !side("before").starts_with("AttributeError")
                && !side("after").starts_with("AttributeError"),
            "{case}"
        );
    }
    assert_eq!(compute["counts"]["unknown"], 0, "{compute}");
    let unpack = entry("m.unpack");
    let reasons: Vec<&str> = unpack["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["unknown"] == true)
        .filter_map(|c| c["unknown_reason"].as_str())
        .collect();
    assert!(
        reasons
            .iter()
            .all(|r| !r.contains("call different functions outside")),
        "{unpack}"
    );
    assert!(
        unpack["cases"].as_array().unwrap().iter().any(|c| {
            c["difference"]
                .as_str()
                .is_some_and(|d| d.contains("zlib.adler32") && d.contains("zlib.crc32"))
        }),
        "{unpack}"
    );
}

const FRAMEWORK_DECORATORS: &str = r#"import click
import numba
import torch
from fastapi import APIRouter, FastAPI

app = FastAPI()
router = APIRouter()


@app.get("/items")
def items(limit):
    return limit * 2


@router.post("/add")
def add(a, b):
    return a + b


@torch.no_grad()
def scale(x):
    return x * 3


@numba.njit
def square(x):
    return x * x


@click.command()
@click.option("--n")
def cli(n):
    return n + 1
"#;

/// Found by the eighth pilot: route decorators of a FastAPI app or router
/// give the function back, and `torch.no_grad` / `numba.njit` only wrap
/// it; a click command is another object, which a call from the analyzed
/// code does not run, but as the function Explore calls it runs as written.
#[test]
fn framework_route_decorators_give_the_function_back() {
    let after = FRAMEWORK_DECORATORS
        .replace("return limit * 2", "return limit * 3")
        .replace("return a + b", "return a - b")
        .replace("return x * 3", "return x * 4")
        .replace("return x * x", "return x * x * x")
        .replace("return n + 1", "return n + 2");
    let repo = scenario_repo(FRAMEWORK_DECORATORS, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored: {}", data["explorations"]))
            .clone()
    };
    for name in ["m.items", "m.add", "m.scale", "m.square"] {
        let e = entry(name);
        assert!(
            e["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{name}: {e}"
        );
    }
    let cli = entry("m.cli");
    assert!(
        cli["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{cli}"
    );
}

/// Found by the eighth pilot: a change to a class or module body alone
/// (attributes, a migration) left Explore empty without a word; each such
/// symbol now has a skipped exploration that says why.
#[test]
fn class_and_module_body_changes_say_why_they_are_not_explored() {
    let before = "LIMIT = 3\n\n\nclass Config:\n    size = 1\n";
    let after = "LIMIT = 4\n\n\nclass Config:\n    size = 2\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let skipped: Vec<String> = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| {
            e["skipped"]
                .as_str()
                .map(|s| format!("{}: {s}", e["entry"]))
        })
        .collect();
    assert!(
        skipped
            .iter()
            .any(|s| s.contains("m.Config") && s.contains("a class-level change")),
        "{skipped:?}"
    );
    assert!(
        skipped.iter().any(|s| s.contains("a module-level change")),
        "{skipped:?}"
    );
}

/// Found by the rerun of the 1667-repository pilot: a parameter annotated
/// with a model class (`req: RegisterRequest` where the class body says
/// `email: str`, base outside the analyzed code) got numbers for its
/// attributes, and `req.email.strip()` raised a made-up `AttributeError`.
/// The declared kinds are used; a kind Explore cannot generate
/// (`list[Wallet]`) gets no made-up value.
#[test]
fn declared_attribute_kinds_of_model_classes_are_used() {
    let before = "from pydantic import BaseModel\n\n\nclass Wallet:\n    pass\n\n\nclass RegisterRequest(BaseModel):\n    email: str\n    wallets: list[Wallet]\n\n\ndef register(req: RegisterRequest):\n    return req.email.lower()\n\n\ndef count(req: RegisterRequest):\n    return len(req.wallets)\n";
    let after = before
        .replace(
            "return req.email.lower()",
            "return req.email.strip().lower()",
        )
        .replace("return len(req.wallets)", "return [w for w in req.wallets]");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored: {}", data["explorations"]))
            .clone()
    };
    let register = entry("m.register");
    let email = register["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "req.email")
        .unwrap_or_else(|| panic!("req.email is a dimension: {register}"))
        .clone();
    assert!(
        email["values"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["type"] == "str"),
        "{email}"
    );
    assert!(
        !register.to_string().contains("object has no attribute"),
        "{register}"
    );
    let count = entry("m.count");
    assert!(!count.to_string().contains("is not iterable"), "{count}");
    assert_eq!(count["counts"]["error_changed"], 0, "{count}");
}

/// A made-up number used as a slice index (`t[:find_end(t)]` with the call
/// stubbed with 0.5) raises `TypeError: slice indices must be integers`;
/// like a method looked up on a number, that error says nothing about the
/// code, so the case runs again with the call left as an outside value.
#[test]
fn type_errors_on_stub_values_are_not_changes() {
    let before = "def cut(t: str):\n    return t[:find_end(t)]\n";
    let after = "def cut(t: str):\n    if not t:\n        return ''\n    return t[:find_end(t)]\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let ex = data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == "m.cut")
        .expect("m.cut is explored")
        .clone();
    for c in ex["cases"].as_array().unwrap() {
        let on_stub = ["before", "after"].iter().any(|s| {
            c[s]["reason"]
                .as_str()
                .is_some_and(|r| r.starts_with("TypeError: slice indices"))
        });
        assert!(!on_stub || c["unknown"] == true, "{c:#}");
    }
}

/// Found on datalad: PyCG gave 858 possible targets for every call through a
/// decorator factory, which made a million CALLS edges and a 2.3 GB report.
/// A call with more than 32 possible targets is listed as unresolved, unless
/// the search for what it calls finds all of them and they are at most 100.
#[test]
fn calls_with_too_many_possible_targets_are_unresolved() {
    let run = |count: usize| {
        let mut src = String::new();
        for i in 0..count {
            src.push_str(&format!("def f{i}():\n    return {i}\n\n\n"));
        }
        let names: Vec<String> = (0..count).map(|i| format!("f{i}")).collect();
        let body = |n: i32| {
            format!(
                "def run_all():\n    total = {n}\n    for fn in [{}]:\n        total += fn()\n    return total\n",
                names.join(", ")
            )
        };
        let repo = scenario_repo(&format!("{src}{}", body(0)), &format!("{src}{}", body(1)));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        let said = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{said}");
        let data = report(out.path());
        let after = &data["snapshots"]["after"];
        let edges = after["edges"].as_array().unwrap().iter();
        let calls = edges
            .filter(|e| e["kind"] == "CALLS" && e["from"] == "h:fn:m.run_all")
            .count();
        let unresolved = after["unresolved_calls"].as_array().unwrap().iter();
        let causes: Vec<String> = unresolved
            .filter_map(|u| u["cause"].as_str().map(str::to_owned))
            .collect();
        (calls, causes)
    };
    let (calls, causes) = run(120);
    assert_eq!(calls, 0);
    let gave = "PyCG gave 120 possible targets";
    assert!(causes.iter().any(|c| c.contains(gave)), "{causes:?}");
    let (calls, causes) = run(40);
    assert_eq!((calls, causes.len()), (40, 0), "{causes:?}");
}

/// `--pycg-cap`: PyCG's object cap is a positive number or `auto`; a low
/// cap leaves calls through a value with more objects unresolved.
#[test]
fn pycg_cap_option() {
    let repo = scenario_repo(
        "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef run(flag):\n    f = a if flag else b\n    return f()\n",
        "def a():\n    return 1\n\n\ndef b():\n    return 3\n\n\ndef run(flag):\n    f = a if flag else b\n    return f()\n",
    );
    let out = tempfile::tempdir().unwrap();
    let bad = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--no-html", "--pycg-cap", "0"],
    );
    assert_eq!(
        bad.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    let callers_of_b = |cap: &str| {
        let out = tempfile::tempdir().unwrap();
        let result = analyze(
            &repo,
            out.path(),
            &["--base", "HEAD~1", "--no-html", "--pycg-cap", cap],
        );
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        callers(&report(out.path()), "m.b", "DIRECT")
    };
    assert_eq!(callers_of_b("auto"), vec!["m.run".to_owned()]);
    assert_eq!(callers_of_b("1"), Vec::<String>::new());
}

/// From an outside review: `partial` was set by unresolved calls anywhere in
/// the repository, so almost every report was partial. An unresolved call
/// counts only when it may reach the change: here `model.predict(n)` may
/// call the changed `predict`, and `x.transform()` cannot.
#[test]
fn only_unresolved_calls_that_may_reach_the_change_make_it_partial() {
    let other = "def other(x):\n    return x.transform()\n";
    let serve = "def serve(model, n):\n    return model.predict(n)\n";
    let src = |k: i32, extra: &str| format!("def predict(n):\n    return n + {k}\n\n\n{extra}");
    let completeness = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())["completeness"].clone()
    };
    let c = completeness(other);
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"]
            .to_string()
            .contains("1 other call site(s) have unresolved targets"),
        "{c}"
    );
    // A call on a value from outside the analyzed code does not reach
    // `predict` of the repository, whatever its name.
    let outside = "import sklearn\n\n\ndef load(n):\n    model = sklearn.load()\n    return model.predict(n)\n";
    let c = completeness(outside);
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"]
            .to_string()
            .contains("(`predict`) on an object that comes from code outside"),
        "{c}"
    );
    // Nothing of the analyzed code calls `serve` or gives it an object.
    let c = completeness(&format!("{other}\n\n{serve}"));
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"]
            .to_string()
            .contains("(`predict`) on an object that comes from code outside"),
        "{c}"
    );
    let serve = "import sys\n\n\ndef serve(name, n):\n    return sys.modules[name].predict(n)\n";
    let c = completeness(&format!("{other}\n\n{serve}"));
    assert_eq!(c["static_status"], "partial", "{c}");
    let reasons = c["reasons"].to_string();
    assert!(
        reasons.contains("1 call site(s) with unresolved targets use the name of a changed function or of one of its callers (`predict`)"),
        "{c}"
    );
    assert!(!reasons.contains("transform"), "{c}");
}

#[test]
fn unresolved_calls_by_a_generic_name_count_only_when_they_fit() {
    let src = |k: i32, extra: &str| {
        format!("def get(key, default=None):\n    return key + {k}\n\n\n{extra}")
    };
    let completeness = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())["completeness"].clone()
    };
    // A method call on a parameter annotated with an outside class, on a
    // builtin type, or with arguments `get` does not take: not a call of
    // the module function `get`.
    let c = completeness(
        "from fastapi import Request\n\n\ndef route(request: Request, data: dict, store):\n    a = request.get('x')\n    b = data.get('y', 1)\n    c = store.get(1, 2, 3)\n    d = store.get(1, limit=2)\n    return a, b, c, d\n",
    );
    assert_eq!(c["static_status"], "complete", "{c}");
    // A call that fits stays a possible caller.
    let c = completeness(
        "import sys\n\n\ndef route(name):\n    return sys.modules[name].get('x', default=2)\n",
    );
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(c["reasons"].to_string().contains("(`get`)"), "{c}");
}

#[test]
fn only_attribute_writes_of_changed_values_make_flow_partial() {
    let src = |k: i32, extra: &str| format!("def predict(n):\n    return n + {k}\n\n\n{extra}");
    let completeness = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())["completeness"].clone()
    };
    // A reached function writes another value to an attribute; a function
    // the change does not reach (outside the scope) is not counted.
    let c = completeness(
        "def keep(n, holder: dict):\n    y = predict(n)\n    holder['flag'] = 1\n    return y\n\n\ndef run(n, holders):\n    return keep(n, holders[0])\n\n\ndef other(xs):\n    return [x * 2 for x in xs]\n",
    );
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"]
            .to_string()
            .contains("value flow approximated or not fully modeled in 1 function(s)"),
        "{c}"
    );
    // The changed value itself is written into an object from elsewhere:
    // followed to what the analyzed code does with the object.
    let c = completeness(
        "def store(n, cache: dict):\n    cache[n] = predict(n)\n    return 0\n\n\ndef run(n, caches):\n    return store(n, caches[0])\n",
    );
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"].to_string().contains(
            "changed values are written into objects at 1 place(s) where other code may hold the same object"
        ),
        "{c}"
    );
    // A global name that is computed: any module may read it.
    let c = completeness(
        "class Record:\n    def store(self, n):\n        globals()[self.key] = predict(n)\n        return 0\n\n\ndef run(n):\n    return Record().store(n)\n",
    );
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(
        c["reasons"]
            .to_string()
            .contains("changed values are written to an attribute, an item or a global name at 1 place(s) in 1 function(s) (m.Record.store)"),
        "{c}"
    );
    // How much of the changed flow is followed: `predict` fully, `store`
    // not (its write).
    assert_eq!(
        c["flow"],
        serde_json::json!({"functions": 2, "followed": 1}),
        "{c}"
    );
}

/// The summary says how many of the functions the change concerns the
/// value flow follows fully, so one write left differs from many.
#[test]
fn partial_status_says_how_much_of_the_changed_flow_is_followed() {
    let src = |k: i32| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\n\
             class Record:\n    def store(self, n):\n        globals()[self.key] = predict(n)\n        return 0\n\n\n\
             def run(n):\n    return Record().store(n)\n\n\n\
             def double(n):\n    return predict(n) * 2\n\n\n\
             def total(n):\n    return double(n) + 1\n"
        )
    };
    let repo = scenario_repo(&src(1), &src(2));
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r = report(out.path());
    assert_eq!(
        r["completeness"]["flow"],
        serde_json::json!({"functions": 4, "followed": 3}),
        "{}",
        r["completeness"]
    );
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        stdout.contains(
            "Analysis: partial, the value flow follows 3 of the 4 function(s) the change concerns fully ("
        ),
        "{stdout}"
    );
    let summary = std::fs::read_to_string(out.path().join("summary.md")).unwrap();
    assert!(
        summary.contains("Analysis: **partial**, the value flow follows 3 of the 4 function(s)"),
        "{summary}"
    );
}

/// A write into an attribute of an object whose class is known (`m:
/// Meter`, `g = Gauge()`) is followed to the reads from instances of that
/// class: reads of the same name from instances of unrelated classes do not
/// count as its readers, so a common name does not leave it unfollowed.
#[test]
fn attribute_writes_follow_reads_narrowed_by_the_class_of_the_object() {
    let src = |k: i32, typed: bool| {
        let mut s = format!(
            "from dataclasses import dataclass\n\n\ndef rate(n):\n    return n + {k}\n\n\n\
             @dataclass\nclass Meter:\n    value: int = 0\n\n\n\
             @dataclass\nclass Gauge:\n    value: int = 0\n\n\n\
             def update(m: Meter, n):\n    m.value = rate(n)\n\n\n\
             def show(m: Meter):\n    return m.value * 2\n\n\n"
        );
        for i in 0..24 {
            if typed && i % 2 == 0 {
                s.push_str(&format!(
                    "def gauge{i}(g: Gauge):\n    return g.value + {i}\n\n\n"
                ));
            } else if typed {
                s.push_str(&format!(
                    "def gauge{i}(n):\n    g = Gauge()\n    g.value = n\n    return g.value + {i}\n\n\n"
                ));
            } else {
                s.push_str(&format!("def gauge{i}(g):\n    return g.value + {i}\n\n\n"));
            }
        }
        s
    };
    let run = |typed: bool| {
        let repo = scenario_repo(&src(1, typed), &src(2, typed));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    for typed in [true, false] {
        // Objects of no known class: every read of `value` may read the
        // write, too many to link. The object is followed instead: only the
        // functions that may get it read it.
        let r = run(typed);
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "complete", "{c}");
        let reached = reached_functions(&r, "m.rate");
        assert!(reached.iter().any(|f| f == "m.show"), "{reached:?}");
        assert!(!reached.iter().any(|f| f == "m.gauge1"), "{reached:?}");
    }
}

/// Whether the static flow of a change to `rate` (`n + 1` to `n + 2`) in
/// a one-module repository is followed completely, and the reasons.
fn rate_change_completeness(src: &str) -> Value {
    let repo = scenario_repo(src, &src.replace("n + 1", "n + 2"));
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    report(out.path())["completeness"].clone()
}

/// A container given to a function of the analyzed code (`count(d)`)
/// stays the function's own when that function keeps no reference to it:
/// a later write into it is followed. A function that keeps it (`SEEN.
/// append(d)`), or a coroutine that is not awaited before the write (it
/// may run later), leaves the write unfollowed.
#[test]
fn writes_into_containers_given_to_calls_that_keep_none_are_followed() {
    let src = |body: &str| {
        format!(
            "SEEN = []\n\n\ndef rate(n):\n    return n + 1\n\n\n\
             def count(d):\n    return len(d)\n\n\n\
             def keep(d):\n    SEEN.append(d)\n\n\n\
             async def look(d):\n    return len(d)\n\n\n\
             async def build(n):\n    d = {{\"a\": 1}}\n{body}    d[\"x\"] = rate(n)\n    return d\n"
        )
    };
    // Kept by a call: followed to the reads of what keeps it.
    for (body, kept) in [
        ("    count(d)\n", false),
        ("    await look(d)\n", false),
        ("    keep(d)\n", true),
        ("    c = look(d)\n    await c\n", true),
    ] {
        let c = rate_change_completeness(&src(body));
        assert_eq!(c["static_status"], "complete", "{body}{c}");
        let followed = c["notes"]
            .to_string()
            .contains("where other code may hold the same object");
        assert_eq!(followed, kept, "{body}{c}");
    }
}

/// What makes a container the function's own is read finer: an item
/// that is a plain value (`len(...)`, a joined string), names bound from
/// a tuple of new containers (`rows, conf = [], {...}`), and containers
/// only iterated over (`next(... for ...)`, `enumerate(items)`).
#[test]
fn writes_into_own_containers_after_plain_values_tuples_and_iteration_are_followed() {
    let src = "def rate(n):\n    return n + 1\n\n\n\
               def build(n, items):\n    out = {\"sub\": {\"v\": 0}}\n    out[\"count\"] = len(items)\n    \
               out[\"name\"] = \",\".join(items).strip()\n    out[\"sub\"][\"v\"] = rate(n)\n    return out\n\n\n\
               def pair(n):\n    rows, conf = [], {\"a\": {}}\n    conf[\"a\"][\"v\"] = rate(n)\n    rows.append(1)\n    \
               return rows, conf\n\n\n\
               def first(n):\n    items = {\"a\": 0, \"b\": 1}\n    k = next(k for k, v in items.items() if v)\n    \
               items[k] = rate(n)\n    return items\n\n\n\
               def walk(n):\n    items = [0, 1]\n    total = 0\n    for i, v in enumerate(items):\n        \
               total += v + i\n    items[0] = rate(n)\n    return items, total\n";
    let c = rate_change_completeness(src);
    assert_eq!(c["static_status"], "complete", "{c}");
}

/// `for row in rows: row[k] = v` on a container the function made is a
/// write into an item of it, followed as `rows[i][k] = v`, unless the
/// items may be held elsewhere (`SEEN.append(row)`, another loop that
/// keeps them).
#[test]
fn writes_through_the_target_of_a_loop_over_an_own_container_are_followed() {
    let src = |body: &str| {
        format!(
            "SEEN = []\n\n\ndef rate(n):\n    return n + 1\n\n\n\
             def build(n):\n    rows = [{{\"a\": i}} for i in range(3)]\n{body}    return rows\n"
        )
    };
    // Also when something else holds the items.
    for (body, shared) in [
        (
            "    for row in rows:\n        row[\"r\"] = rate(n)\n",
            false,
        ),
        (
            "    for i, row in enumerate(rows):\n        row[\"r\"] = rate(n) + i\n",
            false,
        ),
        (
            "    for row in rows:\n        row[\"r\"] = rate(n)\n        SEEN.append(row)\n",
            true,
        ),
        (
            "    for row in rows:\n        row[\"r\"] = rate(n)\n    for other in rows:\n        SEEN.append(other)\n",
            true,
        ),
    ] {
        let c = rate_change_completeness(&src(body));
        assert_eq!(c["static_status"], "complete", "{body}{c}");
        let followed = c["notes"]
            .to_string()
            .contains("where other code may hold the same object");
        assert_eq!(followed, shared, "{body}{c}");
    }
    let c = rate_change_completeness(
        "def rate(n):\n    return n + 1\n\n\n\
         def build(n):\n    rows = {\"x\": {\"a\": 1}}\n    for key, row in rows.items():\n        \
         row[\"r\"] = rate(n)\n    return rows\n",
    );
    assert_eq!(c["static_status"], "complete", "{c}");
}

/// Tests, examples, docs and benchmarks are outside the scope, as for
/// Explore: an unresolved call there or one that can only call a function
/// of them, a test file that cannot be analyzed, and a write of a changed
/// value in a test are noted and do not make the change partial.
#[test]
fn gaps_in_tests_and_examples_do_not_make_a_change_partial() {
    let run = |files: &[(&str, &str)]| {
        let repo = Repo::new();
        repo.write("m.py", "def predict(n):\n    return n + 1\n");
        for (path, text) in files {
            repo.write(path, text);
        }
        repo.commit("before");
        repo.write("m.py", "def predict(n):\n    return n + 2\n");
        repo.commit("after");
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())["completeness"].clone()
    };
    let tests = "import m\n\n\ndef test_serve(model):\n    assert model.predict(1) == 2\n\n\ndef test_store():\n    seen = load()\n    seen['v'] = m.predict(1)\n\n\ndef check(n):\n    return m.predict(n)\n";
    let c = run(&[
        ("tests/test_m.py", tests),
        (
            "tests/test_broken.py",
            "def test_x(:\n    model.predict(1)\n",
        ),
        (
            "examples/demo.py",
            "def main(model):\n    return model.predict(3)\n",
        ),
        // `check` is only a function of the tests.
        ("app.py", "def run(plugin):\n    return plugin.check(1)\n"),
    ]);
    assert_eq!(c["static_status"], "complete", "{c}");
    let notes = c["notes"].to_string();
    for note in [
        "2 call site(s) with unresolved targets use the name of a changed function or of one of its callers in tests, examples, docs or benchmarks, or can only call functions of them",
        "1 Python file(s) in tests, examples, docs or benchmarks could not be analyzed and use the name of a changed function",
        "changed values are written to an attribute, an item or a global name at 1 place(s) in tests, examples, docs or benchmarks",
    ] {
        assert!(notes.contains(note), "{note}: {c}");
    }
    // The same call in product code may be a caller: here the object is
    // looked up by a computed name.
    let c = run(&[(
        "serve.py",
        "import sys\n\n\ndef serve(name):\n    return sys.modules[name].predict(1)\n",
    )]);
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(c["reasons"].to_string().contains("(`predict`)"), "{c}");
}

/// What a new example script does when it is run (`login()` at its top
/// level) is no part of the import of the code the example shows.
#[test]
fn an_example_script_does_not_change_the_state_of_the_code_it_shows() {
    let api = "import web\n\n\nclass Session:\n    user = None\n\n\ndef login(name):\n    Session.user = web.login(name)\n\n\ndef ready():\n    return Session.user is not None\n";
    let head = api.replace(
        "    return Session.user is not None\n",
        "    user = Session.user\n    return user is not None\n",
    );
    let script = "from api import login\n\nlogin('ann')\n";
    for name in ["queue_example.py", "example_queue.py", "examples/queue.py"] {
        let data = explore_files(&[("api.py", api, &head), (name, "", script)]);
        let f = exploration(&data, "api.ready");
        assert_eq!(f["counts"]["same"], 1, "{name}: {f}");
    }
}

/// More classes than the call graph follows, whose objects come through many
/// functions: the first search for what `row.load(n)` calls ends before it
/// has all of them, the one with more states has them.
#[test]
fn a_call_left_open_is_looked_at_with_more_states() {
    use std::fmt::Write as _;
    let code = |k: i32| {
        let mut m = format!(
            "def predict(n):\n    return n + {k}\n\n\nclass Rate:\n    def load(self, n):\n        return predict(n)\n\n\ndef use(n):\n    return Rate().load(n)\n\n\ndef run(rows, n):\n    row = rows[n]\n    return row.load(n)\n"
        );
        for i in 0..40 {
            let class =
                format!("\n\nclass Other{i}:\n    def load(self, n):\n        return {i}\n");
            m += &class;
        }
        for i in 0..100 {
            for j in 0..40 {
                let next = match j {
                    0 => "run".to_owned(),
                    j => format!("give{i}_{}", j - 1),
                };
                let given = format!(
                    "\n\ndef give{i}_{j}(rows, n):\n    held = [rows]\n    return {next}(held[0], n)\n"
                );
                m += &given;
            }
            let class = i % 40;
            write!(
                m,
                "\n\ndef start{i}(n):\n    return give{i}_39([Other{class}()], n)\n"
            )
            .unwrap();
        }
        m
    };
    let repo = Repo::new();
    for k in [1, 2] {
        repo.write("m.py", &code(k));
        repo.commit("load");
    }
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    let said = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{said}");
    let report = report(out.path());
    let c = &report["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let callers = report["impacts"][0]["callers"].as_array().unwrap();
    let callers: Vec<&str> = callers
        .iter()
        .filter_map(|c| c["symbol"].as_str())
        .collect();
    assert_eq!(callers, ["m.Rate.load", "m.use"]);
}

/// More methods than the call graph follows, called by a name of which only
/// the start is known: these are all the call may call.
#[test]
fn a_call_of_one_of_many_methods_by_the_start_of_its_name() {
    let code = |k: i32| {
        let mut m = format!(
            "class Parser:\n    def parse(self, word):\n        f = getattr(self, f'parse_{{word}}')\n        return f() + {k}\n"
        );
        for i in 0..40 {
            m += &format!("\n    def parse_{i}(self):\n        return {i}\n");
        }
        m + "\n    def other(self):\n        return 0\n"
    };
    let repo = Repo::new();
    for k in [1, 2] {
        repo.write("m.py", &code(k));
        repo.commit("parse");
    }
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    let said = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{said}");
    let report = report(out.path());
    let c = &report["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let edges = report["snapshots"]["after"]["edges"].as_array().unwrap();
    let called: std::collections::BTreeSet<&str> = edges
        .iter()
        .filter(|e| e["kind"] == "CALLS" && e["from"] == "h:fn:m.Parser.parse")
        .filter_map(|e| e["to"].as_str()?.strip_prefix("h:fn:m.Parser."))
        .collect();
    assert_eq!(called.len(), 40, "{called:?}");
    assert!(!called.contains("other"));
}

/// An unresolved call may be a call of what has its name in that version:
/// not of a function only the other version has, and never of a module.
#[test]
fn unresolved_calls_are_checked_against_the_functions_of_their_version() {
    let run = |before: [&str; 3], after: [&str; 3]| {
        let repo = Repo::new();
        for ([m, limits, pick], say) in [(before, "before"), (after, "after")] {
            repo.write("m.py", m);
            repo.write("limits.py", limits);
            repo.write(
                "pick.py",
                &format!("import sys\n\nimport m\n\n\ndef pick(name):\n    return {pick}\n"),
            );
            repo.write(
                "serve.py",
                "import sys\n\nfrom pick import pick\n\n\ndef serve(name):\n    return pick(name).load(1)\n\n\ndef other(name):\n    return sys.modules[name].limits(1)\n",
            );
            repo.commit(say);
        }
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        let said = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{said}");
        report(out.path())["completeness"].clone()
    };
    let limits = |n: i32| {
        format!(
            "import sys\n\n\ndef show(name):\n    return sys.modules[name].x({n})\n\n\nLIMIT = show('m')\n"
        )
    };
    let old = "def predict(n):\n    return n + 1\n";
    let new = "def predict(n):\n    return n + 2\n\n\ndef load(n):\n    return predict(n)\n";
    // Only the old version does not know what `pick` gives, and has no
    // `load`.
    let c = run(
        [old, &limits(1), "sys.modules[name]"],
        [new, &limits(1), "m"],
    );
    assert_eq!(c["static_status"], "complete", "{c}");
    let c = run(
        [new, &limits(1), "sys.modules[name]"],
        [old, &limits(1), "m"],
    );
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(c["reasons"].to_string().contains("(`load`)"), "{c}");
    // The body of `limits` changes: a module is not called.
    let c = run([old, &limits(1), "m"], [old, &limits(2), "m"]);
    assert_eq!(c["static_status"], "complete", "{c}");
}

/// A function only the new version has writes the changed value into an
/// object others hold: the write is counted on that side too.
#[test]
fn writes_in_added_functions_make_a_change_partial() {
    let repo = Repo::new();
    repo.write("m.py", "def predict(n):\n    return n + 1\n");
    repo.commit("before");
    repo.write(
        "m.py",
        "def predict(n):\n    return n + 2\n\n\nclass Record:\n    def keep(self, n):\n        globals()[self.key] = predict(n)\n\n\ndef run(n):\n    Record().keep(n)\n",
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let c = report(out.path())["completeness"].clone();
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(
        c["reasons"].to_string().contains("written to an attribute, an item or a global name at 1 place(s) in 1 function(s) (m.Record.keep)"),
        "{c}"
    );
}

/// PyCG does not resolve `self.add(n)` in a class with a base from outside
/// (`numbers.Number`): the method the class finds, and the override in its
/// subclass, are the callees.
#[test]
fn calls_of_methods_through_self_are_resolved_by_the_class() {
    let src = |k: i32, extra: &str| {
        format!(
            "import numbers\n\n\ndef predict(n):\n    return n + {k}\n\n\nclass Meter(numbers.Number):\n    def add(self, n):\n        return predict(n)\n\n    def extend(self, n):\n        return self.add(n)\n{extra}"
        )
    };
    let run = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    let r = run("");
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert_eq!(
        callers(&r, "m.predict", "TRANSITIVE"),
        vec!["m.Meter.extend"]
    );
    // A subclass may override the method: both are possible callees.
    let r = run("\n\nclass Fast(Meter):\n    def add(self, n):\n        return n\n");
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    let edges: Vec<(String, String)> = r["snapshots"]["after"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "CALLS" && e["from"] == "h:fn:m.Meter.extend")
        .map(|e| {
            (
                e["to"].as_str().unwrap().to_owned(),
                e["resolution"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        edges,
        vec![
            ("h:fn:m.Fast.add".to_owned(), "POSSIBLE".to_owned()),
            ("h:fn:m.Meter.add".to_owned(), "POSSIBLE".to_owned()),
        ]
    );
    // An attribute stored by that name may hide the method: the method is
    // one of the possible callees.
    let r = run("\n\ndef patch(meter):\n    meter.add = print\n");
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert_eq!(
        callers(&r, "m.predict", "TRANSITIVE"),
        vec!["m.Meter.extend"]
    );
}

/// Functions the changed values of `changed` reach in the head snapshot.
fn reached_functions(report: &Value, changed: &str) -> Vec<String> {
    report["value_impacts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["changed_symbol"] == changed)
        .flat_map(|v| v["after"].as_array().unwrap().iter())
        .filter_map(|n| n["function"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn writes_into_new_containers_and_self_attributes_are_followed() {
    let src = |k: i32, extra: &str| format!("def predict(n):\n    return n + {k}\n\n\n{extra}");
    let run = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    // A container made in the function and given back.
    let r = run(
        "def build(n):\n    out = {}\n    out['v'] = predict(n)\n    rows = []\n    rows.append(out)\n    return rows\n",
    );
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert_eq!(value_flow(&r, "m.predict", "m.build"), "PROVEN");
    // New containers made by a tuple assignment, a conditional expression
    // or a known constructor.
    let r = run(
        "import pandas as pd\n\n\ndef build(n, wide):\n    a, b = {}, []\n    c = {'w': 1} if wide else {}\n    df = pd.DataFrame()\n    a['v'] = predict(n)\n    c['v'] = predict(n)\n    df['v'] = predict(n)\n    return a, b, c, df\n",
    );
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    // An attribute of `self` read only by the methods of its class.
    let counter = "class Counter:\n    def __init__(self):\n        self._last = 0\n        self._seen = []\n\n    def record(self, n):\n        self._last = predict(n)\n        self._seen.append(predict(n))\n        return 0\n\n    def last(self):\n        return self._last\n\n    def seen(self):\n        return len(self._seen)\n\n\nclass Child(Counter):\n    def doubled(self):\n        return self._last * 2\n";
    let r = run(counter);
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    let reached = reached_functions(&r, "m.predict");
    for f in [
        "m.Counter.record",
        "m.Counter.last",
        "m.Counter.seen",
        "m.Child.doubled",
    ] {
        assert!(reached.iter().any(|r| r == f), "{f}: {reached:?}");
    }
    // A function stored on `self` and called from another method.
    let r = run(
        "class Retry:\n    def __init__(self, wait):\n        self._wait = wait\n\n    def next_wait(self, n):\n        return self._wait(n) if self._wait else 0\n\n\ndef make(n):\n    return Retry(predict(n))\n",
    );
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.Retry.next_wait")
    );
    // Read through another object in a function: linked too.
    let r = run(&format!("{counter}\n\ndef peek(c):\n    return c._last\n"));
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.peek")
    );
    // Read by `getattr` with a literal name: a read of that attribute,
    // followed like `c._last`.
    let r = run(&format!(
        "{counter}\n\ndef peek(c):\n    return getattr(c, '_last', None)\n"
    ));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.peek")
    );
    // A read through `vars` in a function reads every attribute: the
    // writes are followed to it too.
    let r = run(&format!("{counter}\n\ndef dump(c):\n    return vars(c)\n"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.dump"),
        "{c}"
    );
    // A base class from elsewhere, or `self` handed to code from
    // elsewhere: only code outside may read the attributes too, so the
    // writes are followed by name, with a note.
    for r in [
        run(&counter.replace(
            "class Counter:",
            "import threading\n\n\nclass Counter(threading.Thread):",
        )),
        run(&counter.replace(
            "        return self._last\n",
            "        print(self)\n        json.dump(self, open('f'))\n        return self._last\n",
        )),
    ] {
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "complete", "{c}");
        assert!(
            c["notes"]
                .to_string()
                .contains("followed to every read of an attribute of that name"),
            "{c}"
        );
        assert!(
            reached_functions(&r, "m.predict")
                .iter()
                .any(|f| f == "m.Counter.last"),
            "{c}"
        );
    }
    // An item written into an attribute that holds an object from elsewhere.
    let r = run(&counter
        .replace("self._seen = []", "self._seen = list_from_elsewhere")
        .replace(
            "self._seen.append(predict(n))",
            "self._seen[0] = predict(n)",
        )
        .replace("len(self._seen)", "sum(self._seen)"));
    let outside = "where other code may hold the same object";
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(c["notes"].to_string().contains(outside), "{c}");
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.Counter.seen"),
        "{c}"
    );
    // A container passed on before it gets the changed value.
    let r = run(
        "def build(n, registry):\n    out = {}\n    registry.add(out)\n    out['v'] = predict(n)\n    return 0\n\n\ndef run(n):\n    seen = set()\n    build(n, seen)\n    return [r['v'] for r in seen]\n",
    );
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(c["notes"].to_string().contains(outside), "{c}");
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.run"),
        "{c}"
    );
}

#[test]
fn a_logger_configured_at_import_time_is_still_a_logger() {
    // The logger is configured and used at import time; what is asked about
    // is `REG.ready`, assigned at import time, not the logger.
    let before = "import logging\n\nlogging.basicConfig(level=logging.INFO)\nlogger = logging.getLogger(__name__)\nlogger.setLevel(logging.INFO)\nlogger.propagate = False\nlogger.info('loaded')\n\n\nclass Registry:\n    ready = False\n\n\nREG = Registry()\nREG.ready = True\n\n\ndef label(n: int):\n    logger.info('label %s', n)\n    if n > 5 and REG.ready:\n        return 'ready'\n    if n > 1:\n        return 'many'\n    return 'one'\n";
    let after = before.replace("n > 1", "n > 2");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.label");
    let asked: Vec<&str> = entry["dimensions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "stub")
        .filter_map(|d| d["name"].as_str())
        .collect();
    assert_eq!(asked, ["?bool(m.REG.ready)"], "{entry}");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

#[test]
fn async_with_runs_asynccontextmanager_functions_and_outside_managers() {
    // An `@asynccontextmanager` function of the analyzed code runs up to
    // its `yield`, as `@contextmanager` does.
    let before = "import contextlib\n\n\n@contextlib.asynccontextmanager\nasync def scaled(k):\n    yield k * 2\n\n\nasync def total(n: int):\n    async with scaled(n) as v:\n        return v + 1\n";
    let out = explore_ok(before, &before.replace("k * 2", "k * 3"));
    for name in ["m.total", "m.scaled"] {
        let entry = explored(out.path(), name);
        assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
        assert_eq!(entry["counts"]["same_error"], 0, "{entry}");
        assert!(
            entry["counts"]["output_changed"].as_u64().unwrap() > 0,
            "{entry}"
        );
    }
    // A manager from outside the analyzed code gives an external value.
    let before = "import httpx\n\n\nasync def fetch(url: str, retries: int):\n    async with httpx.AsyncClient() as client:\n        await client.get(url)\n    if retries > 2:\n        return 'many'\n    return 'few'\n";
    let out = explore_ok(before, &before.replace("retries > 2", "retries > 3"));
    let entry = explored(out.path(), "m.fetch");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

#[test]
fn json_loads_of_bytes_and_of_outside_values() {
    // Bytes parse as UTF-8 text; the text of a response from outside the
    // analyzed code gives a value from outside, which Explore asks about.
    let before = "import json\nimport requests\n\n\ndef status(url: str, limit: int):\n    data = json.loads(requests.get(url).text)\n    base = json.loads(b'{\"a\": 1}')['a']\n    if data.get('ok') and limit > 2:\n        return base + 1\n    return base\n";
    let out = explore_ok(before, &before.replace("limit > 2", "limit > 3"));
    let entry = explored(out.path(), "m.status");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

#[test]
fn a_bare_dict_annotation_is_explored_with_the_keys_it_reads() {
    let before = "def total(cfg: dict, n: int):\n    if cfg.get('debug'):\n        return n * 2\n    return n\n";
    let out = explore_ok(before, &before.replace("n * 2", "n * 3"));
    let entry = explored(out.path(), "m.total");
    assert!(entry["skipped"].is_null(), "{entry}");
    assert_eq!(entry["counts"]["unknown"], 0, "{entry}");
    assert!(
        entry["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{entry}"
    );
}

#[test]
fn assignment_expressions_and_item_deletes_keep_the_flow_complete() {
    let src = |k: i32| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\ndef use(n, cache):\n    del cache['old']\n    if (y := predict(n)) > 3:\n        return y\n    return 0\n"
        )
    };
    let repo = scenario_repo(&src(1), &src(2));
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r = report(out.path());
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert_eq!(value_flow(&r, "m.predict", "m.use"), "PROVEN");
}

#[test]
fn match_global_and_nonlocal_keep_the_flow_complete() {
    let src = |k: i32, store: &str| {
        format!(
            "COUNT = 0\n\n\ndef predict(n):\n    return n + {k}\n\n\ndef use(n):\n    global COUNT\n    COUNT = {store}\n    match predict(n):\n        case 0:\n            return 'zero'\n        case int(x) if x > 3:\n            return x\n        case _:\n            pass\n    return 0\n\n\ndef counter(n):\n    total = predict(n)\n\n    def add(v):\n        nonlocal total\n        total += v\n        return total\n\n    return add\n\n\ndef report():\n    return COUNT * 2\n"
        )
    };
    let repo = scenario_repo(&src(1, "1"), &src(2, "1"));
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r = report(out.path());
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert_eq!(value_flow(&r, "m.predict", "m.use"), "PROVEN");
    // A changed value stored in a global name reaches its reads.
    let repo = scenario_repo(&src(1, "predict(n)"), &src(2, "predict(n)"));
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(result.status.success());
    let r = report(out.path());
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.report"), "{reached:?}");
    // Read through the module as well: followed there too, also when it is
    // rebound through the module, but not when code run by `exec` may read
    // it.
    let run = |extra: &str| {
        let repo = scenario_repo(
            &format!("{}{extra}", src(1, "predict(n)")),
            &format!("{}{extra}", src(2, "predict(n)")),
        );
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(result.status.success());
        report(out.path())
    };
    let r = run("\n\nimport m as self_module\n\n\ndef peek():\n    return self_module.COUNT\n");
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.peek"), "{reached:?}");
    let r = run("\n\nimport m as self_module\n\n\ndef reset():\n    self_module.COUNT = 0\n");
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.report"), "{reached:?}");
    let r = run("\n\ndef script(code):\n    exec(code)\n");
    let reasons = r["completeness"]["reasons"].to_string();
    assert!(
        reasons.contains("written to an attribute, an item or a global name"),
        "{reasons}"
    );
}

#[test]
fn a_nested_object_that_only_gained_an_attribute_next_to_outside_values_is_the_same() {
    let before = "import requests\n\n\nclass Box:\n    def __init__(self, url):\n        self.session = requests.Session()\n        self.url = url\n\n\ndef make(url: str):\n    return (Box(url), 'x')\n";
    let after = before.replace(
        "        self.url = url\n",
        "        self.url = url\n        self.extra = False\n",
    );
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.make");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
    assert!(entry["counts"]["same"].as_u64().unwrap() > 0, "{entry}");
    // An outside value made with an argument the evaluator does not know
    // may differ between the versions: not comparable, and no change.
    let before = before
        .replace(
            "class Box:",
            "class Reg:\n    pass\n\n\nREG = Reg()\nREG.path = 'm'\n\n\nclass Box:",
        )
        .replace("requests.Session()", "requests.Session(REG.path)");
    let after = before.replace(
        "        self.url = url\n",
        "        self.url = url\n        self.extra = False\n",
    );
    let out = explore_ok(&before, &after);
    let entry = explored(out.path(), "m.make");
    assert_eq!(entry["counts"]["output_changed"], 0, "{entry}");
}

#[test]
fn module_and_class_level_changes_say_what_changed_and_who_reads_it() {
    let before = "LIMIT = 3\nTAGS = ['a']\n\n\nclass Item:\n    name: str\n    size: int = 1\n\n    def big(self):\n        return self.size > 1\n\n\ndef check(n):\n    return n < LIMIT\n\n\ndef label(item):\n    return item.name\n";
    let after = "LIMIT = 5\n\n\nclass Item:\n    name: str\n    size: int = 2\n    kind: str = 'x'\n\n    def big(self):\n        return self.size > 1\n\n\ndef check(n):\n    return n < LIMIT\n\n\ndef label(item):\n    return item.name\n\n\nclass Extra(Item):\n    tag = 'e'\n";
    let out = explore_ok(before, after);
    let module = explored(out.path(), "m");
    let notes = module["notes"].to_string();
    assert!(notes.contains("`LIMIT`: 3 → 5; read by m.check"), "{notes}");
    assert!(
        notes.contains("`TAGS`: removed (was ['a']); no function reads it in the old version"),
        "{notes}"
    );
    let class = explored(out.path(), "m.Item");
    let notes = class["notes"].to_string();
    assert!(
        notes.contains("`size`: int = 1 → int = 2; read by m.Item.big"),
        "{notes}"
    );
    assert!(
        notes.contains("`kind`: added (str = 'x'); no function reads it"),
        "{notes}"
    );
    // Unchanged fields are not listed.
    assert!(!notes.contains("`name`"), "{notes}");
    // A class of one version only is said to be new, not listed as an
    // added header.
    let extra = explored(out.path(), "m.Extra")["notes"].to_string();
    assert!(extra.contains("new class: class Extra(Item)"), "{extra}");
    assert!(extra.contains("`tag`: added ('e')"), "{extra}");
    assert!(!extra.contains("added: class"), "{extra}");
    // The class body is the class's own change, not the module's.
    assert!(
        !module["notes"].to_string().contains("class Item"),
        "{module}"
    );
    let summary = std::fs::read_to_string(out.path().join("summary.md")).unwrap();
    assert!(summary.contains("3 → 5"), "{summary}");
    let prompt = std::fs::read_to_string(out.path().join("verify-prompt.md")).unwrap();
    assert!(
        prompt.contains("## Changes Explore does not run"),
        "{prompt}"
    );
    assert!(prompt.contains("`LIMIT`: 3 → 5"), "{prompt}");
}

#[test]
fn changed_tests_say_which_checks_changed() {
    let before = "import pytest\n\n\ndef total(items):\n    return sum(items)\n\n\ndef test_total():\n    assert total([1, 2]) == 3\n    assert total([]) == 0\n\n\ndef test_empty():\n    with pytest.raises(TypeError):\n        total(None)\n";
    let after = "import pytest\n\n\ndef total(items):\n    return sum(items) + 1\n\n\n@pytest.mark.skip(reason='flaky')\ndef test_total():\n    assert total([1, 2]) == 4\n\n\ndef test_empty():\n    total(None)\n\n\ndef test_one():\n    assert total([5]) == 6\n";
    let out = explore_ok(before, after);
    let notes = explored(out.path(), "m.test_total")["notes"].to_string();
    assert!(
        notes.contains("test changed: 2 check(s) → 1; calls m.total (changed)"),
        "{notes}"
    );
    assert!(
        notes.contains(
            "expected value changed: assert total([1, 2]) == 3 → assert total([1, 2]) == 4"
        ),
        "{notes}"
    );
    assert!(
        notes.contains("check removed: assert total([]) == 0"),
        "{notes}"
    );
    assert!(
        notes.contains("now skipped or expected to fail: @pytest.mark.skip(reason='flaky')"),
        "{notes}"
    );
    // An expected exception that is no longer checked.
    let notes = explored(out.path(), "m.test_empty")["notes"].to_string();
    assert!(
        notes.contains("check removed: pytest.raises(TypeError)"),
        "{notes}"
    );
    let notes = explored(out.path(), "m.test_one")["notes"].to_string();
    assert!(
        notes.contains("new test with 1 check(s); calls m.total (changed)"),
        "{notes}"
    );
    assert!(notes.contains("checks: assert total([5]) == 6"), "{notes}");
}

/// A stub for a function of the analyzed code whose result is unpacked
/// (`a, b = load_pair(name)`) is a tuple of that size, with items of the
/// kinds the function's own `return left, len(name)` gives and values from
/// outside for the rest; a result the code measures gets lists. No case
/// fails on an unpacking or `len()` of a made-up value.
#[test]
fn stubs_of_unpacked_and_measured_results_have_their_shape() {
    let before = "def load_pair(name):\n    left = globals()[name]\n    return left, len(name)\n\n\ndef read_lines(source):\n    return globals()[source].splitlines()\n\n\ndef use(name, k: int):\n    a, b = load_pair(name)\n    if k > 1:\n        return b + k\n    return k\n\n\ndef count(source, k: int):\n    lines = read_lines(source)\n    return len(lines) + k\n";
    let after = before
        .replace("    return k\n", "    return k * 2\n")
        .replace("len(lines) + k", "len(lines) + k * 2");
    let out = explore_ok(before, &after);
    for (entry, stub) in [("m.use", "m.load_pair"), ("m.count", "m.read_lines")] {
        let e = explored(out.path(), entry);
        let text = e.to_string();
        assert!(!text.contains("values to unpack"), "{e}");
        assert!(!text.contains("cannot unpack"), "{e}");
        assert!(!text.contains("has no len()"), "{e}");
        assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e}");
        let values: Vec<String> = e["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == stub)
            .unwrap_or_else(|| panic!("a stub of {stub}: {e}"))["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["repr"].as_str().unwrap().to_owned())
            .collect();
        if stub == "m.load_pair" {
            assert!(
                values.contains(&"(<load_pair()[0]>, 0)".to_owned()),
                "{values:?}"
            );
            assert!(
                values
                    .iter()
                    .all(|v| v == "real call" || v.starts_with("(<load_pair()[0]>, ")),
                "{values:?}"
            );
        } else {
            assert_eq!(values[..2], ["[]", "[<read_lines()[0]>]"], "{values:?}");
        }
    }
}

/// An exception message built from an f-string with values from outside
/// keeps its text, with the fields it cannot fill written as in the source;
/// `HTTPException` reads `status: detail`, with the standard phrase when no
/// detail is given, and its class gets no made-up stub.
#[test]
fn exception_messages_keep_their_text_and_http_details() {
    let before = "import requests\nfrom fastapi import HTTPException\n\n\ndef get_user(uid: int):\n    resp = requests.get(\"http://x/users\")\n    if uid < 0:\n        raise ValueError(f\"bad id {uid} from {resp.url}\")\n    if uid > 100:\n        raise HTTPException(status_code=404, detail=f\"user {uid} not found\")\n    if uid == 50:\n        raise HTTPException(403)\n    return uid\n";
    let after = before.replace("    return uid\n", "    return uid + 1\n");
    let out = explore_ok(before, &after);
    let e = explored(out.path(), "m.get_user");
    let reasons: Vec<String> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["after"]["reason"].as_str().map(str::to_owned))
        .collect();
    for want in [
        "ValueError: bad id -1 from {resp.url}",
        "HTTPException: 404: user 101 not found",
        "HTTPException: 403: Forbidden",
    ] {
        assert!(reasons.iter().any(|r| r == want), "{want} in {reasons:?}");
    }
    assert!(
        !e["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "fastapi.HTTPException"),
        "{e}"
    );
}

/// Standard-library calls Explore stubs get values of their return types
/// (`Path.read_text` a str, `Path.is_file` a bool); a parameter given to
/// `Path()` is text, one checked with `isinstance` gets values of each type
/// checked, and an example of what new code raises names the stubs it ran
/// on when it has no arguments.
#[test]
fn stdlib_stubs_and_inputs_have_the_types_the_code_expects() {
    let before = "from pathlib import Path\n\n\ndef read_config(path):\n    p = Path(path)\n    if p.is_file():\n        return len(p.read_text().strip()) + 1\n    return 0\n\n\ndef norm(x):\n    if isinstance(x, str):\n        return [x]\n    if isinstance(x, (list, tuple)):\n        return list(x)\n    raise TypeError(\"bad\")\n";
    let after = before
        .replace("strip()) + 1", "strip()) + 2")
        .replace("return [x]", "return [x, x]")
        + "\n\ndef boot():\n    if Path(\"/etc/app.cfg\").is_file():\n        raise RuntimeError(\"found\")\n    return 1\n";
    let out = explore_ok(before, &after);
    let types = |e: &Value, dim: &str| -> Vec<String> {
        e["dimensions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == dim)
            .unwrap_or_else(|| panic!("{dim}: {e}"))["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["type"].as_str().unwrap().to_owned())
            .collect()
    };
    let e = explored(out.path(), "m.read_config");
    assert_eq!(e["counts"]["unknown"], 0, "{e}");
    assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e}");
    assert!(types(&e, "path").iter().all(|t| t == "str"), "{e}");
    assert!(
        types(&e, "pathlib.Path.read_text")
            .iter()
            .all(|t| t == "str"),
        "{e}"
    );
    assert!(
        types(&e, "pathlib.Path.is_file")
            .iter()
            .all(|t| t == "bool"),
        "{e}"
    );
    let e = explored(out.path(), "m.norm");
    let x = types(&e, "x");
    assert!(
        x.contains(&"str".to_owned()) && x.contains(&"list".to_owned()),
        "{x:?}"
    );
    assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e}");
    let e = explored(out.path(), "m.boot");
    let notes = e["notes"].to_string();
    assert!(
        notes.contains("for example RuntimeError: found with stubs pathlib.Path.is_file -> True"),
        "{notes}"
    );
}

/// A case lists the answers the runs used to questions about an outside
/// value: two equality questions about one value are never both true, and
/// the combination that only differs by an answer no run could use is the
/// same case, counted once.
#[test]
fn cases_list_the_answers_the_runs_used() {
    let before = "from somelib import settings\n\n\ndef pick():\n    if settings.MODE == \"auto\":\n        x = 1\n    elif settings.MODE == \"multinomial\":\n        x = 2\n    else:\n        x = 3\n    return x\n";
    let after = before.replace("return x\n", "return x * 2\n");
    let out = explore_ok(before, &after);
    let e = explored(out.path(), "m.pick");
    let cases = e["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 3, "{e}");
    for c in cases {
        let yes = c["stubs"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, v)| k.starts_with('?') && v["repr"] == "True")
            .count();
        assert!(yes <= 1, "{c}");
    }
    let results: std::collections::BTreeSet<String> = cases
        .iter()
        .map(|c| c["before"]["result"]["repr"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(results, ["1", "2", "3"].map(String::from).into(), "{e}");
}

/// Imports written with the source root's directory name in front (`from
/// src.pkg.util import scale` with `--source-root src`) resolve to nothing:
/// a warning names them and the analysis is partial; from the directory
/// above, the caller is found.
#[test]
fn imports_that_miss_the_source_root_make_the_analysis_partial() {
    let repo = Repo::new();
    repo.write("src/__init__.py", "");
    repo.write("src/pkg/__init__.py", "");
    repo.write("src/pkg/util.py", "def scale(x):\n    return x * 2\n");
    repo.write(
        "src/pkg/api.py",
        "from src.pkg.util import scale\n\n\ndef handler(x):\n    return scale(x) + 1\n",
    );
    repo.commit("before");
    repo.write("src/pkg/util.py", "def scale(x):\n    return x * 3\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        &out.path().join("src"),
        &["--base", "HEAD~1", "--source-root", "src", "--no-html"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = report(&out.path().join("src"));
    let d = r["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "RD105")
        .unwrap_or_else(|| panic!("RD105 in {}", r["diagnostics"]));
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains("first: `from src.pkg.util import scale`"),
        "{d}"
    );
    assert!(
        d["message"].as_str().unwrap().contains("--source-root ."),
        "{d}"
    );
    let summary = std::fs::read_to_string(out.path().join("src/summary.md")).unwrap();
    assert!(
        summary.contains("Analysis: **partial** (the source root does not match the imports"),
        "{summary}"
    );
    let o = analyze(
        &repo,
        &out.path().join("dot"),
        &["--base", "HEAD~1", "--source-root", ".", "--no-html"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = report(&out.path().join("dot"));
    assert!(
        !r["diagnostics"].to_string().contains("RD105"),
        "{}",
        r["diagnostics"]
    );
    assert_eq!(
        callers(&r, "src.pkg.util.scale", "DIRECT"),
        ["src.pkg.api.handler"]
    );
}

/// A changed value written to an attribute of an object whose class is not
/// known (a parameter, the first parameter of a function) is followed to
/// every read of an attribute of that name; a property of that name, a
/// read by computed name or a custom `__setattr__` keeps it an escape.
#[test]
fn writes_to_attributes_of_other_objects_are_followed_by_name() {
    let src = |k: i32, extra: &str| format!("def predict(n):\n    return n + {k}\n\n\n{extra}");
    let run = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    let base = "def update(state, n):\n    state.total = predict(n)\n\n\ndef keep(n, holder):\n    holder.limit = predict(n)\n    holder.seen = []\n\n\ndef report(state):\n    return state.total * 2\n\n\ndef check(h, v):\n    return v > h.limit\n";
    let r = run(base);
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"].to_string().contains(
            "changed values are written to an attribute at 2 place(s) of an object whose class is not known"
        ),
        "{c}"
    );
    let reached = reached_functions(&r, "m.predict");
    for f in ["m.report", "m.check"] {
        assert!(reached.iter().any(|r| r == f), "{f}: {reached:?}");
    }
    // A model with a base class from elsewhere reads its own attribute.
    let r = run(
        "import torch.nn as nn\n\n\nclass Model(nn.Module):\n    def set_scale(self, n):\n        self.scale = predict(n)\n\n    def forward(self, x):\n        return x * self.scale\n",
    );
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.Model.forward")
    );
    // A read by computed name in a function reads every attribute: linked.
    let r = run(&format!(
        "{base}\n\ndef dump(obj, name):\n    return getattr(obj, name)\n"
    ));
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.dump")
    );
    // A property of that name: its setter gets the value.
    let r = run(&format!(
        "{base}\n\nclass Account:\n    def __init__(self):\n        self._t = 0\n\n    @property\n    def total(self):\n        return self._t\n\n    @total.setter\n    def total(self, v):\n        self._t = v\n\n    def show(self):\n        return self._t + 1\n"
    ));
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert!(
        reached_functions(&r, "m.predict")
            .iter()
            .any(|f| f == "m.Account.show")
    );
    // A getter by computed name reads where it is called.
    let r = run(&format!(
        "{base}\n\nimport operator\n\n\ndef getter(name):\n    return operator.attrgetter(name)\n\n\ndef show(state, n):\n    update(state, n)\n    get = getter('total')\n    return get(state)\n"
    ));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.show"), "{reached:?}");
    // A class with a custom `__setattr__` stores what the hook makes of it.
    let class = |hook: &str| {
        format!(
            "class Record:\n    def __setattr__(self, k, v):\n        {hook}\n\n    def put(self, n):\n        self.v = predict(n)\n\n    def get(self):\n        return self.v\n"
        )
    };
    let r = run(&class("object.__setattr__(self, k, [v])"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.Record.get"), "{reached:?}");
    // A hook that does not show where it stores the value.
    let r = run(&class("exec('self.' + k + ' = v')"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(c["reasons"].to_string().contains("m.Record.put"), "{c}");
}

/// `info = im.info; info[k] = v` writes into what the attribute holds, as
/// `im.info[k] = v` does; `del self.cache[k]` reads the attribute.
#[test]
fn writes_through_attribute_aliases_and_deleted_items_are_followed() {
    let src = |k: i32, extra: &str| format!("def predict(n):\n    return n + {k}\n\n\n{extra}");
    let run = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    let r = run(
        "class Image:\n    def __init__(self):\n        self.info = {}\n        self.cache = {}\n\n    def tag(self, n):\n        info = self.info\n        info['k'] = predict(n)\n\n    def keep(self, n):\n        self.cache[n] = predict(n)\n\n    def drop(self, n):\n        del self.cache[n]\n\n    def size(self):\n        return len(self.info) + len(self.cache)\n",
    );
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.Image.size"), "{reached:?}");
}

/// Writes into a dict made at module level and rebinding a name declared
/// `global` are followed to every read of the name, when all of them are
/// known; a read the flow does not see (an alias at module level,
/// `globals()`) keeps them escapes.
#[test]
fn writes_into_module_level_names_are_followed() {
    let src = |k: i32, extra: &str| format!("def predict(n):\n    return n + {k}\n\n\n{extra}");
    let run = |extra: &str| {
        let repo = scenario_repo(&src(1, extra), &src(2, extra));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    let base = "CACHE = {}\n_LAST = None\n\n\ndef put(n):\n    CACHE[n] = predict(n)\n\n\ndef get(n):\n    return CACHE.get(n, 0) + 1\n\n\ndef remember(n):\n    global _LAST\n    _LAST = predict(n)\n\n\ndef last():\n    return _LAST\n";
    let r = run(base);
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    for f in ["m.get", "m.last"] {
        assert!(reached.iter().any(|r| r == f), "{f}: {reached:?}");
    }
    for (extra, reader) in [
        // Another name for the same dict, bound to something else too.
        (
            "\nALIAS = CACHE\nif predict(0):\n    ALIAS = {}\n\n\ndef peek():\n    return ALIAS[0]\n",
            "m.peek",
        ),
        // Names read by computed name.
        (
            "\n\ndef lookup(name):\n    return globals()[name]\n",
            "m.lookup",
        ),
        (
            "\n\nimport m\n\n\ndef lookup(name):\n    return getattr(m, name)\n",
            "m.lookup",
        ),
        ("\n\ndef lookup(text):\n    return eval(text)\n", "m.lookup"),
        // A dict that came from elsewhere.
        (
            "\nimport os\n\nCACHE = os.environ\n\n\ndef env():\n    return os.getenv('X')\n",
            "m.env",
        ),
        // A function of a closure: not the module-level name.
        (
            "\n\ndef outer(n):\n    CACHE = {}\n\n    def inner():\n        CACHE[n] = predict(n)\n\n    inner()\n    return CACHE\n",
            "m.outer",
        ),
    ] {
        let r = run(&format!("{base}{extra}"));
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "complete", "{extra}: {c}");
        let reached = reached_functions(&r, "m.predict");
        assert!(reached.iter().any(|r| r == reader), "{extra}: {reached:?}");
    }
    // Code run from a text may read the names in any way.
    let r = run(&format!("{base}\n\ndef script(code):\n    exec(code)\n"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "partial", "{c}");
    assert!(c["reasons"].to_string().contains("m.put"), "{c}");
}

/// `self.save()` that PyCG left unresolved runs a method of the class, its
/// bases or its subclasses: a changed `save` of an unrelated class is not
/// what it calls. A subclass that also derives from that class makes it a
/// caller; an attribute stored by that name keeps it a possible caller.
#[test]
fn calls_through_self_reach_only_the_class_family() {
    let base = "import threading\n\n\nclass Store:\n    def save(self, n):\n        return n + 1\n\n\nclass Report(threading.Thread):\n    def go(self, n):\n        return self.save(n)\n";
    let run = |src: &str| {
        let repo = scenario_repo(src, &src.replace("n + 1", "n + 2"));
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    let r = run(base);
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert!(callers(&r, "m.Store.save", "DIRECT").is_empty());
    let r = run(&format!("{base}\n\nclass Both(Report, Store):\n    pass\n"));
    assert_eq!(
        r["completeness"]["static_status"], "complete",
        "{}",
        r["completeness"]
    );
    assert_eq!(callers(&r, "m.Store.save", "DIRECT"), ["m.Report.go"]);
    let r = run(&format!("{base}\n\ndef wire(r, s):\n    r.save = s.save\n"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert_eq!(callers(&r, "m.Store.save", "DIRECT"), ["m.Report.go"]);
    // A parameter annotated with a class of the analyzed code holds an
    // instance of that class or of a subclass.
    let cache = "\n\nclass Cache:\n    def save(self, n):\n        return n\n\n\ndef flush(c: Cache, n):\n    return c.save(n)\n";
    let r = run(&format!("{base}{cache}"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(callers(&r, "m.Store.save", "DIRECT").is_empty());
    // Without it, the object of a function nothing calls may be of any
    // class with the method.
    let r = run(&format!("{base}{}", cache.replace("c: Cache", "c")));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert_eq!(callers(&r, "m.Store.save", "DIRECT"), ["m.flush"]);
}

/// The explorations of a report by entry.
fn exploration(data: &Value, name: &str) -> Value {
    data["explorations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["entry"] == name)
        .unwrap_or_else(|| panic!("{name} is explored: {}", data["explorations"]))
        .clone()
}

/// The reasons the unknown cases of an exploration give.
fn unknown_reasons(e: &Value) -> Vec<String> {
    e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["unknown"] == true)
        .map(|c| {
            [
                c["unknown_reason"].as_str(),
                c["before"]["reason"].as_str(),
                c["after"]["reason"].as_str(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" | ")
        })
        .collect()
}

fn explore_files(files: &[(&str, &str, &str)]) -> Value {
    let repo = Repo::new();
    for (path, before, _) in files {
        repo.write(path, before);
    }
    repo.commit("before");
    for (path, _, after) in files {
        repo.write(path, after);
    }
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    report(out.path())
}

const FETCH: &str = r#"import requests


def fetch(url):
    r = requests.get(url)
    r.raise_for_status()
    return r.json()
"#;

/// Outside calls a version makes after it got the value it returns, and
/// calls that only read, do not make the returned values incomparable.
#[test]
fn outside_calls_after_the_returned_value_do_not_make_it_unknown() {
    let later = FETCH.replace(
        "    return r.json()\n",
        "    data = r.json()\n    if data.get(\"error\"):\n        pass\n    requests.post(\"https://log.example/seen\", json={\"url\": url})\n    return data\n",
    );
    let data = explore_files(&[("m.py", FETCH, &later)]);
    let e = exploration(&data, "m.fetch");
    // The results are the same; the new call is told.
    assert!(e["counts"]["outside_changed"].as_u64().unwrap() > 0, "{e}");
    assert!(
        e["cases"].as_array().unwrap().iter().any(|c| {
            c["difference"].as_str().is_some_and(|d| {
                d.starts_with("uses requests.post('https://log.example/seen'")
                    && d.ends_with("only after the change")
            })
        }),
        "{e}"
    );
    assert!(
        unknown_reasons(&e)
            .iter()
            .all(|r| !r.contains("different outside calls")),
        "{e}"
    );
}

/// A round in which every case ends UNKNOWN for one reason stops once
/// every pair of input values was in a case: the other cases would end
/// the same.
#[test]
fn explore_stops_early_when_every_case_is_unknown_for_one_reason() {
    let before = "def label(n: int, flag: bool, upper: bool, short: bool) -> str:\n    return f\"{upper!a}\" + (\"x\" if flag else \"y\")\n";
    let after = before.replace("else \"y\"", "else \"z\"");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.label");
    let cases = e["cases"].as_array().unwrap();
    assert!(cases.iter().all(|c| c["unknown"] == true), "{e}");
    assert!(
        (cases.len() as u64) < e["combinations"].as_u64().unwrap(),
        "{e}"
    );
    assert!(
        e["notes"][0]
            .as_str()
            .is_some_and(|n| n.starts_with("Explore stopped after")),
        "{e}"
    );
}

const CHECKSUM_TAG: &str = r#"import zlib


def tag(data):
    h = zlib.adler32(data)
    if h >= 0 or h < 0:
        return "ok"
    return "?"
"#;

/// Stubs only one version calls do not make a case unknown where both
/// versions do the same with the values the case assumes.
#[test]
fn unpaired_stubs_with_the_same_outcome_are_the_same() {
    let after = CHECKSUM_TAG.replace("zlib.adler32", "zlib.crc32");
    let data = explore_files(&[("m.py", CHECKSUM_TAG, &after)]);
    let e = exploration(&data, "m.tag");
    assert!(e["counts"]["same"].as_u64().unwrap() > 0, "{e}");
    assert_eq!(e["counts"]["unknown"], 0, "{e}");
}

const STATE: &str = r#"class State:
    def __init__(self):
        self.items = {}

    def add(self, key, value):
        self.items[key] = value


state = State()
"#;

const PLUGINS: &str = r#"from pkg.state import state

state.add("a", 1)
"#;

const LOOKUP: &str = r#"from pkg.state import state


def lookup(key):
    return state.items.get(key)
"#;

/// An object another module changes at import time is one value from
/// outside the run, the same in both versions when the code that builds
/// and changes it is; a test module's changes do not count.
#[test]
fn objects_changed_at_import_are_the_same_when_their_code_is() {
    let lookup_after = LOOKUP.replace(
        "def lookup(key):\n",
        "def lookup(key):\n    if key is None:\n        raise ValueError(\"key\")\n",
    );
    let test_module =
        "from pkg.state import state\n\nstate.add(\"t\", 0)\n\n\ndef test_x():\n    pass\n";
    let files = [
        ("pkg/__init__.py", "", ""),
        ("pkg/state.py", STATE, STATE),
        ("pkg/plugins.py", PLUGINS, PLUGINS),
        ("pkg/api.py", LOOKUP, lookup_after.as_str()),
        ("tests/test_api.py", test_module, test_module),
    ];
    let data = explore_files(&files);
    let e = exploration(&data, "pkg.api.lookup");
    let reasons = unknown_reasons(&e);
    assert!(
        reasons
            .iter()
            .all(|r| !r.contains("changed at import time")),
        "{e}"
    );
    assert!(e["counts"]["same"].as_u64().unwrap() > 0, "{e}");
    // The registering module changed too: the values may differ.
    let plugins_after = PLUGINS.replace("(\"a\", 1)", "(\"a\", 2)");
    let files = [
        ("pkg/__init__.py", "", ""),
        ("pkg/state.py", STATE, STATE),
        ("pkg/plugins.py", PLUGINS, plugins_after.as_str()),
        ("pkg/api.py", LOOKUP, lookup_after.as_str()),
    ];
    let data = explore_files(&files);
    let e = exploration(&data, "pkg.api.lookup");
    assert_eq!(e["counts"]["same"], 0, "{e}");
    assert_eq!(e["counts"]["output_changed"], 0, "{e}");
}

const DOUBLE: &str = r#"import os

if os.environ.get("FAST"):
    def double(x):
        return x * 2
else:
    def double(x):
        return x + x


def quad(x):
    return double(double(x))
"#;

const CLIENT: &str = r#"class Client:
    def get(self, key):
        return "real:" + key


def fetch(client, key):
    return client.get(key)
"#;

/// Of several call targets, test doubles do not count for product code;
/// definitions that may each be in effect run, and agree.
#[test]
fn several_call_targets_are_narrowed_or_agree() {
    let after = DOUBLE.replace(
        "    return double(double(x))\n",
        "    y = double(x)\n    return double(y)\n",
    );
    let data = explore_files(&[("m.py", DOUBLE, &after)]);
    let e = exploration(&data, "m.quad");
    assert!(
        unknown_reasons(&e)
            .iter()
            .all(|r| !r.contains("possible call targets")),
        "{e}"
    );
    assert!(e["counts"]["same"].as_u64().unwrap() > 0, "{e}");
    let fake = "from m import fetch\n\n\nclass FakeClient:\n    def get(self, key):\n        return \"fake\"\n\n\ndef test_fetch():\n    assert fetch(FakeClient(), \"a\") == \"fake\"\n";
    let after = CLIENT.replace(
        "    return client.get(key)\n",
        "    value = client.get(key)\n    return value\n",
    );
    let data = explore_files(&[("m.py", CLIENT, &after), ("tests/test_m.py", fake, fake)]);
    let e = exploration(&data, "m.fetch");
    assert!(
        unknown_reasons(&e)
            .iter()
            .all(|r| !r.contains("possible call targets")),
        "{e}"
    );
}

fn static_report(before: &str, after: &str) -> Value {
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    report(out.path())
}

/// A changed value written into the object a parameter gives is followed
/// back to the callers that pass a container they made (or the object of a
/// parameter of their own, on to their callers); a caller that passes an
/// object others may hold leaves it an escape.
#[test]
fn writes_into_parameters_are_followed_back_to_the_callers() {
    let src = |k: i32, extra: &str| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\ndef fill(d, n):\n    d['v'] = predict(n)\n    d.setdefault('seen', []).append(n)\n\n\ndef relay(d, n):\n    fill(d, n)\n\n\ndef run(n):\n    out = {{}}\n    relay(out, n)\n    return out['v']\n{extra}"
        )
    };
    let r = static_report(&src(1, ""), &src(2, ""));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let nodes = value_nodes(&r, "m.predict", "after");
    assert!(
        nodes.iter().any(|n| n.0 == "RETURN" && n.1 == "m.run"),
        "{nodes:?}"
    );
    // An object of `self` handed in: a write into the attribute's object,
    // followed to its reads when the class made it.
    let extra = "\n\nclass Cache:\n    def __init__(self):\n        self.store = {}\n\n    def put(self, n):\n        fill(self.store, n)\n\n    def get(self):\n        return self.store['v']\n";
    let r = static_report(&src(1, extra), &src(2, extra));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.Cache.get"), "{reached:?}");
    // An object handed to the class from elsewhere: followed as well.
    let extra = extra.replace(
        "__init__(self):\n        self.store = {}",
        "__init__(self, store):\n        self.store = store",
    );
    let r = static_report(&src(1, &extra), &src(2, &extra));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.Cache.get"), "{reached:?}");
    assert!(
        c["notes"]
            .to_string()
            .contains("where other code may hold the same object"),
        "{c}"
    );
    // `args.append(v)` into such an object stays what a method call on any
    // object is: followed back where it can be, no escape where not.
    let adds = |k: i32| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\ndef build(args, n):\n    args.append(predict(n))\n\n\ndef local(n):\n    args = []\n    build(args, n)\n    return args\n\n\nclass Runner:\n    def go(self, n):\n        build(self.args, n)\n"
        )
    };
    let r = static_report(&adds(1), &adds(2));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let nodes = value_nodes(&r, "m.predict", "after");
    assert!(
        nodes.iter().any(|n| n.0 == "RETURN" && n.1 == "m.local"),
        "{nodes:?}"
    );
    // A new container made in the argument (`send({"cmd": c, **extra})`):
    // only the callee holds it, whatever it writes into it.
    let fresh = |k: i32, arg: &str| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\ndef send(payload, n):\n    payload['v'] = predict(n)\n    return len(payload)\n\n\ndef run(n, extra):\n    return send({arg}, n)\n"
        )
    };
    for arg in [
        "{'cmd': 1, **extra}",
        "{\n        'cmd': 1,\n    }",
        "dict(extra)",
        "[x for x in extra]",
    ] {
        let r = static_report(&fresh(1, arg), &fresh(2, arg));
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "complete", "{arg}: {c}");
    }
    // An object in one the caller got from elsewhere: a note says that code
    // outside the analyzed code may read it.
    let r = static_report(&fresh(1, "extra['p']"), &fresh(2, "extra['p']"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        c["notes"]
            .to_string()
            .contains("where other code may hold the same object"),
        "{c}"
    );
}

/// Writes into an object in an attribute's or a name's object
/// (`self.rows[k][j] = v`, `state = self.states[m]; state[k] = v`,
/// `CACHE[a][b] = v`, `out.setdefault(k, {})[j] = v`) are followed to the
/// reads of the outer object when every object on the way was made there;
/// one that came from elsewhere, or a reference kept to an item of a
/// function's own container, keeps the write an escape.
#[test]
fn writes_into_items_of_items_are_followed() {
    let src = |k: i32, extra: &str| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\nclass Table:\n    def __init__(self):\n        self.rows = {{}}\n        self.states = {{}}\n\n    def put(self, k, j, n):\n        self.rows.setdefault(k, {{}})[j] = predict(n)\n\n    def mark(self, m, n):\n        if m not in self.states:\n            self.states[m] = {{}}\n        state = self.states[m]\n        state['last'] = predict(n)\n\n    def get(self, k, j):\n        return self.rows[k][j]\n\n    def last(self, m):\n        return self.states[m]['last']\n\n\nCACHE = {{}}\n\n\ndef remember(a, b, n):\n    CACHE.setdefault(a, {{}})[b] = predict(n)\n\n\ndef recall(a, b):\n    return CACHE[a][b]\n\n\ndef group(rows):\n    out = {{}}\n    for r in rows:\n        out.setdefault(r, {{}})[r] = predict(r)\n    return out\n{extra}"
        )
    };
    let r = static_report(&src(1, ""), &src(2, ""));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    for f in ["m.Table.get", "m.Table.last", "m.recall"] {
        assert!(reached.iter().any(|r| r == f), "{f}: {reached:?}");
    }
    let nodes = value_nodes(&r, "m.predict", "after");
    assert!(
        nodes.iter().any(|n| n.0 == "RETURN" && n.1 == "m.group"),
        "{nodes:?}"
    );
    for (extra, reader) in [
        // An object from elsewhere stored as an item: read where it came
        // from too.
        (
            "\n\ndef adopt(t: Table, k):\n    d = {}\n    t.rows[k] = d\n    return d\n",
            "m.adopt",
        ),
        (
            "\n\ndef share(x):\n    CACHE[1] = x\n\n\ndef hand():\n    d = {}\n    share(d)\n    return d[1]\n",
            "m.hand",
        ),
        // A reference to an item of a function's own dict.
        (
            "\n\ndef regroup(rows):\n    out = {}\n    for r in rows:\n        out[r] = {}\n        x = out[r]\n        out[r][r] = predict(r)\n        print(x[r])\n    return 0\n",
            "m.regroup",
        ),
    ] {
        let r = static_report(&src(1, extra), &src(2, extra));
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "complete", "{extra}: {c}");
        let reached = reached_functions(&r, "m.predict");
        assert!(reached.iter().any(|r| r == reader), "{extra}: {reached:?}");
    }
}

/// Reads of a module-level name through its module (`m.CACHE`), through
/// another name bound to its object (`ALIAS = CACHE`, a class attribute
/// `table = CACHE`) and writes a nested function makes into a name it
/// declares `nonlocal` are followed when every read is known.
#[test]
fn writes_into_names_read_through_modules_aliases_and_closures_are_followed() {
    let m = |k: i32, extra: &str| {
        format!(
            "CACHE = {{}}\nALIAS = CACHE\n\n\ndef predict(n):\n    return n + {k}\n\n\ndef put(n):\n    CACHE[n] = predict(n)\n\n\ndef peek(n):\n    return ALIAS[n]\n\n\nclass Store:\n    table = CACHE\n\n    def look(self, n):\n        return self.table[n]\n\n\ndef count(xs):\n    total = 0\n\n    def add(v):\n        nonlocal total\n        total += predict(v)\n\n    for x in xs:\n        add(x)\n    return total\n{extra}"
        )
    };
    let run = |extra: &str, views: &str| {
        let repo = Repo::new();
        repo.write("m.py", &m(1, extra));
        repo.write("views.py", views);
        repo.commit("before");
        repo.write("m.py", &m(2, extra));
        repo.commit("after");
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(out.path())
    };
    let views = "import m\n\n\ndef show(n):\n    return m.CACHE.get(n, 0) + 1\n";
    let r = run("", views);
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    for f in ["views.show", "m.peek", "m.Store.look"] {
        assert!(reached.iter().any(|r| r == f), "{f}: {reached:?}");
    }
    let nodes = value_nodes(&r, "m.predict", "after");
    assert!(
        nodes.iter().any(|n| n.0 == "RETURN" && n.1 == "m.count"),
        "{nodes:?}"
    );
    for (extra, views, reader) in [
        // The module's name rebound from elsewhere.
        (
            "",
            "import m\n\n\ndef reset():\n    m.CACHE = {}\n",
            "m.peek",
        ),
        // The alias rebound by a function.
        (
            "\n\ndef swap():\n    global ALIAS\n    ALIAS = {}\n    return ALIAS\n",
            views,
            "m.swap",
        ),
        // The enclosing function reads its names by computed name.
        (
            "\n\ndef count2(xs):\n    total = 0\n\n    def add(v):\n        nonlocal total\n        total = predict(v)\n\n    add(xs)\n    return locals()\n",
            views,
            "m.count2",
        ),
        // The module found by a computed name.
        (
            "",
            "import importlib\n\n\ndef load(name):\n    mod = importlib.import_module(name)\n    return mod.CACHE\n",
            "views.load",
        ),
    ] {
        let r = run(extra, views);
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "complete", "{extra} {views}: {c}");
        let reached = reached_functions(&r, "m.predict");
        assert!(
            reached.iter().any(|r| r == reader),
            "{extra} {views}: {reached:?}"
        );
    }
}

/// An assignment to a property runs its setter: the value is followed into
/// it. A write through `self` followed by the attribute's name leaves out
/// the reads through `self` in classes unrelated to the written object's,
/// so many such reads elsewhere do not stop it.
#[test]
fn writes_into_properties_and_attributes_many_classes_read_are_followed() {
    let src = |k: i32, extra: &str| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\nclass Temp:\n    def __init__(self):\n        self._c = 0\n\n    @property\n    def celsius(self):\n        return self._c\n\n    @celsius.setter\n    def celsius(self, v):\n        self._c = v\n\n    def set(self, n):\n        self.celsius = predict(n)\n\n    def show(self):\n        return self._c + 1\n\n\nclass Failure(Exception):\n    def __init__(self, n):\n        super().__init__()\n        self.message = predict(n)\n\n\ndef explain(e):\n    return e.message\n{extra}"
        )
    };
    let others: String = (0..25)
        .map(|i| format!("\n\nclass Other{i}:\n    def text(self):\n        return self.message\n"))
        .collect();
    let r = static_report(&src(1, &others), &src(2, &others));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    for f in ["m.Temp.show", "m.explain"] {
        assert!(reached.iter().any(|r| r == f), "{f}: {reached:?}");
    }
    assert!(!reached.iter().any(|r| r == "m.Other0.text"), "{reached:?}");
    // Reads through objects that cannot be the same one do not count.
    let readers: String = (0..25)
        .map(|i| format!("\n\ndef read{i}(x):\n    return x.message\n"))
        .chain(["\n\ndef fail(n):\n    return read7(Failure(n))\n".to_owned()])
        .collect();
    let r = static_report(&src(1, &readers), &src(2, &readers));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|r| r == "m.read7"), "{reached:?}");
    assert!(!reached.iter().any(|r| r == "m.read8"), "{reached:?}");
}

/// A write into the object a parameter gives, in a function no analyzed
/// code calls or names (a route, a hook): what it leaves there is given
/// back to its caller, as its result is, and Explore compares it.
#[test]
fn writes_into_parameters_of_uncalled_functions_are_outputs() {
    let src = |k: i32, extra: &str| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\ndef handle(payload: dict, n: int):\n    payload['v'] = predict(n)\n{extra}"
        )
    };
    let r = static_report(&src(1, ""), &src(2, ""));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    // Named by other code: it gets the objects the calls of the values it
    // is held in give it.
    let extra = "\n\nHANDLERS = [handle]\n\n\ndef run(p, n):\n    for h in HANDLERS:\n        h(p, n)\n    return p['v']\n\n\ndef other(p):\n    return p['v']\n";
    let r = static_report(&src(1, extra), &src(2, extra));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let reached = reached_functions(&r, "m.predict");
    assert!(reached.iter().any(|f| f == "m.run"), "{reached:?}");
    assert!(!reached.iter().any(|f| f == "m.other"), "{reached:?}");
    let out = explore_ok(&src(1, ""), &src(2, ""));
    let entry = explored(out.path(), "m.handle");
    let c = &entry["counts"];
    assert_eq!(c["unknown"], 0, "{entry}");
    assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
}

/// `issubclass` of a class from outside the analyzed code is a question,
/// and of an analyzed class with no bases from elsewhere it is known.
#[test]
fn issubclass_of_outside_values() {
    let before = "import requests\nfrom somewhere import Base\n\n\nclass Mine:\n    pass\n\n\ndef kind(url: str, n: int):\n    cls = requests.get(url).json()\n    if issubclass(cls, dict):\n        return n * 2\n    return n * 2 + 1\n\n\ndef mine(n: int):\n    if issubclass(Mine, Base):\n        return n * 2\n    return n * 2 + 1\n";
    let after = before.replace("n * 2", "n * 3");
    let out = explore_ok(before, &after);
    for name in ["m.kind", "m.mine"] {
        let entry = explored(out.path(), name);
        let c = &entry["counts"];
        assert_eq!(c["unknown"], 0, "{entry}");
        assert!(c["output_changed"].as_u64().unwrap() > 0, "{entry}");
    }
}

/// Item stores into what a call returned are followed when every function
/// the call may call returns a new dict, list or set (through such calls in
/// turn); one that may return an object other code holds (a cache entry)
/// or that is decorated (a cache) keeps the write an escape.
#[test]
fn writes_into_new_containers_returned_by_calls_are_followed() {
    let src = |k: i32, extra: &str| {
        format!(
            "def predict(n):\n    return n + {k}\n\n\ndef make_row(n):\n    row = {{'n': n}}\n    if n < 0:\n        return None\n    return row\n\n\ndef relay(n):\n    return make_row(n)\n\n\nasync def fetch(n):\n    return [n]\n\n\ndef build(n):\n    data = relay(n)\n    data['score'] = predict(n)\n    data['seen'] = data['n'] > 0\n    return data\n\n\nasync def gather(n):\n    items = await fetch(n)\n    items[0] = predict(n)\n    return items\n{extra}"
        )
    };
    let r = static_report(&src(1, ""), &src(2, ""));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let nodes = value_nodes(&r, "m.predict", "after");
    for f in ["m.build", "m.gather"] {
        assert!(
            nodes.iter().any(|n| n.0 == "RETURN" && n.1 == f),
            "{f}: {nodes:?}"
        );
    }
    // A cache entry, a cached result, a container kept before the write:
    // followed to the other reads of the same object.
    let extra = "\n\nCACHE = {'a': {}}\n\n\ndef entry(key):\n    return CACHE[key]\n\n\ndef touch(key, n):\n    e = entry(key)\n    e['score'] = predict(n)\n    return e\n\n\nimport functools\n\n\n@functools.lru_cache\ndef conf():\n    return {}\n\n\ndef tune(n):\n    c = conf()\n    c['score'] = predict(n)\n\n\ndef tuned():\n    return conf()['score']\n\n\ndef keep(n, out):\n    d = make_row(n)\n    out.append(d)\n    d['score'] = predict(n)\n\n\ndef kept(n):\n    out = []\n    keep(n, out)\n    return out[0]\n\n\ndef other(n):\n    row = make_row(n)\n    return row['score']\n";
    let r = static_report(&src(1, extra), &src(2, extra));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let nodes = value_nodes(&r, "m.predict", "after");
    for f in ["m.touch", "m.tuned", "m.kept", "m.build"] {
        assert!(
            nodes.iter().any(|n| n.0 == "RETURN" && n.1 == f),
            "{f}: {nodes:?}"
        );
    }
    // Another call of the function makes another object.
    assert!(!nodes.iter().any(|n| n.1 == "m.other"), "{nodes:?}");
}

/// Reads of attributes by computed name are readers of every attribute
/// written: many of them do not stop writes from being followed, nor do
/// reads of attributes of modules and classes, `getattr` with a literal
/// name, or code that runs only as a script.
#[test]
fn attribute_writes_are_followed_past_many_dynamic_reads() {
    let mut dynamic = String::new();
    for i in 0..14 {
        dynamic.push_str(&format!(
            "\n\ndef dyn{i}(obj, name):\n    return getattr(obj, name)\n"
        ));
    }
    let src = |k: i32| {
        format!(
            "import os\n\n\ndef predict(n):\n    return n + {k}\n\n\nclass Meter:\n    def __init__(self):\n        self.level = 0\n\n    def set(self, n):\n        self.level = predict(n)\n\n    def show(self):\n        return getattr(self, 'level', None)\n\n\nclass Base:\n    level = 3\n\n\nclass Child(Base):\n    def read(self):\n        return Base.level + len(os.sep)\n{dynamic}\n\nif __name__ == '__main__':\n    print(Meter().level)\n"
        )
    };
    let r = static_report(&src(1), &src(2));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let nodes = value_nodes(&r, "m.predict", "after");
    for f in ["m.Meter.show", "m.dyn0", "m.dyn13"] {
        assert!(nodes.iter().any(|n| n.1 == f), "{f}: {nodes:?}");
    }
}

/// Code that reads every field of an object (`asdict(row)`) is a reader of
/// each attribute written, also when there are many such places, and only of
/// objects of its class.
#[test]
fn attribute_writes_are_followed_past_many_reads_of_whole_objects() {
    let mut dumps = String::new();
    for i in 0..14 {
        dumps.push_str(&format!(
            "\n\ndef dump{i}(row: Row):\n    return asdict(row)\n"
        ));
    }
    let src = |k: i32| {
        format!(
            "from dataclasses import asdict, dataclass\n\n\ndef predict(n):\n    return n + {k}\n\n\n@dataclass\nclass Row:\n    score: int = 0\n    title: str = ''\n\n    def rate(self, n):\n        self.score = predict(n)\n\n    def name(self, text):\n        self.title = text\n\n\n@dataclass\nclass Other:\n    size: int = 0\n\n\ndef other(o: Other):\n    return asdict(o)\n{dumps}"
        )
    };
    let r = static_report(&src(1), &src(2));
    let nodes = value_nodes(&r, "m.predict", "after");
    for f in ["m.dump0", "m.dump13"] {
        assert!(nodes.iter().any(|n| n.1 == f), "{f}: {nodes:?}");
    }
    assert!(!nodes.iter().any(|n| n.1 == "m.other"), "{nodes:?}");
}

/// Errors of `analysis.json` against the schema.
fn schema_errors(report: &Value) -> Vec<String> {
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("docs/schema/analysis.schema.json")).unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).expect("valid schema");
    validator
        .iter_errors(report)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect()
}

/// A patch applied to the base commit gives the analysis of the commit it
/// makes: the same changes, callers and value flow. A patch that does not
/// apply is an input error.
#[test]
fn a_patch_is_analyzed_like_the_commit_it_makes() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let diff = repo.git(&["diff", "HEAD~1", "HEAD"]) + "\n";
    let mail = repo.git(&["format-patch", "-1", "--stdout", "HEAD"]) + "\n";
    let commit = out.path().join("commit");
    let result = analyze(
        &repo,
        &commit,
        &["--base", "HEAD~1", "--comparison", "direct", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let expected = report(&commit);
    for (name, text) in [("diff", &diff), ("mail", &mail)] {
        let file = out.path().join(format!("{name}.patch"));
        std::fs::write(&file, text).unwrap();
        let dir = out.path().join(name);
        let result = analyze(
            &repo,
            &dir,
            &[
                "--base",
                "HEAD~1",
                "--patch",
                file.to_str().unwrap(),
                "--no-html",
            ],
        );
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let r = report(&dir);
        assert!(schema_errors(&r).is_empty(), "{:#?}", schema_errors(&r));
        for key in [
            "changed_symbols",
            "impacts",
            "value_impacts",
            "call_changes",
            "change_sets",
        ] {
            assert_eq!(r[key], expected[key], "{name}: {key}");
        }
        assert_eq!(
            r["completeness"]["static_status"],
            expected["completeness"]["static_status"]
        );
        let c = &r["comparison"];
        assert_eq!(c["patch"], file.to_str().unwrap());
        assert_eq!(c["base_sha"], expected["comparison"]["base_sha"]);
        let head = c["head_sha"].as_str().unwrap();
        assert!(
            head.len() == 40 && head != expected["comparison"]["head_sha"],
            "{head}"
        );
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        assert!(summary.contains("(patch `"), "{summary}");
    }
    // The base commit has moved on: the hunk's context is not there.
    let file = out.path().join("diff.patch");
    let result = analyze(
        &repo,
        &out.path().join("late"),
        &["--base", "HEAD", "--patch", file.to_str().unwrap()],
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("does not apply"));
    let result = analyze(
        &repo,
        &out.path().join("both"),
        &[
            "--base",
            "HEAD~1",
            "--head",
            "HEAD",
            "--patch",
            file.to_str().unwrap(),
        ],
    );
    assert_eq!(result.status.code(), Some(2));
}

/// Secrets on added lines of any file and configuration changes in YAML
/// are reported, redacted, also with a patch.
#[test]
fn secrets_and_configuration_changes_are_reported() {
    let deploy = |replicas: u32, memory: &str| {
        format!(
            "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: api\nspec:\n  replicas: {replicas}\n  template:\n    spec:\n      containers:\n        - name: app\n          resources:\n            limits:\n              memory: {memory}\n"
        )
    };
    // Made up, and built here so that the source holds no key.
    let token = format!("gh{}_{}", "p", "Q7wE9rT1yU3i".repeat(3));
    let repo = Repo::new();
    repo.write("m.py", "def f(x):\n    return x + 1\n");
    repo.write("deploy/api.yaml", &deploy(3, "512Mi"));
    repo.commit("before");
    repo.write(
        "m.py",
        &format!("TOKEN = \"{token}\"\n\n\ndef f(x):\n    return x + 2\n"),
    );
    repo.write("deploy/api.yaml", &deploy(1, "1Gi"));
    std::fs::write(repo.path().join("logo.png"), [0u8, 1, 2, 3]).unwrap();
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let check = |dir: &Path| {
        let r = report(dir);
        assert!(schema_errors(&r).is_empty(), "{:#?}", schema_errors(&r));
        let secrets = r["secrets"].as_array().unwrap();
        assert_eq!(secrets.len(), 1, "{secrets:?}");
        assert_eq!(secrets[0]["path"], "m.py");
        assert_eq!(secrets[0]["line"], 1);
        assert_eq!(secrets[0]["kind"], "github-token");
        let changes: Vec<(String, String, String)> = r["config_changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["key"].as_str().unwrap().to_owned(),
                    c["category"].as_str().unwrap().to_owned(),
                    c["change"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            changes,
            [
                (
                    "spec.replicas".into(),
                    "replicas".into(),
                    "decreased".into()
                ),
                (
                    "spec.template.spec.containers[app].resources.limits.memory".into(),
                    "resources".into(),
                    "increased".into()
                ),
            ]
        );
        assert!(r["diagnostics"].to_string().contains("RD601"));
        for f in ["analysis.json", "summary.md", "verify-prompt.md"] {
            let text = std::fs::read_to_string(dir.join(f)).unwrap();
            assert!(!text.contains(&token), "{f} holds the secret");
        }
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        assert!(
            summary.contains("#### Configuration changes")
                && summary.contains("Possible secrets added (1)"),
            "{summary}"
        );
    };
    let dir = out.path().join("commit");
    let result = analyze(&repo, &dir, &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!String::from_utf8_lossy(&result.stdout).contains(&token));
    check(&dir);
    let file = out.path().join("change.patch");
    std::fs::write(
        &file,
        repo.git(&["diff", "--binary", "HEAD~1", "HEAD"]) + "\n",
    )
    .unwrap();
    let dir = out.path().join("patch");
    let result = analyze(
        &repo,
        &dir,
        &[
            "--base",
            "HEAD~1",
            "--patch",
            file.to_str().unwrap(),
            "--no-html",
        ],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    check(&dir);
}

/// Explore on several threads and a call graph read from the cache give
/// the same report as one thread and a fresh call graph.
#[test]
fn threads_and_the_call_graph_cache_do_not_change_the_report() {
    let repo = checkout_repo();
    let out = tempfile::tempdir().unwrap();
    let cache = out.path().join("cache");
    let compare = |versions: [&str; 2], name: &str, extra: &[&str]| -> Vec<u8> {
        let dir = out.path().join(name);
        let mut flags = vec![
            "--base",
            versions[0],
            "--head",
            versions[1],
            "--comparison",
            "direct",
            "--explore",
            "--no-html",
        ];
        flags.extend_from_slice(extra);
        let result = analyze(&repo, &dir, &flags);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        std::fs::read(dir.join("analysis.json")).unwrap()
    };
    let run = |name: &str, extra: &[&str]| compare(["HEAD~1", "HEAD"], name, extra);
    let one = run("one", &["--explore-threads", "1"]);
    assert_eq!(run("four", &["--explore-threads", "4"]), one);
    let cache_flag = [
        "--explore-threads",
        "1",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];
    assert_eq!(run("cold", &cache_flag), one);
    let entries = std::fs::read_dir(&cache).unwrap().count();
    assert_eq!(entries, 2, "one call graph per commit");
    // Each entry is gzipped JSON.
    for e in std::fs::read_dir(&cache).unwrap() {
        let path = e.unwrap().path();
        assert!(path.to_string_lossy().ends_with(".json.gz"), "{path:?}");
        assert_eq!(std::fs::read(&path).unwrap()[..2], [0x1f, 0x8b], "{path:?}");
    }
    assert_eq!(run("warm", &cache_flag), one);
    // The head of one run is the base of the next one.
    let back = ["HEAD", "HEAD~1"];
    let fresh = compare(back, "back", &["--explore-threads", "1"]);
    assert!(compare(back, "warm-back", &cache_flag) == fresh);
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 2);
}

/// What Explore may do in all is a number of steps, not a time: functions
/// that use it up leave the same ones out with any number of threads.
#[test]
fn a_used_up_budget_leaves_the_same_functions_out() {
    // A debug build is too slow for the steps of two seconds.
    if cfg!(debug_assertions) {
        return;
    }
    let module = |start: u32| -> String {
        (0..12)
            .map(|i| {
                format!(
                    "def f{i}(n: int, m: int):\n    total = {start}\n    for i in range(1500):\n        total = total + i * n % 7 - m\n    return total\n\n\n"
                )
            })
            .collect()
    };
    let repo = scenario_repo(&module(0), &module(1));
    let out = tempfile::tempdir().unwrap();
    let run = |threads: &str| -> Value {
        let dir = out.path().join(threads);
        let flags = [
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--explore-seconds",
            "2",
            "--explore-threads",
            threads,
            "--no-html",
        ];
        let result = analyze(&repo, &dir, &flags);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        report(&dir)["explorations"].clone()
    };
    let one = run("1");
    assert_eq!(run("4"), one);
    let all = one.as_array().unwrap();
    let left_out = "the run's exploration step budget was exhausted";
    let skipped = all.iter().filter(|e| e["skipped"] == left_out).count();
    assert!((1..12).contains(&skipped), "{skipped} of {}", all.len());
    for e in all.iter().filter(|e| e["skipped"].is_null()) {
        let cases = e["cases"].as_array().unwrap();
        assert!(
            cases.iter().any(|c| c["output_changed"] == true),
            "{}",
            e["entry"]
        );
        assert!(
            e["notes"].to_string().contains("this function's share"),
            "{}",
            e["notes"]
        );
    }
}

const DICT_AS_OBJECT: &str = r#"def measure(style):
    return style["font_size"] * 2


def split(text, style):
    if style.get("white_space") == "pre":
        return text
    return measure(style)


def scale(style):
    return style["font_size"] * 2
"#;

#[test]
fn a_dict_made_up_for_an_object_input_is_no_finding() {
    // After the change `measure` also reads `style.font_config`: the code
    // expects an object with items and attributes, so the dict Explore
    // makes from the keys read gives a made-up `AttributeError`.
    let after = DICT_AS_OBJECT
        .replace(
            "def measure(style):\n    return style[\"font_size\"] * 2",
            "def measure(style):\n    return style.font_config.size * style[\"font_size\"]",
        )
        .replace(
            "def scale(style):\n    return style[\"font_size\"] * 2",
            "def scale(style):\n    return style[\"font_size\"] * 3",
        );
    assert!(after.contains("font_config") && after.contains("* 3"));
    let repo = scenario_repo(DICT_AS_OBJECT, &after);
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let entry = |name: &str| {
        data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["entry"] == name)
            .unwrap_or_else(|| panic!("{name} is explored"))
            .clone()
    };
    // `measure` reads `style.font_config` itself: Explore gives an object.
    let measure = entry("m.measure");
    assert_eq!(measure["counts"]["error_changed"], 0, "{measure}");
    // `split` reads only keys: a dict, which `measure` then reads as an
    // object in the new version.
    let split = entry("m.split");
    assert_eq!(split["counts"]["error_changed"], 0, "{split}");
    assert_eq!(split["counts"]["output_changed"], 0, "{split}");
    // Such cases say nothing about a caller: left out next to settled ones.
    assert!(
        split["notes"]
            .to_string()
            .contains("case(s) left out: they only show that the code does not take a value"),
        "{split}"
    );
    assert!(split["counts"]["same"].as_u64().unwrap() > 0, "{split}");
    // A dict read only as a dict still shows the change.
    let scale = entry("m.scale");
    assert!(
        scale["counts"]["output_changed"].as_u64().unwrap() > 0,
        "{scale}"
    );
}

/// Both versions failing on a generated value of the wrong kind, each in
/// its own way, is no changed error: neither takes such a value.
#[test]
fn both_versions_rejecting_a_generated_value_is_no_finding() {
    let repo = scenario_repo(
        "def size(n: int):\n    return n[0]\n",
        "def size(n: int):\n    return n.items()\n",
    );
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let data = report(out.path());
    let e = &data["explorations"][0];
    assert_eq!(e["entry"], "m.size", "{e}");
    assert_eq!(e["counts"]["error_changed"], 0, "{e}");
    assert!(e["counts"]["unknown"].as_u64().unwrap() > 0, "{e}");
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["unknown_reason"]
                .as_str()
                .is_some_and(|r| r.contains("both versions fail on a generated value"))),
        "{e}"
    );
}

/// The function Explore calls, behind a decorator from outside the
/// analyzed code that the run cannot apply (`@cli.command()` of a click
/// group), runs as written in both versions, and the run says so.
#[test]
fn an_entry_behind_an_outside_decorator_runs_as_written() {
    let before = "import click\n\n\n@click.group()\ndef cli():\n    pass\n\n\n@cli.command()\n@click.pass_context\ndef report(ctx, n: int):\n    return n * 2\n";
    let after = before.replace("n * 2", "n * 3");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.report");
    assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e:#}");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let spec = serde_json::json!({
        "scenario_version": "0.1",
        "id": "report",
        "entry": "m.report",
        "inputs": {"ctx": null, "n": 2},
    });
    let file = write_scenario(out.path(), "report.json", &spec);
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[file]);
    let side = &r["scenario_runs"][0]["after"];
    assert_eq!(side["result"]["repr"], "6", "{side}");
    assert!(
        side["diagnostics"].as_array().unwrap().iter().any(|d| d
            .as_str()
            .unwrap()
            .contains("m.report ran as written, without what the decorator adds around it")),
        "{side}"
    );
}

/// `@asyncio.coroutine` makes a coroutine function of a generator function:
/// `yield from` is its `await`, so `async def` is no change
/// (prometheus-async).
#[test]
fn a_coroutine_written_as_a_generator_is_one() {
    let server = "import asyncio\n\n\nclass Server:\n    def __init__(self, port):\n        self.port = port\n\n\n";
    let before = format!(
        "{server}@asyncio.coroutine\ndef start(loop, port=0):\n    yield from loop.create_server(port)\n    return Server(port)\n"
    );
    let after = format!(
        "{server}async def start(loop, port=0):\n    await loop.create_server(port)\n    return Server(port)\n"
    );
    let data = explore_files(&[("m.py", &before, &after)]);
    let e = exploration(&data, "m.start");
    assert_eq!(e["counts"]["output_changed"], 0, "{e:#}");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    assert!(e["counts"]["same"].as_u64().unwrap() > 0, "{e:#}");
}

/// A run stopped by SIGTERM (`timeout`, a cancelled CI job) removes the
/// copies of the commits it made in the temporary directory and exits with
/// code 130.
#[cfg(unix)]
#[test]
fn an_interrupted_run_removes_its_temporary_directories() {
    let repo = Repo::new();
    // Enough modules that the run is still going when it is stopped.
    let module = |i: usize, k: usize| {
        format!(
            "from pkg.m{j} import f{j}\n\n\ndef f{i}(x):\n    return f{j}(x) + {k}\n",
            j = (i + 1) % 1500
        )
    };
    for i in 0..1500 {
        repo.write(&format!("pkg/m{i}.py"), &module(i, 1));
    }
    repo.write("pkg/__init__.py", "");
    repo.commit("before");
    repo.write("pkg/m0.py", &module(0, 2));
    repo.commit("after");
    let tmp = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut child = Command::new(BIN)
        .args([
            "analyze",
            "--explore",
            "--base",
            "HEAD~1",
            "--head",
            "HEAD",
            "--repo",
        ])
        .arg(repo.path())
        .arg("--out")
        .arg(out.path().join("report"))
        .env("TMPDIR", tmp.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("run ripplediff");
    let start = std::time::Instant::now();
    while std::fs::read_dir(tmp.path()).unwrap().next().is_none() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the run ended before it made a snapshot"
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(120));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let sent = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("kill");
    assert!(sent.success());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130), "{status:?}");
    let left: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A run killed outright (`SIGKILL`, out of memory) leaves its temporary
/// directories; the next run removes them, as their lock is free, and
/// keeps those of a run still going, whose lock is held.
#[test]
fn the_next_run_removes_directories_a_killed_run_left() {
    let repo = Repo::new();
    let module = |i: usize, k: usize| {
        format!(
            "from pkg.m{j} import f{j}\n\n\ndef f{i}(x):\n    return f{j}(x) + {k}\n",
            j = (i + 1) % 1500
        )
    };
    for i in 0..1500 {
        repo.write(&format!("pkg/m{i}.py"), &module(i, 1));
    }
    repo.write("pkg/__init__.py", "");
    repo.commit("before");
    repo.write("pkg/m0.py", &module(0, 2));
    repo.commit("after");
    let tmp = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let start = |report: &str| {
        Command::new(BIN)
            .args(["analyze", "--base", "HEAD~1", "--head", "HEAD", "--repo"])
            .arg(repo.path())
            .arg("--out")
            .arg(out.path().join(report))
            .env("TMPDIR", tmp.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("run ripplediff")
    };
    let dirs = || -> Vec<std::path::PathBuf> {
        std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect()
    };
    let wait_for_dir = |child: &mut std::process::Child, known: &[std::path::PathBuf]| {
        let t = std::time::Instant::now();
        loop {
            let new: Vec<_> = dirs().into_iter().filter(|d| !known.contains(d)).collect();
            if !new.is_empty() {
                return new;
            }
            assert!(child.try_wait().unwrap().is_none(), "the run ended first");
            assert!(t.elapsed() < std::time::Duration::from_secs(120));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    let mut killed = start("killed");
    let left = wait_for_dir(&mut killed, &[]);
    // Killed once it holds the lock of its directory.
    let t = std::time::Instant::now();
    while !left.iter().all(|d| d.join(".ripplediff-lock").exists()) {
        assert!(t.elapsed() < std::time::Duration::from_secs(60));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    killed.kill().unwrap();
    killed.wait().unwrap();
    assert!(left.iter().all(|d| d.exists()), "{left:?}");
    // A run still going: its lock is held (here by the test).
    let live = tmp.path().join("ripplediff-live");
    std::fs::create_dir(&live).unwrap();
    let lock = std::fs::File::create(live.join(".ripplediff-lock")).unwrap();
    lock.lock().unwrap();
    let next = analyze_in(&repo, &out.path().join("next"), tmp.path());
    assert!(
        next.status.success(),
        "{}",
        String::from_utf8_lossy(&next.stderr)
    );
    assert!(left.iter().all(|d| !d.exists()), "{left:?}");
    assert!(live.exists());
    drop(lock);
}

fn analyze_in(repo: &Repo, out: &std::path::Path, tmp: &std::path::Path) -> std::process::Output {
    Command::new(BIN)
        .args([
            "analyze",
            "--base",
            "HEAD~1",
            "--head",
            "HEAD",
            "--no-html",
            "--repo",
        ])
        .arg(repo.path())
        .arg("--out")
        .arg(out)
        .env("TMPDIR", tmp)
        .output()
        .expect("run ripplediff")
}

/// `except X, e:` binds the exception in Python 2 only (Python 3 rejects
/// it): the run stays unknown when the handler is checked, rather than
/// failing on an unbound `e` (genpac).
#[test]
fn a_python2_except_clause_stays_unknown() {
    let before = "def load(n):\n    try:\n        return int(n) + 1\n    except ValueError, e:\n        return str(e)\n";
    let after = before.replace("+ 1", "+ 2");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let spec = serde_json::json!({
        "scenario_version": "0.1",
        "id": "load",
        "entry": "m.load",
        "inputs": {"n": "abc"},
    });
    let file = write_scenario(out.path(), "load.json", &spec);
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[file]);
    let side = &r["scenario_runs"][0]["after"];
    assert_eq!(side["status"], "UNKNOWN", "{side}");
    assert!(
        side["reason"]
            .as_str()
            .unwrap()
            .contains("binds the exception as Python 2 code does"),
        "{side}"
    );
}

/// `**kwargs` and `*args` are made afresh by each call: what the function
/// leaves in them is not compared as an argument the caller sees (JobSpy,
/// where the two versions were given `proxy` and `proxies`).
#[test]
fn packed_arguments_are_not_compared_as_arguments_left_changed() {
    let before = "def run(n, **kwargs):\n    return n\n";
    let after = "def run(n, **kwargs):\n    return n * 1\n";
    let repo = scenario_repo(before, after);
    let out = tempfile::tempdir().unwrap();
    let spec = serde_json::json!({
        "scenario_version": "0.1",
        "id": "run",
        "entry": "m.run",
        "inputs": {"n": 1},
        "inputs_before": {"proxy": null},
        "inputs_after": {"proxies": null},
    });
    let file = write_scenario(out.path(), "run.json", &spec);
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[file]);
    let run = &r["scenario_runs"][0];
    assert_eq!(run["result"]["comparison"], "SAME", "{run}");
    assert_eq!(run["assumptions"], serde_json::json!([]), "{run}");
}

/// A class pattern on a value from outside the analyzed code asks whether
/// the value is an instance of the class (mopidy): a stub answers it, and
/// without one the run stays unknown rather than taking the pattern as not
/// matching.
#[test]
fn a_class_pattern_on_an_outside_value_asks_isinstance() {
    let before = "import lib\n\n\nclass Point:\n    pass\n\n\nclass Line:\n    pass\n\n\ndef pick(x):\n    v = lib.get(x)\n    match v:\n        case Point():\n            return 1\n        case Line():\n            return 2\n    return 0\n";
    let after = before.replace("return 1", "return 10");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let answered = serde_json::json!({
        "scenario_version": "0.1",
        "id": "answered",
        "entry": "m.pick",
        "inputs": {"x": 1},
        "stubs": {"?isinstance(lib.get()#1, m.Point)": true},
    });
    let open = serde_json::json!({
        "scenario_version": "0.1",
        "id": "open",
        "entry": "m.pick",
        "inputs": {"x": 1},
    });
    let files = [
        write_scenario(out.path(), "answered.json", &answered),
        write_scenario(out.path(), "open.json", &open),
    ];
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &files);
    let runs = r["scenario_runs"].as_array().unwrap();
    assert_eq!(runs[0]["before"]["result"]["repr"], "1", "{}", runs[0]);
    assert_eq!(runs[0]["after"]["result"]["repr"], "10", "{}", runs[0]);
    assert_eq!(runs[1]["after"]["status"], "UNKNOWN", "{}", runs[1]);
    assert!(
        runs[1]["after"]["reason"]
            .as_str()
            .unwrap()
            .contains("class pattern m.Point() on a value whose class is not known"),
        "{}",
        runs[1]
    );
}

/// A version that asks outside code once more (`print(find())` before
/// `return find()`) gives another result only where the case answers the two
/// calls differently: that is made up, so the finding has low confidence. A
/// loop that asks until the answer changes needs such answers, and its
/// findings keep theirs.
#[test]
fn a_repeated_outside_call_makes_no_certain_finding() {
    let before = "from shop import client\n\n\ndef board():\n    rows = list(client.find({}))[:10]\n    return rows\n\n\ndef polled():\n    while not client.status():\n        pass\n    return 1\n";
    let after = before
        .replace(
            "    rows = list(client.find({}))[:10]\n    return rows\n",
            "    print(list(client.find({}))[:10])\n    return list(client.find({}))[:10]\n",
        )
        .replace("return 1", "return 2");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let args = ["--base", "HEAD~1", "--explore", "--no-html"];
    let o = analyze(&repo, out.path(), &args);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let data = report(out.path());
    let of = |name: &str| -> Vec<(String, String)> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        exploration(&data, name)["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["output_changed"] == true)
            .map(|c| (text(&c["confidence"]), text(&c["confidence_reason"])))
            .collect()
    };
    let board = of("m.board");
    assert!(!board.is_empty(), "{data:#}");
    for (level, why) in &board {
        assert_eq!(level, "low");
        assert!(why.contains("another number of times"), "{why}");
    }
    let polled = of("m.polled");
    assert!(!polled.is_empty(), "{data:#}");
    assert!(polled.iter().all(|(level, _)| level != "low"), "{polled:?}");
}

/// Code that splits URLs and compares the host (`urlsplit(u).hostname ==
/// "api.qa.example.ai"`) is explored with that host as a URL, and the split
/// is computed rather than made up (wandb). A changed result that no
/// made-up value decided has high confidence; the summary line counts the
/// changed cases by confidence.
#[test]
fn explore_splits_urls_and_rates_findings_by_confidence() {
    let before = "from urllib.parse import urlsplit\n\n\ndef app_url(api_url):\n    parsed = urlsplit(api_url)\n    if parsed.hostname == \"api.qa.example.ai\":\n        return \"https://qa.example.ai\"\n    return api_url\n";
    let after = before.replace("\"https://qa.example.ai\"", "\"https://qa2.example.ai\"");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let stdout = String::from_utf8_lossy(&o.stdout);
    let data = report(out.path());
    assert_eq!(data["schema_version"], "1.0");
    let e = exploration(&data, "m.app_url");
    let changed: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["output_changed"] == true)
        .collect();
    assert_eq!(changed.len(), 1, "{e:#}");
    let c = changed[0];
    assert_eq!(
        c["inputs"]["api_url"]["text"], "https://api.qa.example.ai/",
        "{c}"
    );
    assert_eq!(c["stubs"], serde_json::json!({}), "{c}");
    assert_eq!(c["confidence"], "high", "{c}");
    assert!(c["confidence_reason"].as_str().is_some(), "{c}");
    // A parameter given to `urlsplit` is a URL: only text, no numbers
    // (`urlsplit(0)` gives an empty bytes result, not a URL).
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["inputs"]["api_url"]["type"] == "str"),
        "{e:#}"
    );
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["output_changed"] != true)
            .all(|c| c.get("confidence").is_none()),
        "{e:#}"
    );
    assert!(
        stdout.contains("Explore: 1 function(s), ")
            && stdout.contains("changed output or error: 1 high, 0 medium, 0 low confidence")
            && stdout.contains("  m.app_url: 1 high"),
        "{stdout}"
    );
    let summary = std::fs::read_to_string(out.path().join("summary.md")).unwrap();
    assert!(
        summary.contains("changed output or error by confidence: 1 high"),
        "{summary}"
    );
}

/// An error that changes only past code outside the repository, whose
/// answers are made up, is still reported, with low confidence: both
/// versions raise, each its own exception.
#[test]
fn an_error_change_past_outside_code_has_low_confidence() {
    let before = "import lib\n\n\ndef check(x):\n    v = lib.fetch(x)\n    if v.ready:\n        raise ValueError(\"x\")\n    return 1\n";
    let after = before.replace("raise ValueError", "raise KeyError");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.check");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    let changed: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["error_changed"] == true && c["output_changed"] != true)
        .collect();
    assert!(!changed.is_empty(), "{e:#}");
    assert!(changed.iter().all(|c| c["confidence"] == "low"), "{e:#}");
}

/// Each str parameter is tried first with the literals it is compared
/// with, here or in a callee it is passed to: `strength` reaches the
/// `"paraphrase"` branch even when another parameter is compared with many
/// more literals first (watermarks-remover `rewrite`).
#[test]
fn explore_tries_the_literals_each_parameter_is_compared_with() {
    let providers = [
        "http", "https", "ollama", "openai", "azure", "local", "vllm", "groq", "mistral", "gemini",
        "claude", "bedrock",
    ];
    let mut before =
        String::from("def rewrite(text: str, provider: str, strength: str):\n    p = 0\n");
    for (i, name) in providers.iter().enumerate() {
        before.push_str(&format!(
            "    if provider == \"{name}\":\n        p = {}\n",
            i + 1
        ));
    }
    before.push_str("    return wrap_prompt(text, strength), p\n\n\ndef wrap_prompt(text: str, strength: str) -> str:\n    if strength == \"paraphrase\":\n        return \"P:\" + text\n    if strength == \"humanize\":\n        return \"H:\" + text\n    raise ValueError(\"unknown strength: \" + strength)\n");
    let after = before.replace("\"P:\"", "\"PARA:\"");
    let data = explore_files(&[("m.py", &before, &after)]);
    let e = exploration(&data, "m.rewrite");
    let changed: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["output_changed"] == true)
        .collect();
    assert!(!changed.is_empty(), "{e:#}");
    assert!(
        changed
            .iter()
            .all(|c| c["inputs"]["strength"]["text"] == "paraphrase"),
        "{e:#}"
    );
    // The literals of the other parameter are still tried for it.
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["inputs"]["strength"]["text"] == "http"),
        "{e:#}"
    );
}

/// `kind not in KINDS` with `KINDS` a module constant: the items of the
/// constant in either version are tried for `kind`, the one the change
/// adds among them (stocking-texture-tool's `export`).
#[test]
fn explore_tries_the_items_of_a_module_constant_a_parameter_is_looked_up_in() {
    let mut before = String::from(
        "KINDS = (\"png\", \"cutout\", \"guides\")\n\n\ndef export(path: str, kind: str, mode: str, lang: str):\n    if kind not in KINDS:\n        raise ValueError(\"unknown kind\")\n    n = 0\n",
    );
    for (i, name) in [
        "fast", "slow", "draft", "final", "print", "screen", "web", "mail", "zh", "en", "fr", "de",
    ]
    .iter()
    .enumerate()
    {
        before.push_str(&format!(
            "    if mode == \"{name}\" or lang == \"{name}\":\n        n = {}\n",
            i + 1
        ));
    }
    before.push_str("    return path + \".\" + kind, n\n");
    let after = before.replace(
        "\"cutout\", \"guides\")",
        "\"cutout\", \"texture\", \"guides\")",
    );
    let data = explore_files(&[("m.py", &before, &after)]);
    let e = exploration(&data, "m.export");
    let changed: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["error_changed"] == true)
        .collect();
    assert!(!changed.is_empty(), "{e:#}");
    assert!(
        changed
            .iter()
            .all(|c| c["inputs"]["kind"]["text"] == "texture"),
        "{e:#}"
    );
}

/// The versions take another branch at a condition the input alone
/// decides (`kind not in KINDS`), and past it call different functions
/// outside the analyzed code (a clock read before the condition, another
/// one only on the new branch): the paths differ whatever those calls
/// return, so the case is a branch change, not unknown.
#[test]
fn explore_counts_a_branch_the_input_decides_before_different_outside_calls() {
    let before = "import time\n\n\ndef export(kind: str):\n    t0 = time.perf_counter()\n    if kind not in (\"png\", \"guides\"):\n        raise ValueError(\"unknown kind\")\n    if kind == \"png\":\n        return \"png\", t0\n    return \"guides\", t0\n";
    let after = before
        .replace("(\"png\", \"guides\")", "(\"png\", \"guides\", \"texture\")")
        .replace(
            "    if kind == \"png\":",
            "    if kind == \"texture\":\n        return \"texture\", time.time() - t0\n    if kind == \"png\":",
        );
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.export");
    let texture: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["inputs"]["kind"]["text"] == "texture")
        .collect();
    assert!(!texture.is_empty(), "{e:#}");
    assert!(
        texture
            .iter()
            .all(|c| c["unknown"] == false && c["branch_changed"] == true),
        "{e:#}"
    );
    // The new version's outcome rests on made-up clock readings and the
    // old one's does not: the error change is reported too.
    assert!(texture.iter().all(|c| c["error_changed"] == true), "{e:#}");
}

/// The new version adds a branch before the `raise` the old one reaches
/// on the input alone (Qwen-MM-Plugins' `backend == "serply"`), and the
/// branch asks about what a call outside the analyzed code returned: the
/// old version decides no condition there, so the paths part whatever
/// that call returns, and the case is a branch and error change.
#[test]
fn explore_counts_a_branch_added_before_a_raise_the_input_decides() {
    let before = "import requests\n\n\ndef search(query: str, backend: str):\n    if backend == \"serper\":\n        return [query]\n    if backend == \"exa\":\n        return [query, query]\n    raise ValueError(\"unsupported backend \" + backend)\n";
    let after = before.replace(
        "    raise ValueError",
        "    if backend == \"serply\":\n        data = requests.get(\"https://api.serply.io\", params={\"q\": query}).json()\n        return [d for d in (data or {}).get(\"results\", [])]\n    raise ValueError",
    );
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.search");
    // Cases where the new version itself stops at a question no round
    // answered stay unknown.
    let serply: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["inputs"]["backend"]["text"] == "serply" && c["after"]["status"] != "UNKNOWN")
        .collect();
    assert!(!serply.is_empty(), "{e:#}");
    assert!(
        serply.iter().all(|c| c["unknown"] == false
            && c["branch_changed"] == true
            && c["error_changed"] == true),
        "{e:#}"
    );
    // The backends both versions know are the same.
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["inputs"]["backend"]["text"] == "exa")
            .all(|c| c["branch_changed"] == false && c["error_changed"] == false),
        "{e:#}"
    );
}

/// A loop that checks each key of a dict from outside the analyzed code
/// (`if key in data:` for every default) asks one question per key: one
/// answer for the whole family ("every key is there", "none is") settles
/// the run, where one question per round never reached the last key
/// (cfnb `load_config`).
#[test]
fn explore_answers_a_family_of_membership_questions_at_once() {
    let keys: Vec<String> = (1..=30).map(|i| format!("\"k{i:02}\": {i}")).collect();
    let before = format!(
        "import json\n\nDEFAULTS = {{{}}}\n\n\ndef load_config(path):\n    with open(path) as fh:\n        data = json.load(fh)\n    cfg = {{}}\n    for key, default in DEFAULTS.items():\n        if key in data:\n            cfg[key] = data[key]\n        else:\n            cfg[key] = default\n    return cfg\n",
        keys.join(", ")
    );
    let after = before.replace("\"k30\": 30", "\"k30\": 31");
    let data = explore_files(&[("m.py", &before, &after)]);
    let e = exploration(&data, "m.load_config");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    let cases = e["cases"].as_array().unwrap();
    let family = |c: &Value, answer: &str| c["stubs"]["?* in json.load()#1"]["repr"] == answer;
    // With no key in the file, the new default is returned.
    assert!(
        cases
            .iter()
            .any(|c| family(c, "False") && c["output_changed"] == true),
        "{e:#}"
    );
    // With every key in the file, the defaults are not read.
    assert!(
        cases
            .iter()
            .filter(|c| family(c, "True"))
            .all(|c| c["output_changed"] == false),
        "{e:#}"
    );
}

/// Annotations Explore reads as the types they stand for: `Annotated[T,
/// ...]` is `T`, the numeric ABCs of `numbers` are numbers, and an alias
/// bound only for type checkers (`if TYPE_CHECKING: Word = Annotated[str,
/// ...]`, a class at run time) is what it says (inflect's `num: Number |
/// Word` was an object of unknown class, and every case a question).
#[test]
fn explore_reads_annotated_numbers_and_type_checking_aliases() {
    let types = "from typing import TYPE_CHECKING, Annotated\n\nif TYPE_CHECKING:\n    Word = Annotated[str, \"at least one character\"]\nelse:\n    class Word:\n        pass\n";
    let before = "from numbers import Number\nfrom typing import Annotated\n\nfrom pkg.types import Word\n\n\ndef words(num: Number | Word, sep: Annotated[str, \"x\"] = \",\") -> str:\n    return str(num) + sep\n";
    let after = before.replace("str(num) + sep", "sep + str(num)");
    let data = explore_files(&[
        ("pkg/__init__.py", "", ""),
        ("pkg/types.py", types, types),
        ("pkg/m.py", before, &after),
    ]);
    let e = exploration(&data, "pkg.m.words");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    let kinds = |name: &str| -> Vec<String> {
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["inputs"][name]["type"].as_str().unwrap_or("").to_owned())
            .collect()
    };
    let num = kinds("num");
    assert!(
        num.iter().any(|k| k == "float") && num.iter().any(|k| k == "str"),
        "{e:#}"
    );
    assert!(kinds("sep").iter().all(|k| k == "str"), "{e:#}");
    assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e:#}");
}

/// A dispatch on a value from outside that a change extends (`section in
/// (..., "indexers")`) asks one question per value: the family of them is
/// also answered with each value only one version compares with, so the
/// new one is tried (sabnzbd `del_from_section`).
#[test]
fn explore_answers_an_equality_family_with_a_value_the_change_adds() {
    let before = "import configobj\n\n\ndef del_from_section() -> bool:\n    section = configobj.ConfigObj().get(\"section\", \"\")\n    if section in (\"sorters\", \"servers\", \"rss\", \"categories\"):\n        return True\n    return False\n";
    let after = before.replace("\"categories\")", "\"categories\", \"indexers\")");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.del_from_section");
    let cases = e["cases"].as_array().unwrap();
    let changed: Vec<&Value> = cases
        .iter()
        .filter(|c| c["output_changed"] == true)
        .collect();
    assert!(!changed.is_empty(), "{e:#}");
    assert!(
        changed
            .iter()
            .all(|c| c["before"]["result"]["repr"] == "False"
                && c["after"]["result"]["repr"] == "True"
                && c["stubs"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .any(|(k, v)| k.ends_with(" == *") && v["repr"] == "'indexers'")),
        "{e:#}"
    );
}

/// A constructor parameter typed `Callable[[str], None]` is a function from
/// outside the analyzed code, as the entry's own parameters are: the methods
/// of the class are explored instead of skipped (PasteMD `HotkeyDialog`).
#[test]
fn explore_builds_objects_whose_constructor_takes_a_callable() {
    let before = "from typing import Callable, Optional\n\n\nclass Dialog:\n    def __init__(self, hotkey: str, on_save: Callable[[str], None], on_close: Optional[Callable[[], None]] = None):\n        self.hotkey = hotkey\n        self.on_save = on_save\n        self.on_close = on_close\n\n    def label(self, n: int) -> str:\n        if n > 1:\n            return \"many\"\n        return \"one\"\n";
    let after = before.replace("\"many\"", "\"several\"");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.Dialog.label");
    assert!(e["skipped"].is_null(), "{e:#}");
    assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e:#}");
}

/// A parameter compared with many literals keeps the first few: the one
/// only the new version compares with comes first, so the branch the change
/// adds is run (Osintgram `estimate_command`, past a dozen names of a
/// module constant).
#[test]
fn explore_tries_first_the_literal_only_one_version_compares_with() {
    let free: Vec<String> = (1..=12).map(|i| format!("\"free{i}\"")).collect();
    let before = format!(
        "_FREE = ({})\n\n\ndef estimate(name: str) -> tuple:\n    if name in _FREE:\n        return (0, 0)\n    if name == \"search\":\n        return (2, 2)\n    return (1, 1)\n",
        free.join(", ")
    );
    let after = before.replace(
        "    if name == \"search\":",
        "    if name == \"comments\":\n        return (5, 7)\n    if name == \"search\":",
    );
    let data = explore_files(&[("m.py", &before, &after)]);
    let e = exploration(&data, "m.estimate");
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["output_changed"] == true
                && c["inputs"]["name"]["repr"] == "'comments'"
                && c["before"]["result"]["repr"] == "(1, 1)"
                && c["after"]["result"]["repr"] == "(5, 7)"),
        "{e:#}"
    );
}

/// A `for` over a display that spreads a value from outside (`for folder
/// in (here, *here.parents)`) follows it as iteration does: a question
/// decides whether it has items (factoid `find_root`).
#[test]
fn explore_follows_a_loop_over_a_display_spreading_an_outside_value() {
    let before = "from pathlib import Path\n\n\ndef find_root(marker: str):\n    here = Path.cwd().resolve()\n    for folder in (here, *here.parents):\n        if (folder / marker).is_file():\n            return folder\n    return None\n";
    let after = before.replace("    return None", "    return False");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.find_root");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e:#}");
    assert!(
        e["cases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["stubs"]["?pathlib.Path.cwd()#1.resolve()#1.parents has items"].is_object()),
        "{e:#}"
    );
}

/// Code that runs at import (`CFG = load_config()` looping over a changed
/// dict of defaults) is not a branch of the functions that read its
/// result: only the function's own conditions are compared.
#[test]
fn explore_does_not_count_import_time_conditions_as_branches() {
    let before = "DEFAULTS = {\"a\": 1, \"b\": 5}\n\n\ndef load_config():\n    cfg = {}\n    for key, value in DEFAULTS.items():\n        if value > 1:\n            cfg[key] = value\n    return cfg\n\n\nCFG = load_config()\n\n\ndef limit(n: int):\n    return min(n, CFG.get(\"b\", 0))\n";
    let after = before
        .replace("\"b\": 5}", "\"b\": 5, \"c\": 0}")
        .replace("min(n, CFG.get(\"b\", 0))", "min(CFG.get(\"b\", 0), n)");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.limit");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    assert_eq!(e["counts"]["branch_changed"], 0, "{e:#}");
    assert!(e["counts"]["same"].as_u64().unwrap() > 0, "{e:#}");
    // Called by the function, its conditions are the function's own.
    let e = exploration(&data, "m.load_config");
    assert!(e["counts"]["branch_changed"].as_u64().unwrap() > 0, "{e:#}");
}

/// A function defined in both branches of a module-level `if` that reads
/// the environment at import (`if int(os.getenv("DEBUG", "0")) > 0:`) is
/// the definition for Linux with the variable unset, with a note, instead
/// of two possible call targets (uwsm `print_debug`).
#[test]
fn explore_picks_the_import_time_definition_for_an_unset_environment() {
    let before = "import os\nimport sys\n\nif int(os.getenv(\"APP_DEBUG\", \"0\")) > 0:\n\n    def log(msg):\n        print(msg, file=sys.stderr)\n        return msg\n\nelse:\n\n    def log(msg):\n        return None\n\n\nif sys.platform == \"win32\":\n\n    def sep():\n        return \"\\\\\"\n\nelse:\n\n    def sep():\n        return \"/\"\n\n\ndef total(x):\n    log(x)\n    return sep() + str(x + 1)\n";
    let after = before.replace("x + 1", "x + 2");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.total");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    let changed: Vec<&Value> = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["output_changed"] == true)
        .collect();
    assert!(!changed.is_empty(), "{e:#}");
    let c = changed
        .iter()
        .find(|c| c["inputs"]["x"]["repr"] == "1")
        .unwrap_or_else(|| panic!("{e:#}"));
    assert_eq!(c["before"]["result"]["repr"], "'/2'", "{c}");
    // A scenario run says which definition it called.
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let s = write_scenario(
        out.path(),
        "t.json",
        &serde_json::json!({"scenario_version": "0.1", "id": "t", "entry": "m.total", "inputs": {"x": 1}}),
    );
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &[s]);
    let run = &r["scenario_runs"][0];
    assert_eq!(run["after"]["result"]["repr"], "'/3'", "{run}");
    assert!(
        run["after"]["diagnostics"].to_string().contains(
            "log is defined in the branches of an `if` that reads the environment or the platform at import"
        ),
        "{run}"
    );
}

/// `urllib.parse.quote`, `quote_plus`, `unquote` and `unquote_plus` are
/// computed as CPython does, for text and for bytes (python-lsp-server
/// `uris.urlparse`).
#[test]
fn explore_computes_percent_quoting() {
    let before = "from urllib.parse import quote, quote_plus, unquote, unquote_plus\n\n\ndef encode(name):\n    return quote(name) + \"|\" + quote_plus(name, safe=\"/\") + \"|\" + unquote(name) + \"|\" + unquote_plus(name) + \"|\" + unquote(b\"a%20b%C3%BC\") + \"|\" + quote(b\"a b\\xff\")\n";
    let after = before.replace("return quote(name)", "return \"[\" + quote(name)");
    let test =
        "from m import encode\n\n\ndef test_encode():\n    assert encode(\"a b/\\u00fc%2F+x\")\n";
    let data = explore_files(&[("m.py", before, &after), ("test_m.py", test, test)]);
    let e = exploration(&data, "m.encode");
    let c = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["inputs"]["name"]["text"] == "a b/\u{fc}%2F+x")
        .unwrap_or_else(|| panic!("{e:#}"));
    assert_eq!(
        c["before"]["result"]["repr"],
        "'a%20b/%C3%BC%252F%2Bx|a+b/%C3%BC%252F%2Bx|a b/\u{fc}/+x|a b/\u{fc}/ x|a b\u{fc}|a%20b%FF'",
        "{c}"
    );
    assert_eq!(c["output_changed"], true, "{c}");
}

/// `pathlib` paths made from known text are computed as CPython does on
/// Linux (`name`, `suffix`, `stem`, `parent`, `parts`, `/`, `with_suffix`,
/// `relative_to`, `str()`, `repr()`, `==`), and a path is never None and
/// always true; what reads the file system stays outside (claude-obsidian
/// `validate_wiki_route`).
#[test]
fn scenarios_compute_pure_pathlib_paths() {
    let before = "import os\nfrom pathlib import Path, PurePosixPath\n\n\ndef kind(p):\n    path = Path(p)\n    if path is None or not path:\n        return \"none\"\n    if path.suffix.lower() == \".md\":\n        return \"markdown:\" + path.stem\n    if path.parent == Path(\"docs\"):\n        return \"doc:\" + str(path.with_suffix(\".txt\"))\n    if len(PurePosixPath(p).parts) < 2:\n        return \"short:\" + os.path.join(path, \"x\")\n    return f\"{path.name}|{PurePosixPath(p).parts}|{path / 'x'}|{repr(path)}|{path.relative_to('a')}\"\n";
    let after = before.replace("\"markdown:\"", "\"md:\"");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let cases = [
        ("a/README.MD", "'markdown:README'", "'md:README'"),
        ("docs/x.rst", "'doc:docs/x.txt'", "'doc:docs/x.txt'"),
        (
            "a/b/c.tar.gz",
            "\"c.tar.gz|('a', 'b', 'c.tar.gz')|a/b/c.tar.gz/x|PosixPath('a/b/c.tar.gz')|b/c.tar.gz\"",
            "\"c.tar.gz|('a', 'b', 'c.tar.gz')|a/b/c.tar.gz/x|PosixPath('a/b/c.tar.gz')|b/c.tar.gz\"",
        ),
        ("top", "'short:top/x'", "'short:top/x'"),
    ];
    let scenarios: Vec<PathBuf> = cases
        .iter()
        .enumerate()
        .map(|(i, (p, _, _))| {
            write_scenario(
                out.path(),
                &format!("s{i}.json"),
                &serde_json::json!({"scenario_version": "0.1", "id": format!("s{i}"), "entry": "m.kind", "inputs": {"p": p}}),
            )
        })
        .collect();
    let (_, r) = run_scenarios(&repo, &out.path().join("r"), &scenarios);
    for (i, (_, before, after)) in cases.iter().enumerate() {
        let run = &r["scenario_runs"][i];
        assert_eq!(run["before"]["result"]["repr"], *before, "{run}");
        assert_eq!(run["after"]["result"]["repr"], *after, "{run}");
    }
}

/// Code that makes `pathlib` paths from an input and checks their parts
/// and suffix is explored with a relative path made of the names and the
/// suffix it compares against (`wiki/page.md`), which passes the checks.
#[test]
fn explore_builds_paths_from_compared_names_and_suffixes() {
    let before = "from pathlib import PurePosixPath\n\n\ndef route(value):\n    if not isinstance(value, str):\n        raise ValueError(\"not text\")\n    parsed = PurePosixPath(value)\n    if len(parsed.parts) < 2 or parsed.parts[0] != \"wiki\" or parsed.suffix.lower() != \".md\":\n        raise ValueError(\"not a wiki page\")\n    return parsed.stem\n";
    let after = before.replace("return parsed.stem", "return parsed.name");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.route");
    assert_eq!(e["counts"]["unknown"], 0, "{e:#}");
    let c = e["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["output_changed"] == true)
        .unwrap_or_else(|| panic!("{e:#}"));
    assert_eq!(c["inputs"]["value"]["text"], "wiki/page.md", "{c}");
    assert_eq!(c["before"]["result"]["repr"], "'page'", "{c}");
    assert_eq!(c["after"]["result"]["repr"], "'page.md'", "{c}");
}

/// Analyzes modules with `predict(n)` changed, one for each case: the report
/// is complete, and the functions with a changed return value are those of
/// the case.
fn static_cases(cases: &[(&str, &str, &[&str])]) {
    std::thread::scope(|s| {
        for (name, code, expected) in cases {
            s.spawn(move || {
                let src = |k: i32| format!("def predict(n):\n    return n + {k}\n\n\n{code}");
                let r = static_report(&src(1), &src(2));
                let c = &r["completeness"];
                assert_eq!(c["static_status"], "complete", "{name}: {c}");
                let returned: std::collections::BTreeSet<String> =
                    value_nodes(&r, "m.predict", "after")
                        .into_iter()
                        .filter(|n| n.0 == "RETURN" && n.1 != "m.predict")
                        .map(|n| n.1)
                        .collect();
                assert_eq!(
                    returned.iter().map(String::as_str).collect::<Vec<_>>(),
                    *expected,
                    "{name}"
                );
            });
        }
    });
}

/// The cases of `tests/flows/*.txt` (see `static_cases`; `predict(n)` is put
/// before the code). Programs `scripts/fuzz/flows.py` finds go there too.
#[test]
fn changed_values_reach_the_functions_that_return_them() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/flows");
    let mut cases: Vec<(String, String, Vec<String>)> = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for case in text.split("\n=== ").skip(1) {
            let (head, code) = case.split_once('\n').unwrap();
            let (name, returned) = head.split_once(':').unwrap();
            let mut returned: Vec<String> = returned
                .split_whitespace()
                .map(|f| format!("m.{f}"))
                .collect();
            returned.sort();
            cases.push((name.to_owned(), format!("{code}\n"), returned));
        }
    }
    assert!(cases.len() > 1950, "{}", cases.len());
    for some in cases.chunks(8) {
        let returned: Vec<Vec<&str>> = some
            .iter()
            .map(|c| c.2.iter().map(String::as_str).collect())
            .collect();
        let some: Vec<(&str, &str, &[&str])> = some
            .iter()
            .zip(&returned)
            .map(|((name, code, _), r)| (name.as_str(), code.as_str(), r.as_slice()))
            .collect();
        static_cases(&some);
    }
}

/// The cases of `tests/packages/*.txt`: small packages of several files, in
/// which `pkg.reader.predict` changes.
#[test]
fn changed_values_reach_the_users_of_lazy_packages() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/packages");
    let mut cases = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
        for case in text.split("\n=== ").skip(1) {
            let (head, code) = case.split_once('\n').unwrap();
            let (name, expected) = head.split_once(':').unwrap();
            let repo = Repo::new();
            for k in ["1", "2"] {
                for part in format!("\n{code}").split("\n--- ").skip(1) {
                    let (path, code) = part.split_once('\n').unwrap_or((part, ""));
                    repo.write(path, &format!("{code}\n").replace("NNN", k));
                }
                repo.commit(k);
            }
            let out = tempfile::tempdir().unwrap();
            let args = ["--base", "HEAD~1", "--no-html"];
            let result = analyze(&repo, out.path(), &args);
            let said = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{name}: {said}");
            let r = report(out.path());
            let c = &r["completeness"];
            assert_eq!(c["static_status"], "complete", "{name}: {c}");
            let returned: std::collections::BTreeSet<String> =
                value_nodes(&r, "pkg.reader.predict", "after")
                    .into_iter()
                    .filter(|n| n.0 == "RETURN" && n.1 != "pkg.reader.predict")
                    .map(|n| n.1)
                    .collect();
            let expected = expected.split_whitespace().map(str::to_owned).collect();
            assert_eq!(returned, expected, "{name}");
            cases += 1;
        }
    }
    assert!(cases > 20, "{cases}");
}

/// A changed function that makes objects of one class of a big family: what
/// the call runs is the constructor of that class, not of the whole family.
#[test]
fn a_call_of_a_class_runs_its_own_constructor() {
    let mut code = String::from("class Node:\n    pass\n\n\n");
    for i in 0..60 {
        let init = match i % 2 {
            0 => "    def __init__(self, v):\n        self.v = v\n",
            _ => "    v = 1\n",
        };
        code.push_str(&format!("class N{i}(Node):\n{init}\n\n"));
    }
    code.push_str("class Leaf(N1):\n    pass\n\n\n");
    let src = |k: i32| {
        format!(
            "{code}def parse(n):\n    if n > {k}:\n        return Leaf()\n    return N2(n)\n\n\ndef top(n):\n    return parse(n)\n"
        )
    };
    let r = static_report(&src(1), &src(2));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    assert_eq!(c["after"]["unresolved_calls"], 0, "{c}");
}

/// What a report says next to "complete" about values it does not follow.
#[test]
fn values_that_leave_the_flow_are_noted_or_make_the_report_partial() {
    let of = |code: &str| {
        let src = |k: i32| format!("def predict(n):\n    return n + {k}\n\n\n{code}");
        static_report(&src(1), &src(2))["completeness"].clone()
    };
    let has = |c: &Value, list: &str, text: &str| {
        c[list]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x.as_str().unwrap().contains(text)))
    };
    // Caught somewhere else.
    let c = of(
        "def check(n):\n    raise ValueError(predict(n))\n\ndef run(n):\n    try:\n        check(n)\n    except ValueError as e:\n        return str(e)\n",
    );
    assert_eq!(c["static_status"], "complete", "{c}");
    assert!(
        has(&c, "notes", "part of the exceptions raised at 1 place(s)"),
        "{c}"
    );
    // A method of an object from other code is a call of it.
    let c = of("import client\n\ndef send(n):\n    client.connect().rows.append(predict(n))\n");
    assert_eq!(c["static_status"], "complete", "{c}");
    // A method of an object code reads by a computed name.
    let c = of(
        "ROWS = {}\n\ndef put(n):\n    ROWS.update(v=predict(n))\n\ndef show(name, rest):\n    table = globals()\n    rest.table = table\n    exec(name)\n",
    );
    assert_eq!(c["static_status"], "partial", "{c}");
}

// Functions kept in lists, tables and attributes, given to other functions, and methods and classes taken by a computed name.
#[test]
fn writes_are_followed_into_functions_taken_as_values() {
    static_cases(&[
        (
            "value-list",
            "def handle(payload: dict, n: int):\n    payload['v'] = predict(n)\n\nHANDLERS = [handle]\n\ndef run(p):\n    for h in HANDLERS:\n        h(p, 1)\n    return p['v']\n\ndef other(p):\n    return p['v']\n",
            &["m.run"],
        ),
        (
            "dispatch-dict",
            "def handle(payload, n):\n    payload['v'] = predict(n)\n\nHANDLERS = {'a': handle}\n\ndef run(p, k):\n    fn = HANDLERS.get(k)\n    fn(p, 1)\n    return show(p)\n\ndef show(q):\n    return q['v']\n",
            &["m.run", "m.show"],
        ),
        (
            "registry-append",
            "HANDLERS = []\n\ndef register(f):\n    HANDLERS.append(f)\n    return f\n\n@register\ndef handle(payload, n):\n    payload['v'] = predict(n)\n\ndef run(p):\n    for h in HANDLERS:\n        h(p, 1)\n    return p['v']\n",
            &["m.run"],
        ),
        (
            "callback-attr",
            "class Job:\n    def __init__(self, cb):\n        self.cb = cb\n    def go(self, p):\n        self.cb(p, 1)\n        return p['v']\n\ndef handle(payload, n):\n    payload['v'] = predict(n)\n\ndef make():\n    return Job(handle)\n",
            &["m.Job.go"],
        ),
        (
            "method-value",
            "class Work:\n    def __init__(self):\n        self.steps = [self.first]\n    def first(self, d):\n        d['v'] = predict(1)\n    def go(self, d):\n        for s in self.steps:\n            s(d)\n        return d['v']\n",
            &["m.Work.go"],
        ),
        (
            "lambda-reader",
            "def fill(d, n):\n    d['v'] = predict(n)\n\ndef use(d):\n    f = lambda x: x['v'] + 1\n    fill(d, 1)\n    return f(d)\n",
            &["m.use"],
        ),
        (
            "class-map",
            "class Foo:\n    def __init__(self, d):\n        self.d = d\n    def fill(self, n):\n        self.d['v'] = predict(n)\n\nKINDS = {'foo': Foo}\n\ndef run(k):\n    d = {}\n    f = KINDS[k](d)\n    f.fill(1)\n    return d['v']\n",
            &["m.run"],
        ),
        (
            "class-map-obj",
            "class Foo:\n    def fill(self, n):\n        self.v = {}\n        self.v['x'] = predict(n)\n    def show(self):\n        return self.v['x']\n\nKINDS = {'foo': Foo}\n\ndef run(k):\n    f = KINDS[k]()\n    f.fill(1)\n    return f.v['x']\n",
            &["m.Foo.show", "m.run"],
        ),
        (
            "value-call-arg",
            "def grab(d):\n    return d['v']\n\ndef use(n, cbs):\n    d = {}\n    d['v'] = predict(n)\n    return cbs[0](d)\n\ndef start():\n    return use(1, [grab])\n",
            &["m.grab", "m.start", "m.use"],
        ),
        (
            "map-param",
            "def rate(row):\n    return row['v']\n\ndef apply(fn, rows):\n    return list(map(fn, rows))\n\ndef run(n):\n    rows = [{}]\n    rows[0]['v'] = predict(n)\n    return apply(rate, rows)\n",
            &["m.apply", "m.rate", "m.run"],
        ),
        (
            "decorated",
            "def deco(fn):\n    def wrapper(d):\n        fn(d)\n        return d['v']\n    return wrapper\n\n@deco\ndef fill(d):\n    d['v'] = predict(1)\n",
            &["m.deco.wrapper"],
        ),
        (
            "lambda-dict",
            "def fill(d, n):\n    d['v'] = predict(n)\n\nOPS = {'v': lambda d: d['v'], 'w': lambda d: d['w']}\n\ndef run(k):\n    d = {}\n    fill(d, 1)\n    return OPS[k](d)\n",
            &["m.run"],
        ),
        (
            "visitor",
            "class V:\n    def visit(self, node, kind):\n        fn = getattr(self, 'visit_' + kind)\n        return fn(node)\n    def visit_add(self, node):\n        return node['v']\n\ndef run(n, kind):\n    d = {}\n    d['v'] = predict(n)\n    V().visit(d, kind)\n",
            &["m.V.visit", "m.V.visit_add"],
        ),
        (
            "eval-class",
            "class Foo:\n    def __init__(self, d):\n        self.d = d\n    def fill(self, n):\n        self.d['v'] = predict(n)\n\ndef go(name):\n    d = {}\n    f = eval(name)(d)\n    f.fill(1)\n    return d['v']\n",
            &["m.go"],
        ),
        (
            "getter-global",
            "from operator import itemgetter\n\nKEY = itemgetter('v')\n\ndef rank(rows):\n    for r in rows:\n        r['v'] = predict(1)\n    return sorted(rows, key=KEY)\n",
            &["m.rank"],
        ),
        (
            "getter-returned",
            "import operator\n\ndef update(state, n):\n    state.total = predict(n)\n\ndef getter(name):\n    return operator.attrgetter(name)\n\ndef use(state, n):\n    update(state, n)\n    g = getter('total')\n    return g(state)\n",
            &["m.use"],
        ),
        (
            "result-of-value-call",
            "def make():\n    return {}\n\nMAKERS = [make]\n\ndef use(n):\n    d = MAKERS[0]()\n    d['v'] = predict(n)\n    return d\n",
            &["m.use"],
        ),
    ]);
}

// A function that makes a new object gives another one at each call, unless it keeps it (a cache, a module-level container).
#[test]
fn objects_made_by_different_calls_are_kept_apart() {
    static_cases(&[
        (
            "factory-two-calls",
            "def make(n):\n    row = {'n': n}\n    return row\n\ndef a(n):\n    r = make(n)\n    r['v'] = predict(n)\n    return 0\n\ndef b(n):\n    r = make(n)\n    return r['v']\n",
            &[],
        ),
        (
            "factory-cached",
            "import functools\n\n@functools.lru_cache\ndef make(n):\n    return {}\n\ndef a(n):\n    r = make(n)\n    r['v'] = predict(n)\n    return 0\n\ndef b(n):\n    r = make(n)\n    return r['v']\n",
            &["m.b"],
        ),
        (
            "factory-global",
            "STATE = {}\n\ndef make(n):\n    s = STATE.setdefault(n, {})\n    return s\n\ndef a(n):\n    r = make(n)\n    r['v'] = predict(n)\n    return 0\n\ndef b(n):\n    r = make(n)\n    return r['v']\n",
            &["m.b"],
        ),
        (
            "ident",
            "def ident(d):\n    return d\n\ndef a(d, n):\n    x = ident(d)\n    x['v'] = predict(n)\n    y = ident(d)\n    return y['v']\n",
            &["m.a"],
        ),
        (
            "new-objects",
            "class Box:\n    def __init__(self):\n        self.d = {}\n    def show(self):\n        return self.items['v']\n\ndef a(n):\n    b = Box()\n    b.items = {}\n    b.items['v'] = predict(n)\n    return b.show()\n",
            &["m.Box.show", "m.a"],
        ),
    ]);
}

// `globals()`, `vars(m)`, `getattr(m, name)` and `import_module(name)`.
#[test]
fn writes_into_module_names_read_through_modules_as_objects_are_followed() {
    static_cases(&[
        (
            "globals",
            "CACHE = {}\n\ndef put(n):\n    CACHE[n] = predict(n)\n\ndef lookup(name):\n    return globals()[name]\n",
            &["m.lookup"],
        ),
        (
            "module-getattr",
            "import m as me\n\nCACHE = {}\n\ndef put(n):\n    CACHE[n] = predict(n)\n\ndef lookup(name):\n    return getattr(me, name)\n",
            &["m.lookup"],
        ),
        (
            "vars-module",
            "import m\n\nCACHE = {}\n\ndef put(n):\n    CACHE[n] = predict(n)\n\ndef lookup(name):\n    for k, v in vars(m).items():\n        return v\n",
            &["m.lookup"],
        ),
        (
            "import-module",
            "import importlib\n\nCACHE = {}\n\ndef put(n):\n    CACHE[n] = predict(n)\n\ndef lookup(name):\n    mod = importlib.import_module(name)\n    return mod.CACHE\n",
            &["m.lookup"],
        ),
        (
            "locals",
            "def outer(xs):\n    total = 0\n\n    def add(v):\n        nonlocal total\n        total = predict(v)\n\n    add(xs)\n    return locals()\n",
            &["m.outer"],
        ),
        (
            "environ",
            "import os\n\ndef put(n):\n    os.environ['V'] = str(predict(n))\n\ndef read():\n    return os.getenv('V')\n\ndef other():\n    return os.getenv('W')\n",
            &["m.read"],
        ),
    ]);
}

#[test]
fn code_that_names_things_by_text_keeps_a_change_partial() {
    for (code, reason) in [
        (
            // Code run in the names of the module.
            "CACHE = {}\n\n\ndef put(n):\n    CACHE[n] = predict(n)\n\n\ndef run(code):\n    exec(code)\n",
            "changed values are written to an attribute, an item or a global name at 1 place(s)",
        ),
        (
            // A function of a module with a computed name.
            "import importlib\n\n\ndef plugin(d, n):\n    d['v'] = predict(n)\n\n\ndef run(name, d):\n    mod = importlib.import_module(name)\n    mod.plugin(d, 1)\n    return d['v']\n",
            "(`plugin`)",
        ),
    ] {
        let src = |k: i32| format!("def predict(n):\n    return n + {k}\n\n\n{code}");
        let r = static_report(&src(1), &src(2));
        let c = &r["completeness"];
        assert_eq!(c["static_status"], "partial", "{c}");
        assert!(c["reasons"].to_string().contains(reason), "{c}");
    }
}

/// Calls PyCG gives no target: found by where the object of the call comes
/// from.
#[test]
fn callers_are_found_by_the_class_of_the_object() {
    let callers_of = |code: &str| {
        let src = |k: i32| {
            format!(
                "class Model:\n    def predict(self, n):\n        return n + {k}\n\n\nclass Other:\n    def predict(self, n):\n        return n\n\n\n{code}"
            )
        };
        let r = static_report(&src(1), &src(2));
        (
            callers(&r, "m.Model.predict", "DIRECT"),
            r["completeness"].clone(),
        )
    };
    // Through a table of classes, a list of objects, a class given to
    // outside code, `==` with another object.
    for (code, expected) in [
        (
            "KINDS = {'a': Model}\n\n\ndef run(k, n):\n    m = KINDS[k]()\n    return m.predict(n)\n",
            &["m.run"][..],
        ),
        (
            "KINDS = {'a': Other}\n\n\ndef run(k, n):\n    m = KINDS[k]()\n    return m.predict(n)\n",
            &[],
        ),
        (
            "class Pool:\n    def __init__(self):\n        self.models = []\n\n    def add(self):\n        self.models.append(Model())\n\n    def run(self, n):\n        return [m.predict(n) for m in self.models]\n",
            &["m.Pool.run"],
        ),
        (
            "def run(session, n):\n    m = session.query(Model).first()\n    return m.predict(n)\n",
            &["m.run"],
        ),
        (
            "def run(session, n):\n    m = session.query(Other).first()\n    return m.predict(n)\n",
            &[],
        ),
        // Nothing calls the function: an object of any class with the
        // method may be given.
        ("def run(m, n):\n    return m.predict(n)\n", &["m.run"]),
        (
            "def run(m, n):\n    return m.predict(n)\n\n\ndef start(n):\n    return run(Other(), n)\n",
            &[],
        ),
    ] {
        let (found, c) = callers_of(code);
        assert_eq!(found, expected, "{code}");
        assert_eq!(c["static_status"], "complete", "{code}: {c}");
    }
}

/// `from m import *`: what a name refers to depends on the modules and their
/// `__all__`.
#[test]
fn names_of_star_imports_are_resolved() {
    let run = |lib: &str, extra: &str| {
        let repo = Repo::new();
        let app = format!(
            "import os\nfrom lib import *\nfrom more import *\n\n\ndef run(k, n):\n    m = KINDS[k]()\n    return m.predict(n)\n{extra}"
        );
        let more = "class Model:\n    def predict(self, n):\n        return n + 1\n\n\nKINDS = {'a': Model}\n";
        repo.write("lib.py", lib);
        repo.write("more.py", more);
        repo.write("app.py", &app);
        repo.commit("before");
        repo.write("more.py", &more.replace("n + 1", "n + 2"));
        repo.commit("after");
        let out = tempfile::tempdir().unwrap();
        let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let r = report(out.path());
        (
            callers(&r, "more.Model.predict", "DIRECT"),
            r["completeness"]["static_status"].clone(),
        )
    };
    // The last module with the name.
    let (found, status) = run("KINDS = {}\n", "");
    assert_eq!(
        (found, status),
        (vec!["app.run".to_owned()], "complete".into())
    );
}

// An annotation or a parameter list the object does not fit ends a way.
#[test]
fn objects_are_not_followed_where_they_do_not_fit() {
    static_cases(&[
        (
            "annotated",
            "def fill(d, n):\n    d['v'] = predict(n)\n\ndef size(name: str):\n    return name['v']\n\ndef show(d: dict):\n    return d['v']\n\nclass Job:\n    def __init__(self):\n        self.steps = []\n    def on(self, f):\n        self.steps.append(f)\n    def run(self, n):\n        d = {}\n        for s in self.steps:\n            s(d)\n        fill(d, n)\n\ndef make(n):\n    j = Job()\n    j.on(size)\n    j.on(show)\n    j.run(n)\n",
            &["m.show"],
        ),
        (
            "too-many-arguments",
            "def fill(d, n):\n    d['v'] = predict(n)\n\ndef one(d):\n    return d['v']\n\ndef two(d, k):\n    return d['v']\n\nSTEPS = [one, two]\n\ndef run(n):\n    d = {}\n    fill(d, n)\n    for s in STEPS:\n        s(d, 1)\n",
            &["m.two"],
        ),
    ]);
}

// Code at module level that takes the object on.
#[test]
fn writes_are_followed_through_code_at_module_level() {
    static_cases(&[
        (
            "module-call",
            "ROWS = {}\n\ndef put(n):\n    ROWS['v'] = predict(n)\n\nclass Table:\n    def __init__(self, rows):\n        self.rows = rows\n    def show(self):\n        return self.rows['v']\n    def size(self):\n        return 1\n\nTABLE = Table(ROWS)\n",
            &["m.Table.show"],
        ),
        (
            "module-default",
            "ROWS = {}\n\ndef put(n):\n    ROWS['v'] = predict(n)\n\ndef show(rows=ROWS):\n    return rows['v']\n",
            &["m.show"],
        ),
        (
            "module-alias",
            "ROWS = {}\nLINES = {'rows': ROWS}\n\ndef put(n):\n    ROWS['v'] = predict(n)\n\ndef show():\n    return LINES['rows']['v']\n",
            &["m.show"],
        ),
        (
            // The getter's name is that of another attribute.
            "attrgetter-computed",
            "import operator\n\nclass Box:\n    def __init__(self):\n        self.v = None\n        self.w = None\n    def put(self, n):\n        self.v = {}\n        self.v['x'] = predict(n)\n    def show(self):\n        return self.v['x']\n\ndef name_of(x):\n    return str(x)\n\nBY = operator.attrgetter(name_of(1))\n",
            &["m.Box.show"],
        ),
    ]);
}

// `eval` and `exec` with their own names read no name of the module.
#[test]
fn eval_with_its_own_names_reads_no_module_name() {
    static_cases(&[(
        "eval-names",
        "CACHE = {}\n\ndef put(n):\n    CACHE[n] = predict(n)\n\ndef run(code, x):\n    return eval(code, {'__builtins__': {}}, {'x': x})\n",
        &[],
    )]);
}

/// Reports of small projects of several files whose `lib.predict` changed.
fn project_report(files: &[(&str, &str)]) -> Value {
    let repo = Repo::new();
    for (path, text) in files {
        repo.write(path, text);
    }
    repo.commit("before");
    for (path, text) in files {
        repo.write(path, &text.replace("return n + 1", "return n + 2"));
    }
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    report(out.path())
}

// `import pkg.__init__` names the package itself, and directories named
// like `unit-tests` hold tests.
#[test]
fn packages_named_by_their_init_file_and_test_directories_with_a_dash() {
    let r = project_report(&[
        ("lib.py", "def predict(n):\n    return n + 1\n"),
        (
            "pkg/__init__.py",
            "from lib import predict\n\nCACHE = {}\n\n\ndef put(n):\n    CACHE['v'] = predict(n)\n\n\ndef get():\n    return CACHE['v']\n",
        ),
        (
            "app.py",
            "from pkg.__init__ import get, put\n\n\ndef run(n):\n    put(n)\n    return get()\n",
        ),
        (
            "unit-tests/check_it.py",
            "import lib\n\n\ndef check(thing, n):\n    thing.anything.v = lib.predict(n)\n",
        ),
    ]);
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let returned: Vec<String> = value_nodes(&r, "lib.predict", "after")
        .into_iter()
        .filter(|n| n.0 == "RETURN" && n.1 == "app.run")
        .map(|n| n.1)
        .collect();
    assert_eq!(returned, ["app.run"], "{r:#}");
}

/// Calls of a changed function PyCG cannot narrow down: a method taken by a
/// computed name is one of the methods that start so; in tests they are
/// outside the analysis scope.
#[test]
fn computed_method_names_of_changed_functions_are_resolved() {
    let code = "class Phone:\n    def do_tap(self, n):\n        return n\n\n    def do_swipe(self, n):\n        return n * 2\n\n    def other(self, n):\n        return n\n\n\nclass Runtime:\n    def __init__(self):\n        self.phone = Phone()\n\n    def predict(self, op, n):\n        n = n + 0\n        return getattr(self.phone, 'do_' + op)(n)\n";
    let r = static_report(code, &code.replace("n + 0", "n + 1"));
    let c = &r["completeness"];
    assert_eq!(c["static_status"], "complete", "{c}");
    let returned: std::collections::BTreeSet<String> =
        value_nodes(&r, "m.Runtime.predict", "after")
            .into_iter()
            .filter(|n| n.0 == "RETURN")
            .map(|n| n.1)
            .collect();
    assert!(returned.contains("m.Phone.do_tap"), "{returned:?}");
    assert!(!returned.contains("m.Phone.other"), "{returned:?}");
}

/// A stub stands in for `middle`, which calls the changed function: the
/// cases without a difference say nothing about the change, and the
/// report tells it.
#[test]
fn a_stub_that_hides_the_change_is_told() {
    let before = "def changed(n: int) -> int:
    return n + 1


def middle(n: int) -> int:
    k = eval(\"n\")
    return k + changed(n)


def caller(n: int):
    return middle(n) > 1


def other(n: int):
    changed(n)
    return n
";
    let after = before.replacen("n + 1", "n + 2", 1);
    let data = explore_files(&[("m.py", before, &after)]);
    let note = |entry: &str| {
        exploration(&data, entry)["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|n| n.as_str().unwrap().to_owned())
            .find(|n| n.starts_with("a stub gave the result of a function the change reaches"))
    };
    let told = note("m.caller").expect("the note");
    assert!(
        told.ends_with("cases without a difference (m.middle)"),
        "{told}"
    );
    assert_eq!(note("m.other"), None);
}

/// "The same" in every case says nothing about a change no case came to:
/// the report counts the changed statements the cases ran, and names the
/// lines of the others.
#[test]
fn changed_lines_no_case_ran_are_told() {
    let before = "def guard(x: int):
    try:
        return x + 1
    except OSError:
        return 0


def through(x: int):
    return guard(x) * 2


def part(x: int):
    if x == 7:
        return 1
    try:
        return x
    except OSError:
        return 0


def whole(x: int):
    \"\"\"One.\"\"\"
    return x + 1
";
    let after = before
        .replace(
            "    except OSError:\n        return 0\n",
            "    except OSError:\n        return 2\n",
        )
        .replace("        return 1\n", "        return 3\n")
        .replace(
            "One.\"\"\"\n    return x + 1",
            "Two.\"\"\"\n    return 1 + x",
        )
        + "

def fresh(x: int):
    try:
        return x
    except OSError:
        return 0
";
    let data = explore_files(&[("m.py", before, &after)]);
    let lines = |entry: &str| exploration(&data, entry)["changed_lines"].clone();
    let note = |entry: &str| {
        (exploration(&data, entry)["notes"]
            .as_array()
            .into_iter()
            .flatten())
        .filter_map(|n| n.as_str())
        .find(|n| n.starts_with("no case ran a changed line"))
        .map(str::to_owned)
    };
    let line = |function: &str, version: &str, line: u32| serde_json::json!({"function": function, "version": version, "start": line, "end": line});
    let guard = [line("m.guard", "after", 5), line("m.guard", "before", 5)];
    assert_eq!(
        lines("m.guard"),
        serde_json::json!({"statements": 2, "ran": 0, "not_run": guard})
    );
    assert_eq!(
        note("m.guard").as_deref(),
        Some(
            "no case ran a changed line (line 5 of the new version; line 5 of the old version), so the cases do not show what the change does"
        )
    );
    // A caller has no changed line of its own: those of what it calls count.
    assert_eq!(lines("m.through"), lines("m.guard"));
    assert_eq!(
        note("m.through").as_deref(),
        Some(
            "no case ran a changed line of m.guard, so the cases do not show what the change does"
        )
    );
    // The changed branch ran, the changed handler did not.
    assert_eq!(
        lines("m.part"),
        serde_json::json!({"statements": 4, "ran": 2, "not_run": [line("m.part", "after", 18), line("m.part", "before", 18)]})
    );
    assert_eq!(note("m.part"), None);
    assert_eq!(
        lines("m.whole"),
        serde_json::json!({"statements": 2, "ran": 2, "not_run": []})
    );
    // New code: every statement of it.
    assert_eq!(
        lines("m.fresh"),
        serde_json::json!({"statements": 3, "ran": 1, "not_run": [{"function": "m.fresh", "version": "after", "start": 29, "end": 30}]})
    );
    assert_eq!(note("m.fresh"), None);
}

/// Errors that no input avoids once the line runs are named first: a call
/// that does not fit, a name or an attribute that nothing sets. What an
/// input or code from outside may be the cause of is not among them.
#[test]
fn errors_the_new_code_makes_by_itself_are_named() {
    let shop = |after: bool| {
        let pick = |old: &'static str, new: &'static str| if after { new } else { old };
        format!(
            "import store


class Order:
    def __init__(self, total, notes=None):
        self.total = total
        self.notes = notes

    def price(self, rate):
        return self.total * rate

    def label(self):
        return {label}


class Loose:
    def __init__(self, values):
        for key, value in values.items():
            setattr(self, key, value)

    def name(self):
        return {loose}


def fee(amount, rate):
    return amount * rate


def pay(amount: int):
    return fee({fee})


def total(amount: int):
    size = amount + 1
    return {name}


def make(amount: int):
    return Order({order}).price(2)


def saved(amount: int):
    return store.{saved}(amount)


def handed(order, amount: int):
    if amount > 3:
        return order.{handed}
    return 0


def spread(amount: int, *rates):
    return fee(amount, {spread})


def caught(amount: int):
    try:
        return {caught}
    except NameError:
        return amount
",
            label = pick("self.total", "self.missing"),
            loose = pick("1", "self.title"),
            fee = pick("amount, 2", "amount, 2, 3"),
            name = pick("size", "sizes"),
            order = pick("amount", "amount, tax=1"),
            saved = pick("save", "keep"),
            handed = pick("total", "missing"),
            spread = pick("*rates[:1]", "*rates"),
            caught = pick("amount", "amounts"),
        )
    };
    let store = "def save(amount):\n    return amount\n";
    let data = explore_files(&[
        ("shop.py", &shop(false), &shop(true)),
        ("store.py", store, store),
    ]);
    let found: Vec<(String, u64, String)> = (data["likely_errors"].as_array().unwrap().iter())
        .map(|e| {
            let text = |k: &str| e[k].as_str().unwrap().to_owned();
            assert_eq!(text("path"), "shop.py");
            assert!(e["cases"].as_u64() > Some(0), "{e}");
            assert!(!e["entries"].as_array().unwrap().is_empty(), "{e}");
            (text("function"), e["line"].as_u64().unwrap(), text("error"))
        })
        .collect();
    let expected = [
        (
            "shop.Order.label",
            13,
            "AttributeError: 'Order' object has no attribute 'missing'",
        ),
        (
            "shop.pay",
            30,
            "TypeError: fee() takes 2 positional arguments but 3 were given",
        ),
        ("shop.total", 35, "NameError: name 'sizes' is not defined"),
        (
            "shop.make",
            39,
            "TypeError: Order.__init__() got an unexpected keyword argument 'tax'",
        ),
        (
            "shop.saved",
            43,
            "AttributeError: module 'store' has no attribute 'keep'",
        ),
    ];
    let expected = expected.map(|(f, line, error)| (f.to_owned(), line, error.to_owned()));
    assert_eq!(found, expected);
}

/// Every report shows them before anything else it found.
#[test]
fn likely_errors_come_first_in_the_reports() {
    let before = "def fee(amount: int, rate: int) -> int:
    return amount * rate


def pay(amount: int) -> int:
    return fee(amount, 2)
";
    let after = before
        .replace("rate: int)", "rate: int, extra: int)")
        .replace("* rate", "* rate + extra");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let options = ["--base", "HEAD~1", "--comparison", "direct", "--explore"];
    let o = analyze(&repo, out.path(), &options);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let error = "TypeError: fee() missing 1 required positional argument: 'extra'";
    let first = |text: &str, before: &str| {
        let at = text.find(error).unwrap_or_else(|| panic!("{text}"));
        assert!(at < text.find(before).unwrap(), "{text}");
    };
    first(&String::from_utf8_lossy(&o.stdout), "Explore:");
    let read = |name: &str| std::fs::read_to_string(out.path().join(name)).unwrap();
    first(&read("summary.md"), "#### 1. ");
    first(&read("verify-prompt.md"), "## Findings");
    assert!(read("analysis.json").contains("\"likely_errors\": [\n"));
}

/// Docstrings, comments and annotations change nothing a run does, unless
/// code reads them.
#[test]
fn functions_with_the_same_code_are_not_run() {
    let before = "class Door:
    def shut(self):
        return 1


def told(n: int):
    \"\"\"One.\"\"\"
    return n


def closes(thing):
    \"\"\"One.\"\"\"
    thing.shut()
    return 1


def caller(n: int):
    return told(n)
";
    let after = before
        .replace("One.", "Two.")
        .replacen("return 1", "return 2", 1);
    let data = explore_files(&[("m.py", before, &after)]);
    let why = |entry: &str| {
        let e = exploration(&data, entry);
        assert_eq!(e["same_code"], true, "{e:#}");
        e["skipped"].as_str().unwrap().to_owned()
    };
    let same = "the code it runs is the same in both versions";
    assert_eq!(why("m.told"), same);
    assert_eq!(
        why("m.closes"),
        format!("{same}, unless it is given an object with the changed `shut` of m.Door")
    );
    let marked: Vec<&str> = data["changed_symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["same_code"] == true)
        .map(|c| c["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(marked, ["m.closes", "m.told"]);
    // Nothing is followed from a docstring.
    assert!(
        !data["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["entry"] == "m.caller"),
    );

    let read = |text: &str| format!("{text}\n\ndef shows(n: int):\n    return told.__doc__\n");
    let data = explore_files(&[("m.py", &read(before), &read(&after))]);
    let marked = data["changed_symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["same_code"] == true);
    assert!(!marked, "{}", data["changed_symbols"]);
}

/// Packages below other directories (`core/src/app/core`,
/// `web/src/app/web`) have the names the code imports them by, so the
/// calls between them are followed; the old names still work on the command
/// line and in scenarios.
#[test]
fn packages_below_other_directories_have_the_names_the_code_imports() {
    let repo = Repo::new();
    let rate = "def rate(n: int) -> int:\n    return n + 1\n\n\ndef apply(f, n: int) -> int:\n    return f(n)\n";
    repo.write("core/src/app/core/__init__.py", "");
    repo.write("core/src/app/core/rates.py", rate);
    repo.write("web/src/app/web/__init__.py", "");
    repo.write(
        "web/src/app/web/pages.py",
        "from app.core.rates import apply, rate\nfrom app.core import rates\n\n\ndef page(n: int) -> int:\n    return rate(n) * 2\n\n\ndef other(n: int) -> int:\n    return rates.rate(n)\n\n\ndef given(n: int) -> int:\n    return apply(rate, n)\n",
    );
    repo.write(
        "web/tests/test_pages.py",
        "from app.web.pages import page\n\n\ndef test_page():\n    assert page(1) == 4\n",
    );
    repo.commit("before");
    repo.write(
        "core/src/app/core/rates.py",
        &rate.replace("n + 1", "n + 2"),
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let common = ["--base", "HEAD~1", "--comparison", "direct", "--no-html"];
    let run = |extra: &[&str]| {
        let args: Vec<&str> = common.iter().chain(extra).copied().collect();
        let o = analyze(&repo, out.path(), &args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        report(out.path())
    };
    let r = run(&["--explore"]);
    assert_eq!(
        changed(&r),
        [("app.core.rates.rate".to_owned(), "MODIFIED".to_owned())]
    );
    let direct = callers(&r, "app.core.rates.rate", "DIRECT");
    for caller in ["app.web.pages.page", "app.web.pages.other"] {
        assert!(direct.contains(&caller.to_owned()), "{direct:?}");
    }
    for entry in ["page", "other", "given"] {
        let e = exploration(&r, &format!("app.web.pages.{entry}"));
        assert!(e["counts"]["output_changed"].as_u64().unwrap() > 0, "{e:#}");
    }
    // The files keep their paths, and the report says what was renamed.
    let nodes = &r["snapshots"]["after"]["nodes"];
    let node = nodes.as_array().unwrap().iter();
    let mut paths = node
        .filter(|n| n["symbol"] == "app.web.pages.page")
        .map(|n| n["source"]["path"].as_str().unwrap_or_default());
    assert!(paths.any(|p| p == "web/src/app/web/pages.py"), "{nodes}");
    let told = |r: &Value, code: &str| -> Vec<String> {
        let all = r["diagnostics"].as_array().unwrap().iter();
        all.filter(|d| d["code"] == code)
            .map(|d| d["message"].as_str().unwrap().to_owned())
            .collect()
    };
    let named = told(&r, "RD107");
    assert!(
        named.len() == 1 && named[0].contains("core/src/app") && named[0].contains("`app"),
        "{named:?}"
    );
    assert_eq!(told(&r, "RD106"), Vec::<String>::new());

    // The names by path are understood.
    let r = run(&["--symbol", "core.src.app.core.rates.rate"]);
    assert_eq!(changed(&r).len(), 1);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("s.json");
    let spec = serde_json::json!({
        "scenario_version": "0.1", "id": "s", "entry": "web.src.app.web.pages.page",
        "inputs": {"n": 1}, "stubs": {},
    });
    std::fs::write(&file, spec.to_string()).unwrap();
    let mut args = vec!["scenario-template", "--repo", repo.path().to_str().unwrap()];
    args.extend(["--base", "HEAD~1", "--entry", "web.src.app.web.pages.page"]);
    let o = Command::new(BIN).args(&args).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let template: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(template["entry"], "app.web.pages.page", "{template:#}");
    let r = run(&["--scenario", file.to_str().unwrap()]);
    let s = &r["scenario_runs"][0];
    assert_eq!(s["entry"], "app.web.pages.page", "{s:#}");
    assert_eq!(s["before"]["result"]["repr"], "4", "{s:#}");
    assert_eq!(s["after"]["result"]["repr"], "6", "{s:#}");
}

/// Two copies of a package below different directories: which one the code
/// means is not known, so nothing is renamed and the report says that
/// calls are missing.
#[test]
fn copies_of_a_package_are_named_as_missed() {
    let repo = Repo::new();
    let code = "def rate(n: int) -> int:\n    return n + 1\n";
    for dir in ["one", "two"] {
        repo.write(&format!("{dir}/lib/shop/__init__.py"), "");
        repo.write(&format!("{dir}/lib/shop/rates.py"), code);
    }
    repo.write(
        "tools/run.py",
        "from shop.rates import rate\n\n\ndef main(n: int) -> int:\n    return rate(n)\n",
    );
    repo.commit("before");
    repo.write("one/lib/shop/rates.py", &code.replace("+ 1", "+ 2"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let o = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--comparison", "direct", "--no-html"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = report(out.path());
    let all = r["diagnostics"].as_array().unwrap();
    let missed: Vec<&Value> = all.iter().filter(|d| d["code"] == "RD106").collect();
    assert_eq!(missed.len(), 1, "{all:?}");
    let text = missed[0]["message"].as_str().unwrap();
    assert!(
        text.contains("`shop`") && text.contains("one/lib") && text.contains("two/lib"),
        "{text}"
    );
    assert!(!all.iter().any(|d| d["code"] == "RD107"), "{all:?}");
}

/// A class as an input: `{"class": "pkg.module.Class"}`.
#[test]
fn a_scenario_takes_a_class_as_a_value() {
    let before = "class Shape:\n    sides = 3\n\n\nclass Box(Shape):\n    sides = 4\n\n\ndef sides(kind: type[Shape], n: int) -> int:\n    return kind.sides * n\n\n\ndef guarded(kinds, text):\n    try:\n        return int(text)\n    except kinds:\n        return 'bad'\n";
    let after = before.replace("kind.sides * n", "kind.sides + n");
    let out = explore_ok(before, &after);
    let entry = explored(out.path(), "m.sides");
    let kinds: Vec<&str> = (entry["dimensions"].as_array().unwrap().iter())
        .filter(|d| d["name"] == "kind")
        .flat_map(|d| d["values"].as_array().unwrap())
        .map(|v| v["json"].as_str().unwrap_or_default())
        .collect();
    assert!(
        kinds.contains(&r#"{"class":"m.Shape"}"#) && kinds.contains(&r#"{"class":"m.Box"}"#),
        "{kinds:?}"
    );
    let result = |entry: &str, inputs: Value| {
        let repo = scenario_repo(before, &after);
        let out = tempfile::tempdir().unwrap();
        let file = out.path().join("s.json");
        let spec = serde_json::json!({
            "scenario_version": "0.1", "id": "s", "entry": entry, "inputs": inputs, "stubs": {},
        });
        std::fs::write(&file, spec.to_string()).unwrap();
        let args = ["--base", "HEAD~1", "--comparison", "direct", "--no-html"];
        let args: Vec<&str> = (args.iter().copied())
            .chain(["--scenario", file.to_str().unwrap()])
            .collect();
        let o = analyze(&repo, &out.path().join("r"), &args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        report(&out.path().join("r"))["scenario_runs"][0]["after"]["result"]["repr"].clone()
    };
    let shape = serde_json::json!({"kind": {"class": "m.Box"}, "n": 2});
    assert_eq!(result("m.sides", shape), "6");
    let bad = serde_json::json!({"kinds": {"class": "builtins.ValueError"}, "text": "x"});
    assert_eq!(result("m.guarded", bad), "'bad'");
}

/// `from tools import flag` keeps what `flag` was at import when a function
/// of `tools` sets it later; `tools.flag` and an import after that see the
/// new value.
#[test]
fn imported_names_keep_their_first_value() {
    let repo = Repo::new();
    repo.write(
        "tools.py",
        "import os\n\n\ndef quiet():\n    return 'quiet'\n\n\ndef loud():\n    return 'loud'\n\n\nsay = None\nflag = 0\nbox = [1]\n\n\ndef enable():\n    global say, flag, box\n    say, flag = loud, 5\n    box = [2]\n\n\ndef disable():\n    global say, flag\n    say = quiet\n    flag += 1\n\n\nif os.environ.get('LOUD'):\n    enable()\nelse:\n    disable()\n",
    );
    let main = "import tools\nfrom tools import box, flag, say\n\n\ndef first():\n    tools.enable()\n    from tools import flag as late\n    return say(), flag, box, tools.say(), tools.flag, tools.box, late, 1\n\n\ndef changed():\n    box.append(3)\n    return tools.box, tools.say(), say(), 1\n";
    repo.write("m.py", main);
    repo.commit("before");
    repo.write("m.py", &main.replace(", 1\n", ", 2\n"));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let args = [
        "--base",
        "HEAD~1",
        "--comparison",
        "direct",
        "--no-html",
        "--explore",
    ];
    let o = analyze(&repo, out.path(), &args);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let r = report(out.path());
    for (entry, result) in [
        ("m.first", "('quiet', 1, [1], 'loud', 5, [2], 5, 2)"),
        ("m.changed", "([1, 3], 'quiet', 'quiet', 2)"),
    ] {
        let e = exploration(&r, entry);
        assert_eq!(e["cases"][0]["after"]["result"]["repr"], result, "{e:#}");
    }
}

/// Every `tests/pairs/*.txt` file holds a small project in two versions
/// (`=== base PATH`, `=== head PATH`) and the outcomes its functions show
/// (`=== expect`, `entry: outcome ...`; `same_code`: not run, because the
/// code is the same; `not_explored`: the change does not reach it).
#[test]
fn pairs_of_versions_show_the_expected_outcomes() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pairs");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    assert!(!files.is_empty());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut base: std::collections::BTreeMap<&str, String> = Default::default();
        let mut head = base.clone();
        let mut expected: Vec<(&str, Vec<&str>)> = Vec::new();
        // Before the first header: what the file is about.
        let mut part = ["", ""];
        for line in text.lines() {
            if let Some(header) = line.strip_prefix("=== ") {
                let mut words = header.split(' ');
                part = [words.next().unwrap(), words.next().unwrap_or("")];
                if part[0] != "expect" {
                    let side = if part[0] == "base" {
                        &mut base
                    } else {
                        &mut head
                    };
                    side.insert(part[1], String::new());
                }
                continue;
            }
            match part[0] {
                "base" => *base.get_mut(part[1]).unwrap() += &format!("{line}\n"),
                "head" => *head.get_mut(part[1]).unwrap() += &format!("{line}\n"),
                "expect" => {
                    let (entry, outcomes) = line.split_once(": ").unwrap();
                    expected.push((entry, outcomes.split(' ').collect()));
                }
                _ => {}
            }
        }
        let files: Vec<(&str, &str, &str)> = base
            .iter()
            .map(|(path, before)| {
                let after = head.get(path).unwrap_or(before);
                (*path, before.as_str(), after.as_str())
            })
            .collect();
        let data = explore_files(&files);
        for (entry, outcomes) in expected {
            if outcomes == ["not_explored"] {
                let mut all = data["explorations"].as_array().unwrap().iter();
                assert!(
                    !all.any(|e| e["entry"] == entry),
                    "{}: {entry}",
                    file.display()
                );
                continue;
            }
            let e = exploration(&data, entry);
            let mut shown: Vec<&str> = [
                "same",
                "same_error",
                "outside_changed",
                "output_changed",
                "branch_changed",
                "error_changed",
                "unknown",
            ]
            .into_iter()
            .filter(|k| e["counts"][k].as_u64().unwrap_or(0) > 0)
            .collect();
            if e["same_code"] == true {
                shown.push("same_code");
            }
            assert_eq!(shown, outcomes, "{}: {entry}: {e:#}", file.display());
        }
    }
}

/// The functions that read what a change sets at import, and their
/// callers, belong to its change set: the summary names their changed
/// results. What reads other names of the module is not run.
#[test]
fn readers_of_a_changed_constant_are_in_its_change_set() {
    let repo = Repo::new();
    repo.write("conf.py", "LIMIT = 3\nOTHER = 7\n");
    repo.write(
        "m.py",
        "import conf


def over(x: int):
    from conf import LIMIT

    return x > LIMIT


def label(x: int):
    return \"big\" if over(x) else \"small\"


def other(x: int):
    return x > conf.OTHER
",
    );
    repo.commit("before");
    repo.write("conf.py", "LIMIT = 4\nOTHER = 7\n");
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(
        &repo,
        out.path(),
        &["--base", "HEAD~1", "--explore", "--no-html"],
    );
    assert!(result.status.success());
    let data = report(out.path());
    for entry in ["m.over", "m.label"] {
        let e = exploration(&data, entry);
        assert!(e["counts"]["output_changed"].as_u64() > Some(0), "{e:#}");
    }
    let entries = data["explorations"].as_array().unwrap();
    assert!(!entries.iter().any(|e| e["entry"] == "m.other"));
    let sets = data["change_sets"].as_array().unwrap();
    assert_eq!(sets.len(), 1);
    assert_eq!(
        sets[0]["scope_functions"],
        serde_json::json!(["conf", "m.label", "m.over"])
    );
    let summary = std::fs::read_to_string(out.path().join("summary.md")).unwrap();
    assert!(summary.contains("`m.over`: output changed in"), "{summary}");
    assert!(
        summary.contains("`m.label`: output changed in"),
        "{summary}"
    );
}

/// A parameter whose default value changed is left out of some cases.
#[test]
fn a_changed_default_value_is_left_out_of_some_cases() {
    let before = "def fetch(url: str, timeout: int = 10):\n    return (url, timeout)\n";
    let after = before.replace("10", "30");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.fetch");
    let cases = e["cases"].as_array().unwrap();
    let without = cases
        .iter()
        .filter(|c| c["inputs"].get("timeout").is_none())
        .count();
    assert!(without > 0 && without * 2 < cases.len(), "{e:#}");
    assert_eq!(e["counts"]["output_changed"], without);
    assert_eq!(
        e["notes"][0],
        format!("the default value of 'timeout' changed: the first {without} case(s) leave it out")
    );
}

/// Every `tests/values/*.txt` file holds a small project (`=== file PATH`,
/// NNN is 1 in the old version and 2 in the new one) and what CPython gives
/// for calls of its functions in both (`=== values`, written by
/// `scripts/values-expect.py`): Explore shows the same.
#[test]
fn values_are_those_of_cpython() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/values");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    assert!(!names.is_empty());
    let mut wrong = Vec::new();
    for name in names {
        let text = std::fs::read_to_string(&name).unwrap();
        let (project, values) = text.split_once("=== values\n").unwrap();
        let files: Vec<(&str, String, String)> = project
            .split("=== file ")
            .skip(1)
            .map(|part| {
                let (path, code) = part.split_once('\n').unwrap();
                (path, code.replace("NNN", "1"), code.replace("NNN", "2"))
            })
            .collect();
        let files: Vec<(&str, &str, &str)> = files
            .iter()
            .map(|(p, b, a)| (*p, b.as_str(), a.as_str()))
            .collect();
        let data = explore_files(&files);
        let lines: Vec<&str> = values.lines().collect();
        for call in lines.chunks(3) {
            let (entry, args) = call[0].strip_suffix(')').unwrap().split_once('(').unwrap();
            let e = exploration(&data, entry);
            let shown: Vec<[String; 2]> = e["cases"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| {
                    c["inputs"]
                        .as_object()
                        .unwrap()
                        .values()
                        .map(|v| v["repr"].as_str().unwrap())
                        .collect::<Vec<_>>()
                        .join(", ")
                        == args
                })
                .map(|c| {
                    ["before", "after"].map(|side| {
                        let r = &c[side];
                        match r["status"].as_str().unwrap() {
                            "VALUE" => r["result"]["repr"].as_str().unwrap().to_owned(),
                            "ERROR" => format!("raises {}", r["reason"].as_str().unwrap()),
                            other => format!("{other}: {}", r["reason"]),
                        }
                    })
                })
                .collect();
            let expected = [
                call[1].strip_prefix("  before: ").unwrap().to_owned(),
                call[2].strip_prefix("  after: ").unwrap().to_owned(),
            ];
            if shown.is_empty() || shown.iter().any(|s| *s != expected) {
                wrong.push(format!(
                    "{}: {}\n  expected {expected:?}\n  shown    {shown:?}",
                    name.file_name().unwrap().display(),
                    call[0]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `mask = data > limit` with `mask.any()` after it: an array, whose
/// comparison is no yes/no question; one only branched on stays one.
#[test]
fn comparisons_used_as_objects_are_no_questions() {
    let before = "import numpy as np


def keep(scores: list, limit: int):
    data = np.asarray(scores)
    mask = (data > limit) & (data != 0)
    if mask.any():
        return data[mask].sum()
    return 0


def count(scores: list):
    return (~(np.asarray(scores) == 0)).sum() + 1


def size(scores: list):
    big = np.asarray(scores).max() > 3
    return 'big' if big else 'small'
";
    let after = before
        .replace("data > limit", "data >= limit")
        .replace("+ 1", "+ 2")
        .replace("'small'", "'tiny'");
    let data = explore_files(&[("m.py", before, &after)]);
    for entry in ["m.keep", "m.count", "m.size"] {
        let e = exploration(&data, entry);
        let counts = &e["counts"];
        assert_eq!(counts["unknown"], 0, "{entry}: {counts}");
        assert_eq!(counts["same_error"], 0, "{entry}: {counts}");
        let differs = |k: &str| counts[k].as_u64().unwrap_or_default();
        assert!(
            differs("output_changed") + differs("outside_changed") > 0,
            "{entry}: {counts}"
        );
        // Only what is branched on is asked.
        for d in e["dimensions"].as_array().unwrap() {
            let name = d["name"].as_str().unwrap();
            assert!(
                !name.starts_with('?') || entry == "m.size" || name.contains(".any()"),
                "{entry}: {name}"
            );
        }
    }
}

/// Every made-up `spec` stops at a key it does not have; one that stands for
/// any value comes to the change.
#[test]
fn inputs_that_stand_for_any_value_reach_the_change() {
    let before = "def run(spec, tools):
    first, second = spec['pair']
    tool = tools[second]
    label = tool.label.strip()
    return tool.start(first, label, 1)
";
    let after = before.replace("label, 1", "label, 2");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.run");
    assert!(e["changed_lines"]["ran"].as_u64() > Some(0), "{e}");
    assert!(e["counts"]["outside_changed"].as_u64() > Some(0), "{e}");
    let notes = e["notes"].to_string();
    assert!(
        notes.contains("with inputs that stand for any value did"),
        "{notes}"
    );
}

/// A changed line some cases came to does not stop the search for another.
#[test]
fn changed_lines_only_some_cases_missed_are_reached_too() {
    let before = "def run(spec, level: int):
    level = level + 1
    if level > 3:
        first, second = spec['pair' + str(level)]
        return second.start(first, level, 1)
    return level
";
    let after = before
        .replace("level + 1", "level + 2")
        .replace("level, 1", "level, 2");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.run");
    let lines = &e["changed_lines"];
    assert_eq!(lines["ran"], lines["statements"], "{lines}");
    let notes = e["notes"].to_string();
    assert!(
        notes.contains("no made-up input came to some of the changed lines"),
        "{notes}"
    );
}

/// The cases of `e` whose stub `question` makes an outside call raise, as
/// "status or result" of both versions.
fn raised_cases(e: &Value, question: &str) -> Vec<[String; 2]> {
    let side = |r: &Value| match r["status"].as_str() {
        Some("VALUE") => r["result"]["repr"].as_str().unwrap_or_default().to_owned(),
        _ => r["reason"].as_str().unwrap_or_default().to_owned(),
    };
    (e["cases"].as_array().unwrap().iter())
        .filter(|c| c["stubs"][question]["repr"] == "True")
        .map(|c| [side(&c["before"]), side(&c["after"])])
        .collect()
}

#[test]
fn an_exception_only_one_version_catches_is_raised_by_the_outside_call() {
    let before = "import requests

def fetch(url: str):
    try:
        return requests.get(url).text
    except requests.ConnectionError:
        return None
";
    let after = before.replace(
        "except requests.ConnectionError",
        "except (requests.ConnectionError, requests.Timeout)",
    );
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.fetch");
    let lines = &e["changed_lines"];
    assert_eq!(lines["ran"], lines["statements"], "{e}");
    let cases = raised_cases(&e, "?requests.get()#1 raises requests.Timeout");
    assert!(!cases.is_empty(), "{e}");
    for [before, after] in cases {
        assert!(before.starts_with("requests.Timeout"), "{before}");
        assert!(after.contains("None"), "{after}");
    }
    // Both catch the other one.
    for [before, after] in raised_cases(&e, "?requests.get()#1 raises requests.ConnectionError") {
        assert_eq!(before, after);
    }
    let changed = (e["cases"].as_array().unwrap().iter()).find(|c| c["output_changed"] == true);
    if let Some(case) = changed {
        assert_eq!(case["confidence"], "medium", "{case}");
    }
}

#[test]
fn what_a_changed_except_clause_does_with_the_exception_is_compared() {
    let before = "def load(path: str, reply):
    try:
        data = reply.json()
        with open(path) as f:
            return f.read(), data
    except ValueError as e:
        return f'bad reply: {e}'
    except OSError as e:
        return f'cannot read {path}: {e.strerror}'
";
    let after = before
        .replace("bad reply", "no JSON")
        .replace("{e.strerror}", "{e}");
    let data = explore_files(&[("m.py", before, &after)]);
    let e = exploration(&data, "m.load");
    let lines = &e["changed_lines"];
    assert_eq!(lines["ran"], lines["statements"], "{e}");
    let of = |question: &str| {
        let cases = raised_cases(&e, question);
        assert!(!cases.is_empty(), "{question}: {e}");
        cases
    };
    for [before, after] in of("?reply.json()#1 raises ValueError") {
        assert!(before.contains("bad reply: "), "{before}");
        assert!(after.contains("no JSON: "), "{after}");
    }
    for [before, after] in of("?open()#1 raises OSError") {
        assert!(!before.contains("[Errno "), "{before}");
        assert!(after.contains("[Errno "), "{after}");
    }
    let notes = e["notes"].to_string();
    assert!(notes.contains("`except` clause was not reached"), "{notes}");
}

/// A scenario file can make an outside call raise, and names version 1.0
/// of the format (or 0.1, which is the same).
#[test]
fn a_scenario_makes_an_outside_call_raise() {
    let before = "import os\n\ndef size(path):\n    try:\n        return os.stat(path)['st_size']\n    except FileNotFoundError as e:\n        return e.filename\n";
    let after = before.replace("return e.filename", "return -1");
    let repo = scenario_repo(before, &after);
    let out = tempfile::tempdir().unwrap();
    let write = |id: &str, version: &str, question: &str| {
        write_scenario(
            out.path(),
            &format!("{id}.json"),
            &serde_json::json!({"scenario_version": version, "id": id, "entry": "m.size", "inputs": {"path": "x"}, "stubs": {question: true}}),
        )
    };
    let files = [
        write("gone", "1.0", "?os.stat()#1 raises FileNotFoundError"),
        write("denied", "0.1", "?os.stat()#1 raises PermissionError"),
    ];
    let (_, r) = run_scenarios(&repo, &out.path().join("report"), &files);
    let runs = r["scenario_runs"].as_array().unwrap();
    let of = |id: &str| runs.iter().find(|r| r["scenario_id"] == id).unwrap();
    assert_eq!(of("gone")["after"]["result"]["repr"], "-1", "{r}");
    for side in ["before", "after"] {
        assert_eq!(of("denied")[side]["status"], "ERROR", "{r}");
        let reason = of("denied")[side]["reason"].as_str().unwrap();
        assert!(reason.starts_with("PermissionError"), "{reason}");
    }
}

/// A virtual environment and `node_modules` in the repository are not the
/// project's code: they are left out, and the report says so.
#[test]
fn installed_packages_in_the_repository_are_left_out() {
    let repo = Repo::new();
    let site = "tools/env/lib/python3.13/site-packages";
    repo.write("tools/env/pyvenv.cfg", "version = 3.13.1\n");
    repo.write(
        &format!("{site}/req/__init__.py"),
        "def get(x):\n    return x\n",
    );
    repo.write("tools/env/bin/run.py", "import app\n\napp.price(1)\n");
    repo.write(
        "web/node_modules/gyp/make.py",
        "def price(x):\n    return x\n",
    );
    repo.write(
        "app.py",
        "import req\n\n\ndef price(x: int):\n    return x + 1\n",
    );
    repo.commit("before");
    repo.write(
        "app.py",
        "import req\n\n\ndef price(x: int):\n    return x + 2\n",
    );
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let run = |name: &str, extra: &[&str]| {
        let dir = out.path().join(name);
        let result = analyze(&repo, &dir, &[&["--no-html"], extra].concat());
        let text = String::from_utf8_lossy(&result.stderr).into_owned();
        assert!(result.status.success(), "{text}");
        report(&dir)
    };
    let r = run("commit", &["--base", "HEAD~1"]);
    assert_eq!(
        r["completeness"]["after"]["python_files"], 1,
        "{:#}",
        r["completeness"]
    );
    let mut left: Vec<(&str, &str)> = (r["diagnostics"].as_array().unwrap().iter())
        .filter(|d| d["code"] == "RD002" && d["snapshot"] == "after")
        .map(|d| (d["path"].as_str().unwrap(), d["message"].as_str().unwrap()))
        .collect();
    left.sort();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(
        left[0].0 == "tools/env" && left[0].1.contains("(2 Python file(s))"),
        "{left:?}"
    );
    assert!(left[1].0 == "web/node_modules", "{left:?}");
    assert_eq!(r["completeness"]["static_status"], "complete");
    let notes = r["completeness"]["notes"].to_string();
    assert!(
        notes.contains("installed packages in the repository are not analyzed"),
        "{notes}"
    );

    // A patch may change what is installed; the project's part is analyzed.
    repo.write(
        &format!("{site}/req/__init__.py"),
        "def get(x):\n    return x + 1\n",
    );
    repo.write(&format!("{site}/more.py"), "X = 1\n");
    repo.write(
        "app.py",
        "import req\n\n\ndef price(x: int):\n    return x + 3\n",
    );
    repo.commit("both");
    let patch = out.path().join("both.patch");
    std::fs::write(&patch, repo.git(&["diff", "HEAD~1", "HEAD"]) + "\n").unwrap();
    let patched = run(
        "patch",
        &["--base", "HEAD~1", "--patch", patch.to_str().unwrap()],
    );
    for r in [run("both", &["--base", "HEAD~1"]), patched] {
        assert_eq!(r["changed_symbols"].as_array().unwrap().len(), 1);
        assert_eq!(r["completeness"]["static_status"], "partial");
        let reasons = r["completeness"]["reasons"].to_string();
        assert!(
            reasons.contains("1 Python file(s) of installed packages"),
            "{reasons}"
        );
    }

    // Named as the source root, the directory is what is analyzed.
    let r = run("root", &["--base", "HEAD~1", "--source-root", site]);
    let changed = r["changed_symbols"].to_string();
    assert!(changed.contains("req.get"), "{changed}");
}

/// A decorator that keeps the class and gives it back does not make each
/// decorated name every decorated class.
#[test]
fn decorated_classes_stay_apart() {
    let repo = Repo::new();
    let text = |size: usize| {
        let mut text = String::from(
            "import inspect


class Meta(type):
    def register(cls, given=None, *, same=None):
        def keep(given):
            if not inspect.isclass(given):
                raise ValueError(given)
            cls.known.append((given, same))
            return given

        if given:
            return keep(given)
        return keep


class Engine(metaclass=Meta):
    known = []


class Base:
    def size(self, x: int):
        return x


class Part:
    pass
",
        );
        for i in 0..12 {
            let bases = match i {
                0 | 1 => "Base".to_owned(),
                _ => format!("C{}, D{}", i - 1, i - 2),
            };
            let n = if i == 9 { size } else { i };
            text += &format!(
                "

@Engine.register(same=[{i}])
class C{i}({bases}):
    def size(self, x: int):
        return super().size(x) + {n}


@Engine.register
class D{i}(Part):
    pass
"
            );
        }
        text + "

def use(x: int):
    return C9().size(x)


def other(x: int):
    return C5().size(x)
"
    };
    repo.write("m.py", &text(9));
    repo.commit("before");
    repo.write("m.py", &text(10));
    repo.commit("after");
    let out = tempfile::tempdir().unwrap();
    let result = analyze(&repo, out.path(), &["--base", "HEAD~1", "--no-html"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let r = report(out.path());
    let callers: Vec<&str> = (r["impacts"][0]["callers"].as_array())
        .expect("callers")
        .iter()
        .map(|c| c["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(
        callers,
        ["m.C10.size", "m.use", "m.C11.size"],
        "{:#}",
        r["impacts"][0]
    );
}
