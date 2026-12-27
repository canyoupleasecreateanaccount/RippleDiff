import { useMemo, useState } from 'react';
import { shortSymbol, simulatableFunctions } from './data.js';
import { check, editorValue, specToJson } from './values.js';

// "Explore all functions": generate values for every function of the change
// set, run each case on both versions in the simulator and list the cases
// whose output, branch or exception differs. Results embedded by
// `ripplediff analyze --explore` are shown until the reviewer reruns.

const MAX_ROWS = 200;
// Starts the note about stubs that stand in for functions the change reaches (src/simulation/explore.rs).
const HIDDEN_CHANGE = 'a stub gave the result of a function the change reaches';
const NOT_RUN = 'no case ran a changed line';

/** The changed lines no case ran, as text ("line 12 of the new version"). */
export function notRunText(lines) {
  const by = { after: [], before: [] };
  for (const l of lines?.not_run || []) by[l.version].push(l);
  return [['after', 'new'], ['before', 'old']].filter(([v]) => by[v].length).map(([v, name]) => {
    const ranges = by[v].map((l) => (l.start === l.end ? `${l.start}` : `${l.start}-${l.end}`));
    const several = ranges.length > 1 || ranges[0].includes('-');
    return `line${several ? 's' : ''} ${ranges.join(', ')} of the ${name} version`;
  }).join('; ');
}

function ChangedLines({ ex }) {
  const lines = ex.changed_lines;
  if (!lines) return <span className="rd-muted" title="Not known for this function: what changed is not a statement it runs, or it was explored here in the report">–</span>;
  const missed = notRunText(lines);
  return <span title={missed ? `No case ran ${missed}` : 'The cases ran every changed line'}>{lines.ran} of {lines.statements}</span>;
}
const CASE_LIMITS = [64, 256, 1024];
const FLAGS = [
  ['changed', 'any change'],
  ['high', 'high confidence'],
  ['output_changed', 'output changed'],
  ['branch_changed', 'branch changed'],
  ['error_changed', 'error changed'],
  ['same_error', 'same exception type'],
  ['outside_changed', 'outside code used differently'],
  ['unknown', 'unknown'],
  ['external', 'relies on outside code'],
  ['all', 'all cases'],
];

function caseResult(r) {
  if (r.status === 'VALUE' && r.result) return r.result.repr;
  if (r.status === 'ERROR') return r.reason ? `ERROR (${r.reason})` : 'ERROR';
  return r.status;
}

/** Results that print the same but differ (Unicode normalization, a float
 * shown alike): escape non-ASCII characters so the difference shows. */
function shownResults(c) {
  const b = caseResult(c.before);
  const a = caseResult(c.after);
  if (b !== a || !c.output_changed) return [b, a];
  const esc = (s) => s.replace(/[^\x20-\x7e]/g, (ch) => `\\u${ch.charCodeAt(0).toString(16).padStart(4, '0')}`);
  return [esc(b), esc(a)];
}

// Tests, examples and benchmarks exercise the code: not behavior to compare
// (the same rule as `ripplediff analyze --explore`).
const NON_PRODUCT = new Set(['tests', 'test', 'testing', 'conftest', 'examples', 'example', 'docs', 'benchmarks', 'benchmark']);
function isTestOrExample(symbol) {
  return symbol.split('.').some((p) => NON_PRODUCT.has(p) || p.startsWith('test_') || p.endsWith('_test') || p.endsWith('_tests'));
}

// Confidence of a changed case (see docs/SIMULATION.md, "Confidence of a
// finding"): changed cases are listed high first.
const CONFIDENCE_RANK = { high: 3, medium: 2, low: 1 };

function confidenceCounts(ex) {
  const n = { high: 0, medium: 0, low: 0 };
  for (const c of ex.cases) if (c.confidence) n[c.confidence] += 1;
  return ['high', 'medium', 'low'].filter((k) => n[k]).map((k) => `${n[k]} ${k}`).join(', ');
}

function changedCase(c) {
  return c.output_changed || c.branch_changed || c.error_changed;
}

function sameError(c) {
  return c.same_error ?? (c.before.status === 'ERROR' && c.after.status === 'ERROR' && !c.error_changed);
}

function sameCount(ex) {
  if (ex.counts.same_error !== undefined) return ex.counts.same;
  const matchingErrors = ex.cases.filter((c) => sameError(c) && !changedCase(c)).length;
  return Math.max(0, ex.counts.same - matchingErrors);
}

function matches(filter, c) {
  if (filter === 'all') return true;
  if (filter === 'changed') return changedCase(c);
  if (filter === 'same_error') return sameError(c);
  if (filter === 'high') return c.confidence === 'high';
  return c[filter];
}

function valueLabel(v) {
  return v.type === 'object' && v.json ? v.json : v.repr;
}

function pairs(map) {
  return Object.entries(map).map(([k, v]) => `${k}=${valueLabel(v)}`).join(', ');
}

/** The inputs of a case, then the calls of what it returned (`f(x)(y)`). */
function callText(c) {
  const then = (c.then_call || []).map((m) => ` → result(${pairs(m)})`).join('');
  return `${pairs(c.inputs)}${then}`;
}

/** Values that trigger a change: for each dimension, how many of the cases
 * using a value changed. Sorted so the values that always change come first. */
function triggers(ex) {
  const out = [];
  for (const d of ex.dimensions) {
    const stats = new Map();
    for (const c of ex.cases) {
      const v = (d.kind === 'input' ? c.inputs : d.kind === 'field' ? c.fields || {} : c.stubs)[d.name];
      if (!v) continue;
      const label = valueLabel(v);
      const s = stats.get(label) || { value: label, total: 0, changed: 0 };
      s.total += 1;
      if (changedCase(c)) s.changed += 1;
      stats.set(label, s);
    }
    const values = [...stats.values()].filter((s) => s.changed > 0).sort((a, b) => b.changed / b.total - a.changed / a.total || b.changed - a.changed);
    out.push({ name: d.name, kind: d.kind, values, all: stats.size });
  }
  return out;
}

export function Explore({ data, sim, set, editor, nextRev, onOpenCase }) {
  const functions = useMemo(() => {
    const known = new Set(simulatableFunctions(data));
    const scope = set ? set.scope_functions : [...known];
    // The changed functions, their callers and the callees that receive a
    // changed value (the same choice as `ripplediff analyze --explore`).
    const changed = new Set(set ? set.changed_symbols : data.report.changed_symbols.map((c) => c.symbol));
    const relevant = new Set(changed);
    for (const i of data.report.impacts) {
      if (!changed.has(i.changed_symbol)) continue;
      for (const c of i.callers) relevant.add(c.symbol);
      for (const c of i.callees || []) relevant.add(c.symbol);
    }
    // A nested function runs only inside its enclosing call (the CLI
    // explores the enclosing function instead), unless the CLI ran it on
    // its own (a route registered inside a factory).
    const ranAlone = new Set((data.report.explorations || []).filter((ex) => !ex.skipped).map((ex) => ex.entry));
    const nested = (f) => known.has(f.slice(0, f.lastIndexOf('.'))) && !ranAlone.has(f);
    return scope.filter((f) => known.has(f) && relevant.has(f) && !isTestOrExample(f) && !nested(f)).sort();
  }, [data, set]);
  const embedded = useMemo(() => {
    const m = new Map();
    const scope = set && new Set([...set.changed_symbols, ...set.scope_functions]);
    for (const ex of data.report.explorations || []) if (!scope || scope.has(ex.entry)) m.set(ex.entry, ex);
    return m;
  }, [data, set]);
  const [results, setResults] = useState(embedded);
  const [errors, setErrors] = useState(new Map());
  const [busy, setBusy] = useState(null);
  const [selected, setSelected] = useState(null);
  const [filter, setFilter] = useState('changed');
  const [maxCases, setMaxCases] = useState(CASE_LIMITS[0]);

  const fixedStubs = () => {
    const stubs = {};
    for (const [k, v] of Object.entries(editor.stubs || {})) if (!check(v)) stubs[k] = v;
    return stubs;
  };

  const exploreAll = async () => {
    const stubs = fixedStubs();
    const next = new Map([...embedded].filter(([entry, ex]) => ex.skipped && !functions.includes(entry)));
    const errs = new Map();
    for (let i = 0; i < functions.length; i++) {
      const entry = functions[i];
      setBusy({ done: i, total: functions.length, entry });
      const text = specToJson({ id: 'explore', entry, inputs: {}, stubs }, { max_cases: maxCases });
      const res = await sim.explore(text, nextRev());
      if (res.run) next.set(entry, res.run);
      else errs.set(entry, res.error || 'failed');
      setResults(new Map(next));
      setErrors(new Map(errs));
    }
    setBusy(null);
    window.__RIPPLEDIFF__.lastExplore = Object.fromEntries(next);
    const first = [...next.values()].find((ex) => ex.cases.some(changedCase));
    setSelected(first ? first.entry : null);
  };

  const open = (ex, c, i) => {
    const inputs = {};
    for (const [k, v] of Object.entries(c.inputs)) inputs[k] = editorValue(v);
    const stubs = {};
    for (const [k, v] of Object.entries(c.stubs)) stubs[k] = editorValue(v);
    const thenCall = (c.then_call || []).map((m) => Object.fromEntries(Object.entries(m).map(([k, v]) => [k, editorValue(v)])));
    onOpenCase({ id: `${ex.entry.split('.').pop()}-case-${i + 1}`, entry: ex.entry, inputs, stubs, then_call: thenCall });
  };

  const rows = [...results.values()];
  const skippedCount = rows.filter((ex) => ex.skipped).length;
  const sameCodeCount = rows.filter((ex) => ex.same_code).length;
  const notRunCount = rows.filter((ex) => (ex.notes || []).some((n) => n.startsWith(NOT_RUN))).length;
  const withChanges = rows.filter((ex) => !ex.new_code && ex.cases.some(changedCase));
  const current = selected && results.get(selected);
  const shown = current
    ? current.cases
      .map((c, i) => [c, i])
      .filter(([c]) => matches(filter, c))
      .sort(([a], [b]) => (CONFIDENCE_RANK[b.confidence] || 0) - (CONFIDENCE_RANK[a.confidence] || 0))
    : [];

  return (
    <section className="rd-explore" aria-label="Explore all functions">
      <div className="rd-row">
        <h2>Explore all functions</h2>
        <button onClick={exploreAll} disabled={!sim.available() || Boolean(busy) || !functions.length} data-testid="explore-all">
          {busy ? `Running ${busy.done + 1}/${busy.total}…` : 'Explore all functions'}
        </button>
        <label className="rd-muted">Cases per function{' '}
          <select value={maxCases} onChange={(e) => setMaxCases(Number(e.target.value))} data-testid="explore-max-cases">
            {CASE_LIMITS.map((n) => <option key={n} value={n}>{n}</option>)}
          </select>
        </label>
      </div>
      <p className="rd-muted">
        A diff shows which lines changed, not which inputs now behave differently. Explore finds those inputs for you,
        without writing scenarios: it generates values for every function on this page, runs each case on the old and
        the new version and keeps the cases where the result, the branch taken or the exception differs.
      </p>
      <details className="rd-why">
        <summary>How values are chosen and what “64 of 2400” means</summary>
        <ul>
          <li>Values come from parameter annotations (numbers, str, Enum, Decimal, dates, containers, dataclasses, unions):
            numbers the code compares against and their neighbours (10 → 9, 10, 11), strings it compares against, defaults, Enum members, None for Optional.</li>
          <li>Calls the simulator cannot run (network, files, missing objects) become stubs: Explore tries a few return values
            for them: values the function returns literally, values of its return annotation, then None and boundary numbers.
            A stub is never placed on a function the change edits. When it stands in for one that calls such a function,
            the function’s “Cases” cell says so: what the change does there is not seen.</li>
          <li>Each input and stub is a dimension. When there are more combinations than the case limit,
            Explore uses a deterministic sample within the budget. “64 of 2400” means 64 cases out of 2400 combinations. Raise
            “Cases per function” to run more.</li>
          <li>Stub values filled in the scenario editor stay fixed. Open a case to load it into the editor and see its path in the graph.</li>
        </ul>
      </details>
      {busy && <p className="rd-muted" role="status">Exploring {shortSymbol(busy.entry)}…</p>}
      {rows.length > 0 && (
        <>
          <p role="status" data-testid="explore-summary">
            {withChanges.length} of {rows.length - skippedCount} explored function(s) behaved differently for at least one case
            {embedded.size > 0 && results === embedded ? ' (results from the CLI run)' : ''}.
            {sameCodeCount > 0 && ` ${sameCodeCount} not run: the code they run is the same in both versions.`}
            {' '}{skippedCount - sameCodeCount} skipped.
            {notRunCount > 0 && ` In ${notRunCount} no case ran a changed line: their cases do not show what the change does there.`}
          </p>
          <table className="rd-table" data-testid="explore-table">
            <thead>
              <tr><th>Function</th><th>Cases</th><th>Changed statements run</th><th>Unchanged</th><th>Output changed</th><th>Branch changed</th><th>Error changed</th><th>Outside code used differently</th><th>Same exception type</th><th>Unknown</th><th>Confidence of changes</th></tr>
            </thead>
            <tbody>
              {rows.map((ex) => (
                <tr key={ex.entry} className={selected === ex.entry ? 'rd-selected' : ''} tabIndex={0}
                  onClick={() => setSelected(ex.entry)} onKeyDown={(e) => e.key === 'Enter' && setSelected(ex.entry)} data-entry={ex.entry}>
                  <td title={ex.entry}>{shortSymbol(ex.entry)}</td>
                  {ex.skipped ? (
                    <td colSpan={10} className="rd-muted">
                      {ex.same_code ? 'not run' : 'skipped'}: {ex.skipped}
                      {(ex.notes || []).map((n) => <div key={n} data-testid="explore-note">{n}</div>)}
                    </td>
                  ) : ex.new_code ? (
                    <td colSpan={10} data-testid="explore-new-code">
                      new code, run alone (nothing to compare): returns a value in {ex.counts.same}, raises in {ex.counts.same_error},
                      unknown in {ex.counts.unknown} of {ex.cases.length}
                      {(ex.notes || []).slice(1).map((n) => <div key={n} className="rd-muted">{n}</div>)}
                      {ex.changed_lines?.not_run.length > 0 && <div className="rd-muted" data-testid="explore-lines">no case ran {notRunText(ex.changed_lines)}</div>}
                    </td>
                  ) : (
                    <>
                      <td title={[ex.combinations > ex.cases.length ? `${ex.cases.length} sampled cases out of ${ex.combinations} combinations of the input and stub values` : 'every combination was run', ...(ex.notes || [])].join('\n')}>
                        {ex.cases.length}{ex.combinations > ex.cases.length ? ` of ${ex.combinations}` : ''}
                        {(ex.notes || []).filter((n) => n.startsWith(HIDDEN_CHANGE) || n.startsWith(NOT_RUN)).map((n) => <div key={n} className="rd-muted" data-testid="explore-hidden">{n}</div>)}
                      </td>
                      <td className={ex.changed_lines?.ran === 0 ? 'rd-hot' : ''} data-testid="explore-lines"><ChangedLines ex={ex} /></td>
                      <td>{sameCount(ex)}</td>
                      <td className={ex.counts.output_changed ? 'rd-hot' : ''}>{ex.counts.output_changed}</td>
                      <td className={ex.counts.branch_changed ? 'rd-hot' : ''}>{ex.counts.branch_changed}</td>
                      <td className={ex.counts.error_changed ? 'rd-hot' : ''}>{ex.counts.error_changed}</td>
                      <td data-testid="explore-outside">{ex.counts.outside_changed ?? 0}</td>
                      <td>{ex.counts.same_error ?? ex.cases.filter(sameError).length}</td>
                      <td>{ex.counts.unknown}</td>
                      <td data-testid="explore-confidence">{confidenceCounts(ex)}</td>
                    </>
                  )}
                </tr>
              ))}
              {[...errors.entries()].map(([entry, err]) => (
                <tr key={entry}><td>{shortSymbol(entry)}</td><td colSpan={10} className="rd-error">{err}</td></tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      {!rows.length && !busy && <p className="rd-muted">Not explored yet.</p>}

      {current && !current.skipped && (
        <div data-testid="explore-cases">
          <h3>{current.entry}</h3>
          <div className="rd-triggers">
            {triggers(current).map((t) => (
              <p key={t.name}>
                <strong>{t.name}</strong> <span className="rd-muted">({t.kind})</span>:{' '}
                {t.values.length ? t.values.map((v) => (
                  <span key={v.value} className="rd-badge b-output" title={`${v.changed} of ${v.total} cases with this value changed`}>{v.value} · {v.changed}/{v.total}</span>
                )) : <span className="rd-muted">no value changes the behaviour</span>}
              </p>
            ))}
          </div>
          <div className="rd-chips" role="radiogroup" aria-label="Explore filter">
            {FLAGS.map(([k, label]) => (
              <label key={k}><input type="radio" name="explore-filter" checked={filter === k} onChange={() => setFilter(k)} data-testid={`explore-filter-${k}`} /> {label}</label>
            ))}
          </div>
          <table className="rd-table">
            <thead><tr><th>#</th><th>Inputs</th><th>Stubs</th><th>Before</th><th>After</th><th>Flags</th><th /></tr></thead>
            <tbody>
              {shown.slice(0, MAX_ROWS).map(([c, i]) => (
                <tr key={i}>
                  <td>{i + 1}</td>
                  <td>{callText(c)}</td>
                  <td>{pairs(c.stubs)}</td>
                  <td>{shownResults(c)[0]}</td>
                  <td>{shownResults(c)[1]}</td>
                  <td>
                    {c.output_changed && <span className="rd-badge b-output">output</span>}
                    {c.branch_changed && <span className="rd-badge b-branch">branch</span>}
                    {c.error_changed && <span className="rd-badge b-removed">error</span>}
                    {c.outside_changed && (
                      <span
                        className="rd-badge b-branch"
                        title="Both versions ran to the end and use code outside the analyzed repository, or a function whose result a stub gives, differently. What they give or do there depends on that code, so it is not compared."
                        data-testid="explore-outside-badge"
                      >
                        outside code used differently
                      </span>
                    )}
                    {c.confidence && (
                      <span className={`rd-badge b-conf-${c.confidence}`} title={c.confidence_reason || undefined} data-testid="explore-confidence-badge">
                        {c.confidence} confidence
                      </span>
                    )}
                    {c.difference && <div className="rd-muted">{c.difference}</div>}
                    {sameError(c) && <span className="rd-badge b-unknown">same exception type</span>}
                    {c.unknown && (
                      <span className="rd-badge b-unknown" title={c.unknown_reason || undefined} data-testid="explore-unknown">
                        unknown
                      </span>
                    )}
                    {c.unknown_reason && <div className="rd-muted">{c.unknown_reason}</div>}
                    {c.external && (
                      <span
                        className="rd-badge b-unknown"
                        title="This outcome relies on code outside the analyzed repository: its results are placeholders, not real values."
                      >
                        relies on outside code
                      </span>
                    )}
                  </td>
                  <td><button onClick={() => open(current, c, i)} data-testid="explore-open">Open</button></td>
                </tr>
              ))}
              {!shown.length && <tr><td colSpan={7} className="rd-muted">No case matches the filter.</td></tr>}
            </tbody>
          </table>
          {shown.length > MAX_ROWS && <p className="rd-muted">Showing the first {MAX_ROWS} of {shown.length} cases.</p>}
        </div>
      )}
    </section>
  );
}
