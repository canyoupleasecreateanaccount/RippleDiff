import { createRoot } from 'react-dom/client';
import '@xyflow/react/dist/style.css';
import './styles.css';
import { App } from './App.jsx';
import { readEmbedded, readWasm } from './data.js';
import { Simulator } from './sim.js';

const root = document.getElementById('root');

async function start() {
  if (typeof DecompressionStream === 'undefined') {
    throw new Error('this browser is too old for it (Chrome 80, Firefox 113 or Safari 16.4 is needed)');
  }
  root.textContent = 'Loading the report…';
  const data = await readEmbedded();
  const sim = new Simulator(await readWasm(), data.bundles);
  window.__RIPPLEDIFF__ = { sim };
  createRoot(root).render(<App data={data} sim={sim} />);
}

start().catch((e) => {
  root.textContent = `The report could not be opened: ${(e && e.message) || e}. The same data is in analysis.json.`;
});
