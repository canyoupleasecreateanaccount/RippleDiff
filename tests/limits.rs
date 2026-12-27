//! Resource limits of the evaluator. The analyzed code is not trusted: a
//! function may build values that cannot be copied, compared or printed in
//! reasonable time or memory, or ask for a string of ten gigabytes. Such a
//! run ends as UNKNOWN with a reason (or keeps its value when the hostile
//! part does not reach the result); it never takes the analysis down.
//!
//! Before its limit existed, each case here ran for minutes, used all
//! memory or crashed. A run is given a time and (on Unix) a memory limit,
//! so a missing limit fails the test instead of the machine.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_ripplediff");

/// Longest one analysis may take. The slowest case needs a fraction of a
/// second; without its limit it would not end at all.
const TIME_LIMIT: Duration = Duration::from_secs(30);

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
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
}

/// A repository whose module `m` has one function per body: `f0`, `f1`...
/// take `x`; before the change each returns `x`.
fn repo(imports: &str, bodies: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    let module = |body_of: &dyn Fn(usize) -> String| {
        let mut text = format!("{imports}\n");
        for i in 0..bodies.len() {
            text.push_str(&format!("\n\ndef f{i}(x):\n{}\n", body_of(i)));
        }
        text
    };
    for (message, text) in [
        ("before", module(&|_| "    return x".to_owned())),
        ("after", module(&|i| bodies[i].to_owned())),
    ] {
        std::fs::write(dir.path().join("m.py"), text).expect("write");
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", message]);
    }
    dir
}

/// `ripplediff analyze` on `repo` with a limit on time and memory; the
/// report it wrote.
fn analyze(repo: &Path, extra: &[String]) -> Value {
    let out = tempfile::tempdir().expect("tempdir");
    let mut args: Vec<String> = vec![
        "analyze".into(),
        "--repo".into(),
        repo.to_str().expect("utf8").into(),
        "--out".into(),
        out.path().join("r").to_str().expect("utf8").into(),
        "--base".into(),
        "HEAD~1".into(),
        "--comparison".into(),
        "direct".into(),
        "--no-html".into(),
    ];
    args.extend(extra.iter().cloned());
    // 4 GB of address space: far more than any case needs.
    let mut command = if cfg!(unix) {
        let mut c = Command::new("sh");
        c.args(["-c", "ulimit -v 4000000; exec \"$0\" \"$@\"", BIN]);
        c
    } else {
        Command::new(BIN)
    };
    let mut child = command
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run ripplediff");
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if start.elapsed() > TIME_LIMIT {
            child.kill().expect("kill");
            panic!("the analysis did not end within {TIME_LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        use std::io::Read;
        pipe.read_to_string(&mut stderr).expect("stderr");
    }
    assert_eq!(status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    let text = std::fs::read_to_string(out.path().join("r/analysis.json")).expect("analysis.json");
    serde_json::from_str(&text).expect("json")
}

/// One scenario run per body, each with `x = 1` (see [`repo`]).
fn runs(imports: &str, bodies: &[&str]) -> Vec<Value> {
    let repo = repo(imports, bodies);
    let scenarios = tempfile::tempdir().expect("tempdir");
    let mut extra = Vec::new();
    for i in 0..bodies.len() {
        let path = scenarios.path().join(format!("f{i}.json"));
        let spec = serde_json::json!({
            "scenario_version": "0.1",
            "id": format!("f{i}"),
            "entry": format!("m.f{i}"),
            "inputs": {"x": 1},
        });
        std::fs::write(&path, spec.to_string()).expect("write");
        extra.push("--scenario".to_owned());
        extra.push(path.to_str().expect("utf8").to_owned());
    }
    let report = analyze(repo.path(), &extra);
    let runs = report["scenario_runs"].as_array().expect("runs").clone();
    assert_eq!(runs.len(), bodies.len());
    runs
}

/// What the changed version did: `VALUE <repr>`, `ERROR <reason>` or
/// `UNKNOWN <reason>`.
fn after(run: &Value) -> String {
    let side = &run["after"];
    let detail = match side["status"].as_str().expect("status") {
        "VALUE" => side["result"]["repr"].as_str(),
        _ => side["reason"].as_str(),
    };
    format!(
        "{} {}",
        side["status"].as_str().expect("status"),
        detail.unwrap_or("")
    )
}

/// The reasons of the changed version's cells that hold no value.
fn unrecorded(run: &Value) -> Vec<String> {
    run["after"]["cells"]
        .as_array()
        .expect("cells")
        .iter()
        .filter(|c| c["status"] == "UNKNOWN")
        .map(|c| c["reason"].as_str().unwrap_or("").to_owned())
        .collect()
}

fn recorded(run: &Value) -> usize {
    run["after"]["cells"]
        .as_array()
        .expect("cells")
        .iter()
        .filter(|c| c["status"] == "VALUE")
        .count()
}

const WALK: &str =
    "UNKNOWN copying, comparing or printing more than 2000000 nested items is outside the subset";
const TOO_DEEP: &str = "UNKNOWN nesting too deep for the simulation subset";
const STR: &str = "UNKNOWN strings longer than 10000 bytes are outside the subset";
const BYTES: &str = "UNKNOWN bytes longer than 10000 are outside the subset";
const ITEMS: &str = "UNKNOWN containers with more than 10000 items are outside the subset";
const LOOKUPS: &str =
    "UNKNOWN comparing more than 20000000 items in set and dict lookups is outside the subset";

/// `a = [a, a]` in a loop: 25 objects that print, compare and copy as a
/// tree of 2**25 lists.
#[test]
fn shared_structure_is_not_expanded() {
    let twice = |start: &str, step: &str, end: &str| {
        format!("    a = {start}\n    for i in range(25):\n        a = {step}\n{end}")
    };
    let both = "    a = []\n    b = []\n    for i in range(25):\n        a = [a, a]\n        b = [b, b]\n    return a == b";
    let bodies = [
        twice("[]", "[a, a]", "    return 1"),
        twice("{}", "{'l': a, 'r': a}", "    return 1"),
        twice("()", "(a, a)", "    return 1"),
        twice("[]", "[a, a]", "    return a"),
        both.to_owned(),
        twice("[]", "[a, a]", "    return len(str(a))"),
        twice("[]", "[a, a]", "    return len(copy.deepcopy(a))"),
        twice("()", "(a, a)", "    return len({a: 1})"),
        twice("[]", "[a, a]", "    return len(json.dumps(a))"),
    ];
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let r = runs("import copy\nimport json", &bodies);
    // The value is built (CPython builds it at once, too); the trace does
    // not hold what cannot be shown.
    for run in &r[..3] {
        assert_eq!(after(run), "VALUE 1");
        assert!(
            unrecorded(run)
                .iter()
                .any(|why| why == "not recorded: more than 20000 nested items"),
            "{:?}",
            unrecorded(run)
        );
        assert!(recorded(run) > 10, "small values are still recorded");
    }
    assert_eq!(
        after(&r[3]),
        "UNKNOWN results with more than 100000 nested items are outside the subset"
    );
    assert_eq!(after(&r[4]), WALK);
    assert_eq!(after(&r[5]), WALK);
    // A deep copy keeps the sharing, as `copy.deepcopy` does.
    assert_eq!(after(&r[6]), "VALUE 2");
    assert_eq!(after(&r[7]), WALK);
    assert_eq!(after(&r[8]), WALK);
}

/// A container inside itself is one object: nothing to expand.
#[test]
fn values_that_hold_themselves_still_work() {
    let r = runs(
        "",
        &[
            "    a = [x]\n    a.append(a)\n    return str(a)",
            "    d = {}\n    d['k'] = d\n    return str(d)",
            "    a = []\n    a.append(a)\n    a.append(a)\n    return a",
            "    a = [x]\n    a.append(a)\n    return a[1][1][0] + len(a)",
            "    a = [x]\n    a.append(a)\n    b = [x]\n    b.append(b)\n    return a == a, a is b",
        ],
    );
    assert_eq!(after(&r[0]), "VALUE '[1, [...]]'");
    assert_eq!(after(&r[1]), "VALUE \"{'k': {...}}\"");
    assert_eq!(after(&r[2]), "VALUE [[...], [...]]");
    assert_eq!(after(&r[3]), "VALUE 3");
    assert_eq!(after(&r[4]), "VALUE (True, False)");
    for run in &r {
        assert!(unrecorded(run).is_empty(), "{:?}", unrecorded(run));
    }
}

/// `a = [a]` in a loop: every step used to copy and print all levels.
#[test]
fn deep_nesting_is_not_walked() {
    let nest = |levels: usize, end: &str| {
        format!(
            "    a = []\n    b = []\n    for i in range({levels}):\n        a = [a]\n        b = [b]\n{end}"
        )
    };
    let bodies = [
        nest(4500, "    return 1"),
        nest(4500, "    return a == b"),
        nest(300, "    return a"),
        nest(300, "    return str(a)"),
        nest(300, "    return copy.deepcopy(a)"),
        nest(240, "    return len(str(a))"),
        "    a = ()\n    for i in range(9999):\n        a = (a,)\n    return 1".to_owned(),
    ];
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let r = runs("import copy", &bodies);
    assert_eq!(after(&r[0]), "VALUE 1");
    assert!(
        unrecorded(&r[0])
            .iter()
            .any(|why| why == "not recorded: nesting too deep for the simulation subset")
    );
    assert_eq!(
        after(&r[1]),
        "UNKNOWN containers nested too deeply (or cyclic) to compare"
    );
    assert_eq!(after(&r[2]), TOO_DEEP);
    assert_eq!(after(&r[3]), TOO_DEEP);
    assert_eq!(after(&r[4]), TOO_DEEP);
    // 240 levels are within the limit.
    assert_eq!(after(&r[5]), "VALUE 482");
    assert!(unrecorded(&r[5]).is_empty());
    assert_eq!(after(&r[6]), "VALUE 1");
}

/// The trace keeps a copy of the value at every step: a loop over a
/// growing value made it quadratic.
#[test]
fn the_trace_is_bounded() {
    let r = runs(
        "",
        &[
            "    s = ''\n    for i in range(9000):\n        s += 'x'\n    return len(s)",
            "    a = list(range(10000))\n    for i in range(3000):\n        b = a\n    return len(b)",
            "    acc = []\n    for i in range(5000):\n        acc.append(i)\n        b = acc\n    return len(b)",
        ],
    );
    let full = "not recorded: the trace of this run already holds 100000 nested items";
    for (run, result) in r.iter().zip(["9000", "10000", "5000"]) {
        assert_eq!(after(run), format!("VALUE {result}"));
        assert!(unrecorded(run).iter().all(|why| why == full));
        assert!(!unrecorded(run).is_empty());
        // The first values of the loop are there.
        assert!(recorded(run) > 8, "{}", recorded(run));
    }
    let size = serde_json::to_string(&r).expect("json").len();
    assert!(size < 20_000_000, "{size} bytes of scenario runs");
}

/// Ordinary values are recorded as before.
#[test]
fn ordinary_values_are_all_recorded() {
    let r = runs(
        "",
        &[
            "    rows = []\n    for i in range(200):\n        rows.append({'id': i, 'tags': ('a', 'b'), 'name': 'row %d' % i})\n    return rows[-1]",
            "    text = 'abc' * 100\n    parts = [text[i:] for i in range(50)]\n    return len(parts)",
        ],
    );
    assert_eq!(
        after(&r[0]),
        "VALUE {'id': 199, 'tags': ('a', 'b'), 'name': 'row 199'}"
    );
    assert_eq!(after(&r[1]), "VALUE 50");
    for run in &r {
        assert!(unrecorded(run).is_empty(), "{:?}", unrecorded(run));
    }
}

/// A width, a precision or a count that asks for more than a string or a
/// container may hold is refused before anything is allocated.
#[test]
fn sizes_are_checked_before_allocating() {
    let cases: &[(&str, &str)] = &[
        ("    return '%09999999999d' % 1", STR),
        ("    return '%-9999999999s' % 'a'", STR),
        ("    return '%9999999999s' % 'a'", STR),
        ("    return '%.9999999999d' % 1", STR),
        ("    return '%9999999999x' % 255", STR),
        ("    return '%9999999999c' % 'a'", STR),
        // Rust's formatter panics on a precision above 65535.
        ("    return '%.9999999999f' % 1.5", STR),
        ("    return '%.70000f' % 1.5", STR),
        ("    return '%.70000e' % 1.5", STR),
        ("    return '%.70000g' % 1.5", STR),
        ("    return '\\t'.expandtabs(10 ** 9)", STR),
        // Past a C int CPython refuses the tab size itself.
        (
            "    return '\\t'.expandtabs(10 ** 10)",
            "ERROR OverflowError: Python int too large to convert to C int",
        ),
        ("    return 'a'.ljust(10 ** 10)", STR),
        ("    return 'a'.rjust(10 ** 10, '*')", STR),
        ("    return 'a'.center(10 ** 10)", STR),
        ("    return '1'.zfill(10 ** 10)", STR),
        ("    return ('ab' * 4000).replace('a', 'cde')", STR),
        ("    return ('a' * 6000).replace('', 'b')", STR),
        ("    return ('x' * 9000).join(['a', 'b', 'c'])", STR),
        ("    return json.dumps([1], indent=10 ** 10)", STR),
        (
            "    b = io.StringIO()\n    b.seek(10 ** 10)\n    b.write('x')\n    return 1",
            STR,
        ),
        (
            "    b = io.BytesIO()\n    b.seek(10 ** 10)\n    b.write(b'x')\n    return 1",
            BYTES,
        ),
        ("    return (b'a' * 6000).replace(b'', b'b')", BYTES),
        (
            "    return list(itertools.product([1, 2], repeat=10 ** 10))",
            ITEMS,
        ),
        (
            "    return list(itertools.combinations_with_replacement([1, 2], 10 ** 10))",
            ITEMS,
        ),
        // A short string with a precision that only truncates is fine.
        ("    return '%.9999999999s' % 'abc'", "VALUE 'abc'"),
        (
            "    return '%5d|%-5s|%.2f' % (1, 'a', 1.5)",
            "VALUE '    1|a    |1.50'",
        ),
        ("    return 'a\\tb'.expandtabs(4)", "VALUE 'a   b'"),
    ];
    let bodies: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let r = runs("import io\nimport itertools\nimport json", &bodies);
    for (run, (body, expected)) in r.iter().zip(cases) {
        assert_eq!(after(run), *expected, "{body}");
    }
}

/// Decimal exponents are any size: operations on far-apart exponents must
/// not build the digits in between.
#[test]
fn decimal_exponents_do_not_build_their_digits() {
    let cases: &[(&str, &str)] = &[
        (
            "    return Decimal('1e999999') + Decimal('1e-999999')",
            "VALUE Decimal('1.000000000000000000000000000E+999999')",
        ),
        (
            "    return Decimal('1e999999') > Decimal('1e-999999')",
            "VALUE True",
        ),
        (
            "    return Decimal('1e999999').quantize(Decimal('1'))",
            "ERROR InvalidOperation: [<class 'decimal.InvalidOperation'>]",
        ),
        (
            "    return '%s' % format(Decimal('1e999999'), '.2f')[:3]",
            STR,
        ),
    ];
    let bodies: Vec<&str> = cases.iter().map(|c| c.0).collect();
    let r = runs("from decimal import Decimal", &bodies);
    for (run, (body, expected)) in r.iter().zip(cases) {
        assert_eq!(after(run), *expected, "{body}");
    }
}

/// Explore runs each function many times: the limits hold there too.
#[test]
fn explore_is_bounded() {
    let repo = repo(
        "",
        &[
            "    a = []\n    b = []\n    for i in range(25):\n        a = [a, a]\n        b = [b, b]\n    return a == b",
            "    s = ''\n    for i in range(9000):\n        s += 'x'\n    return len(s)",
            "    return '%.9999999999f' % x",
        ],
    );
    let report = analyze(repo.path(), &["--explore".to_owned()]);
    let explorations = report["explorations"].as_array().expect("explorations");
    assert_eq!(explorations.len(), 3);
    let reasons = |entry: &str| -> Vec<String> {
        let e = explorations
            .iter()
            .find(|e| e["entry"] == entry)
            .unwrap_or_else(|| panic!("{entry}"));
        e["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .map(|c| {
                format!(
                    "{} {}",
                    c["after"]["status"].as_str().unwrap_or(""),
                    c["after"]["reason"].as_str().unwrap_or("")
                )
            })
            .collect()
    };
    let shared = reasons("m.f0");
    assert!(!shared.is_empty());
    assert!(shared.iter().all(|r| r == WALK), "{shared:?}");
    let grown = reasons("m.f1");
    assert!(grown.iter().all(|r| r == "VALUE "), "{grown:?}");
    let formatted = reasons("m.f2");
    assert!(
        formatted
            .iter()
            .all(|r| r == STR || r.starts_with("ERROR TypeError") || r == "VALUE "),
        "{formatted:?}"
    );
    assert!(formatted.iter().any(|r| r == STR), "{formatted:?}");
    // The text of an input that stands for any value is not made.
    let made = formatted.iter().filter(|r| *r == "VALUE ").count();
    assert!(made <= 1, "{formatted:?}");
}

/// A list of 9999 references to one long list is two objects; comparing it
/// with another one compares every item at every place.
#[test]
fn comparing_shared_flat_containers_is_counted() {
    let r = runs(
        "",
        &[
            "    a = [[[0] * 9999] * 9999] * 9999\n    b = [[[0] * 9999] * 9999] * 9999\n    return a == b",
            "    d = {i: i for i in range(2000)}\n    e = {i: i for i in range(2000)}\n    return [[d] * 9999] * 9999 == [[e] * 9999] * 9999",
            // Once is fine, in either order of the keys.
            "    a = [[0] * 9999] * 99\n    b = [[0] * 9999] * 99\n    return a == b, a < b, a != b",
            "    d = {i: i for i in range(3000)}\n    e = {i: i for i in range(2999, -1, -1)}\n    return d == e",
        ],
    );
    assert_eq!(after(&r[0]), WALK);
    assert_eq!(after(&r[1]), WALK);
    assert_eq!(after(&r[2]), "VALUE (True, False, False)");
    assert_eq!(after(&r[3]), "VALUE True");
}

/// With a value from outside the analyzed code in them, containers compare
/// item by item in the evaluator: the items are counted there too.
#[test]
fn comparing_shared_containers_of_outside_values_is_counted() {
    let r = runs(
        "import tool",
        &[
            "    v = tool.make()\n    a = [[[0] * 9999 + [v]] * 9999] * 9999\n    b = [[[0] * 9999 + [v]] * 9999] * 9999\n    return a == b",
            "    v = tool.make()\n    a = [[0] * 999 + [v]] * 9\n    b = [[0] * 999 + [v]] * 9\n    return a == b",
            "    v = tool.make()\n    xs = [v]\n    for i in range(200):\n        xs = [xs, xs]\n    ys = [v]\n    for i in range(200):\n        ys = [ys, ys]\n    return xs == ys",
        ],
    );
    assert_eq!(after(&r[0]), WALK);
    assert_eq!(after(&r[1]), "VALUE True");
    assert_eq!(after(&r[2]), WALK);
}

/// Set items and dict keys are found by comparing with each in turn, where
/// CPython hashes: `len(set(xs))` in a loop that grows `xs` is quadratic
/// work in each step (found by the differential fuzzer, it ran for hours).
/// The comparisons are counted.
#[test]
fn set_and_dict_lookups_are_counted() {
    let r = runs(
        "",
        &[
            "    xs = [0]\n    for v in xs:\n        xs.append(len(set(xs)))\n    return x",
            "    d = {}\n    for v in range(9999):\n        d[v] = v in d\n    return x",
            "    s = set(range(3000))\n    d = dict.fromkeys(range(3000))\n    return len(s), 2999 in s, 0 in d",
        ],
    );
    assert_eq!(after(&r[0]), LOOKUPS);
    assert_eq!(after(&r[1]), LOOKUPS);
    assert_eq!(after(&r[2]), "VALUE (3000, True, True)");
}

/// A step can make thousands of items: `repeat` copies of a long pool, or
/// a row of a table. Neither the size of one container nor the step budget
/// kept the memory small (12 GB for the product), and nothing times a huge
/// count went over the count.
#[test]
fn items_made_are_counted() {
    let r = runs(
        "import itertools\nfrom collections import deque",
        &[
            "    n = 0\n    for t in itertools.product(range(10000), repeat=9000):\n        n += len(t)\n        if n > 20000:\n            break\n    return n + x",
            "    out = []\n    for t in itertools.product(range(2), repeat=9000):\n        out.append(t)\n    return len(out)",
            "    out = []\n    for i in range(9000):\n        out.append([i] * 9000)\n    return len(out)",
            "    out = []\n    for i in range(9000):\n        row = []\n        row.extend(range(9000))\n        out.append(row)\n    return len(out)",
            "    d = deque() * 10 ** 15\n    return len(d) + len([] * 10 ** 15)",
        ],
    );
    assert_eq!(after(&r[0]), "VALUE 27001");
    for run in &r[1..4] {
        assert_eq!(
            after(run),
            "UNKNOWN making containers of more than 20000000 items in all is outside the subset"
        );
    }
    assert_eq!(after(&r[4]), "VALUE 0");
}

/// Counts and sizes at the end of the 64-bit ints: refused or computed,
/// without wrapping around and without a panic.
#[test]
fn counts_at_the_end_of_the_int_range() {
    let cases: &[(&str, &str)] = &[
        ("'ab' * M", STR),
        ("[1, 2] * M", ITEMS),
        ("(1, 2) * (M // 2 + 1)", ITEMS),
        ("b'ab' * M", BYTES),
        ("'a'.center(M, '*')", STR),
        ("list(range(M))", ITEMS),
        ("bytes(M)", BYTES),
        ("len(range(M))", "VALUE 9223372036854775807"),
        ("range(-M - 1, M)[5]", "VALUE -9223372036854775803"),
        (
            "list(range(-M - 1, M, M))",
            "VALUE [-9223372036854775808, -1, 9223372036854775806]",
        ),
        (
            "list(enumerate('ab', M))",
            "VALUE [(9223372036854775807, 'a'), (9223372036854775808, 'b')]",
        ),
        (
            "abs(-M - 1), -(-M - 1), (-M - 1) // -1",
            "VALUE (9223372036854775808, 9223372036854775808, 9223372036854775808)",
        ),
        ("float(-M - 1) + 0.5", "VALUE -9.223372036854776e+18"),
        (
            "'abc'[::-M - 1], [1, 2, 3][M:-M - 1:-1]",
            "VALUE ('c', [3, 2, 1])",
        ),
        (
            "'abcabc'.count('', M), 'abcabc'.find('', 7)",
            "VALUE (0, -1)",
        ),
        ("1 << M", "UNKNOWN shift count too large for the simulation"),
        ("2 ** M", "UNKNOWN this power is outside the subset"),
        (
            "timedelta(days=M)",
            "ERROR OverflowError: days=1000000000; must have magnitude <= 999999999",
        ),
        (
            "Counter(a=M) + Counter(a=1)",
            "UNKNOWN integer overflow beyond i64 (CPython has arbitrary precision)",
        ),
        (
            "str(timedelta(microseconds=7) // -2)",
            "VALUE '-1 day, 23:59:59.999996'",
        ),
    ];
    let bodies: Vec<String> = cases
        .iter()
        .map(|c| format!("    M = 9223372036854775807\n    return {}", c.0))
        .collect();
    let bodies: Vec<&str> = bodies.iter().map(String::as_str).collect();
    let r = runs(
        "from collections import Counter\nfrom datetime import timedelta",
        &bodies,
    );
    for (run, (body, expected)) in r.iter().zip(cases) {
        assert_eq!(after(run), *expected, "{body}");
    }
}

/// What the static search keeps must not grow with every step of the code it
/// reads.
#[test]
fn the_static_search_does_not_grow_without_end() {
    // Each call of `walk` hands a longer path on.
    let shown: String = (0..12)
        .map(|i| format!("    outside.show(error.part{i})\n"))
        .collect();
    let calls_itself = format!(
        "import outside\n\nERROR = outside.make()\n\n\ndef walk(error, depth):\n{shown}    walk(error.cause, depth + 1)\n\n\nwalk(ERROR, 0)\n"
    );
    // Each statement gives a name what another one holds, one deeper.
    let steps: String = (0..4000)
        .map(|i| format!("        n{} = n{}.a{}\n", i % 30, (i * 7 + 3) % 30, i % 40))
        .collect();
    let names = format!(
        "class C:\n    def __init__(self):\n        self.rows = {{}}\n\n    def add(self, k, v):\n        self.rows[k] = v\n\n    def work(self):\n        n3 = self.rows\n{steps}"
    );
    for module in [&calls_itself, &names] {
        let run = runs(module, &["    return x + 1"]);
        assert_eq!(after(&run[0]), "VALUE 2");
    }
}
