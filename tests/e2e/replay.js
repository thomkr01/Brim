// A page that reads live data again (a poll, a new step) changes only what changed: nothing in it fades
// in again, and a loading sign keeps its pace. The Update page reads the run every second; here its
// answers are made by the test, with a new step in the middle. The check is in the page: every part
// that gets an entry fade (`motion::enter`, classes mv-a and mv-b) or starts an entry animation is
// noted, and every running loading dot must be at the clock's place in its round
// (common.rs `keep_pace`). A dot drawn again from the start of its round is out of step.
const { chromium } = require('playwright');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const { context, settle } = require('./settle');

// The entry animations of style.css: a part that plays one of these comes into the page.
const ENTRY = ['enter', 'fade', 'slide-in', 'slide-back', 'pop', 'bar-in'];

(async () => {
  const browser = await chromium.launch();
  const ctx = await context(browser, { viewport: { width: 1280, height: 900 } });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  const failed = [];
  await page.goto(`${base}/auth/callback?code=x&state=s`);
  const a = 'a'.repeat(40), b = 'b'.repeat(40);
  const state = { began: Date.now(), step: 1 };
  await page.route('**/api/update', (r) => {
    const elapsed = Math.floor((Date.now() - state.began) / 1000);
    r.fulfill({ json: { current: a, latest: { sha: b, title: 'x' }, newer: true, updater: true, estimate: [2, 60, 10, 10, 20], changes: [], more: 0,
      builds: [{ sha: b, version: 'v1.1.0', at: '2026-11-21T18:00:00Z' }, { sha: a, version: 'v1.0.0', at: '2026-11-20T18:00:00Z' }],
      run: { status: 'running', step: state.step, step_times: [2, 5, 3].slice(0, state.step), step_elapsed: elapsed, to_sha: b, error: null } } });
  });
  await page.addInitScript((entry) => {
    document.addEventListener('DOMContentLoaded', () => {
      window.__replays = [];
      const name = (e) => `${e.tagName.toLowerCase()}${e.className && typeof e.className === 'string' ? '.' + e.className.trim().split(/\s+/).join('.') : ''}`;
      new MutationObserver((recs) => {
        for (const r of recs) {
          const was = (r.oldValue || '').split(/\s+/);
          const now = r.target.classList;
          for (const c of ['mv-a', 'mv-b']) if (now.contains(c) && !was.includes(c)) window.__replays.push(`fade in of ${name(r.target)}`);
        }
      }).observe(document.body, { subtree: true, attributes: true, attributeFilter: ['class'], attributeOldValue: true });
      document.addEventListener('animationstart', (e) => {
        if (entry.includes(e.animationName)) window.__replays.push(`${e.animationName} on ${name(e.target)}`);
      }, true);
    });
  }, ENTRY);
  // A new document, so the recorder above is in it from the start.
  await page.goto(`${base}/#/update`);
  await page.reload();
  await page.waitForSelector('.upd .working .dots', { timeout: 8000 }).catch(() => failed.push('replay: the running update shows no Updating sign'));
  await settle(page);
  // The first load fades in (a part that held only the loading line went); then nothing may fade in again.
  const first = await page.evaluate(() => window.__replays.splice(0).length);
  if (!first) failed.push('replay: the Update page showed at once on its first load, with no fade');
  // Three poll answers with the same step, then a new step and three more.
  await sleep(3200);
  state.step = 2; state.began = Date.now();
  await sleep(3200);
  await settle(page);
  const replays = await page.evaluate(() => window.__replays);
  if (replays.length) failed.push(`replay: a refresh played an entry animation again: ${[...new Set(replays)].slice(0, 5).join('; ')}`);
  // Each loading dot is at the clock's place in its 2.4 s round (100 ms room).
  const off = await page.evaluate(() => document.getAnimations()
    .filter((x) => /^dot[1-4]$/.test(x.animationName) && x.playState === 'running')
    .map((x) => {
      const round = 2400, at = (x.currentTime - x.effect.getTiming().delay) % round, clock = Date.now() % round;
      const d = Math.abs(at - clock);
      return Math.min(d, round - d);
    })
    .filter((d) => d > 100));
  if (off.length) failed.push(`replay: ${off.length} loading dots started their round again (off the clock by ${Math.round(Math.max(...off))} ms)`);
  await browser.close();
  if (failed.length) { console.log('replay.js FAILED:\n' + failed.join('\n')); process.exit(1); }
  console.log('replay.js ok');
})();
