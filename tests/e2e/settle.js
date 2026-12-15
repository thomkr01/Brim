// The one wait before a browser test reads a place, a size or a style of the page.
// A read right after a window size change, a click or a navigation can see a part in the middle of
// its slide or fade, and a fixed wait is too short on a slow runner. `settle` waits until the page
// stands still: the fonts are loaded, two frames are drawn, and every animation and transition that
// has an end has ended. An animation with no end (a spinner, a loop) is not waited for.
// tools/e2e-lint.mjs fails a test that reads the page after such a step without `settle` first.

// Runs in the page. Waits at most `max` ms, then gives the names of the parts that still move.
const settleInPage = (max = 5000) => {
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
  const end = performance.now() + max;
  const moving = () => document.getAnimations().filter((a) => a.playState === 'running' && Number.isFinite(a.effect?.getComputedTiming().endTime));
  const round = async () => {
    await frame();
    await frame();
    const now = moving();
    if (!now.length) return [];
    if (performance.now() > end) return now.map((a) => a.transitionProperty || a.animationName || 'animation');
    const left = end - performance.now();
    await Promise.race([Promise.all(now.map((a) => a.finished.catch(() => {}))), new Promise((r) => setTimeout(r, left))]);
    // A part that ends can start the next one (a fade after a slide): look again.
    return round();
  };
  return document.fonts.ready.then(round);
};

// Waits until `page` stands still. Returns the parts that still moved after `max` ms (empty when all stopped).
const settle = (page, max = 5000) => page.evaluate(settleInPage, max);

module.exports = { settle, settleInPage };
