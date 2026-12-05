// Scenario simulation in a dedicated Web Worker (SDD §9.4).
//
// The worker is created from a Blob, receives the simulator wasm (which
// imports nothing, so it cannot reach the page or the network) and the two
// slice bundles, and answers `run` requests. Every request carries a
// revision; replies for an older revision are dropped by the caller, so
// stale values are never shown as current. A request that takes too long
// terminates the worker (wasm has no clock), and the next request starts a
// fresh one. So does a request that ends in a trap (a panic or a stack
// overflow in the simulator): the wasm instance is not usable after it.

const WORKER_SOURCE = `
let exportsRef = null;
function call(fn, text) {
  const bytes = new TextEncoder().encode(text);
  const ptr = exportsRef.alloc(bytes.length);
  new Uint8Array(exportsRef.memory.buffer, ptr, bytes.length).set(bytes);
  const code = exportsRef[fn](ptr, bytes.length);
  const out = new Uint8Array(exportsRef.memory.buffer, exportsRef.output_ptr(), exportsRef.output_len());
  return { code, json: JSON.parse(new TextDecoder().decode(out)) };
}
self.onmessage = async (msg) => {
  const m = msg.data;
  try {
    if (m.type === 'init') {
      const bytes = Uint8Array.from(atob(m.wasm), (c) => c.charCodeAt(0));
      const { instance } = await WebAssembly.instantiate(bytes, {});
      exportsRef = instance.exports;
      if (exportsRef.abi() !== m.abi) throw new Error('simulator ABI ' + exportsRef.abi() + ' does not match report ABI ' + m.abi);
      const r = call('load', m.bundles);
      if (r.code !== 0) throw new Error(r.json.error);
      self.postMessage({ type: 'ready' });
    } else if (m.type === 'run') {
      const t = performance.now();
      const r = call(m.fn === 'explore' ? 'explore' : 'simulate', m.specText);
      self.postMessage({ type: 'result', rev: m.rev, ms: performance.now() - t, run: r.code === 0 ? r.json : null, error: r.code === 0 ? null : r.json.error });
    }
  } catch (e) {
    let why = String(e && e.message || e);
    if (m.type === 'init') {
      self.postMessage({ type: 'init-error', error: why });
      return;
    }
    // A trap: the simulator's panic hook may have left its message as the
    // output. The instance keeps whatever state the trap interrupted, so
    // the page is told to replace this worker.
    try {
      const out = new Uint8Array(exportsRef.memory.buffer, exportsRef.output_ptr(), exportsRef.output_len());
      const left = JSON.parse(new TextDecoder().decode(out));
      if (left && left.panic) why = left.error;
    } catch (_) {
      // No message: the error of the trap itself is shown.
    }
    self.postMessage({ type: 'result', rev: m.rev, error: 'simulation stopped: ' + why, fatal: true });
  }
};
`;

export const SIM_ABI = 1;
const TIMEOUT_MS = 3000;
const EXPLORE_TIMEOUT_MS = 20000;

export class Simulator {
  constructor(wasmBase64, bundles) {
    this.wasm = wasmBase64;
    this.bundlesJson = JSON.stringify(bundles);
    this.url = URL.createObjectURL(new Blob([WORKER_SOURCE], { type: 'text/javascript' }));
    this.worker = null;
    this.ready = null;
    this.pending = new Map();
  }

  available() {
    return Boolean(this.wasm);
  }

  start() {
    if (this.ready) return this.ready;
    this.worker = new Worker(this.url);
    this.ready = new Promise((resolve, reject) => {
      this.worker.onmessage = (e) => {
        const m = e.data;
        if (m.type === 'ready') resolve();
        else if (m.type === 'init-error') reject(new Error(m.error));
        else if (m.type === 'result') {
          const p = this.pending.get(m.rev);
          if (p) {
            this.pending.delete(m.rev);
            clearTimeout(p.timer);
            p.resolve(m);
          }
          // The worker's instance trapped: the next request gets a new one.
          if (m.fatal) this.restart('simulation stopped: the simulator was restarted');
        }
      };
      this.worker.onerror = (e) => reject(new Error(e.message || 'worker error'));
    });
    this.worker.postMessage({ type: 'init', wasm: this.wasm, bundles: this.bundlesJson, abi: SIM_ABI });
    return this.ready;
  }

  restart(why = 'simulation stopped: time limit exceeded') {
    if (this.worker) this.worker.terminate();
    for (const p of this.pending.values()) {
      clearTimeout(p.timer);
      p.resolve({ rev: p.rev, error: why });
    }
    this.pending.clear();
    this.worker = null;
    this.ready = null;
  }

  /** Run a scenario (JSON text, see specToJson); resolves with {rev, run, error, ms}. */
  async run(specText, rev, fn = 'simulate') {
    await this.start();
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.restart(), fn === 'explore' ? EXPLORE_TIMEOUT_MS : TIMEOUT_MS);
      this.pending.set(rev, { rev, resolve, timer });
      this.worker.postMessage({ type: 'run', rev, specText, fn });
    });
  }

  /** Generate and run cases for the scenario's entry (its stubs stay fixed);
   * resolves with {rev, run: exploration, error, ms}. */
  explore(specText, rev) {
    return this.run(specText, rev, 'explore');
  }
}
