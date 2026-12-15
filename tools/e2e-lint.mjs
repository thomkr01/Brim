// Checks the browser tests in tests/e2e for two faults that made them fail on a slow runner:
//  1. A read of a place, a size or a style after a step that moves the page (a window size change,
//     a click, a key, a navigation) with no `settle` (tests/e2e/settle.js) in between. A fixed wait
//     (`waitForTimeout`) does not count: it is too short on a slow runner. `waitForFunction` counts,
//     because it reads again until its condition holds.
//  2. A frame-by-frame recorder outside tests/e2e/motion.js. A check of one frame depends on the
//     speed of the runner; motion.js gives speeds per second and end states only.
// A line can carry `e2e-lint: <reason>` when a read must see the page as it moves.
// Usage: node tools/e2e-lint.mjs [files...]   (default: every .js file in tests/e2e)
import fs from 'node:fs';
import path from 'node:path';

const root = path.join(path.dirname(new URL(import.meta.url).pathname), '..');
const dir = path.join(root, 'tests/e2e');
const files = process.argv.length > 2 ? process.argv.slice(2) : fs.readdirSync(dir).filter((f) => f.endsWith('.js')).map((f) => path.join(dir, f));

// The page moves after these steps.
const MOVES = /\.setViewportSize\(|\.goto\(|\.reload\(|\.goBack\(|\.click\(|\.dblclick\(|\.tap\(|\.dragTo\(|\bmouse\.(up|down|move|wheel)\(|\bkeyboard\.(press|type|down|up)\(|\.press\(|\.check\(|\.uncheck\(|\.setChecked\(|\.selectOption\(|\.hover\(|location\.hash\s*=/;
// A read of where a part is, how big it is or how it looks.
const READS = /getBoundingClientRect|\.boundingBox\(|getComputedStyle|\.(offset|client|scroll)(Width|Height|Top|Left)\b/;
// A one-time read of whether a part is there, shown, on or off. It does not wait, so right after a step
// it can see the page before the step's answer arrived.
const PRESENCE = /\.(count|isVisible|isHidden|isChecked|isDisabled|isEnabled|isEditable)\(\)/;
// The waits that end when the page stands still, or that read again until a condition holds.
const WAITS = /\bsettle\(|\bsettleInPage\b|\.waitForFunction\(/;
// The waits that end when a part is there (or gone): enough before a presence read, not before a read of
// a place or size, because the part can still move.
const SHOWN = /\.waitForSelector\(|\.waitFor\(|\.waitForURL\(|\.waitForResponse\(|\bshows\(|\bgone\(|\buntil\(|\.waitForFunction\(/;
// Only these files may record frames: the shared recorder, the shared wait and the jump detector.
const FRAMES_OK = new Set(['motion.js', 'settle.js', 'jumps.js']);

const faults = [];
for (const file of files) {
  const name = path.basename(file);
  if (name === 'settle.js' || name === 'jumps.js') continue; // these run inside the page
  const lines = fs.readFileSync(file, 'utf8').split('\n');
  // Top-level functions that run in the page and read it (`const name = (el) => ...`) count as a read
  // where they are passed or called. A test part (`async function`) has its own steps and waits.
  const readers = [];
  let top = null;
  for (const text of lines) {
    const m = /^(?:const|let)\s+([A-Za-z_$][\w$]*)\s*=\s*\(/.exec(text);
    if (m) top = m[1];
    else if (/^\S/.test(text)) top = null;
    if (top && READS.test(text) && !readers.includes(top)) readers.push(top);
  }
  const reads = readers.length ? new RegExp(`${READS.source}|[(,]\\s*(${readers.join('|')})\\b`) : READS;
  let moved = null; // the line of the last step that moved the page, while no wait came after it
  let unseen = null; // the same, while no wait for a part came after it
  lines.forEach((text, i) => {
    const code = text.replace(/^\s*\/\/.*$/, '');
    if (!code.trim() || /e2e-lint:/.test(text)) return;
    // A new top-level function or value starts fresh: the steps of the one before do not run into it.
    if (/^(const|let|function|async function)\b/.test(code)) moved = unseen = null;
    if (!FRAMES_OK.has(name) && /requestAnimationFrame/.test(code)) {
      faults.push(`${name}:${i + 1}: records frames itself; use tests/e2e/motion.js (speeds per second, end states)`);
    }
    // In one line, the order counts: a read before the step that moves is not after it.
    const at = (re) => { const m = re.exec(code); return m ? m.index : -1; };
    const read = at(reads), move = at(MOVES), wait = at(WAITS);
    if (read >= 0 && moved !== null && !(wait >= 0 && wait < read)) {
      faults.push(`${name}:${i + 1}: reads the page after the step on line ${moved} with no settle() between`);
    }
    const shown = at(SHOWN), here = at(PRESENCE);
    // Only a check counts: a line that records a fail from the read. A read that picks the next step
    // (how many rows to walk, whether a dialog is open to close) is not a check.
    const check = /\bfailed\.push\(|\bfail\(|\bnote\(/.test(code);
    if (check && here >= 0 && unseen !== null && !(shown >= 0 && shown < here)) {
      faults.push(`${name}:${i + 1}: checks if a part is there right after the step on line ${unseen}, with no wait for it; use shows() or waitFor() with a time limit`);
    }
    if (move >= 0) moved = wait > move ? null : i + 1;
    else if (wait >= 0) moved = null;
    if (move >= 0) unseen = shown > move ? null : i + 1;
    else if (shown >= 0) unseen = null;
  });
}
if (faults.length) {
  console.log(`e2e-lint: ${faults.length} faults (see pitfalls/tests.md, "Browser sweep faults that were first seen on the join"):\n` + faults.join('\n'));
  process.exit(1);
}
console.log(`e2e-lint: ok (${files.length} files)`);
