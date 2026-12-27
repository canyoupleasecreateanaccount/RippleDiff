import { useMemo, useRef, useState } from 'react';
import { entryParams, enumMembers, resultText, runFlags, shortSymbol, simulatableFunctions, stubCandidates } from './data.js';
import { TYPES, check, editorValue, parseSpec, specToJson, toJsonText } from './values.js';

function FlagBadges({ run }) {
  const f = runFlags(run);
  return (
    <>
      {f.branchChanged && <span className="rd-badge b-branch" title="A condition or an execution status differs">branch changed</span>}
      {f.outputChanged && <span className="rd-badge b-output" title="The final result differs">output changed</span>}
      {!f.branchChanged && !f.outputChanged && <span className="rd-badge b-same">same path and result</span>}
    </>
  );
}

/** Case filters requested for review: show only runs where branches or outputs changed. */
function CaseFilter({ filter, setFilter, id }) {
  const toggle = (k) => setFilter({ ...filter, [k]: !filter[k] });
  return (
    <div className="rd-chips" role="group" aria-label="Case filter">
      <span className="rd-muted">Show only:</span>
      <label><input type="checkbox" checked={filter.branch} onChange={() => toggle('branch')} data-testid={`${id}-branch`} /> branch changed</label>
      <label><input type="checkbox" checked={filter.output} onChange={() => toggle('output')} data-testid={`${id}-output`} /> output changed</label>
    </div>
  );
}

function passes(filter, run) {
  if (!filter.branch && !filter.output) return true;
  const f = runFlags(run);
  return (filter.branch && f.branchChanged) || (filter.output && f.outputChanged);
}

function ValueField({ name, value, onChange, testid, members = [] }) {
  const err = check(value);
  const retype = (type) => {
    if (type === 'bool') return { type, text: 'False' };
    if (type === 'enum') return { type, text: members.some((m) => m.symbol === value.text) ? value.text : members[0]?.symbol || '' };
    if (type === 'dict') return { type, text: '{}' };
    if (type === 'object') return { type, text: '{"object": "", "fields": {}}' };
    if (type === 'timedelta') return { type, text: '{"days": 0}' };
    if (type === 'date') return { type, text: '2024-01-01' };
    if (type === 'datetime') return { type, text: '2024-01-01T00:00:00' };
    if (type === 'decimal') return { type, text: /^[+-]?[\d.]+$/.test(value.text) ? value.text : '0' };
    if (type === 'list' || type === 'tuple') return { type, text: value.type === 'list' || value.type === 'tuple' ? value.text : '[]' };
    return { type, text: value.type === 'enum' || value.type === 'bool' ? '' : value.text };
  };
  return (
    <div className="rd-field">
      <label htmlFor={testid}>{name}</label>
      <select aria-label={`${name} type`} value={value.type} onChange={(e) => onChange(retype(e.target.value))}>
        {TYPES.map((t) => <option key={t} value={t}>{t}</option>)}
      </select>
      {value.type === 'bool' ? (
        <select id={testid} data-testid={testid} value={value.text} onChange={(e) => onChange({ ...value, text: e.target.value })}>
          <option>False</option>
          <option>True</option>
        </select>
      ) : value.type === 'enum' ? (
        <select id={testid} data-testid={testid} value={value.text} onChange={(e) => onChange({ ...value, text: e.target.value })}>
          {!members.some((m) => m.symbol === value.text) && <option value={value.text}>{value.text || 'choose…'}</option>}
          {members.map((m) => <option key={m.symbol} value={m.symbol} title={m.title}>{m.label}</option>)}
        </select>
      ) : ['list', 'tuple', 'dict', 'object', 'timedelta'].includes(value.type) ? (
        <textarea id={testid} data-testid={testid} className="rd-json" rows={2} spellCheck={false} value={value.text} aria-invalid={Boolean(err)} onChange={(e) => onChange({ ...value, text: e.target.value })} />
      ) : value.type === 'str' ? (
        <input id={testid} data-testid={testid} value={value.text} aria-invalid={Boolean(err)} onChange={(e) => onChange({ ...value, text: e.target.value })} />
      ) : value.type === 'None' ? (
        <span className="rd-muted">None</span>
      ) : (
        <input id={testid} data-testid={testid} inputMode="decimal" value={value.text} aria-invalid={Boolean(err)} onChange={(e) => onChange({ ...value, text: e.target.value })} />
      )}
      {err && <span className="rd-error" role="alert">{err}</span>}
    </div>
  );
}

function Comparisons({ run, onSelectNode }) {
  const [mode, setMode] = useState('diff');
  const rows = run.comparisons.filter((c) => mode === 'all' || (mode === 'diff' ? c.comparison !== 'SAME' : c.kind === 'CONDITION' || c.status_changed));
  const show = (s) => (!s ? '—' : s.status === 'VALUE' ? s.value.repr : s.status.replace('_', ' ').toLowerCase());
  return (
    <div>
      <div className="rd-chips" role="radiogroup" aria-label="Rows">
        {[['diff', 'differences'], ['branch', 'branches'], ['all', 'all']].map(([k, label]) => (
          <label key={k}><input type="radio" name="cmp-mode" checked={mode === k} onChange={() => setMode(k)} /> {label}</label>
        ))}
      </div>
      <table className="rd-table" data-testid="comparisons">
        <thead><tr><th>Function</th><th>Node</th><th>Before</th><th>After</th><th>Comparison</th></tr></thead>
        <tbody>
          {rows.map((c, i) => (
            <tr key={i} className={`cmp-${c.comparison.toLowerCase()}`} onClick={() => onSelectNode({ before: c.before_id, after: c.after_id })} tabIndex={0} onKeyDown={(e) => e.key === 'Enter' && onSelectNode({ before: c.before_id, after: c.after_id })}>
              <td>{shortSymbol(c.function)}</td>
              <td>{c.kind.toLowerCase()} {c.label}</td>
              <td>{show(c.before)}</td>
              <td>{show(c.after)}</td>
              <td>{c.comparison.replace('_', ' ').toLowerCase()}{c.status_changed ? ' · status' : ''}</td>
            </tr>
          ))}
          {!rows.length && <tr><td colSpan={5} className="rd-muted">No rows.</td></tr>}
        </tbody>
      </table>
      {run.assumptions.length > 0 && (
        <details open>
          <summary>Assumptions ({run.assumptions.length})</summary>
          <ul>{run.assumptions.map((a) => <li key={a}>{a}</li>)}</ul>
        </details>
      )}
      {['before', 'after'].map((s) => run[s].diagnostics.length > 0 && (
        <p key={s} className="rd-reason">{s}: {run[s].diagnostics.join('; ')}</p>
      ))}
    </div>
  );
}

function Sweep({ spec, sim, nextRev, onPick }) {
  const numeric = Object.entries(spec.inputs).filter(([, v]) => v.type === 'int' || v.type === 'float').map(([k]) => k);
  const [input, setInput] = useState(numeric[0] || '');
  const [from, setFrom] = useState('0');
  const [to, setTo] = useState('1');
  const [count, setCount] = useState('51');
  const [rows, setRows] = useState([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(null);
  const [filter, setFilter] = useState({ branch: false, output: false });
  const cancel = useRef(false);
  const start = async () => {
    setError(null);
    const a = Number(from), b = Number(to), n = Math.min(500, Math.max(2, Math.floor(Number(count))));
    if (!input || !Number.isFinite(a) || !Number.isFinite(b)) return setError('choose a numeric input and a range');
    const type = spec.inputs[input].type;
    setBusy(true);
    cancel.current = false;
    const out = [];
    for (let i = 0; i < n && !cancel.current; i++) {
      const x = a + ((b - a) * i) / (n - 1);
      const text = type === 'int' ? String(Math.round(x)) : String(Number(x.toPrecision(12)));
      const value = { type, text };
      const s = { ...spec, id: `${spec.id}-${input}-${i}`, inputs: { ...spec.inputs, [input]: value } };
      let specText;
      try {
        specText = specToJson(s);
      } catch (e) {
        setError(e.message);
        break;
      }
      const r = await sim.run(specText, nextRev());
      if (r.run) out.push({ x: toJsonText(value), run: r.run, spec: s });
      else out.push({ x: toJsonText(value), error: r.error, spec: s });
      if (i % 10 === 9 || i === n - 1) setRows([...out]);
    }
    setRows([...out]);
    setBusy(false);
  };
  const shown = rows.filter((r) => r.run && passes(filter, r.run));
  return (
    <section aria-label="Sweep">
      <h3>Sweep an input</h3>
      <p className="rd-muted">Run the scenario for many values of one input and keep the cases where the branch or the output changed.</p>
      <div className="rd-row">
        <label>Input <select value={input} onChange={(e) => setInput(e.target.value)} data-testid="sweep-input">{numeric.map((k) => <option key={k}>{k}</option>)}</select></label>
        <label>From <input value={from} onChange={(e) => setFrom(e.target.value)} size={6} data-testid="sweep-from" /></label>
        <label>To <input value={to} onChange={(e) => setTo(e.target.value)} size={6} data-testid="sweep-to" /></label>
        <label>Cases <input value={count} onChange={(e) => setCount(e.target.value)} size={4} data-testid="sweep-count" /></label>
        {busy ? <button onClick={() => { cancel.current = true; }}>Stop</button> : <button onClick={start} disabled={!numeric.length} data-testid="sweep-run">Run sweep</button>}
      </div>
      {error && <p className="rd-error" role="alert">{error}</p>}
      {rows.length > 0 && (
        <>
          <CaseFilter filter={filter} setFilter={setFilter} id="sweep-filter" />
          <p className="rd-muted" role="status" data-testid="sweep-summary">{shown.length} of {rows.length} case(s) shown{busy ? ' (running…)' : ''}.</p>
          <table className="rd-table" data-testid="sweep-table">
            <thead><tr><th>{input}</th><th>Before</th><th>After</th><th>Flags</th></tr></thead>
            <tbody>
              {shown.map((r) => (
                <tr key={r.spec.id} onClick={() => onPick(r.spec, r.run)} tabIndex={0} onKeyDown={(e) => e.key === 'Enter' && onPick(r.spec, r.run)}>
                  <td>{r.x}</td>
                  <td>{resultText(r.run.before)}</td>
                  <td>{resultText(r.run.after)}</td>
                  <td><FlagBadges run={r.run} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
    </section>
  );
}

function AddStub({ functions, existing, onAdd }) {
  const [pick, setPick] = useState('');
  const options = functions.filter((f) => !(f in existing));
  return (
    <div className="rd-row">
      <select aria-label="Function to stub" value={pick} onChange={(e) => setPick(e.target.value)} data-testid="add-stub-select">
        <option value="">Stub another function…</option>
        {options.map((f) => <option key={f} value={f}>{f}</option>)}
      </select>
      <button disabled={!pick} onClick={() => { onAdd(pick); setPick(''); }} data-testid="add-stub">Add stub</button>
    </div>
  );
}

export function emptySpec(data, entry, base) {
  const params = new Set([...entryParams(data, 'before', entry), ...entryParams(data, 'after', entry)]);
  const inputs = {};
  for (const p of params) inputs[p] = base?.inputs?.[p] || { type: 'float', text: '' };
  const stubs = {};
  for (const s of stubCandidates(data, entry)) stubs[s] = base?.stubs?.[s] || { type: 'float', text: '' };
  // Keep stubs chosen earlier (for example a function stubbed on purpose).
  for (const [k, v] of Object.entries(base?.stubs || {})) if (!(k in stubs)) stubs[k] = v;
  // Calls of what the entry returns belong to that entry.
  const thenCall = base?.entry === entry ? base?.then_call || [] : [];
  return { id: base?.id || `${entry.split('.').pop()}-scenario`, entry, inputs, stubs, then_call: thenCall };
}

export function specFromRun(data, run) {
  const inputs = {};
  for (const side of ['after', 'before']) {
    for (const b of run[side].bindings) {
      if (!(b.parameter in inputs) && b.provenance === 'INPUT' && b.value) inputs[b.parameter] = editorValue(b.value);
    }
  }
  const stubs = {};
  for (const side of ['after', 'before']) {
    for (const c of run[side].stub_calls) {
      const cell = run[side].cells.find((x) => x.id === c.callsite && x.value);
      if (cell && !(c.callee in stubs)) stubs[c.callee] = editorValue(cell.value);
    }
  }
  return emptySpec(data, run.entry, { id: run.scenario_id, inputs, stubs });
}

export function Scenarios({ data, sim, runs, active, setActive, live, editor, setEditor, onEdit, nextRev, onSelectNode }) {
  const [filter, setFilter] = useState({ branch: false, output: false });
  const [importError, setImportError] = useState(null);
  const functions = useMemo(() => simulatableFunctions(data), [data]);
  const members = useMemo(() => enumMembers(data), [data]);
  const fileRef = useRef(null);
  const exportSpec = () => {
    try {
      const text = specToJson(editor);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
      a.download = `${editor.id}.json`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (e) {
      setImportError(e.message);
    }
  };
  const importSpec = async (file) => {
    setImportError(null);
    try {
      const spec = parseSpec(await file.text());
      if (!functions.includes(spec.entry)) throw new Error(`${spec.entry} is not part of this report's slice`);
      // Imported scenarios are loaded into the editor; they run only when you press Run.
      setEditor(emptySpec(data, spec.entry, spec), false);
    } catch (e) {
      setImportError(e.message);
    }
  };
  const activeRun = active?.run;
  const shownRuns = runs.filter((r) => passes(filter, r.run));
  return (
    <section className="rd-scenarios" aria-label="Scenarios">
      <div className="rd-scen-col">
        <h2>Scenarios</h2>
        {!sim.available() && <p className="rd-error">Simulation is not available in this report.</p>}
        {runs.length > 0 && <CaseFilter filter={filter} setFilter={setFilter} id="runs-filter" />}
        <ul className="rd-runs" data-testid="runs">
          {shownRuns.map((r) => (
            <li key={r.key}>
              <button className={active?.key === r.key ? 'rd-active' : ''} onClick={() => setActive(r)} aria-pressed={active?.key === r.key}>
                <strong>{r.run.scenario_id}</strong> <span className="rd-muted">{shortSymbol(r.run.entry)}</span>
                <span className="rd-result">{resultText(r.run.before)} → {resultText(r.run.after)}</span>
                <FlagBadges run={r.run} />
              </button>
            </li>
          ))}
          {runs.length > 0 && !shownRuns.length && <li className="rd-muted">No scenario matches the filter.</li>}
          {!runs.length && <li className="rd-muted">No saved scenarios. Edit one below.</li>}
        </ul>

        <h3>Edit and run</h3>
        <div className="rd-field">
          <label htmlFor="entry">Entry</label>
          <select id="entry" data-testid="entry" value={editor.entry} onChange={(e) => setEditor(emptySpec(data, e.target.value, editor), true)}>
            {functions.map((f) => <option key={f} value={f}>{f}</option>)}
          </select>
        </div>
        <fieldset>
          <legend>Inputs</legend>
          {Object.entries(editor.inputs).map(([k, v]) => (
            <ValueField key={k} name={k} value={v} members={members} testid={`input-${k}`} onChange={(nv) => onEdit({ ...editor, inputs: { ...editor.inputs, [k]: nv } })} />
          ))}
          {!Object.keys(editor.inputs).length && <p className="rd-muted">No parameters.</p>}
        </fieldset>
        {(editor.then_call || []).map((m, i) => (
          <fieldset key={`then-${i}`} data-testid={`then-call-${i}`}>
            <legend>Then call the result with</legend>
            {Object.entries(m).map(([k, v]) => (
              <ValueField
                key={k}
                name={k}
                value={v}
                members={members}
                testid={`then-${i}-${k}`}
                onChange={(nv) => onEdit({ ...editor, then_call: editor.then_call.map((x, j) => (j === i ? { ...x, [k]: nv } : x)) })}
              />
            ))}
            {!Object.keys(m).length && <p className="rd-muted">No arguments.</p>}
          </fieldset>
        ))}
        <fieldset>
          <legend>Stubs (values for calls that cannot be simulated)</legend>
          {Object.entries(editor.stubs).map(([k, v]) => (
            <ValueField key={k} name={k} value={v} members={members} testid={`stub-${k}`} onChange={(nv) => onEdit({ ...editor, stubs: { ...editor.stubs, [k]: nv } })} />
          ))}
          {!Object.keys(editor.stubs).length && <p className="rd-muted">No boundary calls.</p>}
          <AddStub functions={functions} existing={editor.stubs} onAdd={(k) => onEdit({ ...editor, stubs: { ...editor.stubs, [k]: { type: 'float', text: '' } } }, false)} />
        </fieldset>
        <div className="rd-row">
          <button onClick={() => onEdit(editor, true)} data-testid="run">Run</button>
          <button onClick={exportSpec}>Export JSON</button>
          <button onClick={() => fileRef.current?.click()}>Import JSON</button>
          <input ref={fileRef} type="file" accept="application/json,.json" hidden data-testid="import" onChange={(e) => e.target.files[0] && importSpec(e.target.files[0])} />
        </div>
        {importError && <p className="rd-error" role="alert">{importError}</p>}
        <p role="status" className="rd-muted" data-testid="live-status">
          {live.state === 'idle' && 'Not run yet.'}
          {live.state === 'computing' && 'Computing…'}
          {live.state === 'done' && `Done in ${live.ms.toFixed(1)} ms (revision ${live.rev}).`}
          {live.state === 'error' && <span className="rd-error">{live.error}</span>}
        </p>
      </div>
      <div className="rd-scen-col">
        {activeRun ? (
          <>
            <h3 data-testid="active-run">{activeRun.scenario_id}: {resultText(activeRun.before)} → {resultText(activeRun.after)} <FlagBadges run={activeRun} /></h3>
            <Comparisons run={activeRun} onSelectNode={onSelectNode} />
          </>
        ) : (
          <p className="rd-muted">{live.state === 'computing' ? 'Computing…' : 'Choose or run a scenario to see before/after values.'}</p>
        )}
        <Sweep spec={editor} sim={sim} nextRev={nextRev} onPick={(s, run) => { setEditor(s, false); setActive({ key: `sweep:${s.id}`, run }); }} />
      </div>
    </section>
  );
}
