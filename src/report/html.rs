//! `report.html`: one offline file with the interactive report (SDD §9.4,
//! §10). The frontend (`frontend/`, built into `assets/report/app.js` and
//! `app.css`) and the simulator (`wasm/`, built into
//! `assets/report/simulator.wasm`) are embedded at compile time; rebuild
//! them with `scripts/build-report-assets.sh`.
//!
//! The page loads nothing from the network: a Content-Security-Policy
//! allows only the embedded script (named by its SHA-256 hash, so no other
//! inline script or event handler attribute runs), inline style, wasm
//! compilation, and a Worker created from a Blob. Repository data is embedded as JSON in a
//! non-executable script element, with `<`, `>` and `&` written as JSON
//! `\uXXXX` escapes so it cannot end the element or open a comment; the
//! frontend renders all strings as text. The frontend's own script and style
//! are embedded as built, after a check that they contain nothing that
//! would end their element.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::languages::python::bundle::BundleData;
use crate::model::AnalysisReport;

pub const HTML_FILE: &str = "report.html";

const APP_JS: &str = include_str!("../../assets/report/app.js");
const APP_CSS: &str = include_str!("../../assets/report/app.css");
const SIMULATOR_WASM: &[u8] = include_bytes!("../../assets/report/simulator.wasm");

/// The policy of the page. `script` is the text of its one script element:
/// a browser runs an inline script only when the hash of its text is named.
fn content_security_policy(script: &str) -> String {
    format!(
        "default-src 'none'; script-src 'sha256-{}' 'wasm-unsafe-eval'; worker-src blob:; \
style-src 'unsafe-inline'; img-src data: blob:; connect-src 'none'; base-uri 'none'; form-action 'none'",
        base64(&sha256(script.as_bytes()))
    )
}

/// SHA-256 (FIPS 180-4).
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    // Padding: a 1 bit, zeros, then the length in bits as 64 bits.
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (word, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *word = word.wrapping_add(add);
        }
    }
    let mut digest = [0u8; 32];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    digest
}

#[derive(Serialize)]
struct Bundles<'a> {
    before: &'a BundleData,
    after: &'a BundleData,
}

#[derive(Serialize)]
struct Embedded<'a> {
    report: &'a AnalysisReport,
    bundles: Bundles<'a>,
    /// The text of `verify-prompt.md`, for the report's copy button.
    verify_prompt: &'a str,
}

/// Serialized JSON made safe inside a `<script>` element.
///
/// In serialized JSON these characters occur only inside strings, where a
/// `\uXXXX` escape means the same character, so the parsed value does not
/// change. Without `<` the text cannot contain `</script` or `<!--`.
/// U+2028 and U+2029 are escaped because some tools still read them as line
/// ends in script text.
fn json_for_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len() + json.len() / 32);
    for c in json.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// Whether `text` contains the ASCII `needle`, ignoring ASCII case.
fn contains_ignore_case(text: &str, needle: &str) -> bool {
    text.as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// The built script is embedded unchanged: rewriting `</` or `<!--` in
/// JavaScript is only correct inside string literals. Instead a bundle is
/// refused when it contains a sequence the HTML parser acts on inside a
/// script element (`</script` ends it, `<!--` starts the escaped states in
/// which `<script` matters).
fn script_is_embeddable(js: &str) -> bool {
    !contains_ignore_case(js, "</script") && !js.contains("<!--")
}

/// A style element ends only at `</style`.
fn style_is_embeddable(css: &str) -> bool {
    !contains_ignore_case(css, "</style")
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn render(
    report: &AnalysisReport,
    before: &BundleData,
    after: &BundleData,
    verify_prompt: &str,
) -> Result<String> {
    anyhow::ensure!(
        script_is_embeddable(APP_JS) && style_is_embeddable(APP_CSS),
        "the built report assets contain text that would end their HTML element; rebuild them"
    );
    let data = serde_json::to_string(&Embedded {
        report,
        bundles: Bundles { before, after },
        verify_prompt,
    })
    .context("cannot serialize report data")?;
    let title = format!(
        "RippleDiff {}..{}",
        &report.comparison.base_sha[..report.comparison.base_sha.len().min(8)],
        &report.comparison.head_sha[..report.comparison.head_sha.len().min(8)]
    );
    Ok(format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<title>{title}</title>\n<style>{css}</style>\n</head>\n<body>\n\
<noscript>This report needs JavaScript. The same data is in analysis.json.</noscript>\n\
<div id=\"root\"></div>\n\
<script id=\"ripplediff-data\" type=\"application/json\">{data}</script>\n\
<script id=\"ripplediff-wasm\" type=\"application/octet-stream\">{wasm}</script>\n\
<script>{js}</script>\n</body>\n</html>\n",
        csp = content_security_policy(APP_JS),
        css = APP_CSS,
        data = json_for_script(&data),
        wasm = base64(SIMULATOR_WASM),
        js = APP_JS,
    ))
}

pub fn write(
    dir: &Path,
    report: &AnalysisReport,
    before: &BundleData,
    after: &BundleData,
    verify_prompt: &str,
) -> Result<PathBuf> {
    let html = render(report, before, after, verify_prompt)?;
    super::write_atomic(dir, HTML_FILE, html.as_bytes())
}

/// What to say about a page of `bytes` that a browser may fail to open.
///
/// Chromium holds the data element in one string of at most about 512 MB
/// and shows an empty page beyond that (500 MB opened, 560 MB did not); the
/// parsed data needs several times as much memory.
pub fn size_warning(bytes: u64) -> Option<String> {
    (bytes > 400_000_000).then(|| {
        format!(
            "{} MB, more than a browser may open; summary.md and analysis.json have the \
             same findings, --symbol limits the report to one changed function",
            bytes / 1_000_000
        )
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_standard_examples() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56 bytes: the padding needs a second block.
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(&sha256(&[b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn the_policy_names_the_embedded_script_and_no_other_inline_script() {
        let policy = content_security_policy("abc");
        // Base64 of the SHA-256 of `abc`.
        assert!(policy.contains(
            "script-src 'sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=' 'wasm-unsafe-eval';"
        ));
        let scripts = policy
            .split(';')
            .find(|d| d.trim_start().starts_with("script-src"))
            .unwrap();
        assert!(!scripts.contains("unsafe-inline"));
    }

    #[test]
    fn the_page_names_the_hash_of_its_script_element() {
        let (report, before, after) = sample("plain");
        let html = render(&report, &before, &after, "").unwrap();
        // The only script element without attributes; it ends the body.
        let start = html.find("\n<script>").unwrap() + "\n<script>".len();
        let end = html.rfind("</script>").unwrap();
        let hash = base64(&sha256(&html.as_bytes()[start..end]));
        assert!(html.contains(&format!("script-src 'sha256-{hash}' ")));
    }

    #[test]
    fn a_page_too_large_for_a_browser_is_named() {
        assert_eq!(size_warning(205_000_000), None);
        assert!(size_warning(560_000_000).unwrap().starts_with("560 MB, "));
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    /// Text that would end the element, open a comment or end a CDATA
    /// section if it were embedded as it is.
    const HOSTILE: &str = "<!-- note --></script><script>alert(1)</script> </SCRIPT ]]> a&amp;b \u{2028}\u{2029} \\<\\!--";

    /// A small report and its bundles with `text` in every free-text place.
    pub(in crate::report) fn sample(text: &str) -> (AnalysisReport, BundleData, BundleData) {
        use crate::model::{
            Comparison, ComparisonMode, Completeness, Counts, Diagnostic, Severity, SnapshotGraph,
            Snapshots, StaticStatus, Tool,
        };
        let report = AnalysisReport {
            schema_version: crate::model::SCHEMA_VERSION,
            tool: Tool {
                name: "ripplediff",
                version: "test",
                analyzers: Vec::new(),
            },
            comparison: Comparison {
                mode: ComparisonMode::Direct,
                requested_base: text.to_owned(),
                requested_head: "HEAD".to_owned(),
                base_sha: "0123456789abcdef".to_owned(),
                head_sha: "fedcba9876543210".to_owned(),
                requested_base_sha: "0123456789abcdef".to_owned(),
                patch: None,
            },
            snapshots: Snapshots {
                before: SnapshotGraph::default(),
                after: SnapshotGraph::default(),
            },
            matches: Vec::new(),
            changed_symbols: Vec::new(),
            impacts: Vec::new(),
            value_impacts: Vec::new(),
            node_matches: Vec::new(),
            call_changes: Vec::new(),
            scenario_runs: Vec::new(),
            change_sets: Vec::new(),
            explorations: Vec::new(),
            likely_errors: Vec::new(),
            secrets: Vec::new(),
            config_changes: Vec::new(),
            diagnostics: vec![Diagnostic {
                code: "RD102",
                severity: Severity::Warning,
                message: text.to_owned(),
                snapshot: None,
                path: Some(text.to_owned()),
            }],
            completeness: Completeness {
                static_status: StaticStatus::Partial,
                reasons: vec![text.to_owned()],
                notes: vec![text.to_owned()],
                flow: Default::default(),
                before: Counts::default(),
                after: Counts::default(),
            },
        };
        let bundle = |prefix: &str| BundleData {
            bundle_version: crate::languages::python::bundle::BUNDLE_VERSION.to_owned(),
            prefix: prefix.to_owned(),
            modules: vec![crate::languages::python::bundle::BundleModule {
                name: "m".to_owned(),
                path: "m.py".to_owned(),
                text: format!("def f(x):\n    return \"{text}\" + str(x)\n"),
                rewritten: Vec::new(),
            }],
            scopes: Vec::new(),
            call_targets: Default::default(),
            uneven_calls: Default::default(),
            methods: Vec::new(),
            flow: Default::default(),
            enums: Default::default(),
            simulated_calls: Vec::new(),
            samples: Default::default(),
        };
        (report, bundle("b"), bundle("h"))
    }

    /// The text between the data element's tags, as the browser sees it.
    fn data_block(html: &str) -> &str {
        let open = "<script id=\"ripplediff-data\" type=\"application/json\">";
        let start = html.find(open).expect("data element") + open.len();
        let len = html[start..].find("</script>").expect("data element end");
        &html[start..start + len]
    }

    #[test]
    fn hostile_text_round_trips_through_the_data_element() {
        let (report, before, after) = sample(HOSTILE);
        let html = render(&report, &before, &after, HOSTILE).unwrap();
        let block = data_block(&html);
        for c in ['<', '>', '&', '\u{2028}', '\u{2029}'] {
            assert!(!block.contains(c), "{c:?} is not escaped");
        }
        // What the page's `JSON.parse` gets is the data that was serialized.
        let parsed: serde_json::Value = serde_json::from_str(block).expect("valid JSON");
        let expected = serde_json::json!({
            "report": serde_json::to_value(&report).unwrap(),
            "bundles": {
                "before": serde_json::to_value(&before).unwrap(),
                "after": serde_json::to_value(&after).unwrap(),
            },
            "verify_prompt": HOSTILE,
        });
        assert_eq!(parsed, expected);
        assert_eq!(
            parsed["report"]["diagnostics"][0]["message"],
            serde_json::Value::from(HOSTILE)
        );
        assert!(
            parsed["bundles"]["after"]["modules"][0]["text"]
                .as_str()
                .unwrap()
                .contains(HOSTILE)
        );
    }

    #[test]
    fn hostile_text_adds_no_element_boundaries() {
        let (report, before, after) = sample(HOSTILE);
        let hostile = render(&report, &before, &after, HOSTILE).unwrap();
        let (report, before, after) = sample("plain");
        let plain = render(&report, &before, &after, "").unwrap();
        let count = |html: &str, needle: &str| html.to_ascii_lowercase().matches(needle).count();
        for html in [&hostile, &plain] {
            // The three script elements we write (data, wasm, app) and the style.
            assert_eq!(html.matches("\n<script").count(), 3);
            assert_eq!(count(html, "</script"), 3);
            assert_eq!(count(html, "</style"), 1);
            assert_eq!(count(html, "<!--"), 0);
            assert!(html.ends_with("</script>\n</body>\n</html>\n"));
        }
        // Every `<script` is one of ours or is in the app's own code.
        assert_eq!(count(&hostile, "<script"), count(&plain, "<script"));
    }

    #[test]
    fn json_escapes_keep_backslashes_intact() {
        let text = "a\\<b \\\\</script> \"<!--\" \\u003c";
        let safe = json_for_script(&serde_json::to_string(text).unwrap());
        assert!(!safe.contains('<'));
        let back: String = serde_json::from_str(&safe).unwrap();
        assert_eq!(back, text);
    }

    #[test]
    fn built_assets_cannot_end_their_element() {
        // The script and style are embedded as built; see `script_is_embeddable`.
        assert!(script_is_embeddable(APP_JS));
        assert!(style_is_embeddable(APP_CSS));
        assert!(!script_is_embeddable("x = a</Script/.test(b)"));
        assert!(!script_is_embeddable("x = a<!--b"));
        assert!(script_is_embeddable("x = '<script><\\/script>'"));
        assert!(!style_is_embeddable("a::after { content: \"</STYLE>\" }"));
        assert!(style_is_embeddable("a > b { color: red }"));
    }

    #[test]
    fn simulator_asset_has_the_expected_abi() {
        // The ABI export is checked at runtime by the page too; here we only
        // make sure the embedded file is a wasm module.
        assert_eq!(&SIMULATOR_WASM[..4], b"\0asm");
    }
}
