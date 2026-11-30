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
    analyze(&repo, &a, &["--base", "HEAD~1", "--comparison", "direct"]);
    analyze(&repo, &b, &["--base", "HEAD~1", "--comparison", "direct"]);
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
    assert_eq!(r["completeness"]["static_status"], "partial");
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
    let src = "COUNT = 0\n\n\nclass Cart:\n    def subtotal(self, n):\n        return n * 10\n\n    def total(self, n):\n        s = self.subtotal(n)\n        return s + 1\n\n    def store(self, n):\n        self.cached = self.subtotal(n)\n\n\ndef ignore():\n    cart = Cart()\n    cart.subtotal(1)\n    return 0\n\n\ndef ignore_global():\n    global COUNT\n    cart = Cart()\n    cart.subtotal(1)\n    COUNT = COUNT + 1\n";
    repo.write("m.py", src);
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
    // store writes the value to an attribute: the value is used (PROVEN), and the
    // write itself is a possible effect that is not tracked further (RD401).
    assert_eq!(value_flow(&r, "m.Cart.subtotal", "m.Cart.store"), "PROVEN");
    assert!(
        r["diagnostics"].as_array().unwrap().iter().any(
            |d| d["code"] == "RD401" && d["message"].as_str().unwrap().contains("m.Cart.store")
        )
    );
    // Fully modeled and the result is ignored: NONE. Not fully modeled: UNKNOWN.
    assert_eq!(value_flow(&r, "m.Cart.subtotal", "m.ignore"), "NONE");
    assert_eq!(
        value_flow(&r, "m.Cart.subtotal", "m.ignore_global"),
        "UNKNOWN"
    );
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
