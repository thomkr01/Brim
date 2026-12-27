// The update bar on the Update page: it is the wizard's bar, it moves at an even pace on every frame
// between two poll answers, it never moves back or jumps (also when the dashboard is away, as in the
// restart during an update, and when a step ends early), the time left only counts down, and it
// never shows a full bar while the update runs. The poll answers are made here;
// they follow the server's rules (step_elapsed is whole seconds since the step began).
const { chromium } = require('playwright');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const out = process.env.E2E_OUT || '/tmp/e2e';
require('fs').mkdirSync(out, { recursive: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// Frames are noted by the shared recorder; the checks use speeds per second and end states, so a slow
// runner with long frames gives the same result as a fast one.
const { record, mark, frames, steps, pace } = require('./motion');
const { context, settle, part } = require('./settle');

(async () => {
  const browser = await chromium.launch();
  const ctx = await context(browser, { viewport: { width: 1280, height: 900 } });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  const failed = [];
  // A step that throws keeps the fails above it (part in settle.js).
  await part(failed, 'update_bar', async () => {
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
    await settle(page);
    if (await page.locator('.pbar').count()) failed.push('the update still draws its own bar');
    // Every frame of the screen: the bar's share and the seconds of "About N left".
    await record(page, () => {
      const i = document.querySelector('.wizprog.live .line i'), p = document.querySelector('.wizprog.live + p');
      if (!i) return null;
      const m = p && /About (?:(\d+) min )?(\d+) s/.exec(p.textContent);
      return [i.getBoundingClientRect().width / i.parentElement.getBoundingClientRect().width, m ? (+(m[1] || 0)) * 60 + +m[2] : null]; // e2e-lint: notes the bar on every frame while it moves, on purpose
    });
    await sleep(2500); // the bar settles into the clock's pace
    let k = await mark(page); await sleep(4000);
    const steady = await frames(page, k), rate = 1 / 102;
    // The bar moves on (almost) every frame the screen draws, not in steps on each poll answer. How many
    // frames a runner draws is not checked: a slow runner draws fewer.
    const still = steps(steady).filter((x) => x.d <= 0).length;
    if (steady.length < 20 || still > 0.1 * steady.length) failed.push(`the bar does not move on each frame: ${still} of ${steady.length} frames in 4 s stood still`);
    const slow = pace(steady).filter((v) => v < rate * 0.5 || v > rate * 2);
    if (slow.length) failed.push(`the bar's pace is uneven between two poll answers: ${slow.length} windows of 200 ms off the clock's pace (${slow.slice(0, 3).map((v) => (v / rate).toFixed(2)).join(', ')} times)`);
    await page.screenshot({ path: `${out}/update_bar_running.png` });
    // The dashboard goes away for 3 seconds, then comes back with the run further on.
    state.away = true; await sleep(3000); state.away = false; await sleep(3000);
    // Step 1 ends after 15 s of its 60: the bar does not wait for the planned time; it speeds up and
    // lands on the new point within about three seconds (one poll, then the glide).
    // The end state is checked with a tolerance: the bar reaches the new point within 6 s.
    state.step = 2; state.began = Date.now();
    const landed = await page.waitForFunction((goal) => { const f = window.__frames; return f.length && f[f.length - 1][1] >= goal; }, 62 / 102 - 0.02, { timeout: 6000 }).then(() => true, () => false);
    if (!landed) failed.push(`early finish: the bar is at ${(await frames(page, (await mark(page)) - 1))[0]?.[1]}, not at the new step after 6 s`);
    await page.screenshot({ path: `${out}/update_bar_early.png` });
    // A step far slower than estimated: the bar waits below the end.
    state.step = 4; state.began = Date.now() - 600 * 1000; await sleep(2500);
    const all = await frames(page);
    if (!(all[all.length - 1][1] < 1)) failed.push('the bar is full while the update still runs');
    await page.screenshot({ path: `${out}/update_bar_slow.png` });
    // Over the whole run: never back, never a jump, and the time left only counts down. A jump is a speed
    // the glide cannot reach (update.rs `glide`, PULL 5): from rest it is at most PULL * distance / e per
    // second, so at most 0.92 of the bar per second for the largest move here (half the bar), with 50 %
    // room. A change of less than 1 % is never a jump. The speed is per second, so a long frame on a slow
    // runner is judged by its length (2026-12-13: a long frame of a correct glide was read as a jump).
    const fastest = 1.5 * (5 * 0.5) / Math.E;
    for (const [f, x] of steps(all).entries()) {
      if (x.d < -0.0005) { failed.push(`the bar moved back at frame ${f + 1}: by ${(-x.d * 100).toFixed(2)} %`); break; }
      if (x.d > 0.01 && x.speed > fastest) { failed.push(`the bar jumped ${(x.d * 100).toFixed(1)} % in ${x.ms.toFixed(0)} ms at frame ${f + 1} (${x.speed.toFixed(2)} of the bar per second)`); break; }
    }
    for (const [f, x] of steps(all, 2).entries()) {
      if (x.d > 0) { failed.push(`the time left went up at frame ${f + 1}: by ${x.d} s`); break; }
    }
  });
  await browser.close();
  if (failed.length) { console.log('update_bar.js FAILED:\n' + failed.join('\n')); process.exit(1); }
  console.log('update_bar.js ok');
})();
