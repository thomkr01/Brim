// The update bar on the Update page: it is the wizard's bar, it grows between two poll answers, it
// never moves back, it never shows a full bar while the update runs, and it does not jump when the
// dashboard is away (the restart during an update) and comes back. The poll answers are made here;
// they follow the server's rules (step_elapsed is whole seconds since the step began).
const { chromium } = require('playwright');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const out = process.env.E2E_OUT || '/tmp/e2e';
require('fs').mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

(async () => {
  const browser = await chromium.launch();
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  const failed = [];
  await page.goto(`${base}/auth/callback?code=x&state=s`);
  const a = 'a'.repeat(40), b = 'b'.repeat(40);
  // The run: step 1 of 5, begun at `began` (ms); `away` answers with an error, as a restarting server does.
  const state = { began: Date.now(), step: 1, away: false };
  const estimate = [2, 60, 10, 10, 20];
  await page.route('**/api/update', (r) => {
    if (state.away) return r.abort();
    const elapsed = Math.floor((Date.now() - state.began) / 1000);
    r.fulfill({ json: { current: a, latest: { sha: b, title: 'x' }, newer: true, updater: true, estimate, changes: [], more: 0,
      builds: [{ sha: b, version: 'v1.1.0', at: '2026-11-21T18:00:00Z' }, { sha: a, version: 'v1.0.0', at: '2026-11-20T18:00:00Z' }],
      run: { status: 'running', step: state.step, step_times: [2], step_elapsed: elapsed, to_sha: b, error: null } } });
  });
  await page.goto(`${base}/#/update`);
  await page.waitForSelector('.wizprog.live .line i', { timeout: 8000 }).catch(() => failed.push('no wizard-style bar on the running update'));
  if (await page.locator('.pbar').count()) failed.push('the update still draws its own bar');
  const width = () => page.evaluate(() => {
    const i = document.querySelector('.wizprog.live .line i'), l = i && i.parentElement;
    return i ? i.getBoundingClientRect().width / l.getBoundingClientRect().width : null;
  });
  const seen = [];
  const sample = async (ms) => { const end = Date.now() + ms; while (Date.now() < end) { const w = await width(); if (w !== null) seen.push(w); await sleep(100); } };
  await sample(4000);
  // Grows within the time between two poll answers (the poll is every second).
  if (!(seen[seen.length - 1] > seen[0])) failed.push(`the bar did not grow: ${seen[0]} to ${seen[seen.length - 1]}`);
  let grew = 0; for (let k = 1; k < seen.length; k++) if (seen[k] > seen[k - 1]) grew++;
  if (grew < seen.length / 2) failed.push(`the bar grew in only ${grew} of ${seen.length} samples: it moves in steps`);
  await page.screenshot({ path: `${out}/update_bar_running.png` });
  // The dashboard goes away for 3 seconds, then comes back with the run further on.
  const before = seen[seen.length - 1];
  state.away = true; await sample(3000); state.away = false; await sample(3000);
  for (let k = 1; k < seen.length; k++) if (seen[k] < seen[k - 1] - 0.0005) { failed.push(`the bar moved back at sample ${k}: ${seen[k - 1]} to ${seen[k]}`); break; }
  const after = seen[seen.length - 1];
  // 6 s of the step is 6 / 102 of the bar; allow twice that, a jump would be far more.
  if (after - before > (6 / 102) * 2 + 0.02) failed.push(`the bar jumped after the reconnect: ${before} to ${after}`);
  // Step 1 ends after 15 s of its 60: the bar does not wait for the planned time. It lands on the
  // new point within about two seconds (one poll, then a glide of half a second), and glides there (a sample between the two points).
  const early = seen.length; state.step = 2; state.began = Date.now(); await sample(2600);
  const mid = seen.slice(early);
  if (!(mid[mid.length - 1] >= 62 / 102 - 0.02)) failed.push(`early finish: the bar is at ${mid[mid.length - 1]}, not at the new step`);
  if (!mid.some((w) => w > after + 0.02 && w < 62 / 102 - 0.05)) failed.push('early finish: the bar jumped without a glide');
  const landed = mid.findIndex((w) => w >= 62 / 102 - 0.02);
  if (landed < 0 || landed > 20) failed.push(`early finish: the bar took ${landed * 0.1} s or more to land`);
  await page.screenshot({ path: `${out}/update_bar_early.png` });
  // A step far slower than estimated: the bar waits below the end.
  state.step = 4; state.began = Date.now() - 600 * 1000; await sample(2500);
  if (!(seen[seen.length - 1] < 1)) failed.push('the bar is full while the update still runs');
  await page.screenshot({ path: `${out}/update_bar_slow.png` });
  await browser.close();
  if (failed.length) { console.log('update_bar.js FAILED:\n' + failed.join('\n')); process.exit(1); }
  console.log(`update_bar.js ok (${seen.length} samples)`);
})();
