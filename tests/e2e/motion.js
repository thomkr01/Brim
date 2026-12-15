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

module.exports = { record, mark, frames, steps, pace };
