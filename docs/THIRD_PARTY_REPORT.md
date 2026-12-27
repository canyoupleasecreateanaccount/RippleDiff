# Third-party components embedded in report.html

`report.html` embeds `assets/report/app.js`, built from `frontend/` with these runtime packages (from `frontend/package-lock.json`). Their license texts are in each package under `frontend/node_modules/` after `npm ci`. `assets/report/simulator.wasm` is built from this repository's Rust code and its crates.io dependencies (see `wasm/Cargo.lock`), and holds the parts of the Python standard library the simulation runs (`src/languages/python/library/`), derived in part from CPython 3.13 under the PSF License Version 2 ([`LICENSES/Python-3.13.txt`](../LICENSES/Python-3.13.txt)).

| Package | Version | License |
|---|---|---|
| @dagrejs/dagre | 3.1.4 | MIT |
| @dagrejs/graphlib | 4.0.8 | MIT |
| @types/d3-color | 3.1.3 | MIT |
| @types/d3-drag | 3.0.7 | MIT |
| @types/d3-interpolate | 3.0.4 | MIT |
| @types/d3-selection | 3.0.13 | MIT |
| @types/d3-transition | 3.0.9 | MIT |
| @types/d3-zoom | 3.0.9 | MIT |
| @xyflow/react | 13.0.3 | MIT |
| @xyflow/system | 1.0.1 | MIT |
| classcat | 5.0.5 | MIT |
| d3-color | 3.1.1 | ISC |
| d3-dispatch | 3.0.2 | ISC |
| d3-drag | 3.0.1 | ISC |
| d3-ease | 3.0.2 | BSD-3-Clause |
| d3-interpolate | 3.0.2 | ISC |
| d3-selection | 3.0.1 | ISC |
| d3-timer | 3.0.2 | ISC |
| d3-transition | 3.0.2 | ISC |
| d3-zoom | 3.0.1 | ISC |
| react | 19.3.1 | MIT |
| react-compiler-runtime | 1.0.0 | MIT |
| react-dom | 19.3.1 | MIT |
| scheduler | 0.28.0 | MIT |
| zustand | 5.1.0 | MIT |
