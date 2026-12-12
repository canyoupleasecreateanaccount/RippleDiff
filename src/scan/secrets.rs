//! Secrets added by the change: keys and tokens of known services, private
//! keys, passwords in connection strings and quoted values assigned to
//! names like `password` or `api_key` that look random enough.
//!
//! Only lines the change adds are read, and what is found is redacted:
//! the report shows the first characters and the length, never the value.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;

use crate::git::ChangedFile;
use crate::model::SecretFinding;

/// At most this many findings are listed per run.
pub const MAX_FINDINGS: usize = 200;

/// Lines longer than this (minified code, data) are not read.
const MAX_LINE: usize = 4_000;

struct Rule {
    kind: &'static str,
    /// Confidence: `high` for a format a service gives its keys, `medium`
    /// for a value found by the name it is assigned to.
    confidence: &'static str,
    re: Regex,
    /// The capture group that holds the secret (0: the whole match).
    group: usize,
}

fn rules() -> &'static [Rule] {
    static RULES: OnceLock<Vec<Rule>> = OnceLock::new();
    RULES.get_or_init(|| {
        let rule = |kind, confidence, re: &str, group| Rule {
            kind,
            confidence,
            re: Regex::new(re).expect("valid pattern"),
            group,
        };
        vec![
            rule("aws-access-key-id", "high", r"\b(?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{16}\b", 0),
            rule(
                "aws-secret-access-key",
                "high",
                r#"(?i)aws_?secret_?(?:access_?)?key\w*["']?\s*[:=]\s*["']?([A-Za-z0-9/+=]{40})\b"#,
                1,
            ),
            rule("github-token", "high", r"\bgh[pousr]_[A-Za-z0-9]{36,255}\b", 0),
            rule("github-token", "high", r"\bgithub_pat_[A-Za-z0-9_]{60,255}\b", 0),
            rule("gitlab-token", "high", r"\bglpat-[A-Za-z0-9_\-]{20,}\b", 0),
            rule("slack-token", "high", r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b", 0),
            rule(
                "slack-webhook",
                "high",
                r"https://hooks\.slack\.com/services/T[A-Z0-9]+/B[A-Z0-9]+/[A-Za-z0-9]{20,}",
                0,
            ),
            rule("google-api-key", "high", r"\bAIza[0-9A-Za-z_\-]{35}\b", 0),
            rule("stripe-key", "high", r"\b(?:sk|rk)_live_[0-9A-Za-z]{20,}\b", 0),
            rule("anthropic-api-key", "high", r"\bsk-ant-[A-Za-z0-9_\-]{32,}\b", 0),
            rule("openai-api-key", "high", r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_\-]{20,}T3BlbkFJ[A-Za-z0-9_\-]{20,}\b", 0),
            rule("huggingface-token", "high", r"\bhf_[A-Za-z0-9]{34,}\b", 0),
            rule("npm-token", "high", r"\bnpm_[A-Za-z0-9]{36}\b", 0),
            rule("pypi-token", "high", r"\bpypi-AgEIcHlwaS5vcmc[A-Za-z0-9_\-]{50,}\b", 0),
            rule("private-key", "high", r"-----BEGIN (?:[A-Z]+ )*PRIVATE KEY(?: BLOCK)?-----", 0),
            rule(
                "jwt",
                "medium",
                r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\b",
                0,
            ),
            rule(
                "password-in-url",
                "high",
                r"\b[a-z][a-z0-9+.\-]{1,20}://[^/\s:@'\x22]{1,64}:([^@\s/'\x22]{6,128})@[A-Za-z0-9.\-]+",
                1,
            ),
            rule(
                "assigned-secret",
                "medium",
                r#"(?i)\b[\w.\-]*(?:password|passwd|pwd|secret|api_?key|apikey|access_?key|auth_?token|access_?token|private_?key|client_?secret|token)[\w.\-]*["']?\s*(?::|=|:=|=>)\s*[bru]?["']([^"'\s]{8,200})["']"#,
                1,
            ),
        ]
    })
}

/// Values that stand for a secret rather than being one.
fn placeholder(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    const WORDS: &[&str] = &[
        "you_",
        "not-a",
        "not_a",
        "notasecret",
        "nosecret",
        "abc123",
        "123456",
        "qwerty",
        "letmein",
        "example",
        "changeme",
        "change_me",
        "change-me",
        "your",
        "xxxx",
        "****",
        "dummy",
        "fake",
        "test",
        "sample",
        "placeholder",
        "redacted",
        "replace",
        "secret",
        "password",
        "token",
        "insert",
        "default",
        "todo",
        "foobar",
        "<",
    ];
    // Short words only as a word of the value (`local-dev-key`, not a key
    // of a service that starts `devn...`).
    const WHOLE: &[&str] = &[
        "must", "please", "enter", "generate", "mock", "insecure", "local", "dev", "demo", "my",
        "admin",
    ];
    WORDS.iter().any(|w| l.contains(w))
        || l.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|t| WHOLE.contains(&t))
        || [
            "${",
            "{{",
            "%(",
            "%s",
            "{}",
            "$(",
            "env(",
            "os.environ",
            "getenv",
        ]
        .iter()
        .any(|w| l.contains(w))
        || v.chars().collect::<std::collections::BTreeSet<_>>().len() <= 3
}

/// Keys of a service's own format that its documentation uses
/// (`AKIAIOSFODNN7EXAMPLE`) or that are visibly made up.
fn documented(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    [
        "example",
        "xxxx",
        "****",
        "dummy",
        "fake",
        "sample",
        "placeholder",
        "redacted",
    ]
    .iter()
    .any(|w| l.contains(w))
}

/// Shannon entropy in bits per character.
fn entropy(v: &str) -> f64 {
    let mut counts: BTreeMap<char, usize> = BTreeMap::new();
    for c in v.chars() {
        *counts.entry(c).or_default() += 1;
    }
    let n = v.chars().count() as f64;
    counts
        .values()
        .map(|&c| {
            let p = c as f64 / n;
            -p * p.log2()
        })
        .sum()
}

/// A value assigned to a secret-sounding name that looks like a secret:
/// random enough, of mixed kinds of characters, not a word or a path.
fn looks_random(v: &str) -> bool {
    let classes = [
        v.chars().any(|c| c.is_ascii_lowercase()),
        v.chars().any(|c| c.is_ascii_uppercase()),
        v.chars().any(|c| c.is_ascii_digit()),
        v.chars().any(|c| !c.is_ascii_alphanumeric()),
    ];
    let kinds = classes.iter().filter(|c| **c).count();
    kinds >= 2
        // Words of a language other than English (a translation), not keys.
        && v.is_ascii()
        && entropy(v) >= 3.0
        && !v.contains('/')
        && !v.starts_with('.')
        && !v.ends_with(".py")
        && !v.chars().all(|c| c.is_ascii_hexdigit()) // commit ids, hashes
}

/// The first characters and the length of a secret.
fn redact(v: &str) -> String {
    let shown: String = v.chars().take(4).collect();
    format!("{shown}… ({} characters)", v.chars().count())
}

/// Tests, documentation and examples: a key there is more often made up
/// for the test or the example than real, so it is listed with `low`
/// confidence.
pub fn low_risk_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    lower.split('/').rev().skip(1).any(|d| {
        matches!(
            d,
            "test"
                | "tests"
                | "testing"
                | "__tests__"
                | "spec"
                | "specs"
                | "fixtures"
                | "fixture"
                | "testdata"
                | "test_data"
                | "docs"
                | "doc"
                | "documentation"
                | "examples"
                | "example"
                | "samples"
                | "sample"
                | "demo"
                | "demos"
                | "tutorial"
                | "tutorials"
                | "notebooks"
                | "cookbook"
        )
    }) || name.starts_with("test_")
        || name.ends_with("_test.py")
        || name.ends_with("_test.go")
        || name == "conftest.py"
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.contains(".example")
        || name.contains(".sample")
        || name.starts_with("example")
        || name.starts_with("sample")
        || matches!(
            ext,
            "md" | "rst" | "txt" | "adoc" | "ipynb" | "template" | "tpl" | "dist"
        )
}

/// Translations: the words for "password" or "token" in other languages,
/// not keys.
fn translation(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(
        ext,
        "po" | "pot" | "mo" | "xliff" | "xlf" | "arb" | "strings" | "resx"
    ) || lower.split('/').rev().skip(1).any(|d| {
        matches!(
            d,
            "locale"
                | "locales"
                | "i18n"
                | "l10n"
                | "translations"
                | "lang"
                | "langs"
                | "languages"
        )
    })
}

/// Files whose content is generated or holds checksums, not secrets.
fn skipped(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    translation(path)
        || name.ends_with(".lock")
        || name.ends_with(".min.js")
        || name.ends_with(".map")
        || name.ends_with(".svg")
        || matches!(
            name,
            "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "go.sum"
                | "Cargo.lock"
                | "poetry.lock"
                | "uv.lock"
        )
}

/// Lines of `after` that are not in `before` (by count: a line `before`
/// has twice and `after` three times is added once), with their 1-based
/// line numbers.
pub fn added_lines<'a>(before: Option<&str>, after: &'a str) -> Vec<(u32, &'a str)> {
    let mut have: BTreeMap<&str, usize> = BTreeMap::new();
    for l in before.unwrap_or("").lines() {
        *have.entry(l.trim_end()).or_default() += 1;
    }
    let mut out = Vec::new();
    for (i, l) in after.lines().enumerate() {
        match have.get_mut(l.trim_end()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push((u32::try_from(i + 1).unwrap_or(u32::MAX), l)),
        }
    }
    out
}

/// Secrets on lines the change adds to `files`, and how many more there
/// were past `MAX_FINDINGS`.
pub fn scan(files: &[ChangedFile]) -> (Vec<SecretFinding>, usize) {
    let mut found: Vec<SecretFinding> = Vec::new();
    let mut more = 0usize;
    for f in files {
        let Some(after) = &f.after else { continue };
        if skipped(&f.path) {
            continue;
        }
        for (line, text) in added_lines(f.before.as_deref(), after) {
            if text.len() > MAX_LINE {
                continue;
            }
            let mut seen_on_line: Vec<(usize, usize)> = Vec::new();
            for rule in rules() {
                for caps in rule.re.captures_iter(text) {
                    let Some(m) = caps.get(rule.group) else {
                        continue;
                    };
                    let value = m.as_str();
                    // One finding per place: a token that a generic rule
                    // also matches is reported by its own rule.
                    if seen_on_line
                        .iter()
                        .any(|&(s, e)| m.start() < e && s < m.end())
                    {
                        continue;
                    }
                    let generic = matches!(rule.kind, "assigned-secret" | "password-in-url");
                    let skip = if generic {
                        placeholder(value)
                            || (rule.kind == "assigned-secret" && !looks_random(value))
                    } else {
                        documented(value)
                    };
                    if skip {
                        continue;
                    }
                    seen_on_line.push((m.start(), m.end()));
                    if found.len() >= MAX_FINDINGS {
                        more += 1;
                        continue;
                    }
                    found.push(SecretFinding {
                        path: f.path.clone(),
                        line,
                        kind: rule.kind.to_owned(),
                        confidence: if low_risk_path(&f.path) {
                            "low".to_owned()
                        } else {
                            rule.confidence.to_owned()
                        },
                        redacted: if rule.kind == "private-key" {
                            value.to_owned()
                        } else {
                            redact(value)
                        },
                    });
                }
            }
        }
    }
    // Tests, docs and examples last.
    found.sort_by(|a, b| (a.confidence == "low", a).cmp(&(b.confidence == "low", b)));
    (found, more)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, before: Option<&str>, after: &str) -> ChangedFile {
        ChangedFile {
            path: path.to_owned(),
            before: before.map(str::to_owned),
            after: Some(after.to_owned()),
        }
    }

    #[test]
    fn added_secrets_are_found_and_redacted() {
        // Made up, and built here so that the source holds no key.
        let token = format!("gh{}_{}", "p", "aB3dE5fG7hJ9".repeat(3));
        let aws = format!("AK{}", "IAQ3FODNN7Q4MPL3XY");
        let after = format!(
            "import os\nKEY = \"{aws}\"\nGH = \"{token}\"\nDB = \"postgres://app:s3cr3tPw0rd@db.internal/app\"\napi_key = \"Zq8Lp2Vx9Rt4Mn7Kw1Yb\"\npassword = \"changeme123\"\nhost = os.environ[\"HOST\"]\n"
        );
        let (found, more) = scan(&[file("app/settings.py", Some("import os\n"), &after)]);
        assert_eq!(more, 0);
        let kinds: Vec<(&str, u32)> = found.iter().map(|f| (f.kind.as_str(), f.line)).collect();
        assert_eq!(
            kinds,
            [
                ("aws-access-key-id", 2),
                ("github-token", 3),
                ("password-in-url", 4),
                ("assigned-secret", 5)
            ]
        );
        for f in &found {
            assert!(f.redacted.contains("characters"), "{f:?}");
            assert!(!f.redacted.contains("s3cr3tPw0rd") && !f.redacted.contains(&token));
        }
    }

    #[test]
    fn lines_already_there_and_placeholders_are_not_findings() {
        let aws = format!("AK{}", "IAQ3FODNN7Q4MPL3XY");
        let old = format!("KEY = \"{aws}\"\n");
        let new = old.clone()
            + "token = \"${GITHUB_TOKEN}\"\nsecret_key = \"your-secret-key-here\"\n"
            + "password: \"{{ .Values.password }}\"\nrevision = \"3f2a9c1b7d4e5f60\"\n"
            + &format!("key = \"AK{}\"\n", "IAIOSFODNN7EXAMPLE");
        let (found, _) = scan(&[file("a.yaml", Some(&old), &new)]);
        assert!(found.is_empty(), "{found:?}");
        let (found, _) = scan(&[file("yarn.lock", None, &old)]);
        assert!(found.is_empty());
    }

    #[test]
    fn tests_docs_translations_and_made_up_values() {
        let key = "Zq8Lp2Vx9Rt4Mn7Kw1Yb";
        let line = format!("api_key = \"{key}\"\n");
        for (path, confidence) in [
            ("app/settings.py", Some("medium")),
            ("tests/test_api.py", Some("low")),
            ("docs/setup.md", Some("low")),
            (".env.example", Some("low")),
            ("examples/client.py", Some("low")),
            ("app/locale/es/LC_MESSAGES/django.po", None),
            ("web/i18n/es.json", None),
        ] {
            let (found, _) = scan(&[file(path, None, &line)]);
            assert_eq!(
                found.first().map(|f| f.confidence.as_str()),
                confidence,
                "{path}: {found:?}"
            );
        }
        let after = "password = \"Contrase\u{f1}a1234\"\nsecret = \"you_should_change_this_1\"\n\
                     token = \"not-a-real-token-42\"\nkey_secret = \"must-be-set-9x\"\n";
        let (found, _) = scan(&[file("app/settings.py", None, after)]);
        assert!(found.is_empty(), "{found:?}");
        // A short word counts only as a word of the value.
        let (found, _) = scan(&[file(
            "app/settings.py",
            None,
            "api_key = \"local-dev-Zq8Lp2Vx9Rt\"\ntoken = \"devnK8qLp2Vx9Rt4Mn7Kw\"\n",
        )]);
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn added_lines_count_repeats() {
        let lines = added_lines(Some("a\nb\na\n"), "a\nb\na\na\nc\n");
        assert_eq!(lines, [(4, "a"), (5, "c")]);
    }
}
