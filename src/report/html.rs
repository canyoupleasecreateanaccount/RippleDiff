//! `report.html`: one offline file with the interactive report (SDD §9.4,
//! §10). The frontend (`frontend/`, built into `assets/report/app.js` and
//! `app.css`) and the simulator (`wasm/`, built into
//! `assets/report/simulator.wasm`) are embedded at compile time; rebuild
//! them with `scripts/build-report-assets.sh`.
//!
//! The page loads nothing from the network: a Content-Security-Policy
//! allows only the embedded script (named by its SHA-256 hash, so no other
//! inline script or event handler attribute runs), inline style, wasm
//! compilation, and a Worker created from a Blob. Repository data is embedded
//! in non-executable script elements as base64 of gzipped JSON, so no text of
//! it can end an element or open a comment; the frontend renders all strings
//! as text. The long lists of the report are elements of their own, in parts
//! a browser can hold as one string. The frontend's own script and style are
//! embedded as built, after a check that they contain nothing that would end
//! their element.

use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flate2::{Compression, write::GzEncoder};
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

/// The report without its long lists and the modules, which are parts of
/// their own.
#[derive(Serialize)]
struct Embedded<'a> {
    report: &'a AnalysisReport,
    bundles: Bundles,
    /// The text of `verify-prompt.md`, for the report's copy button.
    verify_prompt: &'a str,
}

#[derive(Serialize)]
struct Bundles {}

/// JSON text in one element, in bytes before it is compressed. The page reads
/// each element as one string; the longest string of Chromium is about
/// 512 MB.
const PART_BYTES: u64 = 32 << 20;

/// A writer that counts what goes through it.
struct Counted<W> {
    inner: W,
    bytes: u64,
}

impl<W: Write> Write for Counted<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

type Part = Counted<BufWriter<GzEncoder<Vec<u8>>>>;

/// The script elements that hold the report's data.
#[derive(Default)]
struct Parts {
    html: String,
    /// Bytes of JSON in them before it was compressed.
    bytes: u64,
}

impl Parts {
    fn open() -> Part {
        // The serializer writes a few bytes at a time, which the encoder
        // takes twice as long for.
        let gz = GzEncoder::new(Vec::new(), Compression::new(LEVEL));
        Counted {
            inner: BufWriter::with_capacity(1 << 16, gz),
            bytes: 0,
        }
    }

    /// `path` says where in the data the JSON belongs; the page splits it at
    /// the dots.
    fn close(&mut self, path: &str, part: Part) -> Result<()> {
        self.bytes += part.bytes;
        let gz = part.inner.into_inner().map_err(io::Error::from);
        let gz = gz
            .and_then(GzEncoder::finish)
            .context("cannot compress report data")?;
        self.html.push_str(
            "<script type=\"application/octet-stream\" class=\"ripplediff-data\" data-path=\"",
        );
        self.html.push_str(path);
        self.html.push_str("\">");
        self.html.push_str(&base64(&gz));
        self.html.push_str("</script>\n");
        Ok(())
    }

    fn value(&mut self, path: &str, value: &impl Serialize) -> Result<()> {
        let mut part = Self::open();
        serde_json::to_writer(&mut part, value).context("cannot serialize report data")?;
        self.close(path, part)
    }

    /// A list in as many elements as it needs; the page puts them together.
    fn rows<T: Serialize>(&mut self, path: &str, rows: &[T], part_bytes: u64) -> Result<()> {
        let mut rest = rows.iter().peekable();
        while rest.peek().is_some() {
            let mut part = Self::open();
            let mut mark = b'[';
            while part.bytes < part_bytes
                && let Some(row) = rest.next()
            {
                part.write_all(&[mark])?;
                serde_json::to_writer(&mut part, row).context("cannot serialize report data")?;
                mark = b',';
            }
            part.write_all(b"]")?;
            self.close(path, part)?;
        }
        Ok(())
    }
}

/// Compression of the embedded data: this level makes the lists of a large
/// report about as small as the highest one, in a fraction of its time.
const LEVEL: u32 = 4;

/// The data of the page as script elements. The long lists are taken out of
/// the report while the rest of it is written, and put back.
fn data_elements(
    report: &mut AnalysisReport,
    before: &BundleData,
    after: &BundleData,
    verify_prompt: &str,
    part_bytes: u64,
) -> Result<Parts> {
    let mut parts = Parts::default();
    macro_rules! lists {
        ($($path:literal $($field:ident).+;)+) => {
            $(parts.rows($path, &report.$($field).+, part_bytes)?;)+
            let taken = ($(std::mem::take(&mut report.$($field).+),)+);
            let written = parts.value("", &Embedded { report, bundles: Bundles {}, verify_prompt });
            ($(report.$($field).+,)+) = taken;
            written?;
        };
    }
    lists! {
        "report.snapshots.before.nodes" snapshots.before.nodes;
        "report.snapshots.before.edges" snapshots.before.edges;
        "report.snapshots.before.unresolved_calls" snapshots.before.unresolved_calls;
        "report.snapshots.after.nodes" snapshots.after.nodes;
        "report.snapshots.after.edges" snapshots.after.edges;
        "report.snapshots.after.unresolved_calls" snapshots.after.unresolved_calls;
        "report.matches" matches;
        "report.impacts" impacts;
        "report.value_impacts" value_impacts;
        "report.node_matches" node_matches;
        "report.explorations" explorations;
    }
    parts.value("bundles.before", before)?;
    parts.value("bundles.after", after)?;
    Ok(parts)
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

/// The page, and how many bytes of JSON it holds before compression.
fn render(
    report: &mut AnalysisReport,
    before: &BundleData,
    after: &BundleData,
    verify_prompt: &str,
) -> Result<(String, u64)> {
    anyhow::ensure!(
        script_is_embeddable(APP_JS) && style_is_embeddable(APP_CSS),
        "the built report assets contain text that would end their HTML element; rebuild them"
    );
    let data = data_elements(report, before, after, verify_prompt, PART_BYTES)?;
    let mut wasm = GzEncoder::new(Vec::new(), Compression::new(LEVEL));
    wasm.write_all(SIMULATOR_WASM)?;
    let wasm = base64(&wasm.finish()?);
    let title = format!(
        "RippleDiff {}..{}",
        &report.comparison.base_sha[..report.comparison.base_sha.len().min(8)],
        &report.comparison.head_sha[..report.comparison.head_sha.len().min(8)]
    );
    let html = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<title>{title}</title>\n<style>{css}</style>\n</head>\n<body>\n\
<noscript>This report needs JavaScript. The same data is in analysis.json.</noscript>\n\
<div id=\"root\"></div>\n\
{data}\
<script id=\"ripplediff-wasm\" type=\"application/octet-stream\">{wasm}</script>\n\
<script>{js}</script>\n</body>\n</html>\n",
        csp = content_security_policy(APP_JS),
        css = APP_CSS,
        data = data.html,
        js = APP_JS,
    );
    Ok((html, data.bytes))
}

/// The written page.
pub struct Page {
    pub path: PathBuf,
    /// Bytes of JSON the browser reads from it.
    pub data_bytes: u64,
}

pub fn write(
    dir: &Path,
    report: &mut AnalysisReport,
    before: &BundleData,
    after: &BundleData,
    verify_prompt: &str,
) -> Result<Page> {
    let (html, data_bytes) = render(report, before, after, verify_prompt)?;
    let path = super::write_atomic(dir, HTML_FILE, html.as_bytes())?;
    Ok(Page { path, data_bytes })
}

/// What to say about a page with `bytes` of JSON that a browser may fail to
/// open.
///
/// The parsed data needs two to three times as much memory, and a page of
/// Chromium has at most 4 GB. One with 1 GB of JSON opened in 8 s.
pub fn size_warning(bytes: u64) -> Option<String> {
    (bytes > 1_000_000_000).then(|| {
        format!(
            "{} MB of data, more than a browser may open; summary.md and analysis.json have the \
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
        let (mut report, before, after) = sample("plain");
        let (html, _) = render(&mut report, &before, &after, "").unwrap();
        // The only script element without attributes; it ends the body.
        let start = html.find("\n<script>").unwrap() + "\n<script>".len();
        let end = html.rfind("</script>").unwrap();
        let hash = base64(&sha256(&html.as_bytes()[start..end]));
        assert!(html.contains(&format!("script-src 'sha256-{hash}' ")));
    }

    #[test]
    fn a_page_too_large_for_a_browser_is_named() {
        assert_eq!(size_warning(560_000_000), None);
        let warning = size_warning(1_200_000_000).unwrap();
        assert!(warning.starts_with("1200 MB of data, "));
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

    fn from_base64(text: &str) -> Vec<u8> {
        let digit = |c: u8| {
            (b'A'..=b'Z')
                .chain(b'a'..=b'z')
                .chain(b'0'..=b'9')
                .chain(*b"+/")
                .position(|d| d == c)
                .map(|n| n as u32)
        };
        let mut out = Vec::new();
        for four in text.as_bytes().chunks(4) {
            let digits: Vec<u32> = four.iter().filter_map(|c| digit(*c)).collect();
            let n = digits
                .iter()
                .chain([0; 4].iter())
                .take(4)
                .fold(0, |n, d| n << 6 | d);
            out.extend_from_slice(&n.to_be_bytes()[1..digits.len()]);
        }
        out
    }

    /// The path and the JSON of each data element, as the page reads them.
    fn data_parts(html: &str) -> Vec<(String, serde_json::Value)> {
        html.split(
            "<script type=\"application/octet-stream\" class=\"ripplediff-data\" data-path=\"",
        )
        .skip(1)
        .map(|rest| {
            let (path, rest) = rest.split_once("\">").expect("the tag ends");
            let (text, _) = rest.split_once("</script>").expect("the element ends");
            let gz = from_base64(text);
            let json = flate2::read::GzDecoder::new(gz.as_slice());
            let value = serde_json::from_reader(json).expect("gzipped JSON");
            (path.to_owned(), value)
        })
        .collect()
    }

    /// The data as the page puts it together.
    fn data(html: &str) -> serde_json::Value {
        let parts = data_parts(html);
        let (_, mut data) = parts.iter().find(|p| p.0.is_empty()).unwrap().clone();
        for (path, value) in parts.into_iter().filter(|p| !p.0.is_empty()) {
            let at = path.split('.').fold(&mut data, |at, name| &mut at[name]);
            match (at, value) {
                (serde_json::Value::Array(list), serde_json::Value::Array(rows)) => {
                    list.extend(rows);
                }
                (at, value) => *at = value,
            }
        }
        data
    }

    fn expected(
        report: &AnalysisReport,
        before: &BundleData,
        after: &BundleData,
        prompt: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "report": serde_json::to_value(report).unwrap(),
            "bundles": {
                "before": serde_json::to_value(before).unwrap(),
                "after": serde_json::to_value(after).unwrap(),
            },
            "verify_prompt": prompt,
        })
    }

    #[test]
    fn hostile_text_round_trips_through_the_data_elements() {
        let (mut report, before, after) = sample(HOSTILE);
        let (html, bytes) = render(&mut report, &before, &after, HOSTILE).unwrap();
        let data = data(&html);
        assert_eq!(data, expected(&report, &before, &after, HOSTILE));
        assert_eq!(
            data["report"]["diagnostics"][0]["message"],
            serde_json::Value::from(HOSTILE)
        );
        assert!(
            data["bundles"]["after"]["modules"][0]["text"]
                .as_str()
                .unwrap()
                .contains(HOSTILE)
        );
        // The elements without lists hold the same text as one document,
        // but for the two places the modules are put in.
        let whole = serde_json::to_string(&data).unwrap().len() as u64;
        assert!(bytes > whole - 50 && bytes <= whole, "{bytes} of {whole}");
    }

    #[test]
    fn long_lists_are_split_and_left_in_the_report() {
        let (mut report, before, after) = sample("plain");
        report.snapshots.after.nodes = (0..5)
            .map(|n| crate::model::Node {
                id: format!("h:fn:m.f{n}").into(),
                kind: crate::model::NodeKind::Function,
                language: "python",
                symbol: format!("m.f{n}").into(),
                source: None,
                function: None,
                label: None,
                expression: None,
            })
            .collect();
        let whole = expected(&report, &before, &after, "");
        for (part_bytes, elements) in [(1, 5), (PART_BYTES, 1)] {
            let parts = data_elements(&mut report, &before, &after, "", part_bytes).unwrap();
            let nodes = data_parts(&parts.html)
                .into_iter()
                .filter(|p| p.0 == "report.snapshots.after.nodes")
                .count();
            assert_eq!(nodes, elements);
            assert_eq!(data(&parts.html), whole);
            assert_eq!(report.snapshots.after.nodes.len(), 5);
        }
    }

    #[test]
    fn hostile_text_adds_no_element_boundaries() {
        let (mut report, before, after) = sample(HOSTILE);
        let (hostile, _) = render(&mut report, &before, &after, HOSTILE).unwrap();
        let (mut report, before, after) = sample("plain");
        let (plain, _) = render(&mut report, &before, &after, "").unwrap();
        let count = |html: &str, needle: &str| html.to_ascii_lowercase().matches(needle).count();
        for html in [&hostile, &plain] {
            // The script elements we write (the data without lists, the
            // modules of both versions, wasm, app) and the style.
            assert_eq!(html.matches("\n<script").count(), 5);
            assert_eq!(count(html, "</script"), 5);
            assert_eq!(count(html, "</style"), 1);
            assert_eq!(count(html, "<!--"), 0);
            assert!(html.ends_with("</script>\n</body>\n</html>\n"));
        }
        // Every `<script` is one of ours or is in the app's own code.
        assert_eq!(count(&hostile, "<script"), count(&plain, "<script"));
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
