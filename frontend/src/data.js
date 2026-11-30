// Embedded report data and derived indexes. Everything here treats the
// analyzed project as data: strings are only ever rendered as text.

export function readEmbedded() {
  const el = document.getElementById('ripplediff-data');
  return JSON.parse(el ? el.textContent : '{}');
}

export function readWasmBase64() {
  const el = document.getElementById('ripplediff-wasm');
  return el ? el.textContent.trim() : '';
}

const SIDES = ['before', 'after'];

/** Strip the snapshot prefix (`b:` / `h:`) so ids can be compared across versions. */
export function bare(id) {
  return id ? id.replace(/^[bh]:/, '') : id;
}

export function shortSymbol(symbol) {
  if (!symbol) return '';
  const parts = symbol.split('.');
  return parts.slice(-2).join('.');
}

export function buildIndex(data) {
  const report = data.report;
  const nodes = { before: new Map(), after: new Map() };
  const edges = { before: [], after: [] };
  for (const side of SIDES) {
    for (const n of report.snapshots[side].nodes) nodes[side].set(n.id, n);
    edges[side] = report.snapshots[side].edges;
  }
  // before id -> after id for aligned flow nodes; function nodes align by symbol.
  const beforeToAfter = new Map();
  const afterToBefore = new Map();
  for (const m of report.node_matches || []) {
    if (m.before_id && m.after_id) {
      beforeToAfter.set(m.before_id, m.after_id);
      afterToBefore.set(m.after_id, m.before_id);
    }
  }
  const matchStatus = new Map();
  for (const m of report.node_matches || []) {
    if (m.after_id) matchStatus.set(m.after_id, m.status);
    if (m.before_id) matchStatus.set(m.before_id, m.status);
  }
  const symbolStatus = new Map(report.matches.map((m) => [m.symbol, m]));
  const changed = report.changed_symbols;
  const impacts = new Map(report.impacts.map((i) => [i.changed_symbol, i]));
  const valueImpacts = new Map((report.value_impacts || []).map((v) => [v.changed_symbol, v]));
  const incomplete = new Map();
  for (const d of report.diagnostics) {
    if (d.code === 'RD401') {
      const m = /in (\S+?):/.exec(d.message);
      if (m) incomplete.set(m[1], d.message);
    }
  }
  const sources = { before: new Map(), after: new Map() };
  for (const side of SIDES) {
    const b = data.bundles && data.bundles[side];
    if (!b) continue;
    for (const m of b.modules) sources[side].set(m.path, m.text);
  }
  /** Key used to merge both versions in Compare mode. */
  const compareKey = (side, id) => {
    if (side === 'before') return bare(beforeToAfter.get(id) || id);
    return bare(id);
  };
  return { report, data, nodes, edges, beforeToAfter, afterToBefore, matchStatus, symbolStatus, changed, impacts, valueImpacts, incomplete, sources, compareKey };
}

/** Lines `start..end` (1-based, inclusive) of a file in one snapshot, or null. */
export function sourceLines(index, side, span, context = 0) {
  if (!span) return null;
  const text = index.sources[side].get(span.path);
  if (text == null) return null;
  const lines = text.split('\n');
  const from = Math.max(1, span.start_line - context);
  const to = Math.min(lines.length, span.end_line + context);
  return { from, lines: lines.slice(from - 1, to), highlight: [span.start_line, span.end_line] };
}

/** The function node (kind FUNCTION) owning a node, in its snapshot. */
export function ownerFunction(index, side, node) {
  if (!node) return null;
  if (node.kind === 'FUNCTION') return node;
  if (node.function) return index.nodes[side].get(node.function) || null;
  return null;
}

/** Parameters of a function in a bundle, in source order, from its flow nodes. */
export function entryParams(data, side, symbol) {
  const b = data.bundles && data.bundles[side];
  if (!b) return [];
  return Object.entries(b.flow.nodes)
    .filter(([, n]) => n.function === symbol && n.kind === 'PARAMETER')
    .sort((x, y) => x[1].span.start_line - y[1].span.start_line || x[1].span.start_column - y[1].span.start_column)
    .map(([, n]) => n.label);
}

/** Enum members known to the slice bundles: [{symbol, label}]. */
export function enumMembers(data) {
  const out = new Map();
  for (const side of SIDES) {
    const classes = data.bundles?.[side]?.enums?.classes || {};
    for (const [cls, def] of Object.entries(classes)) {
      for (const m of def.members) {
        if (m.alias_of) continue;
        const symbol = `${cls}.${m.name}`;
        out.set(symbol, { symbol, label: `${cls.split('.').pop()}.${m.name}`, title: symbol });
      }
    }
  }
  return [...out.values()].sort((a, b) => a.symbol.localeCompare(b.symbol));
}

/** Functions that can be simulated (present in a bundle). */
export function simulatableFunctions(data) {
  const out = new Set();
  for (const side of SIDES) {
    const b = data.bundles && data.bundles[side];
    if (b) for (const f of b.flow.functions) out.add(f);
  }
  return [...out].sort();
}

// Builtins and str methods the evaluator computes itself.
const SIMULATED_CALLS = new Set(['min', 'max', 'abs', 'len', 'str', 'int', 'float', 'bool', 'round', 'str.lower', 'str.upper', 'str.strip', 'str.lstrip', 'str.rstrip', 'str.startswith', 'str.endswith'].map((n) => `<builtin>.${n}`));

/** Callees in the slice that cannot be simulated without a stub. */
export function stubCandidates(data, entry) {
  const out = new Set();
  for (const side of SIDES) {
    const b = data.bundles && data.bundles[side];
    if (!b) continue;
    const defined = new Set(b.scopes.map((s) => s.symbol));
    const methods = new Set(b.methods);
    const reach = new Set([entry]);
    const queue = [entry];
    while (queue.length) {
      const f = queue.shift();
      for (const [site, targets] of Object.entries(b.call_targets)) {
        const owner = site.split(':').slice(2).join(':').split('@')[0];
        if (owner !== f) continue;
        for (const t of targets) {
          const supported = SIMULATED_CALLS.has(t) || Boolean(b.enums?.classes?.[t]);
          const exception = /^<builtin>\..*(Error|Exception|Warning)$/.test(t);
          if (defined.has(t) && !methods.has(t)) {
            if (!reach.has(t)) {
              reach.add(t);
              queue.push(t);
            }
          } else if (!supported && !exception) {
            out.add(t);
          }
        }
      }
    }
  }
  return [...out].sort();
}

/** A run's summary flags, used by the case filters. */
export function runFlags(run) {
  const comps = run.comparisons || [];
  const branchChanged = comps.some((c) => c.kind === 'CONDITION' && c.comparison === 'DIFFERENT') || comps.some((c) => c.status_changed);
  const outputChanged = run.result.comparison === 'DIFFERENT' || run.result.status_changed;
  return { branchChanged, outputChanged };
}

export function resultText(side) {
  if (!side) return '—';
  if (side.status === 'VALUE' && side.result) return side.result.repr;
  return side.status;
}
