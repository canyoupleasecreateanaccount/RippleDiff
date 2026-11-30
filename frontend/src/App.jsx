import { useCallback, useMemo, useRef, useState } from 'react';
import { buildIndex, shortSymbol } from './data.js';
import { Graph } from './Graph.jsx';
import { Inspector } from './Inspector.jsx';
import { Scenarios, emptySpec, specFromRun } from './Scenarios.jsx';
import { specToJson } from './values.js';

const FLOWS = ['PROVEN', 'NONE', 'UNKNOWN'];

function short(sha) {
  return sha ? sha.slice(0, 12) : '';
}

function cellMaps(run) {
  if (!run) return null;
  const out = {};
  for (const side of ['before', 'after']) {
    const m = new Map();
    for (const c of run[side].cells) m.set(c.id, c);
    out[side] = m;
  }
  return out;
}

export function App({ data, sim }) {
  const index = useMemo(() => buildIndex(data), [data]);
  const report = data.report;
  const changed = report.changed_symbols;
  const [symbol, setSymbol] = useState(() => (changed.find((c) => c.kind === 'FUNCTION') || changed[0])?.symbol || null);
  const [view, setView] = useState('value');
  const [mode, setMode] = useState('compare');
  const [limit, setLimit] = useState(100);
  const [selection, setSelection] = useState(null);
  const [flowFilter, setFlowFilter] = useState({ PROVEN: true, NONE: true, UNKNOWN: true });
  const [changeFilter, setChangeFilter] = useState('all');
  const saved = useMemo(() => (report.scenario_runs || []).map((run) => ({ key: `report:${run.scenario_id}`, run })), [report]);
  const [active, setActive] = useState(saved[0] || null);
  const [editor, setEditorState] = useState(() => {
    if (saved[0]) return specFromRun(data, saved[0].run);
    const impact = report.impacts.find((i) => i.changed_symbol === symbol);
    const top = impact?.callers.filter((c) => c.value_flow === 'PROVEN').sort((a, b) => b.distance - a.distance)[0];
    return emptySpec(data, top?.symbol || symbol || '', null);
  });
  const [live, setLive] = useState({ state: 'idle' });
  const rev = useRef(0);
  const liveRev = useRef(0);
  const timer = useRef(null);
  const nextRev = useCallback(() => ++rev.current, []);

  const runLive = useCallback((spec) => {
    let text;
    try {
      text = specToJson(spec);
    } catch (e) {
      liveRev.current = nextRev();
      setLive({ state: 'error', error: e.message });
      setActive((a) => (a?.key === 'live' ? null : a));
      return;
    }
    const r = nextRev();
    liveRev.current = r;
    // Never show the previous values as current while computing.
    setActive((a) => (a?.key === 'live' ? null : a));
    setLive({ state: 'computing', rev: r });
    sim.run(text, r).then((res) => {
      if (res.rev !== liveRev.current) return; // a newer edit superseded this run
      if (res.run) {
        // Exposed for end-to-end tests and debugging; read-only data.
        window.__RIPPLEDIFF__.lastRun = { rev: r, run: res.run };
        setLive({ state: 'done', rev: r, ms: res.ms || 0 });
        setActive({ key: 'live', run: res.run });
      } else {
        setLive({ state: 'error', rev: r, error: res.error });
      }
    });
  }, [sim, nextRev]);

  const setEditor = useCallback((spec, run) => {
    setEditorState(spec);
    if (run) runLive(spec);
  }, [runLive]);

  const onEdit = useCallback((spec, now) => {
    setEditorState(spec);
    clearTimeout(timer.current);
    if (now) return runLive(spec);
    timer.current = setTimeout(() => runLive(spec), 200);
  }, [runLive]);

  const impact = index.impacts.get(symbol);
  const callers = (impact?.callers || []).filter((c) => flowFilter[c.value_flow]);
  const symbols = changed.filter((c) => changeFilter === 'all' || c.status === changeFilter);
  const cells = useMemo(() => cellMaps(active?.run), [active]);
  const selectIds = (ids) => {
    const side = ids.after ? 'after' : 'before';
    setSelection({ key: index.compareKey(side, ids[side]), ids });
  };
  const selectCaller = (c) => {
    const ids = {};
    for (const side of ['before', 'after']) {
      for (const n of index.nodes[side].values()) {
        if (n.symbol === c.symbol && ['FUNCTION', 'MODULE', 'CLASS'].includes(n.kind)) ids[side] = n.id;
      }
    }
    setView('callers');
    selectIds(ids);
  };
  const comp = report.comparison;
  return (
    <div className="rd-app">
      <header className="rd-header">
        <div>
          <h1>RippleDiff</h1>
          <span className="rd-muted">before <code>{short(comp.base_sha)}</code> → after <code>{short(comp.head_sha)}</code> ({comp.mode})</span>
        </div>
        <div className="rd-header-right">
          <span className={`rd-badge ${report.completeness.static_status === 'complete' ? 'b-same' : 'b-unknown'}`} title={report.completeness.reasons.join('\n')}>
            analysis {report.completeness.static_status}
          </span>
          <span className="rd-muted rd-warn">Contains source code and values from the repository. Share it like the code itself. Static impact is not a verification of runtime behavior.</span>
        </div>
      </header>

      <nav className="rd-sidebar" aria-label="Changes">
        <h2>Changed symbols</h2>
        <div className="rd-chips" role="radiogroup" aria-label="Change filter">
          {['all', 'MODIFIED', 'ADDED', 'REMOVED'].map((k) => (
            <label key={k}><input type="radio" name="chg" checked={changeFilter === k} onChange={() => setChangeFilter(k)} /> {k.toLowerCase()}</label>
          ))}
        </div>
        <ul className="rd-list" data-testid="changed">
          {symbols.map((c) => (
            <li key={c.symbol}>
              <button className={c.symbol === symbol ? 'rd-active' : ''} aria-pressed={c.symbol === symbol} onClick={() => { setSymbol(c.symbol); setSelection(null); }}>
                <span className={`rd-badge b-${c.status.toLowerCase()}`}>{c.status.toLowerCase()}</span> {c.symbol}
                <span className="rd-muted"> {c.kind.toLowerCase()}</span>
              </button>
            </li>
          ))}
        </ul>
        {impact && (
          <>
            <h2>Callers ({impact.callers.length})</h2>
            <div className="rd-chips" role="group" aria-label="Value flow filter">
              {FLOWS.map((f) => (
                <label key={f}><input type="checkbox" checked={flowFilter[f]} onChange={() => setFlowFilter({ ...flowFilter, [f]: !flowFilter[f] })} /> {f.toLowerCase()}</label>
              ))}
            </div>
            <ul className="rd-list" data-testid="callers">
              {callers.map((c) => (
                <li key={c.symbol}>
                  <button onClick={() => selectCaller(c)} title={c.path.join(' → ')}>
                    <span className={`rd-badge b-${c.value_flow.toLowerCase()}`}>{c.value_flow.toLowerCase()}</span> {shortSymbol(c.symbol)}
                    <span className="rd-muted"> {c.kind === 'DIRECT' ? 'direct' : `distance ${c.distance}`}{c.snapshots.length === 1 ? ` · ${c.snapshots[0]} only` : ''}</span>
                  </button>
                </li>
              ))}
            </ul>
          </>
        )}
        {report.call_changes.length > 0 && (
          <details>
            <summary>Call changes ({report.call_changes.length})</summary>
            <ul className="rd-list">
              {report.call_changes.map((c) => (
                <li key={`${c.caller}-${c.callee}-${c.status}`}><span className={`rd-badge b-${c.status.toLowerCase()}`}>{c.status.toLowerCase()}</span> {shortSymbol(c.caller)} → {shortSymbol(c.callee)}</li>
              ))}
            </ul>
          </details>
        )}
      </nav>

      <main className="rd-main">
        <div className="rd-toolbar" role="toolbar" aria-label="Graph options">
          <div className="rd-seg" role="radiogroup" aria-label="View">
            {[['value', 'Value flow'], ['callers', 'Callers']].map(([k, label]) => (
              <button key={k} aria-pressed={view === k} className={view === k ? 'rd-active' : ''} onClick={() => setView(k)}>{label}</button>
            ))}
          </div>
          <div className="rd-seg" role="radiogroup" aria-label="Version">
            {[['before', 'Before'], ['compare', 'Compare'], ['after', 'After']].map(([k, label]) => (
              <button key={k} aria-pressed={mode === k} className={mode === k ? 'rd-active' : ''} onClick={() => setMode(k)}>{label}</button>
            ))}
          </div>
          <label className="rd-muted">Nodes <select value={limit} onChange={(e) => setLimit(Number(e.target.value))}>{[50, 100, 250, 1000].map((n) => <option key={n}>{n}</option>)}</select></label>
          {active?.run && <span className="rd-badge b-prov">values: {active.run.scenario_id}</span>}
          {live.state === 'computing' && active?.key !== 'live' && <span className="rd-muted">computing…</span>}
        </div>
        {symbol ? (
          <Graph index={index} symbol={symbol} view={view} mode={mode} cells={cells} limit={limit} selected={selection?.key} onSelect={(key, ids) => setSelection({ key, ids })} />
        ) : (
          <div className="rd-empty">No changed symbols.</div>
        )}
      </main>

      <Inspector index={index} selection={selection} symbol={symbol} run={active?.run} mode={mode} />

      <Scenarios
        data={data}
        sim={sim}
        runs={saved}
        active={active}
        setActive={(r) => { setActive(r); if (r?.key?.startsWith('report:')) setEditorState(specFromRun(data, r.run)); }}
        live={live}
        editor={editor}
        setEditor={setEditor}
        onEdit={onEdit}
        nextRev={nextRev}
        onSelectNode={selectIds}
      />
    </div>
  );
}
