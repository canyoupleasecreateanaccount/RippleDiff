// Open the harness from file:// in Chromium with every non-file request blocked,
// and print the results. Usage: node check.mjs <page.html> <out.json>
import { createRequire } from 'node:module';
const { chromium } = createRequire(import.meta.url)('playwright');
import { writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const [page_path, out] = process.argv.slice(2);
const browser = await chromium.launch();
const context = await browser.newContext();
const blocked = [];
await context.route('**/*', (route) => {
  const url = route.request().url();
  if (url.startsWith('file:') || url.startsWith('blob:') || url.startsWith('data:')) return route.continue();
  blocked.push(url);
  return route.abort();
});
const page = await context.newPage();
const consoleErrors = [];
page.on('console', (m) => { if (m.type() === 'error') consoleErrors.push(m.text()); });
page.on('pageerror', (e) => consoleErrors.push(String(e)));
await page.goto(pathToFileURL(page_path).href);
await page.waitForFunction(() => window.R1_RESULTS !== undefined, null, { timeout: 120000 });
const results = await page.evaluate(() => window.R1_RESULTS);
const text = await page.textContent('#out');
console.log(text);
console.log('blocked requests:', blocked.length, blocked.slice(0, 5));
console.log('console errors:', consoleErrors.slice(0, 5));
writeFileSync(out, JSON.stringify({ browser: browser.version(), blocked, consoleErrors, results }, null, 2) + '\n');
await browser.close();
