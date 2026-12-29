// The one wait before a browser test reads a place, a size or a style of the page.
// A read right after a window size change, a click or a navigation can see a part in the middle of
// its slide or fade, and a fixed wait is too short on a slow runner. `settle` waits until the page
// stands still: the fonts are loaded, two frames are drawn, and every animation and transition that
// has an end has ended, no request of the page is still open, and no loading sign shows in the page
// (the skeleton `.skel`, the loading dots `.working`, or a page that opens behind its outlines, `main[data-load]`),
// and the app has started (`body[data-up]`). An animation with no end (a
// spinner, a loop) is not waited for. Requests are counted only in a window made by `context` below.
// tools/e2e-lint.mjs fails a test that reads the page after such a step without `settle` first, and a
// check of whether a part is there with no wait for it (`shows`, `gone`, `until` below).

// Runs in the page before its own scripts: counts the fetch and XMLHttpRequest calls that have no
// answer yet, and the timers of up to 1 s that have not run yet. Data that arrived after a check read
// the page made the check see the old page.
const countCalls = () => {
  let open = 0;
  const fetch = window.fetch;
  window.fetch = function (...args) {
    open += 1;
    return fetch.apply(this, args).finally(() => { open -= 1; });
  };
  const send = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.send = function (...args) {
    open += 1;
    this.addEventListener('loadend', () => { open -= 1; }, { once: true });
    return send.apply(this, args);
  };
  // A short timer that has not run yet is work in flight too: the dashboard starts glides, redraws and
  // delayed saves with them. Longer timers (polls every few seconds) are not counted.
  let timers = 0;
  const later = new Set();
  const setT = window.setTimeout, clearT = window.clearTimeout;
  window.setTimeout = function (fn, ms, ...args) {
    if (!(Number(ms) <= 1000)) return setT.call(this, fn, ms, ...args);
    timers += 1;
    const id = setT.call(this, (...a) => {
      if (later.delete(id)) timers -= 1;
      return typeof fn === 'function' ? fn(...a) : undefined;
    }, ms, ...args);
    later.add(id);
    return id;
  };
  // settle() waits with the timer that is not counted, or it would wait for its own wait.
  Object.defineProperty(window, '__e2eRawTimeout', { value: setT.bind(window) });
  window.clearTimeout = function (id) {
    if (later.delete(id)) timers -= 1;
    return clearT.call(this, id);
  };
  Object.defineProperty(window, '__e2eOpenCalls', { get: () => open + timers });
};

// The one way a test makes a browser window: tools/e2e-lint.mjs fails a newContext() elsewhere, so
// every window counts its requests for `settle`.
const context = async (browser, opts = {}) => {
  const ctx = await browser.newContext(opts);
  await ctx.addInitScript(countCalls);
  return ctx;
};

// Runs in the page. Waits at most `max` ms, then gives the names of the parts that still move.
const settleInPage = (max = 5000) => {
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
  const later = window.__e2eRawTimeout || setTimeout;
  const end = performance.now() + max;
  // A loading sign means the page is not done, also in the gap between two requests: the page gate
  // showed its skeleton between the access answer and the next request, so a read there missed "No access".
  // Before the app has started there is no request and no sign at all, so the start counts as one.
  const starting = () => document.querySelectorAll('body:not([data-up]) > #app').length;
  const loading = () => [...document.querySelectorAll('main[data-load], main .skel, main .working')].filter((e) => e.checkVisibility({ visibilityProperty: true }));
  const moving = () => document.getAnimations().filter((a) => a.playState === 'running' && Number.isFinite(a.effect?.getComputedTiming().endTime));
  const round = async () => {
    await frame();
    await frame();
    const now = moving();
    const calls = window.__e2eOpenCalls || 0;
    const signs = loading().length + starting();
    if (!now.length && !calls && !signs) return [];
    if (performance.now() > end) return [...now.map((a) => a.transitionProperty || a.animationName || 'animation'), ...(calls ? [`${calls} open requests`] : []), ...(signs ? [`${signs} loading signs`] : [])];
    const left = end - performance.now();
    // An open request or a loading sign is looked at again every 50 ms; its answer can start a new animation.
    const step = calls || signs ? Math.min(left, 50) : left;
    await Promise.race([Promise.all(now.map((a) => a.finished.catch(() => {}))), new Promise((r) => later(r, step))]);
    // A part that ends can start the next one (a fade after a slide): look again.
    return round();
  };
  return document.fonts.ready.then(round);
};

// Waits until `page` stands still. Returns the parts that still moved after `max` ms (empty when all stopped).
// A step that loads a new page (a log out, a link) ends the old page while settle reads it: then settle
// waits for the new page to load and starts again.
const settle = async (page, max = 5000) => {
  for (let i = 0; ; i++) {
    try {
      return await page.evaluate(settleInPage, max);
    } catch (e) {
      if (i >= 2 || !/Execution context was destroyed|navigat/i.test(e.message)) throw e;
      await page.waitForLoadState('load').catch(() => {});
    }
  }
};

// settle() waits for timers of up to 1 s; a result that comes later, or from the server after the
// answer, is read again with until().
// A check right after a step waits for the step's answer, with a time limit, never a fixed wait: a
// one-time count() or isVisible() can run before the answer arrived, and a slow runner only takes longer.
// shows: the part is there (true), or not after `ms`. gone: the part is not there (true), or still there.
// until: reads again every 100 ms until `ok` says yes or `ms` passed, and gives the last value.
const shows = (locator, ms = 5000) => locator.first().waitFor({ state: 'attached', timeout: ms }).then(() => true, () => false);
const gone = (locator, ms = 5000) => locator.first().waitFor({ state: 'detached', timeout: ms }).then(() => true, () => false);
const until = async (read, ok, ms = 5000) => {
  const end = Date.now() + ms;
  for (;;) {
    const v = await read();
    if (ok(v) || Date.now() > end) return v;
    await new Promise((r) => setTimeout(r, 100));
  }
};

// part: runs one part of a test. A step that throws is a fail of that part, and the fails that the
// part and the parts before it collected stay in `failed`, so one run lists every fail. `after` puts
// the page back for the next part.
const part = async (failed, name, fn, after) => {
  try {
    await fn();
  } catch (e) {
    failed.push(`${name}: stopped at a step: ${String((e && e.message) || e).split('\n')[0]}`);
    if (after) await after().catch(() => {});
  }
};

module.exports = { context, settle, settleInPage, shows, gone, until, part };
