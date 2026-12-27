// A page shows all its parts at once (crates/dashboard/ui/src/pageload.rs). While it opens, only its outlines show; no
// part comes before the others and none comes after; a slow part does not hold the page for ever, a failed part does not
// hold it at all, and live data that is read again never brings the outlines back.
const { chromium } = require('playwright');
const { context, settle, until, part } = require('./settle');
const { record } = require('./motion');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const failed = [];

// In the page: notes when a page opens and shows, and each answer that comes after it showed.
const watch = () => {
  const w = (window.__load = { opened: 0, shown: 0, early: [], late: [], signs: [], ahead: [], cards: [] });
  const fetch = window.fetch;
  window.fetch = function (...a) {
    const url = String(a[0].url || a[0]), turn = w.opened;
    // The menu reads the access and the settings again on each page change; the page does not wait for them.
    const page = !/\/(access|config)$/.test(url);
    return fetch.apply(this, a).finally(() => { if (page && w.shown && w.opened === turn && url.includes('/api/')) w.late.push(url.replace(/^.*\/api/, '')); });
  };
  new MutationObserver((recs) => {
    for (const r of recs) {
      if (r.target.tagName !== 'MAIN') continue;
      if (r.target.hasAttribute('data-load') && r.oldValue === null) { w.opened += 1; w.shown = 0; }
      if (!r.target.hasAttribute('data-load')) w.shown = performance.now();
    }
  }).observe(document, { subtree: true, attributes: true, attributeFilter: ['data-load'], attributeOldValue: true });
};
// In the page, on every frame: notes a part that shows while the page still opens, and a loading sign after it showed.
const look = () => {
  const w = window.__load, m = document.querySelector('main');
  const seen = (e) => e.checkVisibility({ visibilityProperty: true, opacityProperty: true });
  // One fade for all: no part is stronger than another. A wrapper with no box of its own can not fade, so its parts count.
  const parts = (e) => [...e.children].flatMap((c) => (getComputedStyle(c).display === 'contents' ? parts(c) : c.matches('.outlines') || !c.getClientRects().length || getComputedStyle(c).position === 'fixed' ? [] : [c]));
  const together = (list) => {
    const fade = list.map((e) => [Number(getComputedStyle(e).opacity), e]);
    const least = Math.min(...fade.map(([o]) => o));
    if (least < 0.9) w.ahead.push(...fade.filter(([o]) => o - least > 0.05).map(([, e]) => e.className || e.tagName));
  };
  if (m && m.hasAttribute('data-load')) {
    // What stays in view while the page opens (the head, a banner, the tab row) moves in as one too.
    w.stay = parts(m).filter((e) => getComputedStyle(e).visibility !== 'hidden');
    together(w.stay);
    const kept = m.querySelector('[data-keep]');
    for (const e of m.querySelectorAll('.card, h2, table, .working')) {
      if (!e.closest('.outlines') && seen(e) && !(kept && (kept.contains(e) || kept.compareDocumentPosition(e) & Node.DOCUMENT_POSITION_PRECEDING))) w.early.push(e.className || e.tagName);
    }
    w.cards = [...m.querySelectorAll('.outlines i.c')].map((e) => e.getBoundingClientRect()).map((r) => [r.x, r.y + scrollY, r.width, r.height]);
  } else if (m && w.shown && performance.now() - w.shown < 1000) {
    together(parts(m).filter((e) => !(w.stay || []).includes(e)));
    for (const e of m.querySelectorAll('.skel, .working')) if (seen(e) && !e.closest('button')) w.signs.push(e.parentElement.className || e.className);
  }
  return null;
};

(async () => {
  const browser = await chromium.launch();
  const ctx = await context(browser, { viewport: { width: 1280, height: 900 } });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  page.on('pageerror', (e) => failed.push(`pageload: page error: ${e.message}`));
  // A step that throws keeps the fails above it (part in settle.js).
  await part(failed, 'pageload', async () => {
    // Each answer takes its own time, so parts that did not wait for each other would come one by one.
    let n = 0;
    const hold = { slow: true, late: null, fail: null };
    await page.route('**/api/guilds/**', async (r) => {
      const url = r.request().url();
      if (hold.fail && url.includes(hold.fail)) return r.fulfill({ status: 500, json: { error: 'no answer today' } });
      const ms = hold.late && url.includes(hold.late) ? 8000 : hold.slow ? [80, 420, 200, 600][n++ % 4] : 0;
      if (ms) await new Promise((done) => setTimeout(done, ms));
      return r.continue().catch(() => {});
    });
    await page.goto(`${base}/auth/callback?code=x&state=s`);
    await page.waitForSelector('a.gcard', { timeout: 15000 });
    const g = (await page.locator('a.gcard').first().getAttribute('href')).split('/')[1];
    await settle(page);
    await page.evaluate(watch);
    await record(page, look);
    const go = (to) => page.evaluate((h) => { Object.assign(window.__load, { shown: 0, early: [], late: [], signs: [], ahead: [] }); location.hash = h; }, to);
    const open = async (to) => {
      await go(to);
      await settle(page, 12000);
    };
    const state = () => page.evaluate(() => ({ ...window.__load, stay: null }));

    for (const p of ['overview', 'tickets', 'verification', 'history', 'backups', 'cases', 'permits', 'tickets/cases', 'module/auto_mod', 'antinuke_filters']) {
      await open(`#/${g}/${p}`);
      await page.waitForTimeout(700); // e2e-lint: a part that comes late would come now; nothing else to wait for
      const s = await state();
      if (!s.shown) failed.push(`pageload: ${p} never showed`);
      if (s.early.length) failed.push(`pageload: ${p} showed a part before the page was there: ${[...new Set(s.early)].join(', ')}`);
      if (s.ahead.length) failed.push(`pageload: ${p} showed a part before the shared fade: ${[...new Set(s.ahead)].join(', ')}`);
      if (s.signs.length) failed.push(`pageload: ${p} showed with a part still loading: ${[...new Set(s.signs)].join(', ')}`);
      if (s.late.length) failed.push(`pageload: ${p} read more after it showed: ${[...new Set(s.late)].join(', ')}`);
    }
    // The second visit: the outlines of the cards stand where the cards come.
    await open(`#/${g}/tickets`);
    await settle(page);
    const [was, now] = [(await state()).cards, await page.evaluate(() => [...document.querySelectorAll('main .cards .card')].map((e) => e.getBoundingClientRect()).map((r) => [r.x, r.y + scrollY, r.width, r.height]))];
    const near = (a, b) => a.every((v, i) => Math.abs(v - b[i]) < 3);
    const hit = now.filter((c) => was.some((o) => near(o, c))).length;
    if (hit < 2) failed.push(`pageload: the outlines of Tickets are not where its cards come (${hit} of ${now.length} cards, ${was.length} outlines)`);

    // One part that answers after 8 s: the page shows without it after 5 s, and the part comes in alone.
    await open(`#/${g}/cases`);
    hold.late = '/score';
    await go(`#/${g}/overview`);
    const began = Date.now();
    await until(async () => (await state()).shown, Boolean, 9000);
    const took = Date.now() - began; // e2e-lint: measures the wait itself
    if (took < 4000 || took > 7000) failed.push(`pageload: a part of 8 s held the page for ${took} ms, not about 5 s`);
    if (!(await page.locator('main .ring-wait .working').isVisible())) failed.push('pageload: the late part shows no loading sign'); // e2e-lint: until above waited for the page
    const opened = (await state()).opened;
    hold.late = null;
    await settle(page, 12000);
    if ((await state()).opened !== opened) failed.push('pageload: the late part brought the outlines back');

    // A part that fails: the page shows at once, with the error.
    await open(`#/${g}/cases`);
    hold.fail = '/score';
    await open(`#/${g}/overview`);
    if (!(await state()).shown) failed.push('pageload: a failed part held the page');
    hold.fail = null;

    // The start of a server (its Overview) and Commands opened fresh wait for the access answer: it takes away what the
    // person may not open.
    for (const p of [`#/${g}`, '#/commands']) {
      let answered = 0;
      const slow = async (r) => { await new Promise((done) => setTimeout(done, 1500)); answered = Date.now(); await r.continue().catch(() => {}); };
      await page.route('**/access', slow);
      await page.goto(`${base}/${p}`);
      await page.reload();
      await page.waitForSelector('main:not([data-load]):not(.boot) .head', { timeout: 9000 }).catch(() => failed.push(`pageload: ${p} opened fresh did not show`));
      if (!answered) failed.push(`pageload: ${p} opened fresh showed before the access answer`);
      await page.unroute('**/access', slow);
      await settle(page, 12000);
    }
    await page.evaluate(watch);
    await record(page, look);

    // The page reads its live data again (Update asks every second): no outlines.
    await page.route('**/api/update', (r) => r.fulfill({ json: { current: 'a'.repeat(40), latest: { sha: 'b'.repeat(40), title: 'x' }, newer: true, updater: true, estimate: [2, 60, 10, 10, 20], changes: [], more: 0, builds: [],
      run: { status: 'running', step: 1, step_times: [2], step_elapsed: 5, to_sha: 'b'.repeat(40), error: null } } }));
    await open('#/update');
    const first = (await state()).opened;
    let polls = 0;
    page.on('response', (r) => { if (r.url().endsWith('/api/update')) polls += 1; });
    await until(async () => polls, (v) => v >= 3, 8000);
    if (polls < 3) failed.push(`pageload: the Update page asked only ${polls} times`);
    if ((await state()).opened !== first) failed.push('pageload: a poll brought the outlines back');

    // A logout drops all that the browser kept about the person's servers: the page shapes, the last server, an unfinished
    // setup. A server ID in any entry means that one was missed.
    await page.goto(`${base}/#/${g}/wizard`);
    await settle(page);
    await page.locator('button.setup-way', { hasText: 'Choose myself' }).click();
    await settle(page);
    const kept = () => page.evaluate(() => Object.entries(localStorage).filter(([k, v]) => k.startsWith('outline:') || /\d{17}/.test(k + v)).map(([k]) => k.replace(/:.*/, '')));
    const before = await kept();
    for (const k of ['outline', 'last_guild', 'setup']) if (!before.includes(k)) failed.push(`pageload: the browser kept no ${k} before the logout`);
    await page.route('**/auth/logout', (r) => r.fulfill({ json: {} }));
    await page.route('**/api/me', (r) => r.fulfill({ status: 401, json: { error: 'signed out' } }));
    const reload = page.waitForEvent('load');
    await page.evaluate(() => [...document.querySelectorAll('header button')].find((b) => b.textContent === 'Logout').click());
    await reload;
    const after = await kept();
    if (after.length) failed.push(`pageload: kept after a logout: ${[...new Set(after)].join(', ')}`);

  });
  await browser.close();
  if (failed.length) { console.log('pageload.js FAILED:\n' + failed.join('\n')); process.exit(1); }
  console.log('pageload.js ok');
})();
