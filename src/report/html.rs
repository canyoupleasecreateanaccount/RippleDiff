//! `report.html`: one offline file with the interactive report (SDD §9.4,
//! §10). The frontend (`frontend/`, built into `assets/report/app.js` and
//! `app.css`) and the simulator (`wasm/`, built into
//! `assets/report/simulator.wasm`) are embedded at compile time; rebuild
//! them with `scripts/build-report-assets.sh`.
//!
//! The page loads nothing from the network: a Content-Security-Policy
//! allows only the inline script and style, wasm compilation, and a Worker
//! created from a Blob. Repository data is embedded as JSON in a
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

const CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; worker-src blob:; \
style-src 'unsafe-inline'; img-src data: blob:; connect-src 'none'; base-uri 'none'; form-action 'none'";

#[derive(Serialize)]
struct Bundles<'a> {
    before: &'a BundleData,
    after: &'a BundleData,
}

#[derive(Serialize)]
struct Embedded<'a> {
    report: &'a AnalysisReport,
    bundles: Bundles<'a>,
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

pub fn render(report: &AnalysisReport, before: &BundleData, after: &BundleData) -> Result<String> {
    anyhow::ensure!(
        script_is_embeddable(APP_JS) && style_is_embeddable(APP_CSS),
        "the built report assets contain text that would end their HTML element; rebuild them"
    );
    let data = serde_json::to_string(&Embedded {
        report,
        bundles: Bundles { before, after },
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
<meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<title>{title}</title>\n<style>{css}</style>\n</head>\n<body>\n\
<noscript>This report needs JavaScript. The same data is in analysis.json.</noscript>\n\
<div id=\"root\"></div>\n\
<script id=\"ripplediff-data\" type=\"application/json\">{data}</script>\n\
<script id=\"ripplediff-wasm\" type=\"application/octet-stream\">{wasm}</script>\n\
<script>{js}</script>\n</body>\n</html>\n",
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
) -> Result<PathBuf> {
    let html = render(report, before, after)?;
    let target = dir.join(HTML_FILE);
    let tmp = dir.join(format!(".ripplediff-tmp-html-{}", std::process::id()));
    std::fs::write(&tmp, html).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, &target).with_context(|| format!("cannot write {}", target.display()))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn sample(text: &str) -> (AnalysisReport, BundleData, BundleData) {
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
            }],
            scopes: Vec::new(),
            call_targets: Default::default(),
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
        let html = render(&report, &before, &after).unwrap();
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
        let hostile = render(&report, &before, &after).unwrap();
        let (report, before, after) = sample("plain");
        let plain = render(&report, &before, &after).unwrap();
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
