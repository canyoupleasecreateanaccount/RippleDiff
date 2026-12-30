//! On-disk cache of a snapshot's call graph (`--cache-dir`).
//!
//! PyCG is most of the static phase on large code bases, and a base commit
//! is analyzed again for every head compared with it (each push to a pull
//! request). The call graph PyCG gives depends only on the Python files
//! analyzed, the source root and the object cap: an entry is keyed by a
//! digest of those and of the versions of RippleDiff and PyCG, and holds
//! the graph and the diagnostics PyCG gave, as gzipped JSON (about a
//! twelfth of its size: ids repeat). The base of one run is often the head
//! of an earlier one: ids get the side they are read for. A missing, unreadable or mismatched
//! entry is computed again; a failed analysis is not stored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ParsedModule, Side, diag};
use crate::fast::{Id, Known, sharing};
use crate::model::{
    Callsite, Diagnostic, Edge, EdgeKind, Node, NodeKind, Resolution, Severity, SnapshotGraph,
    Span, UnresolvedCall,
};

/// Changes whenever what is stored or how PyCG's output is read changes.
const FORMAT: &str = "rd-callgraph-6";
/// The PyCG revision RippleDiff builds with (Cargo.toml).
const PYCG_REV: &str = "b9c8fdfc6ce1b62ed2c3c46a4b6d93b321edcd1f";

#[derive(Serialize, Deserialize)]
struct CachedNode {
    id: Id,
    kind: NodeKind,
    symbol: Id,
    source: Option<Span>,
    function: Option<Id>,
    label: Option<Id>,
    expression: Option<Id>,
}

#[derive(Serialize, Deserialize)]
struct CachedCallsite {
    id: Id,
    source: Option<Span>,
    construct: Id,
}

#[derive(Serialize, Deserialize)]
struct CachedEdge {
    kind: EdgeKind,
    from: Id,
    to: Id,
    resolution: Resolution,
    callsite: Option<CachedCallsite>,
    slot: Option<Id>,
}

#[derive(Serialize, Deserialize)]
struct CachedUnresolved {
    caller: Id,
    callsite: CachedCallsite,
    cause: Id,
    name: Option<Id>,
}

#[derive(Serialize, Deserialize)]
struct CachedDiagnostic {
    code: String,
    severity: Severity,
    message: String,
    path: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    key: String,
    nodes: Vec<CachedNode>,
    edges: Vec<CachedEdge>,
    unresolved: Vec<CachedUnresolved>,
    diagnostics: Vec<CachedDiagnostic>,
}

/// A call graph read from the cache, with the diagnostics PyCG gave.
pub(super) struct Cached {
    pub graph: SnapshotGraph,
    pub diagnostics: Vec<Diagnostic>,
}

/// Digest of what the call graph depends on (two FNV-1a 64-bit hashes
/// with different offsets: 128 bits). `read_as` holds the modules PyCG
/// reads with another text (see `descriptors`).
pub(super) fn key(
    modules: &BTreeMap<String, ParsedModule>,
    read_as: &BTreeMap<String, String>,
    source_root: &str,
    cap: u32,
) -> String {
    let mut a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut b: u64 = 0x6c62_272e_07bb_0142;
    let mut feed = |bytes: &[u8]| {
        for &x in bytes.iter().chain([0xffu8].iter()) {
            a = (a ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3);
            b = (b ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01b3 ^ 0x2_0000);
        }
    };
    feed(FORMAT.as_bytes());
    feed(env!("CARGO_PKG_VERSION").as_bytes());
    feed(PYCG_REV.as_bytes());
    feed(source_root.as_bytes());
    feed(&cap.to_le_bytes());
    for (name, m) in modules {
        feed(name.as_bytes());
        feed(m.path.as_bytes());
        feed(read_as.get(name).unwrap_or(&m.text).as_bytes());
    }
    format!("{a:016x}{b:016x}")
}

fn file(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("callgraph-{key}.json.gz"))
}

/// The cached call graph for `key`, if there is a readable one.
pub(super) fn load(dir: &Path, key: &str, side: Side) -> Option<Cached> {
    use std::io::Read;
    let gz = std::fs::File::open(file(dir, key)).ok()?;
    let mut text = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut text)
        .ok()?;
    let entry: Entry = sharing(|| serde_json::from_slice(&text)).ok()?;
    drop(text);
    if entry.key != key {
        return None;
    }
    let callsite = |c: CachedCallsite| Callsite {
        id: c.id,
        source: c.source,
        construct: c.construct,
    };
    let mut graph = SnapshotGraph {
        sha: String::new(),
        nodes: entry
            .nodes
            .into_iter()
            .map(|n| Node {
                id: n.id,
                kind: n.kind,
                language: "python",
                symbol: n.symbol,
                source: n.source,
                function: n.function,
                label: n.label,
                expression: n.expression,
            })
            .collect(),
        edges: entry
            .edges
            .into_iter()
            .map(|e| Edge {
                kind: e.kind,
                from: e.from,
                to: e.to,
                resolution: e.resolution,
                callsite: e.callsite.map(callsite),
                slot: e.slot,
            })
            .collect(),
        unresolved_calls: entry
            .unresolved
            .into_iter()
            .map(|u| UnresolvedCall {
                caller: u.caller,
                callsite: callsite(u.callsite),
                cause: u.cause,
                name: u.name,
            })
            .collect(),
    };
    move_to(side, &mut graph);
    let diagnostics = entry
        .diagnostics
        .into_iter()
        .map(|d| Some(diag(code(&d.code)?, d.severity, d.message, side, d.path)))
        .collect::<Option<Vec<Diagnostic>>>()?;
    Some(Cached { graph, diagnostics })
}

/// Gives the ids of a graph stored for the other side the prefix of this
/// one.
fn move_to(side: Side, graph: &mut SnapshotGraph) {
    let prefix = side.prefix();
    let of_side = |id: &str| id.split_once(':').is_some_and(|(p, _)| p == prefix);
    if graph.nodes.first().is_none_or(|n| of_side(&n.id)) {
        return;
    }
    let mut known = Known::default();
    let mut moved = |id: &mut Id| {
        if let Some((_, rest)) = id.split_once(':') {
            *id = known.id(&format!("{prefix}:{rest}"));
        }
    };
    for n in &mut graph.nodes {
        moved(&mut n.id);
        n.function.iter_mut().for_each(&mut moved);
    }
    for e in &mut graph.edges {
        moved(&mut e.from);
        moved(&mut e.to);
        e.callsite.iter_mut().for_each(|c| moved(&mut c.id));
    }
    for u in &mut graph.unresolved_calls {
        moved(&mut u.caller);
        moved(&mut u.callsite.id);
    }
}

/// The codes of diagnostics the call graph analysis gives.
fn code(c: &str) -> Option<&'static str> {
    ["RD301", "RD302", "RD303", "RD304"]
        .into_iter()
        .find(|k| *k == c)
}

/// Store the call graph for `key` (best effort: a cache that cannot be
/// written is no error). Written to a temporary file and renamed, so a
/// concurrent reader sees a whole entry or none.
pub(super) fn store(dir: &Path, key: &str, graph: &SnapshotGraph, diagnostics: &[Diagnostic]) {
    if diagnostics.iter().any(|d| code(d.code).is_none()) {
        return;
    }
    let callsite = |c: &Callsite| CachedCallsite {
        id: c.id.clone(),
        source: c.source.clone(),
        construct: c.construct.clone(),
    };
    let entry = Entry {
        key: key.to_owned(),
        nodes: graph
            .nodes
            .iter()
            .map(|n| CachedNode {
                id: n.id.clone(),
                kind: n.kind,
                symbol: n.symbol.clone(),
                source: n.source.clone(),
                function: n.function.clone(),
                label: n.label.clone(),
                expression: n.expression.clone(),
            })
            .collect(),
        edges: graph
            .edges
            .iter()
            .map(|e| CachedEdge {
                kind: e.kind,
                from: e.from.clone(),
                to: e.to.clone(),
                resolution: e.resolution,
                callsite: e.callsite.as_ref().map(callsite),
                slot: e.slot.clone(),
            })
            .collect(),
        unresolved: graph
            .unresolved_calls
            .iter()
            .map(|u| CachedUnresolved {
                caller: u.caller.clone(),
                callsite: callsite(&u.callsite),
                cause: u.cause.clone(),
                name: u.name.clone(),
            })
            .collect(),
        diagnostics: diagnostics
            .iter()
            .map(|d| CachedDiagnostic {
                code: d.code.to_owned(),
                severity: d.severity,
                message: d.message.clone(),
                path: d.path.clone(),
            })
            .collect(),
    };
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    if serde_json::to_writer(&mut gz, &entry).is_err() {
        return;
    }
    let Ok(bytes) = gz.finish() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let target = file(dir, key);
    let tmp = dir.join(format!(".callgraph-{key}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, &target).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}
