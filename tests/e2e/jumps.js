// The jump detector, injected in the page by dashboard.js: watches every running CSS animation and transition frame by frame,
// and the layout shifts. window.__mon.start(); ... act ...; await window.__mon.stop() -> faults: "double" (two see-through
// text layers over each other, as far as they show: a part clipped by a box around it counts only where it shows),
// "snap" (the last animated place is not the resting place), "shift" (the layout moved more than 12 px in one frame of
// 1/60 s; the front page stars, `.fx`, are left out). A box above that eases its height (a fold, a card that grows,
// `Grow`) moves what is below it faster than that: such a move is part of that ease, and its end is judged as a snap.
// Both are judged by time, not by frames: a slow runner draws fewer, longer frames. A shift is measured against the
// length of its frame, and a snap is not counted when the animation ended before the runner drew its next frame.
(() => {
  const name = (el) => {
    if (!el || !el.tagName) return String(el);
    let s = el.tagName.toLowerCase();
    if (el.id) s += '#' + el.id;
    if (el.classList && el.classList.length) s += '.' + [...el.classList].slice(0, 3).join('.');
    const p = el.parentElement;
    return (p && p.classList && p.classList.length ? p.tagName.toLowerCase() + '.' + [...p.classList].slice(0, 2).join('.') + ' > ' : '') + s;
  };
  const hasText = (el) => (el.innerText || '').trim().length > 3;
  const opac = (el) => { let o = 1; for (let e = el; e && e.nodeType === 1; e = e.parentElement) o *= +getComputedStyle(e).opacity; return o; };
  let on = false, frames = [], shifts = [], seen = new Map(), path = new Map(), ticks = [];
  // The length of the frame that ended at `t` (ms), at least one frame of 1/60 s. The frame starts at its own tick,
  // the last one at or before `t`, and lasts at least until `t`: on a slow runner a shift is timed up to some hundred
  // ms after its tick, so that time is part of the frame. A frame is also at least as long as the gap to the tick
  // before.
  const frameMs = (t) => {
    let last = null, prev = null;
    for (const x of ticks) { if (x > t) break; prev = last; last = x; }
    if (last === null) return 16.7;
    return Math.max(16.7, t - last, prev === null ? 0 : last - prev);
  };
  const po = new PerformanceObserver((l) => { if (!on) return; for (const e of l.getEntries()) for (const s of e.sources || []) {
    const a = s.previousRect, b = s.currentRect; if (!a.width || !a.height || !b.width || !b.height) continue; // comes from or goes to nothing: an ease that opens or closes it
    const d = Math.max(Math.abs(a.x - b.x), Math.abs(a.y - b.y));
    const nd = s.node && (s.node.nodeType === 1 ? s.node : s.node.parentElement); if (nd && d > 12 * (frameMs(e.startTime) / 16.7) && opac(nd) > 0.05 && !nd.closest('.fx')) shifts.push({ t: e.startTime, nd, el: name(nd), d: Math.round(d), dx: Math.round(b.x - a.x), dy: Math.round(b.y - a.y), dh: Math.round(b.height - a.height) }); } });
  // The boxes that ease their height in each frame: [time, boxes].
  let growing = [];
  const BOX = /^(height|margin-(top|bottom)|padding-(top|bottom)|grid-template-rows)$/;
  // Moved by an easing box: inside it (a part held at its bottom), a box around it, or below it in a box around both, moving only
  // up or down, no more
  // than the box's height changed in that frame, and the box itself eased in that frame: it changed less than half of
  // its whole way (a box that snaps to its end in one frame excuses nothing).
  const way = (g) => { const hs = growing.flatMap(([, els]) => els.filter(([e]) => e === g).map(([, h]) => h)); return Math.max(...hs) - Math.min(...hs); };
  const eased = (x) => growing.some(([t, els], i) => i > 0 && t >= x.t - 50 && t <= x.t + 20 && x.dx === 0
    && els.some(([g, h, box, top]) => {
      // The box's change in that frame; in its first frame (no height before it) the change in the frame after it.
      const before = growing[i - 1][1].find(([e]) => e === g), next = growing[i + 1] && growing[i + 1][1].find(([e]) => e === g);
      const dh = before ? Math.abs(h - before[1]) : next ? Math.abs(next[1] - h) : 0;
      // Below it in any box around it (a title and its rows are one box inside the menu), or a box around it that grows with it.
      let under = false;
      for (let p = box; p && p !== document.body && !under; p = p.parentElement) under = p.contains(x.nd) && top <= x.nd.getBoundingClientRect().top;
      return g !== x.nd && (g.contains(x.nd) || x.nd.contains(g) || under) && Math.abs(x.dy) <= dh + 2 && dh <= way(g) / 2;
    }));
  // The part of `el` that shows: its box cut by every box around it that clips what overflows.
  const shown = (el) => {
    const r = el.getBoundingClientRect();
    let x0 = r.left, y0 = r.top, x1 = r.right, y1 = r.bottom;
    for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
      const cs = getComputedStyle(p);
      if (cs.overflowX === 'visible' && cs.overflowY === 'visible') continue;
      const q = p.getBoundingClientRect();
      x0 = Math.max(x0, q.left); y0 = Math.max(y0, q.top); x1 = Math.min(x1, q.right); y1 = Math.min(y1, q.bottom);
    }
    return { x: x0, y: y0, w: Math.max(0, x1 - x0), h: Math.max(0, y1 - y0) };
  };
  try { po.observe({ type: 'layout-shift', buffered: false }); } catch (e) {}
  const tick = (t) => {
    if (!on) return;
    ticks.push(t);
    const f = [];
    growing.push([t, document.getAnimations().filter((a) => BOX.test(a.transitionProperty || '')).map((a) => a.effect && a.effect.target).filter(Boolean).map((g) => {
      let box = g.parentElement; while (box && getComputedStyle(box).display === 'contents') box = box.parentElement; // a wrapper with no box of its own (Grow)
      const r = g.getBoundingClientRect();
      return [g, r.height, box, r.top]; // noted now: a box that closed is gone from the page by the end
    })]);
    for (const a of document.getAnimations()) {
      const el = a.effect && a.effect.target; if (!el || el.nodeType !== 1) continue;
      const r = el.getBoundingClientRect();
      if (r.width < 2 || r.height < 2) continue;
      const o = opac(el);
      // The time the animation has left (ms), to tell a snap from a frame the runner drew late.
      const tm = a.effect.getComputedTiming(), left = Number.isFinite(tm.endTime) ? Math.max(0, tm.endTime - (tm.localTime || 0)) : 0;
      f.push({ el, r: { x: r.x, y: r.y, w: r.width, h: r.height }, s: shown(el), o, left, p: a.transitionProperty || a.animationName || '' });
      seen.set(el, true);
    }
    // Every element seen moving is followed in every frame, to tell an end that snaps from one that keeps easing (a parent's ease).
    for (const el of seen.keys()) { if (!path.has(el)) path.set(el, []); const r = el.getBoundingClientRect(); path.get(el)[frames.length] = { x: r.x, y: r.y, w: r.width, h: r.height }; }
    frames.push(f);
    requestAnimationFrame(tick);
  };
  window.__mon = {
    start() { on = true; frames = []; shifts = []; seen = new Map(); path = new Map(); ticks = []; growing = []; requestAnimationFrame(tick); },
    async stop(settle = 700) {
      await new Promise((r) => setTimeout(r, settle));
      // Then until every animation with an end has ended (at most 5 s more), so a slow runner is not read mid-move.
      const moving = document.getAnimations().filter((a) => a.playState === 'running' && Number.isFinite(a.effect?.getComputedTiming().endTime));
      await Promise.race([Promise.all(moving.map((a) => a.finished.catch(() => {}))), new Promise((r) => setTimeout(r, 5000))]);
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      on = false;
      const faults = [];
      // 1. Two text pieces readable through each other: both partly see-through and overlapping in one frame.
      for (const f of frames) {
        const mid = f.filter((x) => x.o > 0.2 && x.o < 0.8 && hasText(x.el));
        for (let i = 0; i < mid.length; i++) for (let j = i + 1; j < mid.length; j++) {
          const a = mid[i], b = mid[j];
          if (a.el.contains(b.el) || b.el.contains(a.el)) continue;
          const [p, q] = [a.s, b.s];
          const ox = Math.min(p.x + p.w, q.x + q.w) - Math.max(p.x, q.x), oy = Math.min(p.y + p.h, q.y + q.h) - Math.max(p.y, q.y);
          if (ox > 0 && oy > 0 && ox * oy > 0.3 * Math.min(p.w * p.h, q.w * q.h)) faults.push({ kind: 'double', el: name(a.el) + ' + ' + name(b.el), o: [a.o.toFixed(2), b.o.toFixed(2)] });
        }
      }
      // 2. Snap at the end: the last animated place differs from the resting place, and the element got there in one frame.
      const last = new Map();
      frames.forEach((f, i) => { for (const x of f) last.set(x.el, [x.r, i, x.left]); });
      const gap = (a, b) => Math.max(Math.abs(a.x - b.x), Math.abs(a.y - b.y), Math.abs(a.w - b.w), Math.abs(a.h - b.h));
      for (const [el, [r, i, left]] of last) {
        if (!el.isConnected || opac(el) < 0.05) continue;
        // The animation ended before the runner drew its next frame: the step from the last noted place to the
        // resting place is the runner's long frame, not a snap of the page. An animation cut short with time
        // left beyond the next frame is still judged.
        if (ticks[i + 1] !== undefined && left <= ticks[i + 1] - ticks[i]) continue;
        if (document.getAnimations().some((a) => a.effect && a.effect.target === el)) continue; // still running (a loop)
        const b = el.getBoundingClientRect(), n = { x: b.x, y: b.y, w: b.width, h: b.height };
        if (!b.width && !b.height) continue; // not drawn any more (a hidden part)
        const d = gap(n, r), next = (path.get(el) || [])[i + 1];
        if (d > 1.5 && !(next && gap(next, n) > 0.5 && gap(next, r) < d / 2)) faults.push({ kind: 'snap', el: name(el), d: +d.toFixed(1) });
      }
      // 3. Layout shifts.
      for (const { t, nd, ...s } of shifts.filter((x) => !eased(x))) faults.push({ kind: 'shift', ...s });
      const uniq = new Map(); for (const x of faults) { const k = x.kind + x.el; if (!uniq.has(k)) uniq.set(k, x); }
      return { frames: frames.length, animated: [...seen.keys()].map(name).slice(0, 12), faults: [...uniq.values()].slice(0, 25) };
    },
  };
})();
