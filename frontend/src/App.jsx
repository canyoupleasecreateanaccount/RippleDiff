import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { buildIndex, resultText, runFlags, shortSymbol } from './data.js';
import { Graph } from './Graph.jsx';
import { Inspector } from './Inspector.jsx';
import { Explore } from './Explore.jsx';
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

// The way from a caller to the changed function. A long one is listed up to
// a caller whose own way goes on.
function pathOf(caller, callerAt) {
  const path = [...caller.path];
  for (let next = callerAt.get(path.at(-1)); next; next = callerAt.get(path.at(-1))) {
    path.push(...next.path.slice(1));
  }
  return path;
}

function ChangeSetPage({ data, index, sim, set }) {
  const report = data.report;
  const inSet = useMemo(() => new Set(set ? set.changed_symbols : report.changed_symbols.map((c) => c.symbol)), [set, report]);
  const changed = report.changed_symbols.filter((c) => inSet.has(c.symbol));
  const [symbol, setSymbol] = useState(() => (changed.find((c) => c.kind === 'FUNCTION') || changed[0])?.symbol || null);
  const [view, setView] = useState('value');
  const [mode, setMode] = useState('compare');
  const [limit, setLimit] = useState(100);
  const [selection, setSelection] = useState(null);
  const [flowFilter, setFlowFilter] = useState({ PROVEN: true, NONE: true, UNKNOWN: true });
  const [changeFilter, setChangeFilter] = useState('all');
  const saved = useMemo(() => {
    const ids = set ? new Set(set.scenarios) : null;
    return (report.scenario_runs || []).filter((run) => !ids || ids.has(run.scenario_id)).map((run) => ({ key: `report:${run.scenario_id}`, run }));
  }, [report, set]);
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
  const callerAt = useMemo(() => new Map((impact?.callers || []).map((c) => [c.path[0], c])), [impact]);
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
  return (
    <div className="rd-app">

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
                {c.same_code && <span className="rd-muted" data-testid="same-code"> (docstrings or annotations only)</span>}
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
                  <button onClick={() => selectCaller(c)} title={pathOf(c, callerAt).join(' → ')}>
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

      <Explore
        data={data}
        sim={sim}
        set={set}
        editor={editor}
        nextRev={nextRev}
        onOpenCase={(spec) => {
          setEditor(spec, true);
          document.querySelector('.rd-scenarios')?.scrollIntoView({ behavior: 'smooth', block: 'start' });
        }}
      />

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

function useRoute() {
  const parse = () => {
    const h = decodeURIComponent(window.location.hash || '');
    const m = /^#\/change\/(.+)$/.exec(h);
    return m ? { page: 'change', id: m[1] } : { page: h === '#/' ? 'overview' : 'default' };
  };
  const [route, setRoute] = useState(parse);
  useEffect(() => {
    const on = () => setRoute(parse());
    window.addEventListener('hashchange', on);
    return () => window.removeEventListener('hashchange', on);
  }, []);
  return route;
}

const href = (set) => `#/change/${encodeURIComponent(set.id)}`;

/** The text of verify-prompt.md, ready to paste into an LLM. The page
 * opens from disk, where the clipboard API may be missing: then the text
 * is selected for Ctrl+C. */
function VerifyPrompt({ text, onClose }) {
  const area = useRef(null);
  const [copied, setCopied] = useState('');
  const select = () => { area.current?.focus(); area.current?.select(); };
  const copy = async () => {
    select();
    try {
      await navigator.clipboard.writeText(text);
      setCopied('Copied.');
    } catch {
      let ok = false;
      try { ok = document.execCommand('copy'); } catch { ok = false; }
      setCopied(ok ? 'Copied.' : 'Selected: press Ctrl+C (Cmd+C) to copy.');
    }
  };
  return (
    <section className="rd-prompt" aria-label="Prompt to check the findings with an LLM" data-testid="verify-prompt">
      <div className="rd-prompt-bar">
        <strong>Check the findings with an LLM</strong>
        <span className="rd-muted">Paste this into an LLM: it lists the changed functions, the inputs whose results differ and the code of both versions, and asks which findings are real and whether the change has bugs. Same text as <code>verify-prompt.md</code>; it does not include cases explored in this page. It contains source code from the repository.</span>
        <button type="button" onClick={copy} data-testid="copy-prompt">Copy</button>
        <button type="button" onClick={onClose} aria-label="Close the prompt">Close</button>
        <span role="status" className="rd-muted">{copied}</span>
      </div>
      <textarea ref={area} readOnly value={text} rows={16} spellCheck={false} onFocus={(e) => e.target.select()} />
    </section>
  );
}

function Header({ report, sets, current, prompt, onPrompt }) {
  const comp = report.comparison;
  const i = current ? sets.findIndex((s) => s.id === current.id) : -1;
  return (
    <header className="rd-header">
      <div className="rd-header-left">
        <h1>RippleDiff</h1>
        <span className="rd-muted">before <code>{short(comp.base_sha)}</code> → after <code>{short(comp.head_sha)}</code> ({comp.mode})</span>
        <nav className="rd-crumbs" aria-label="Pages">
          <a href="#/" aria-current={current ? undefined : 'page'} data-testid="nav-overview">Overview ({sets.length} change set{sets.length === 1 ? '' : 's'})</a>
          {current && (
            <>
              <span aria-hidden="true"> / </span>
              <strong data-testid="page-title">{current.title}</strong>
              {sets.length > 1 && (
                <span className="rd-pager">
                  {i > 0 ? <a href={href(sets[i - 1])} aria-label="Previous change set">‹ prev</a> : <span className="rd-muted">‹ prev</span>}
                  {' '}{i + 1}/{sets.length}{' '}
                  {i < sets.length - 1 ? <a href={href(sets[i + 1])} aria-label="Next change set">next ›</a> : <span className="rd-muted">next ›</span>}
                </span>
              )}
            </>
          )}
        </nav>
      </div>
      <div className="rd-header-right">
        {prompt && <button type="button" onClick={onPrompt} data-testid="open-prompt">Check with an LLM</button>}
        <span className={`rd-badge ${report.completeness.static_status === 'complete' ? 'b-same' : 'b-unknown'}`} title={[...report.completeness.reasons, ...(report.completeness.notes || []).map((n) => `elsewhere: ${n}`)].join('\n')}>
          analysis {report.completeness.static_status}
        </span>
        <span className="rd-muted rd-warn">Contains source code and values from the repository. Share it like the code itself. Static impact is not a verification of runtime behavior.</span>
      </div>
    </header>
  );
}

function LikelyErrors({ list }) {
  if (!list || !list.length) return null;
  return (
    <section className="rd-errors" data-testid="likely-errors" aria-label="Likely errors">
      <h2>Likely errors in the new version ({list.length})</h2>
      <p className="rd-muted">Cases end with these errors in the new version only, and the line itself is the cause, not the input.</p>
      <ul className="rd-list">
        {list.map((e) => (
          <li key={`${e.path}:${e.line}:${e.error}`}><code>{e.path}:{e.line}</code> {shortSymbol(e.function)}: <strong>{e.error}</strong></li>
        ))}
      </ul>
    </section>
  );
}

function Overview({ report, sets }) {
  const runs = new Map((report.scenario_runs || []).map((r) => [r.scenario_id, r]));
  const status = new Map(report.changed_symbols.map((c) => [c.symbol, c.status]));
  return (
    <main className="rd-overview" aria-label="Overview">
      <h2>Change sets</h2>
      <p className="rd-muted">Changes whose impact overlaps (shared callers or shared value flow) are reviewed together. Independent changes get their own page.</p>
      {!sets.length && <p>No changed symbols.</p>}
      <table className="rd-table rd-sets" data-testid="change-sets">
        <thead>
          <tr><th>Change set</th><th>Changed</th><th>Callers</th><th>Value flow</th><th>Conditions reached</th><th>Scenarios</th></tr>
        </thead>
        <tbody>
          {sets.map((s) => {
            const rs = s.scenarios.map((id) => runs.get(id)).filter(Boolean);
            const branch = rs.filter((r) => runFlags(r).branchChanged).length;
            const output = rs.filter((r) => runFlags(r).outputChanged).length;
            return (
              <tr key={s.id} onClick={() => { window.location.hash = href(s).slice(1); }}>
                <td><a href={href(s)}>{s.title}</a></td>
                <td>
                  {s.changed_symbols.map((c) => (
                    <div key={c}><span className={`rd-badge b-${(status.get(c) || '').toLowerCase()}`}>{(status.get(c) || '').toLowerCase()}</span> {shortSymbol(c)}</div>
                  ))}
                </td>
                <td>{s.direct_callers} direct, {s.transitive_callers} transitive</td>
                <td>
                  <span className="rd-badge b-proven">{s.proven} proven</span>
                  <span className="rd-badge b-none">{s.none} none</span>
                  {s.unknown > 0 && <span className="rd-badge b-unknown">{s.unknown} unknown</span>}
                </td>
                <td>{s.conditions}</td>
                <td>
                  {rs.length ? (
                    <>
                      {rs.length} run{rs.length === 1 ? '' : 's'}
                      {branch > 0 && <span className="rd-badge b-branch">{branch} branch changed</span>}
                      {output > 0 && <span className="rd-badge b-output">{output} output changed</span>}
                      <div className="rd-muted">{rs.slice(0, 3).map((r) => `${r.scenario_id}: ${resultText(r.before)} → ${resultText(r.after)}`).join('; ')}</div>
                    </>
                  ) : <span className="rd-muted">none</span>}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
      {report.call_changes.length > 0 && (
        <details>
          <summary>All call changes ({report.call_changes.length})</summary>
          <ul className="rd-list">
            {report.call_changes.map((c) => (
              <li key={`${c.caller}-${c.callee}-${c.status}`}><span className={`rd-badge b-${c.status.toLowerCase()}`}>{c.status.toLowerCase()}</span> {c.caller} → {c.callee}</li>
            ))}
          </ul>
        </details>
      )}
    </main>
  );
}

export function App({ data, sim }) {
  const index = useMemo(() => buildIndex(data), [data]);
  const report = data.report;
  const sets = report.change_sets || [];
  const route = useRoute();
  let current = null;
  if (route.page === 'change') current = sets.find((s) => s.id === route.id) || null;
  // With a single change set there is nothing to choose: open it directly.
  if (route.page === 'default' && sets.length === 1) current = sets[0];
  const unknownId = route.page === 'change' && !current;
  const [showPrompt, setShowPrompt] = useState(false);
  return (
    <div className="rd-shell">
      <Header report={report} sets={sets} current={current} prompt={data.verify_prompt} onPrompt={() => setShowPrompt((v) => !v)} />
      {showPrompt && data.verify_prompt && <VerifyPrompt text={data.verify_prompt} onClose={() => setShowPrompt(false)} />}
      {unknownId && <p className="rd-error" role="alert">No change set {route.id} in this report.</p>}
      {(!current || sets.length === 1) && <LikelyErrors list={report.likely_errors} />}
      {current ? <ChangeSetPage key={current.id} data={data} index={index} sim={sim} set={current} /> : <Overview report={report} sets={sets} />}
    </div>
  );
}
