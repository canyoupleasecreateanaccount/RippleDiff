//! `report.html`: one offline file with the interactive report (SDD §9.4,
//! §10). The frontend (`frontend/`, built into `assets/report/app.js` and
//! `app.css`) and the simulator (`wasm/`, built into
//! `assets/report/simulator.wasm`) are embedded at compile time; rebuild
//! them with `scripts/build-report-assets.sh`.
//!
//! The page loads nothing from the network: a Content-Security-Policy
//! allows only the inline script and style, wasm compilation, and a Worker
//! created from a Blob. Repository data is embedded as JSON in a
//! non-executable script element, with `</` and `<!--` escaped so it cannot
//! end the element; the frontend renders all strings as text.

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

/// Make text safe inside a `<script>` element.
fn script_safe(text: &str) -> String {
    text.replace("</", "<\\/").replace("<!--", "<\\!--")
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
        css = script_safe(APP_CSS).replace("</style", "<\\/style"),
        data = script_safe(&data),
        wasm = base64(SIMULATOR_WASM),
        js = script_safe(APP_JS),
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

    #[test]
    fn script_safe_cannot_close_the_element() {
        let s = script_safe(r#"{"x":"</script><script>alert(1)</script><!--"}"#);
        assert!(!s.to_ascii_lowercase().contains("</script"));
        assert!(!s.contains("<!--"));
    }

    #[test]
    fn simulator_asset_has_the_expected_abi() {
        // The ABI export is checked at runtime by the page too; here we only
        // make sure the embedded file is a wasm module.
        assert_eq!(&SIMULATOR_WASM[..4], b"\0asm");
    }
}
