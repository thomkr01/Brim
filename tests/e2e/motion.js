// The one way a browser test follows a part while it moves. `record` notes, on every frame of the
// screen, the frame's time and the numbers that `read` gives. A check of motion uses the speed per
// second (`steps`, `pace`) or the end state with a tolerance, never the change in one frame: a slow
// runner draws fewer and longer frames, so one long frame of a correct glide looks like a jump.
// tools/e2e-lint.mjs fails a test that records frames itself.

// Starts the notes. `read` runs in the page on each frame and gives an array of numbers, or null to
// skip the frame. It is sent as source text, so the page's script policy does not block it.
const record = (page, read) => page.evaluate(`(() => {
  const read = ${read.toString()};
  window.__frames = [];
  const tick = (t) => { const v = read(); if (v) window.__frames.push([t, ...v]); requestAnimationFrame(tick); };
  requestAnimationFrame(tick);
})()`);

// How many frames are noted now, and the frames from `from` on: [time in ms, ...numbers].
const mark = (page) => page.evaluate(() => window.__frames.length);
const frames = (page, from = 0) => page.evaluate((k) => window.__frames.slice(k), from);

// Each step from one frame to the next: its time, its length in ms and the change of number `k` per second.
const steps = (fs, k = 1) => fs.slice(1).map((f, i) => ({ at: f[0], ms: f[0] - fs[i][0], d: f[k] - fs[i][k], speed: ((f[k] - fs[i][k]) * 1000) / (f[0] - fs[i][0] || 1) }));

// The mean speed per second of number `k` in each window of at least `ms` milliseconds.
const pace = (fs, ms = 200, k = 1) => {
  const out = [];
  let a = 0;
  for (let b = 1; b < fs.length; b++) {
    if (fs[b][0] - fs[a][0] >= ms) {
      out.push(((fs[b][k] - fs[a][k]) * 1000) / (fs[b][0] - fs[a][0]));
      a = b;
    }
  }
  return out;
};

// Runs in the page. From now on it notes what a person would see blink: a text or a picture that was in view, went
// away and came back within 3 s (`blink`), a part that fades in (`fade`, the classes of `motion::enter`), and a placeholder
// that stands beside what is shown already (what comes in its place moves the rest). It looks
// at each frame after a change of the page. While the Refresh button builds the page anew, its copy is what is seen.
const watchInPage = () => {
  const BACK_MS = 3000, HOT_MS = 700, out = (window.__blinks = []);
  const shown = () => {
    const main = document.querySelector('main[data-old]') || document.querySelector('main');
    const parts = new Map(), seen = new Map();
    if (!main) return seen;
    const clear = (e) => {
      if (e === document.documentElement) return 1;
      if (!parts.has(e)) {
        const cs = getComputedStyle(e);
        parts.set(e, cs.visibility === 'hidden' || cs.display === 'none' ? 0 : Number(cs.opacity) * (e === main ? 1 : clear(e.parentElement)));
      }
      return parts.get(e);
    };
    const add = (e, what) => {
      if (!e.closest('.working, button, .toast, .bar, .outlines, .bubble, .tip, select, textarea') && clear(e) >= 0.9 && e.getClientRects().length) seen.set(what, (seen.get(what) || 0) + 1);
    };
    const texts = document.createTreeWalker(main, NodeFilter.SHOW_TEXT);
    for (let n = texts.nextNode(); n; n = texts.nextNode()) if (n.data.trim().length > 2) add(n.parentElement, n.data.trim().slice(0, 60));
    for (const i of main.querySelectorAll('img')) if (i.complete) add(i, i.src);
    return seen;
  };
  let last = shown(), hot = 0, runs = false;
  const gone = new Map();
  const look = () => {
    const now = shown(), at = performance.now();
    for (const [what, n] of last) if ((now.get(what) || 0) < n && !gone.has(what)) gone.set(what, { n, at });
    for (const [what, g] of gone) {
      if ((now.get(what) || 0) >= g.n) out.push(`blink of "${what}" (${Math.round(at - g.at)} ms)`);
      else if (at - g.at < BACK_MS) continue;
      gone.delete(what);
    }
    last = now;
    runs = at < hot || gone.size > 0;
    if (runs) next();
  };
  // The frame is read after it is drawn: a part that comes and goes before that was never in view.
  const drawn = new MessageChannel();
  drawn.port1.onmessage = look;
  const next = () => requestAnimationFrame(() => drawn.port2.postMessage(0));
  new MutationObserver((recs) => {
    for (const r of recs) {
      const e = r.target;
      if (r.attributeName !== 'class' || !e.closest('main') || e.closest('main[data-load], .toast')) continue;
      const was = (r.oldValue || '').split(/\s+/);
      if (['mv-a', 'mv-b'].some((c) => e.classList.contains(c) && !was.includes(c))) out.push(`fade in of ${e.tagName.toLowerCase()}.${[...e.classList].join('.')}`);
    }
    if (document.querySelector('main:not([data-load]) .skel')) out.push('a placeholder in a page that was there');
    hot = performance.now() + HOT_MS;
    if (!runs) { runs = true; next(); }
  }).observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeOldValue: true });
};
// Starts the watch; `blinks` gives what it saw, each once.
const watch = (page) => page.evaluate(watchInPage);
const blinks = async (page) => [...new Set(await page.evaluate(() => window.__blinks))];

module.exports = { record, mark, frames, steps, pace, watch, blinks };
