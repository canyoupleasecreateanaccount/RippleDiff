import { useMemo } from 'react';
import { ReactFlow, Background, Controls, Handle, Position } from '@xyflow/react';
import dagre from '@dagrejs/dagre';
import { bare, shortSymbol } from './data.js';

const NODE_W = 230;
const NODE_H = 66;
const SIDES = ['before', 'after'];

function symbolIds(index, side) {
  const m = new Map();
  for (const n of index.nodes[side].values()) {
    if (n.kind === 'FUNCTION' || n.kind === 'MODULE' || n.kind === 'CLASS') m.set(n.symbol, n.id);
  }
  return m;
}

/** Node ids per side for the current view, with ordering hints (distance). */
function viewSets(index, symbol, view, limit) {
  const sets = { before: new Map(), after: new Map() };
  const impact = index.impacts.get(symbol);
  const changed = index.changed.find((c) => c.symbol === symbol);
  if (view === 'callers') {
    for (const side of SIDES) {
      const ids = symbolIds(index, side);
      const own = changed && (side === 'before' ? changed.before_id : changed.after_id);
      if (own && index.nodes[side].has(own)) sets[side].set(own, 0);
      for (const c of impact ? impact.callers : []) {
        if (!c.snapshots.includes(side)) continue;
        const id = ids.get(c.symbol);
        if (id) sets[side].set(id, c.distance);
      }
    }
  } else {
    const v = index.valueImpacts.get(symbol);
    for (const side of SIDES) {
      for (const n of v ? v[side] : []) {
        if (index.nodes[side].has(n.id)) sets[side].set(n.id, n.distance);
      }
    }
  }
  let truncated = 0;
  for (const side of SIDES) {
    if (sets[side].size > limit) {
      const keep = [...sets[side].entries()].sort((a, b) => a[1] - b[1] || (a[0] < b[0] ? -1 : 1)).slice(0, limit);
      truncated = Math.max(truncated, sets[side].size - limit);
      sets[side] = new Map(keep);
    }
  }
  return { sets, truncated };
}

function FlowNode({ data }) {
  return (
    <div className={`rd-node ${data.classes}`} title={data.title}>
      <Handle type="target" position={Position.Top} />
      <div className="rd-node-head">
        <span className="rd-kind">{data.kind}</span>
        {data.badges.map((b) => (
          <span key={b.text} className={`rd-badge ${b.cls}`}>{b.text}</span>
        ))}
      </div>
      <div className="rd-node-title">{data.label}</div>
      {data.value != null && <div className="rd-node-value">{data.value}</div>}
      <Handle type="source" position={Position.Bottom} />
    </div>
  );
}

const nodeTypes = { rd: FlowNode };

function layout(nodes, edges) {
  const g = new dagre.graphlib.Graph();
  g.setGraph({ rankdir: 'TB', nodesep: 28, ranksep: 46 });
  g.setDefaultEdgeLabel(() => ({}));
  for (const n of nodes) g.setNode(n.id, { width: NODE_W, height: NODE_H });
  for (const e of edges) g.setEdge(e.source, e.target);
  dagre.layout(g);
  return nodes.map((n) => {
    const p = g.node(n.id);
    return { ...n, position: { x: p.x - NODE_W / 2, y: p.y - NODE_H / 2 } };
  });
}

export function buildGraph(index, { symbol, view, mode, cells, limit }) {
  const { sets, truncated } = viewSets(index, symbol, view, limit);
  const sides = mode === 'compare' ? SIDES : [mode];
  const merged = new Map();
  for (const side of sides) {
    for (const id of sets[side].keys()) {
      const key = mode === 'compare' ? index.compareKey(side, id) : id;
      const entry = merged.get(key) || { key, ids: {} };
      entry.ids[side] = id;
      merged.set(key, entry);
    }
  }
  const impact = index.impacts.get(symbol);
  const callerFlow = new Map((impact ? impact.callers : []).map((c) => [c.symbol, c.value_flow]));
  const changedSymbols = new Set(index.changed.map((c) => c.symbol));
  const nodes = [];
  for (const entry of merged.values()) {
    const side = entry.ids.after ? 'after' : 'before';
    const n = index.nodes[side].get(entry.ids[side]);
    if (!n) continue;
    const isFn = n.kind === 'FUNCTION' || n.kind === 'MODULE' || n.kind === 'CLASS';
    const badges = [];
    let classes = `kind-${n.kind.toLowerCase()}`;
    if (mode === 'compare') {
      if (!entry.ids.before) { badges.push({ text: 'added', cls: 'b-added' }); classes += ' st-added'; }
      else if (!entry.ids.after) { badges.push({ text: 'removed', cls: 'b-removed' }); classes += ' st-removed'; }
    }
    const status = isFn ? index.symbolStatus.get(n.symbol)?.status : index.matchStatus.get(entry.ids[side]);
    if (status === 'MODIFIED' || (isFn && changedSymbols.has(n.symbol))) { badges.push({ text: 'changed', cls: 'b-changed' }); classes += ' st-changed'; }
    if (isFn && callerFlow.has(n.symbol)) {
      const f = callerFlow.get(n.symbol);
      badges.push({ text: f.toLowerCase(), cls: `b-${f.toLowerCase()}` });
    }
    let value = null;
    if (cells) {
      const fmt = (s) => {
        const c = s && cells[s].get(entry.ids[s]);
        if (!c) return s && entry.ids[s] ? '·' : '—';
        return c.status === 'VALUE' ? c.value.repr : c.status.replace('_', ' ').toLowerCase();
      };
      if (!isFn) {
        value = mode === 'compare' ? `${fmt('before')} → ${fmt('after')}` : fmt(mode);
        const vb = cells.before?.get(entry.ids.before);
        const va = cells.after?.get(entry.ids.after);
        if (mode === 'compare' && vb && va && (vb.status !== va.status || (vb.value && va.value && vb.value.repr !== va.value.repr))) {
          classes += ' st-value-diff';
          badges.push({ text: 'Δ', cls: 'b-diff' });
        }
      }
    }
    const label = isFn ? shortSymbol(n.symbol) : `${n.label || ''}${n.expression && n.label !== n.expression ? ': ' + n.expression : ''}`;
    nodes.push({
      id: entry.key,
      type: 'rd',
      data: { kind: n.kind, label, badges, classes, value, title: `${entry.ids.before || ''} ${entry.ids.after || ''}`.trim(), ids: entry.ids },
      position: { x: 0, y: 0 },
    });
  }
  const present = new Set(nodes.map((n) => n.id));
  const edges = new Map();
  for (const side of sides) {
    for (const e of index.edges[side]) {
      if (view === 'callers' ? e.kind !== 'CALLS' : e.kind === 'CALLS') continue;
      if (!sets[side].has(e.from) || !sets[side].has(e.to)) continue;
      const s = mode === 'compare' ? index.compareKey(side, e.from) : e.from;
      const t = mode === 'compare' ? index.compareKey(side, e.to) : e.to;
      if (!present.has(s) || !present.has(t) || s === t) continue;
      const key = `${s}->${t}:${e.kind}`;
      const prev = edges.get(key);
      const inSides = new Set(prev ? prev.inSides : []);
      inSides.add(side);
      edges.set(key, {
        id: key,
        source: s,
        target: t,
        kind: e.kind,
        inSides,
        label: e.kind === 'CALLS' ? undefined : e.kind.replace(/_/g, ' ').toLowerCase(),
        animated: e.kind === 'RETURN_TO_CALL' || e.kind === 'ARG_TO_PARAM',
      });
    }
  }
  const edgeList = [...edges.values()].map(({ inSides, kind, ...e }) => {
    let cls = `edge-${kind.toLowerCase()}`;
    if (mode === 'compare' && inSides.size === 1) cls += inSides.has('after') ? ' edge-added' : ' edge-removed';
    return { ...e, className: cls };
  });
  return { nodes: layout(nodes, edgeList), edges: edgeList, truncated, total: nodes.length };
}

export function Graph({ index, symbol, view, mode, cells, limit, selected, onSelect }) {
  const g = useMemo(() => buildGraph(index, { symbol, view, mode, cells, limit }), [index, symbol, view, mode, cells, limit]);
  const nodes = g.nodes.map((n) => (n.id === selected ? { ...n, selected: true } : n));
  if (!g.nodes.length) {
    return <div className="rd-empty" role="status">No nodes for this view{view === 'value' ? ': the changed symbol has no value flow (for example a class or module change).' : '.'}</div>;
  }
  return (
    <div className="rd-graph" aria-label="Impact graph">
      {g.truncated > 0 && <div className="rd-truncated" role="status">Showing the {limit} nearest nodes; {g.truncated} more hidden.</div>}
      <ReactFlow
        nodes={nodes}
        edges={g.edges}
        nodeTypes={nodeTypes}
        fitView
        fitViewOptions={{ minZoom: 0.45, maxZoom: 1.1, padding: 0.08 }}
        minZoom={0.1}
        nodesDraggable={false}
        nodesConnectable={false}
        onNodeClick={(_, n) => onSelect(n.id, n.data.ids)}
        proOptions={{ hideAttribution: true }}
      >
        <Background gap={16} />
        <Controls showInteractive={false} />
      </ReactFlow>
    </div>
  );
}

export { bare };
