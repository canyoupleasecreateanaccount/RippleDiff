import { ownerFunction, sourceLines } from './data.js';

function Source({ index, side, node }) {
  const owner = ownerFunction(index, side, node);
  const span = owner?.source || node?.source;
  const src = sourceLines(index, side, span);
  if (!src) return <p className="rd-muted">Source not included in this report.</p>;
  const [hs, he] = node.source ? [node.source.start_line, node.source.end_line] : [0, -1];
  return (
    <pre className="rd-source" aria-label={`${side} source`}>
      {src.lines.map((line, i) => {
        const n = src.from + i;
        return (
          <div key={n} className={n >= hs && n <= he ? 'rd-hl' : undefined}>
            <span className="rd-ln">{n}</span>
            {line || ' '}
          </div>
        );
      })}
    </pre>
  );
}

function spanText(span) {
  if (!span) return '—';
  return `${span.path}:${span.start_line}:${span.start_column}–${span.end_line}:${span.end_column}`;
}

function CellValues({ cells, id }) {
  if (!cells || !id) return null;
  const list = cells.all.filter((c) => c.id === id);
  if (!list.length) return <span className="rd-muted">not produced in this run</span>;
  return (
    <ul className="rd-cells">
      {list.map((c) => (
        <li key={`${c.id}-${c.occurrence}`}>
          <span className={`rd-status s-${c.status.toLowerCase()}`}>{c.status.replace('_', ' ')}</span>{' '}
          {c.value ? <code>{c.value.repr}</code> : null}
          {c.value ? <span className="rd-muted"> ({c.value.type})</span> : null}
          {c.occurrence > 1 ? <span className="rd-muted"> #{c.occurrence}</span> : null}
          {c.provenance && c.provenance !== 'COMPUTED' ? <span className="rd-badge b-prov">{c.provenance.toLowerCase()}</span> : null}
          {c.reason ? <div className="rd-muted rd-reason">{c.reason}</div> : null}
        </li>
      ))}
    </ul>
  );
}

export function Inspector({ index, selection, symbol, run, mode }) {
  if (!selection) {
    return (
      <aside className="rd-inspector" aria-label="Node inspector">
        <h2>Inspector</h2>
        <p className="rd-muted">Select a node in the graph or a caller in the list.</p>
      </aside>
    );
  }
  const sides = ['before', 'after'].filter((s) => selection.ids[s]);
  const anyNode = index.nodes[sides.includes('after') ? 'after' : 'before'].get(selection.ids[sides.includes('after') ? 'after' : 'before']);
  const impact = index.impacts.get(symbol);
  const caller = impact?.callers.find((c) => c.symbol === anyNode?.symbol && ['FUNCTION', 'MODULE', 'CLASS'].includes(anyNode?.kind));
  const reason = anyNode && index.incomplete.get(anyNode.symbol);
  const cellsBySide = run ? { before: { all: run.before.cells }, after: { all: run.after.cells } } : null;
  const calls = (side) => {
    const id = selection.ids[side];
    if (!id) return [];
    return index.edges[side].filter((e) => e.kind === 'CALLS' && (e.from === id || e.to === id));
  };
  return (
    <aside className="rd-inspector" aria-label="Node inspector">
      <h2>{anyNode?.kind === 'FUNCTION' ? anyNode.symbol : anyNode?.label || anyNode?.symbol}</h2>
      <dl className="rd-dl">
        <dt>Kind</dt>
        <dd>{anyNode?.kind}</dd>
        <dt>Function</dt>
        <dd><code>{anyNode?.symbol}</code></dd>
        {anyNode?.expression && (<><dt>Expression</dt><dd><code>{anyNode.expression}</code></dd></>)}
        {caller && (<><dt>Caller</dt><dd>{caller.kind.toLowerCase()}, distance {caller.distance}, {caller.resolution.toLowerCase()}, value flow <strong>{caller.value_flow}</strong></dd></>)}
        {reason && (<><dt>Not fully modeled</dt><dd className="rd-reason">{reason}</dd></>)}
      </dl>
      {sides.map((side) => {
        const node = index.nodes[side].get(selection.ids[side]);
        if (!node) return null;
        if (mode !== 'compare' && side !== mode) return null;
        return (
          <section key={side} className={`rd-side rd-side-${side}`}>
            <h3>{side === 'before' ? 'Before' : 'After'}</h3>
            <div className="rd-id"><code>{node.id}</code></div>
            <div className="rd-muted">{spanText(node.source)}</div>
            {cellsBySide && (
              <div>
                <h4>Scenario value</h4>
                <CellValues cells={cellsBySide[side]} id={node.id} />
              </div>
            )}
            <Source index={index} side={side} node={node} />
            {calls(side).length > 0 && (
              <details>
                <summary>Call evidence ({calls(side).length})</summary>
                <ul className="rd-evidence">
                  {calls(side).map((e) => (
                    <li key={e.id}>
                      <code>{e.callsite?.id}</code> {e.resolution.toLowerCase()}
                      <div className="rd-muted">{spanText(e.callsite?.source)} → {index.nodes[side].get(e.to)?.symbol}</div>
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </section>
        );
      })}
    </aside>
  );
}
