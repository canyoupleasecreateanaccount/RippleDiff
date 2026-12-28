// End-to-end test of report.html, offline, from file://, in the browser that
// the environment variable BROWSER names (chromium, firefox).
// Usage: node report.e2e.mjs <checkout report.html> <checkout analysis.json> <injection report.html> <work dir> <change-sets report.html> <orders report.html>
// Exit 77 when Playwright or the browser is not installed (the Rust test
// treats it as skipped, unless RIPPLEDIFF_BROWSERS asks for the browser).
import { createRequire } from 'node:module';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import assert from 'node:assert/strict';

const name = process.env.BROWSER || 'chromium';
let kind;
try {
  kind = createRequire(import.meta.url)('playwright')[name];
} catch {
  console.log('playwright not available');
  process.exit(77);
}
if (name !== 'chromium' && !existsSync(kind.executablePath())) {
  console.log(`${name} not installed`);
  process.exit(77);
}

const [checkoutHtml, analysisJson, injectionHtml, work, setsHtml, ordersHtml] = process.argv.slice(2);
const native = JSON.parse(readFileSync(analysisJson, 'utf8'));
const browser = await kind.launch();

async function open(file) {
  const ctx = await browser.newContext({ viewport: { width: 1500, height: 1100 }, acceptDownloads: true });
  const blocked = [];
  await ctx.route('**/*', (r) => {
    const u = r.request().url();
    if (/^(file|blob|data):/.test(u)) return r.continue();
    blocked.push(u);
    return r.abort();
  });
  const page = await ctx.newPage();
  const errors = [];
  const dialogs = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  page.on('console', (m) => { if (m.type() === 'error') errors.push(m.text()); });
  page.on('dialog', async (d) => { dialogs.push(d.message()); await d.dismiss(); });
  await page.goto('file://' + file);
  await page.waitForSelector('[data-testid="changed"], [data-testid="change-sets"]');
  return { ctx, page, blocked, errors, dialogs };
}

/** Comparable part of a scenario run (ids and digests differ by design). */
function core(run) {
  const { scenario_id, input_digest, ...rest } = run;
  void scenario_id; void input_digest;
  return JSON.stringify(rest);
}

/** CLI replay may schedule extra caller inputs. Compare outcomes for the cases
 * that the browser's per-entry exploration generates independently. */
function assertSharedCases(nativeRun, browserRun) {
  assert.equal(browserRun.dimensions.length, nativeRun.dimensions.length);
  for (const [i, { name, kind, values }] of browserRun.dimensions.entries()) {
    const nativeDimension = nativeRun.dimensions[i];
    assert.equal(nativeDimension.name, name);
    assert.equal(nativeDimension.kind, kind);
    assert.deepEqual(nativeDimension.values.slice(0, values.length), values);
  }
  const key = (c) => JSON.stringify([c.inputs, c.stubs]);
  const byInput = new Map(browserRun.cases.map((c) => [key(c), c]));
  const shared = nativeRun.cases.filter((c) => byInput.has(key(c)));
  assert.ok(shared.length > 0, `native and browser share cases for ${nativeRun.entry}`);
  for (const c of shared) assert.deepEqual(byInput.get(key(c)), c);
}

async function setDiscount(page, text) {
  await page.fill('[data-testid="input-discount"]', text);
}

async function waitDone(page) {
  await page.waitForFunction(() => /Done in/.test(document.querySelector('[data-testid="live-status"]').textContent), null, { timeout: 15000 });
}

// ---- checkout report ----
{
  const { ctx, page, blocked, errors } = await open(checkoutHtml);
  assert.match(await page.textContent('[data-testid="changed"]'), /shop\.pricing\.calculate_discount/);

  // Inspector shows the caller's source.
  await page.click('[data-testid="callers"] >> text=orders.create_order');
  await page.waitForSelector('.rd-inspector .rd-source');
  assert.match(await page.textContent('.rd-inspector'), /if total > 75:/);

  // Live run equals the native run of the same scenario.
  await setDiscount(page, '0.25');
  await page.click('[data-testid="run"]');
  await waitDone(page);
  assert.match(await page.textContent('[data-testid="active-run"]'), /87\.0 → 82\.0/);
  const live = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  const native25 = native.scenario_runs.find((r) => r.scenario_id === 'checkout-25');
  assert.equal(core(live), core(native25), 'browser simulation must equal the native run');

  // No stale results: the last edit wins.
  await setDiscount(page, '0.1');
  await setDiscount(page, '0.4');
  await waitDone(page);
  await page.waitForFunction(() => window.__RIPPLEDIFF__.lastRun.run.before.result.repr === '72.0');
  assert.match(await page.textContent('[data-testid="active-run"]'), /72\.0 → 82\.0/);

  // Sweep discount over [0, 0.5] and filter the cases.
  await page.selectOption('[data-testid="sweep-input"]', 'discount');
  await page.fill('[data-testid="sweep-from"]', '0');
  await page.fill('[data-testid="sweep-to"]', '0.5');
  await page.fill('[data-testid="sweep-count"]', '51');
  await page.click('[data-testid="sweep-run"]');
  await page.waitForFunction(() => /51 of 51/.test(document.querySelector('[data-testid="sweep-summary"]')?.textContent || ''), null, { timeout: 30000 });
  let expectBranch = 0, expectOutput = 0;
  for (let i = 0; i < 51; i++) {
    const d = Number((0.5 * i / 50).toPrecision(12));
    const tb = 100.0 - 100.0 * d, ta = 100.0 - 100.0 * Math.min(d, 0.2);
    const fb = tb + (tb > 75 ? 0 : 10) + 2, fa = ta + (ta > 75 ? 0 : 10) + 2;
    if ((tb > 75) !== (ta > 75)) expectBranch++;
    if (fb !== fa) expectOutput++;
  }
  const rows = async () => page.locator('[data-testid="sweep-table"] tbody tr').count();
  await page.check('[data-testid="sweep-filter-output"]');
  assert.equal(await rows(), expectOutput, 'output-changed cases');
  await page.uncheck('[data-testid="sweep-filter-output"]');
  await page.check('[data-testid="sweep-filter-branch"]');
  assert.equal(await rows(), expectBranch, 'branch-changed cases');
  assert.ok(expectBranch > 0 && expectOutput > 0 && expectOutput < 51);

  // Saved scenarios filter.
  await page.check('[data-testid="runs-filter-output"]');
  const saved = await page.textContent('[data-testid="runs"]');
  assert.match(saved, /checkout-40/);
  assert.match(saved, /checkout-25/);
  assert.doesNotMatch(saved, /checkout-10/);
  assert.doesNotMatch(saved, /checkout-30/);

  // Import loads the editor without running; export writes the edited scenario.
  const revBefore = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.rev);
  const file = join(work, 'import.json');
  writeFileSync(file, JSON.stringify({ scenario_version: '0.1', id: 'imported', entry: 'shop.api.checkout', inputs: { price: 100.0, discount: 0.35 }, stubs: { 'shop.external.get_fee': 3 } }, null, 2).replace('"price": 100', '"price": 100.0'));
  await page.setInputFiles('[data-testid="import"]', file);
  await page.waitForFunction(() => document.querySelector('[data-testid="input-discount"]').value === '0.35');
  assert.equal(await page.inputValue('[data-testid="input-price"]'), '100.0');
  await page.waitForTimeout(400);
  assert.equal(await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.rev), revBefore, 'import must not run the scenario');
  const [download] = await Promise.all([page.waitForEvent('download'), page.click('text=Export JSON')]);
  const exported = readFileSync(await download.path(), 'utf8');
  assert.match(exported, /"discount": 0\.35/);
  assert.match(exported, /"price": 100\.0/);
  assert.match(exported, /"shop\.external\.get_fee": 3\b/);

  // The LLM prompt is the text of verify-prompt.md and copies from file://.
  await page.click('[data-testid="open-prompt"]');
  const prompt = await page.inputValue('[data-testid="verify-prompt"] textarea');
  assert.equal(prompt, readFileSync(join(dirname(checkoutHtml), 'verify-prompt.md'), 'utf8'));
  assert.match(prompt, /shop\.pricing\.calculate_discount/);
  await page.click('[data-testid="copy-prompt"]');
  await page.waitForFunction(() => /Copied|Ctrl\+C/.test(document.querySelector('[data-testid="verify-prompt"] [role="status"]').textContent));

  assert.deepEqual(blocked, [], 'no network requests');
  assert.deepEqual(errors, [], 'no page errors');
  await ctx.close();
}

// ---- hostile strings stay inert ----
{
  const { ctx, page, blocked, errors, dialogs } = await open(injectionHtml);
  await page.click('[data-testid="callers"] button >> nth=0');
  await page.waitForSelector('.rd-inspector .rd-source');
  await page.waitForTimeout(300);
  const text = await page.textContent('body');
  assert.match(text, /<\/script><img src=x onerror=alert\(1\)>/, 'hostile string is shown as text');
  assert.equal(await page.locator('img').count(), 0, 'no element injected');
  assert.deepEqual(dialogs, [], 'no script executed');
  assert.deepEqual(blocked, []);
  assert.deepEqual(errors, []);
  await ctx.close();
}

// ---- independent change sets get their own pages ----
{
  const { ctx, page, blocked, errors } = await open(setsHtml);
  // Several sets: the report opens on the overview.
  const rows = page.locator('[data-testid="change-sets"] tbody tr');
  assert.equal(await rows.count(), 3);
  const overview = await page.textContent('[data-testid="change-sets"]');
  assert.match(overview, /m\.price and 1 more/);
  assert.match(overview, /m\.tax/);
  assert.match(overview, /1 run/);
  // A changed docstring: marked, and the function is not run.
  await page.click('[data-testid="change-sets"] >> text=m.told');
  await page.waitForSelector('[data-testid="same-code"]');
  assert.match(await page.textContent('[data-testid="explore-summary"]'), /1 not run: the code they run is the same.*0 skipped/);
  await page.goBack();
  await page.waitForSelector('[data-testid="change-sets"]');
  // Open the tax set: only its change and its scenario are on the page.
  await page.click('[data-testid="change-sets"] >> text=m.tax');
  await page.waitForSelector('[data-testid="changed"]');
  assert.match(page.url(), /#\/change\/m\.tax$/);
  assert.equal(await page.textContent('[data-testid="page-title"]'), 'm.tax');
  const changed = await page.textContent('[data-testid="changed"]');
  assert.match(changed, /m\.tax/);
  assert.doesNotMatch(changed, /m\.price/);
  assert.match(await page.textContent('[data-testid="runs"]'), /inv/);
  // Explore shows the CLI results first; a reported caller case is replayable
  // in the browser even when its per-entry exploration samples differently.
  const sets = JSON.parse(readFileSync(join(dirname(setsHtml), 'analysis.json'), 'utf8'));
  assert.match(await page.textContent('[data-testid="explore-summary"]'), /2 of 2 explored function\(s\).*CLI run/);
  assert.match(await page.textContent('[data-testid="explore-table"] thead'), /Same exception type/);
  assert.match(await page.textContent('[data-testid="explore-table"] thead'), /Confidence of changes/);
  assert.match(await page.textContent('[data-testid="explore-table"] thead'), /Changed statements run/);
  assert.match(await page.locator('[data-entry="m.invoice"] [data-testid="explore-lines"]').textContent(), /^\d+ of \d+$/);
  const invoice = sets.explorations.find((ex) => ex.entry === 'm.invoice');
  // The page lists changed cases by confidence, highest first (a stable sort).
  const rank = { high: 3, medium: 2, low: 1 };
  const cliCase = invoice.cases
    .filter((c) => c.output_changed)
    .sort((a, b) => (rank[b.confidence] || 0) - (rank[a.confidence] || 0))[0];
  assert.ok(cliCase, 'the CLI found a changed invoice output');
  await page.click('[data-testid="explore-table"] tr[data-entry="m.invoice"]');
  await page.click('[data-testid="explore-filter-output_changed"]');
  // Changed cases carry their confidence, highest first.
  const badges = await page.locator('[data-testid="explore-confidence-badge"]').allTextContents();
  assert.equal(badges.length, invoice.cases.filter((c) => c.output_changed).length);
  assert.match(badges[0], /^(high|medium|low) confidence$/);
  await page.locator('[data-testid="explore-open"]').first().click();
  await waitDone(page);
  const replay = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  for (const side of ['before', 'after']) {
    const { status, result, reason } = replay[side];
    assert.deepEqual({ status, result, reason }, cliCase[side]);
  }
  await page.click('[data-testid="explore-all"]');
  await page.waitForFunction(() => window.__RIPPLEDIFF__.lastExplore, null, { timeout: 60000 });
  const explored = await page.evaluate(() => window.__RIPPLEDIFF__.lastExplore);
  assert.deepEqual(Object.keys(explored).sort(), ['m.invoice', 'm.tax']);
  // Which changed lines the cases ran is known to the CLI run only.
  const { changed_lines: ranLines, ...tax } = sets.explorations.find((ex) => ex.entry === 'm.tax');
  assert.equal(ranLines.ran, ranLines.statements);
  assert.deepEqual(explored['m.tax'], tax);
  assertSharedCases(invoice, explored['m.invoice']);
  assert.doesNotMatch(await page.textContent('[data-testid="explore-summary"]'), /CLI run/);
  await page.click('[data-testid="explore-table"] tr[data-entry="m.invoice"]');
  await page.click('[data-testid="explore-filter-branch_changed"]');
  const cases = await page.textContent('[data-testid="explore-cases"]');
  assert.match(cases, /branch/);
  await page.locator('[data-testid="explore-open"]').first().click();
  await waitDone(page);
  assert.equal(await page.inputValue('[data-testid="entry"]'), 'm.invoice');
  assert.match(await page.textContent('[data-testid="active-run"]'), /branch changed/);
  // Back returns to the overview; a direct link opens the other set.
  await page.goBack();
  await page.waitForSelector('[data-testid="change-sets"]');
  await page.goto(page.url().replace(/#.*$/, '') + '#/change/m.price');
  await page.waitForSelector('[data-testid="changed"]');
  const other = await page.textContent('[data-testid="changed"]');
  assert.match(other, /m\.price/);
  assert.match(other, /m\.label/);
  assert.doesNotMatch(other, /m\.tax/);
  assert.match(await page.textContent('[data-testid="runs"]'), /No saved scenarios/);
  assert.deepEqual(blocked, []);
  assert.deepEqual(errors, []);
  await ctx.close();
}

// ---- orders report: str values and Enum members ----
{
  const { ctx, page, blocked, errors } = await open(ordersHtml);
  const orders = JSON.parse(readFileSync(join(dirname(ordersHtml), 'analysis.json'), 'utf8'));
  // The saved scenario re-run in the browser equals the native run.
  assert.equal(await page.inputValue('[data-testid="entry"]'), 'shop3.api.refund_label');
  assert.equal(await page.inputValue('[data-testid="input-status"]'), 'shop3.models.Status.SHIPPED');
  assert.equal(await page.inputValue('[data-testid="input-channel"]'), 'web');
  await page.click('[data-testid="run"]');
  await waitDone(page);
  const live = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  assert.equal(core(live), core(orders.scenario_runs[0]));
  assert.equal(live.after.result.text, 'Refund WEB');
  // Pick another member from the list and edit the string.
  await page.selectOption('[data-testid="input-status"]', 'shop3.models.Status.PAID');
  await page.fill('[data-testid="input-channel"]', "it's \"partner\"");
  await page.click('[data-testid="run"]');
  await waitDone(page);
  const paid = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  assert.equal(paid.before.result.text, `Refund IT'S "PARTNER"`);
  assert.equal(paid.after.result.repr, `'Refund IT\\'S "PARTNER"'`);
  // A list input (JSON) with Enum members inside.
  await page.selectOption('[data-testid="entry"]', 'shop3.api.refund_summary');
  await page.selectOption('select[aria-label="statuses type"]', 'list');
  await page.selectOption('select[aria-label="channel type"]', 'str');
  await page.fill('[data-testid="input-statuses"]', '[{"enum": "shop3.models.Status.SHIPPED"}, {"enum": "shop3.models.Status.NEW"}');
  assert.match(await page.textContent('.rd-scenarios'), /JSON expected/);
  await page.fill('[data-testid="input-statuses"]', '[{"enum": "shop3.models.Status.SHIPPED"}, {"enum": "shop3.models.Status.NEW"}]');
  await page.fill('[data-testid="input-channel"]', 'web');
  await page.click('[data-testid="run"]');
  await waitDone(page);
  const summary = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  assert.equal(summary.before.result.repr, "{'refund': 0, 'none': 2, 'total': 2}");
  assert.equal(summary.after.result.repr, "{'refund': 1, 'none': 1, 'total': 2}");
  // Decimal and date inputs.
  await page.selectOption('[data-testid="entry"]', 'shop3.api.refund_fee');
  await page.selectOption('select[aria-label="amount type"]', 'decimal');
  await page.fill('[data-testid="input-amount"]', '10.10');
  await page.selectOption('select[aria-label="status type"]', 'enum');
  await page.selectOption('[data-testid="input-status"]', 'shop3.models.Status.SHIPPED');
  await page.click('[data-testid="run"]');
  await waitDone(page);
  const fee = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  assert.equal(fee.before.result.repr, "Decimal('0.00')");
  assert.equal(fee.after.result.repr, "Decimal('0.51')");
  await page.selectOption('[data-testid="entry"]', 'shop3.api.refund_deadline');
  await page.selectOption('select[aria-label="order_date type"]', 'date');
  await page.fill('[data-testid="input-order_date"]', '2024-01-31');
  await page.selectOption('select[aria-label="status type"]', 'enum');
  await page.selectOption('[data-testid="input-status"]', 'shop3.models.Status.SHIPPED');
  await page.click('[data-testid="run"]');
  await waitDone(page);
  const deadline = await page.evaluate(() => window.__RIPPLEDIFF__.lastRun.run);
  assert.equal(deadline.after.result.repr, 'datetime.date(2024, 3, 1)');
  // Explore an enum and date fixture in the browser. Shared inputs must
  // produce identical outcomes even when the CLI has seeded some callers.
  await page.click('[data-testid="explore-all"]');
  await page.waitForFunction(() => window.__RIPPLEDIFF__.lastExplore, null, { timeout: 60000 });
  const explored = await page.evaluate(() => window.__RIPPLEDIFF__.lastExplore);
  assert.deepEqual(Object.keys(explored).sort(), orders.explorations.map((ex) => ex.entry).sort());
  for (const ex of orders.explorations) assertSharedCases(ex, explored[ex.entry]);
  await page.click('[data-testid="explore-table"] tr[data-entry="shop3.rules.can_refund"]');
  assert.match(await page.textContent('.rd-triggers'), /<Status\.SHIPPED: 3> · \d+\/\d+/);
  assert.deepEqual(blocked, []);
  assert.deepEqual(errors, []);
  await ctx.close();
}

await browser.close();
console.log('E2E PASS');
