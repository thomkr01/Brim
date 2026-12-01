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
  // Every frame of the screen: the bar's share and the seconds of "About N left".
  await page.evaluate(() => {
    window.frames_ = [];
    const f = () => {
      const i = document.querySelector('.wizprog.live .line i'), p = document.querySelector('.wizprog.live + p');
      if (i) {
        const m = p && /About (?:(\d+) min )?(\d+) s/.exec(p.textContent);
        frames_.push([performance.now(), i.getBoundingClientRect().width / i.parentElement.getBoundingClientRect().width, m ? (+(m[1] || 0)) * 60 + +m[2] : null]);
      }
      requestAnimationFrame(f);
    };
    requestAnimationFrame(f);
  });
  const mark = () => page.evaluate(() => frames_.length);
  const frames = (from) => page.evaluate((k) => frames_.slice(k), from);
  // Mean speed (share per second) in each 200 ms window: an even pace, no stop and go between answers.
  const windows = (fs) => { const out = []; let a = 0; for (let b = 1; b < fs.length; b++) if (fs[b][0] - fs[a][0] >= 200) { out.push((fs[b][1] - fs[a][1]) / ((fs[b][0] - fs[a][0]) / 1000)); a = b; } return out; };
  await sleep(2500); // the bar settles into the clock's pace
  let k = await mark(); await sleep(4000);
  const steady = await frames(k), rate = 1 / 102;
  if (steady.length < 180) failed.push(`only ${steady.length} frames in 4 s: the bar does not move at 60 frames a second`);
  const slow = windows(steady).filter((v) => v < rate * 0.5 || v > rate * 2);
  if (slow.length) failed.push(`the bar's pace is uneven between two poll answers: ${slow.length} windows of 200 ms off the clock's pace (${slow.slice(0, 3).map((v) => (v / rate).toFixed(2)).join(', ')} times)`);
  await page.screenshot({ path: `${out}/update_bar_running.png` });
  // The dashboard goes away for 3 seconds, then comes back with the run further on.
  state.away = true; await sleep(3000); state.away = false; await sleep(3000);
  // Step 1 ends after 15 s of its 60: the bar does not wait for the planned time; it speeds up and
  // lands on the new point within about three seconds (one poll, then the glide).
  const early = await mark(); state.step = 2; state.began = Date.now(); await sleep(3500);
  const mid = (await frames(early)).map((f) => f[1]);
  if (!(mid[mid.length - 1] >= 62 / 102 - 0.02)) failed.push(`early finish: the bar is at ${mid[mid.length - 1]}, not at the new step`);
  await page.screenshot({ path: `${out}/update_bar_early.png` });
  // A step far slower than estimated: the bar waits below the end.
  state.step = 4; state.began = Date.now() - 600 * 1000; await sleep(2500);
  const all = await frames(0);
  if (!(all[all.length - 1][1] < 1)) failed.push('the bar is full while the update still runs');
  await page.screenshot({ path: `${out}/update_bar_slow.png` });
  // Over the whole run: never back, never a jump (2 % in one frame), and the time left only counts down.
  for (let f = 1; f < all.length; f++) {
    const d = all[f][1] - all[f - 1][1];
    if (d < -0.0005) { failed.push(`the bar moved back at frame ${f}: ${all[f - 1][1]} to ${all[f][1]}`); break; }
    if (d > 0.02) { failed.push(`the bar jumped ${(d * 100).toFixed(1)} % in one frame at frame ${f}`); break; }
    if (all[f][2] > all[f - 1][2]) { failed.push(`the time left went up at frame ${f}: ${all[f - 1][2]} s to ${all[f][2]} s`); break; }
  }
  await browser.close();
  if (failed.length) { console.log('update_bar.js FAILED:\n' + failed.join('\n')); process.exit(1); }
  console.log('update_bar.js ok');
})();
