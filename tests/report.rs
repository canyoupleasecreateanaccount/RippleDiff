//! report.html: static checks, and the browser end-to-end test
//! (tests/e2e/report.e2e.mjs) when Node.js and Playwright are available.

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_ripplediff");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn git(repo: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ])
        .args(args)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn checkout_report(dir: &Path) -> PathBuf {
    let repo = dir.join("checkout");
    assert!(
        Command::new(root().join("fixtures/checkout/make_repo.sh"))
            .arg(&repo)
            .output()
            .unwrap()
            .status
            .success()
    );
    let out = dir.join("checkout-report");
    let mut cmd = Command::new(BIN);
    cmd.args(["analyze", "--repo"])
        .arg(&repo)
        .args(["--base", "HEAD~1", "--comparison", "direct", "--out"])
        .arg(&out);
    for d in ["30", "40", "10", "25"] {
        cmd.arg("--scenario")
            .arg(root().join(format!("fixtures/checkout/scenarios/discount-{d}.json")));
    }
    let res = cmd.output().unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

const HOSTILE: &str = "</script><img src=x onerror=alert(1)>";

fn injection_report(dir: &Path) -> PathBuf {
    let repo = dir.join("hostile");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    let src = |n: i32| {
        format!(
            "LABEL = \"{HOSTILE}\"\n\n\ndef price(x):\n    \"\"\"{HOSTILE}\"\"\"\n    return x + {n}\n\n\ndef caller(x):\n    note = \"{HOSTILE}\"\n    total = price(x)\n    return total\n"
        )
    };
    std::fs::write(repo.join("m.py"), src(1)).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "before"]);
    std::fs::write(repo.join("m.py"), src(2)).unwrap();
    git(&repo, &["commit", "-q", "-am", "after"]);
    let out = dir.join("hostile-report");
    let res = Command::new(BIN)
        .args(["analyze", "--repo"])
        .arg(&repo)
        .args(["--base", "HEAD~1", "--comparison", "direct", "--out"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

/// Three independent change sets (price+label share a caller; tax is separate;
/// only the docstring of `told` changes), with a scenario for the tax set and
/// CLI exploration.
fn change_sets_report(dir: &Path) -> PathBuf {
    let repo = dir.join("sets");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    let before = "def price(x):\n    return x + 1\n\n\ndef order(x):\n    p = price(x)\n    return p\n\n\ndef tax(x):\n    return x * 2\n\n\ndef invoice(x):\n    t = tax(x)\n    if t > 5:\n        return t\n    return 0\n\n\ndef label(x):\n    return x\n\n\ndef page(x):\n    return price(x) + label(x)\n\n\ndef told(x):\n    \"\"\"One.\"\"\"\n    return x * 7\n";
    let after = before
        .replace("x + 1", "x + 2")
        .replace("x * 2", "x * 3")
        .replace("One.", "Two.")
        .replace(
            "    return x\n\n\ndef page",
            "    return x + 0\n\n\ndef page",
        );
    std::fs::write(repo.join("m.py"), before).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "before"]);
    std::fs::write(repo.join("m.py"), after).unwrap();
    git(&repo, &["commit", "-q", "-am", "after"]);
    let scenario = dir.join("inv.json");
    std::fs::write(
        &scenario,
        r#"{"scenario_version": "0.1", "id": "inv", "entry": "m.invoice", "inputs": {"x": 2}}"#,
    )
    .unwrap();
    let out = dir.join("sets-report");
    let res = Command::new(BIN)
        .args(["analyze", "--repo"])
        .arg(&repo)
        .args(["--base", "HEAD~1", "--comparison", "direct", "--out"])
        .arg(&out)
        .arg("--scenario")
        .arg(&scenario)
        .arg("--explore")
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

/// Enum members and strings (fixtures/orders) with a scenario and exploration.
fn orders_report(dir: &Path) -> PathBuf {
    let src = root().join("fixtures/orders");
    let repo = dir.join("orders");
    let res = Command::new("bash")
        .arg(src.join("make_repo.sh"))
        .arg(&repo)
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    let out = dir.join("orders-report");
    let res = Command::new(BIN)
        .args(["analyze", "--repo"])
        .arg(&repo)
        .args([
            "--base",
            "HEAD~1",
            "--comparison",
            "direct",
            "--explore",
            "--out",
        ])
        .arg(&out)
        .arg("--scenario")
        .arg(src.join("scenarios/shipped-web.json"))
        .output()
        .unwrap();
    assert!(
        res.status.success(),
        "{}",
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

#[test]
fn report_html_is_self_contained_and_escaped() {
    let dir = tempfile::tempdir().unwrap();
    for out in [checkout_report(dir.path()), injection_report(dir.path())] {
        let html = std::fs::read_to_string(out.join("report.html")).unwrap();
        assert!(html.contains("http-equiv=\"Content-Security-Policy\""));
        assert!(html.contains("connect-src 'none'"));
        // Only the script elements we write (data, wasm, app), each at the
        // start of a line. (The app's own code contains a "<script>" string
        // literal, which is inert because it cannot close an element.)
        let data =
            "\n<script type=\"application/octet-stream\" class=\"ripplediff-data\" data-path=\"";
        let data = html.matches(data).count();
        assert!(data > 3, "{data} data elements");
        assert_eq!(
            html.matches("\n<script").count(),
            data + 2,
            "unexpected script elements"
        );
        assert_eq!(
            html.to_ascii_lowercase().matches("</script").count(),
            data + 2,
            "embedded text closed a script element"
        );
        assert!(!html.contains("<script src"), "no external scripts");
        assert!(!html.contains("<link"), "no external stylesheets");
    }
}

#[test]
fn report_html_end_to_end_in_a_browser() {
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("node not available; skipping browser test");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let checkout = checkout_report(dir.path());
    let hostile = injection_report(dir.path());
    let sets = change_sets_report(dir.path());
    let orders = orders_report(dir.path());
    // Browsers that have to be there (CI sets both); the others are used
    // when they are installed.
    let wanted = std::env::var("RIPPLEDIFF_BROWSERS").unwrap_or_default();
    for browser in ["chromium", "firefox"] {
        let res = Command::new("node")
            .env("BROWSER", browser)
            .arg(root().join("tests/e2e/report.e2e.mjs"))
            .arg(checkout.join("report.html"))
            .arg(checkout.join("analysis.json"))
            .arg(hostile.join("report.html"))
            .arg(dir.path())
            .arg(sets.join("report.html"))
            .arg(orders.join("report.html"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&res.stdout);
        let stderr = String::from_utf8_lossy(&res.stderr);
        if res.status.code() == Some(77) && !wanted.split(',').any(|w| w == browser) {
            eprintln!("{browser}: {}; skipping the browser test", stdout.trim());
            continue;
        }
        assert!(
            res.status.success(),
            "E2E failed in {browser}:\n{stdout}\n{stderr}"
        );
        assert!(stdout.contains("E2E PASS"), "{browser}: {stdout}");
    }
}
