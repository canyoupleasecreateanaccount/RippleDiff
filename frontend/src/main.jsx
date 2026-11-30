import { createRoot } from 'react-dom/client';
import '@xyflow/react/dist/style.css';
import './styles.css';
import { App } from './App.jsx';
import { readEmbedded, readWasmBase64 } from './data.js';
import { Simulator } from './sim.js';

const data = readEmbedded();
const sim = new Simulator(readWasmBase64(), data.bundles);
window.__RIPPLEDIFF__ = { sim };
createRoot(document.getElementById('root')).render(<App data={data} sim={sim} />);
