//! End-to-end tests of `ripplediff analyze` on hostile or unusual input.
//! Only synthetic fixtures are analyzed.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_ripplediff");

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
        git_in(self.path(), args)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "protocol.file.allow=always",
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

const BEFORE: &str = "def f(x):\n    return x\n\n\ndef g(y):\n    return f(y) + 1\n";

/// `m.py` whose `f` returns `expr`, with an unchanged caller.
fn module(expr: &str) -> String {
    format!("def f(x):\n    return {expr}\n\n\ndef g(y):\n    return f(y) + 1\n")
}

/// Two commits of `m.py`: `BEFORE`, then `after`.
fn two_commits(after: &str) -> Repo {
    let repo = Repo::new();
    repo.write("m.py", BEFORE);
    repo.commit("before");
    repo.write("m.py", after);
    repo.commit("after");
    repo
}

fn analyze_in(repo: &Path, out: &Path, extra: &[&str]) -> Output {
    Command::new(BIN)
        .args(["analyze", "--base", "HEAD~1", "--repo"])
        .arg(repo)
        .arg("--out")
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

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn diagnostics<'a>(report: &'a Value, code: &str) -> Vec<&'a Value> {
    report["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .iter()
        .filter(|d| d["code"] == code)
        .collect()
}

/// The run finished, wrote its reports and counted `m.py` (after) as a file
/// that could not be parsed.
fn assert_skipped_as_unparsed(res: &Output, out: &Path, what: &str) {
    assert_eq!(res.status.code(), Some(0), "{what}: {}", text(&res.stderr));
    let stdout = text(&res.stdout);
    assert!(
        stdout.contains("1 Python file(s) changed by this comparison could not be analyzed"),
        "{what}: {stdout}"
    );
    let report = report(out);
    let skipped = diagnostics(&report, "RD103");
    assert_eq!(skipped.len(), 1, "{what}: {:?}", report["diagnostics"]);
    assert_eq!(skipped[0]["path"], "m.py", "{what}");
    assert_eq!(skipped[0]["snapshot"], "after", "{what}");
    assert_eq!(report["completeness"]["static_status"], "partial", "{what}");
    assert_eq!(
        report["completeness"]["after"]["parse_failures"], 1,
        "{what}"
    );
    assert!(out.join("report.html").is_file(), "{what}");
    assert!(out.join("summary.md").is_file(), "{what}");
}

/// Sources under the 2 MB file limit whose nesting overflowed the stack: in
/// the parser (brackets, prefix operators) or in the first pass over the
/// tree (operator and attribute chains, which the parser reads in a loop).
fn deep_expressions() -> Vec<(&'static str, String)> {
    vec![
        (
            "parentheses",
            format!("{}x{}", "(".repeat(100_000), ")".repeat(100_000)),
        ),
        ("binary operators", format!("{}1", "x + ".repeat(200_000))),
        (
            "lists",
            format!("{}x{}", "[".repeat(50_000), "]".repeat(50_000)),
        ),
        ("attributes", format!("x{}", ".real".repeat(100_000))),
        ("unary operators", format!("{}x", "-".repeat(100_000))),
        // Text the parser rejects, after recursing just as deep.
        ("unclosed brackets", format!("{}x", "(".repeat(100_000))),
        (
            "lambdas without a body",
            "lambda\n    x = ".repeat(50_000) + "0",
        ),
    ]
}

#[test]
fn deeply_nested_source_is_skipped_as_unparsed() {
    let dir = tempfile::tempdir().unwrap();
    for (i, (shape, expr)) in deep_expressions().into_iter().enumerate() {
        let repo = two_commits(&module(&expr));
        for (mode, extra) in [("static", &[][..]), ("explore", &["--explore"][..])] {
            let out = dir.path().join(format!("out-{i}-{mode}"));
            let res = analyze_in(repo.path(), &out, extra);
            assert_skipped_as_unparsed(&res, &out, &format!("{shape} ({mode})"));
        }
    }
}

#[test]
fn a_deeply_nested_string_annotation_is_not_parsed() {
    // The file itself is flat: the nesting is inside one string token, which
    // Explore would parse to learn the type of `x`.
    let n = 400_000;
    let after = format!(
        "def f(x: \"{}int{}\"):\n    return x + 2\n\n\ndef g(y):\n    return f(y) + 1\n",
        "(".repeat(n),
        ")".repeat(n)
    );
    let repo = two_commits(&after);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let res = analyze_in(repo.path(), &out, &["--explore"]);
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    let report = report(&out);
    assert_eq!(report["completeness"]["after"]["parse_failures"], 0);
    let changed: Vec<&str> = report["changed_symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["symbol"].as_str())
        .collect();
    assert_eq!(changed, ["m.f"]);
}

#[test]
fn nesting_that_python_accepts_is_analyzed() {
    // 100 nested parentheses: CPython's own limit is 200.
    let expr = format!("{}x + 1{}", "(".repeat(100), ")".repeat(100));
    let repo = two_commits(&module(&expr));
    let dir = tempfile::tempdir().unwrap();
    for (mode, extra) in [("static", &[][..]), ("explore", &["--explore"][..])] {
        let out = dir.path().join(mode);
        let res = analyze_in(repo.path(), &out, extra);
        assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
        let report = report(&out);
        assert_eq!(report["completeness"]["static_status"], "complete");
        assert_eq!(report["completeness"]["after"]["parse_failures"], 0);
        assert!(diagnostics(&report, "RD103").is_empty());
        let changed: Vec<&str> = report["changed_symbols"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c["symbol"].as_str())
            .collect();
        assert_eq!(changed, ["m.f"]);
        if mode == "explore" {
            let explored = report["explorations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["entry"] == "m.f")
                .expect("m.f explored");
            assert!(explored["counts"]["output_changed"].as_u64().unwrap() > 0);
        }
    }
}

#[test]
fn a_recursive_function_with_nested_calls_is_explored() {
    // Every simulated call of `f` nests 40 argument levels before the next
    // one starts, down to the evaluator's depth limit: more stack than a
    // main thread has.
    let expr = format!("{}x{}", "f(".repeat(40), ")".repeat(40));
    let repo = two_commits(&module(&expr));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let res = analyze_in(repo.path(), &out, &["--explore"]);
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    let report = report(&out);
    assert!(diagnostics(&report, "RD103").is_empty());
    assert!(
        report["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["entry"] == "m.f" && e["skipped"].is_null())
    );
}

#[test]
fn a_deep_file_outside_the_source_root_is_not_parsed_for_samples() {
    // `--explore` reads the whole snapshot for inputs the repository passes
    // to `f`, also files that the analysis itself leaves alone.
    let repo = Repo::new();
    repo.write("src/m.py", BEFORE);
    repo.commit("before");
    repo.write("src/m.py", &module("x + 1"));
    repo.write(
        "tests/test_m.py",
        &format!("f({}1{})\n", "(".repeat(100_000), ")".repeat(100_000)),
    );
    repo.commit("after");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let res = analyze_in(repo.path(), &out, &["--source-root", "src", "--explore"]);
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    let report = report(&out);
    assert_eq!(report["completeness"]["static_status"], "complete");
    assert!(
        report["explorations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["entry"] == "m.f" && e["skipped"].is_null())
    );
}

#[test]
fn a_deep_module_is_kept_from_the_call_graph_engine() {
    // `m` imports and calls the skipped module: the call graph engine
    // resolves imports from the snapshot itself.
    let repo = Repo::new();
    let caller = |n: u32| format!("import deep\n\n\ndef f(x):\n    return deep.h(x) + {n}\n");
    let deep = format!("def h(x):\n    return {}1\n", "x + ".repeat(5_000));
    repo.write("m.py", &caller(1));
    repo.write("deep.py", &deep);
    repo.commit("before");
    repo.write("m.py", &caller(2));
    repo.commit("after");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let res = analyze_in(repo.path(), &out, &["--explore"]);
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    let report = report(&out);
    let skipped = diagnostics(&report, "RD103");
    assert_eq!(skipped.len(), 2, "{:?}", report["diagnostics"]);
    assert!(skipped.iter().all(|d| d["path"] == "deep.py"));
    // No call site of a module that was not indexed.
    assert!(diagnostics(&report, "RD302").is_empty());
    assert_eq!(report["completeness"]["before"]["parse_failures"], 1);
    assert_eq!(report["completeness"]["after"]["parse_failures"], 1);
}

/// Whether `object` is in the local store of `repo`, without fetching it.
#[cfg(unix)]
fn has_object(repo: &Path, object: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "-e", object])
        .env("GIT_NO_LAZY_FETCH", "1")
        .output()
        .expect("git")
        .status
        .success()
}

#[cfg(unix)]
#[test]
fn a_partial_clone_is_not_completed_from_its_remote() {
    let origin = two_commits(&module("x + 1"));
    origin.git(&["config", "uploadpack.allowFilter", "true"]);
    let dir = tempfile::tempdir().unwrap();
    let clone = dir.path().join("clone");
    // Commits and trees only: file contents are fetched when first read.
    git_in(
        dir.path(),
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            "--no-checkout",
            &format!("file://{}", origin.path().display()),
            "clone",
        ],
    );
    let blob = git_in(&clone, &["rev-parse", "HEAD:m.py"]);
    assert!(!has_object(&clone, &blob), "the clone is not partial");

    let out = dir.path().join("out");
    let res = analyze_in(&clone, &out, &[]);
    assert_eq!(res.status.code(), Some(2), "{}", text(&res.stdout));
    let stderr = text(&res.stderr);
    assert!(
        stderr.contains("is not complete in this repository"),
        "{stderr}"
    );
    assert!(stderr.contains("never fetches"), "{stderr}");
    assert!(
        stderr.contains("git fetch --refetch --no-filter origin"),
        "{stderr}"
    );
    assert!(!has_object(&clone, &blob), "the analysis fetched the file");
    assert!(!out.join("analysis.json").exists());

    // The fetch that the message names completes the clone.
    git_in(
        &clone,
        &["fetch", "-q", "--refetch", "--no-filter", "origin"],
    );
    let res = analyze_in(&clone, &out, &[]);
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    assert_eq!(report(&out)["changed_symbols"][0]["symbol"], "m.f");
}

#[cfg(unix)]
#[test]
fn a_file_missing_from_the_object_store_is_an_input_error() {
    let repo = two_commits(&module("x + 1"));
    let blob = repo.git(&["rev-parse", "HEAD:m.py"]);
    let (fan_out, name) = blob.split_at(2);
    std::fs::remove_file(repo.path().join(".git/objects").join(fan_out).join(name))
        .expect("a new commit is stored as loose objects");
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let res = analyze_in(repo.path(), &out, &[]);
    assert_eq!(res.status.code(), Some(2), "{}", text(&res.stdout));
    let stderr = text(&res.stderr);
    assert!(
        stderr.contains(&format!("the content of m.py (object {blob}) is missing")),
        "{stderr}"
    );
    assert!(stderr.contains("never fetches"), "{stderr}");
    assert!(!out.join("analysis.json").exists());
}

/// `analyze` while Git treats every repository as owned by another user, as
/// it does for a checkout mounted into a container.
#[cfg(unix)]
fn analyze_as_other_owner(repo: &Path, out: &Path) -> Output {
    Command::new(BIN)
        .args(["analyze", "--base", "HEAD~1", "--repo"])
        .arg(repo)
        .arg("--out")
        .arg(out)
        .env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")
        .output()
        .expect("run ripplediff")
}

#[cfg(unix)]
#[test]
fn a_repository_of_another_owner_is_read_when_it_is_named() {
    let repo = Repo::new();
    repo.write("pkg/m.py", BEFORE);
    repo.commit("before");
    repo.write("pkg/m.py", &module("x + 1"));
    repo.commit("after");
    let dir = tempfile::tempdir().unwrap();

    let out = dir.path().join("named");
    let res = analyze_as_other_owner(repo.path(), &out);
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    assert_eq!(report(&out)["changed_symbols"][0]["symbol"], "pkg.m.f");

    // Through a symbolic link: Git compares real paths.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(repo.path(), &link).unwrap();
    let res = analyze_as_other_owner(&link, &dir.path().join("linked"));
    assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));

    // A directory inside it: the repository above was not named.
    let out = dir.path().join("inside");
    let res = analyze_as_other_owner(&repo.path().join("pkg"), &out);
    assert_eq!(res.status.code(), Some(2));
    let stderr = text(&res.stderr);
    assert!(stderr.contains("another user owns"), "{stderr}");
    assert!(stderr.contains("top-level directory"), "{stderr}");
    // Git's own advice does not apply: the global configuration is not read.
    assert!(!stderr.contains("git config --global"), "{stderr}");
    assert!(!out.join("analysis.json").exists());
}

#[cfg(unix)]
#[test]
fn links_planted_in_the_output_directory_are_not_written_through() {
    let repo = two_commits(&module("x + 1"));
    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim");
    std::fs::write(&victim, "keep").unwrap();
    // Under a report name, under the name of a left-over temporary file,
    // and pointing at a file that does not exist yet.
    for (i, (name, target)) in [
        ("analysis.json", "victim"),
        ("report.html", "victim"),
        ("summary.md", "victim"),
        ("verify-prompt.md", "victim"),
        (".ripplediff-tmp-1", "victim"),
        ("analysis.json", "created"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.path().join(format!("out-{i}"));
        std::fs::create_dir(&out).unwrap();
        std::os::unix::fs::symlink(dir.path().join(target), out.join(name)).unwrap();
        let res = analyze_in(repo.path(), &out, &[]);
        assert_eq!(res.status.code(), Some(2), "{name}: {}", text(&res.stdout));
        let stderr = text(&res.stderr);
        assert!(
            stderr.contains(&format!("{name}, which is not a regular file")),
            "{stderr}"
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep", "{name}");
        assert!(!dir.path().join("created").exists(), "{name}");
        assert!(out.join(name).symlink_metadata().unwrap().is_symlink());
    }

    // A directory that holds earlier reports is still reused.
    let out = dir.path().join("reused");
    for _ in 0..2 {
        let res = analyze_in(repo.path(), &out, &[]);
        assert_eq!(res.status.code(), Some(0), "{}", text(&res.stderr));
    }
    let mut names: Vec<String> = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "analysis.json",
            "report.html",
            "summary.md",
            "verify-prompt.md"
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_scenario_template_is_not_written_through_a_link() {
    let repo = two_commits(&module("x + 1"));
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("scenario.json");
    // `exists` is false for a link to a missing file.
    std::os::unix::fs::symlink(dir.path().join("created"), &link).unwrap();
    let res = Command::new(BIN)
        .args(["scenario-template", "--base", "HEAD~1", "--entry", "m.f"])
        .arg("--repo")
        .arg(repo.path())
        .arg("--out")
        .arg(&link)
        .output()
        .expect("run ripplediff");
    assert_ne!(res.status.code(), Some(0), "{}", text(&res.stdout));
    assert!(!dir.path().join("created").exists());
}
