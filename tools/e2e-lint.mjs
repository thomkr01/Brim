// Checks the browser tests in tests/e2e for faults that made them fail on a slow runner:
//  1. A read of a place, a size or a style after a step that moves the page (a window size change,
//     a click, a key, a navigation) with no `settle` (tests/e2e/settle.js) in between. A fixed wait
//     (`waitForTimeout`) does not count: it is too short on a slow runner. `waitForFunction` counts,
//     because it reads again until its condition holds.
//     Every awaited call that is not known to only read or wait (QUIET) counts as such a step, so a
//     new kind of step is covered without a change here.
//  2. A check of whether a part is there (count(), isVisible() and the like) right after a step,
//     with no wait for the part (`shows`, `gone`, `until` in settle.js, or a waitFor).
//  3. A window made with newContext() outside settle.js: `context()` counts its requests for settle.
//  4. In a strict file (STRICT): any read of the page with no settle() since the last step and not
//     inside a wait that reads again, an absence check (gone) with no settle() first, and any fixed wait.
//  5. A frame-by-frame recorder outside tests/e2e/motion.js. A check of one frame depends on the
//     speed of the runner; motion.js gives speeds per second and end states only.
//  6. A timer of the web app that tests/e2e/replay.js does not follow. Every interval, every timer of 1 s or more, and
//     every read when the window comes back carries `// replay: <name>` on the line above it. The name is an entry of READS
//     in replay.js, the page that replay.js follows by itself (its own `// replay:` line), or `none, <reason>` for a timer that reads no data.
//  7. A read of the setup page that tests/e2e/setup.js has no answer for (LIVE, SAVED or a line of its own). Such a read gets
//     what an earlier test left in the database, so the test passes alone and fails after the others.
//  8. A forced click (`force: true`). It skips the check of what lies under the pointer, so a click that a
//     sticky bar catches is lost with no error. Use `press` in tests/e2e/deep.js, or give the reason on the line.
//  9. A file that collects fails (`failed.push`) and runs its steps without `part` (tests/e2e/settle.js). A step
//     that throws there ends the file before it prints what it collected, so the first cause is lost. OWN_PARTS
//     lists the files that catch each step themselves.
// A line can carry `e2e-lint: <reason>` when a read must see the page as it moves.
// Usage: node tools/e2e-lint.mjs [files...]   (default: every .js file in tests/e2e)
import fs from 'node:fs';
import path from 'node:path';

const root = path.join(path.dirname(new URL(import.meta.url).pathname), '..');
const dir = path.join(root, 'tests/e2e');
const files = process.argv.length > 2 ? process.argv.slice(2) : fs.readdirSync(dir).filter((f) => f.endsWith('.js')).map((f) => path.join(dir, f));

// The page moves after these steps.
const MOVES = /\.setViewportSize\(|\.goto\(|\.reload\(|\.goBack\(|\.click\(|\.dblclick\(|\.tap\(|\.dragTo\(|\bmouse\.(up|down|move|wheel)\(|\bkeyboard\.(press|type|down|up|insertText)\(|\.press\(|\.check\(|\.uncheck\(|\.setChecked\(|\.selectOption\(|\.hover\(|\.fill\(|\.type\(|\.focus\(|\.blur\(|\.dispatchEvent\(|\.scrollIntoView(IfNeeded)?\(|\.scroll(To|By)\(|\.setInputFiles\(|location\.(hash|href)\s*=|history\.(back|go|pushState)\(/;
// Every other awaited call is a step too, unless it is known to only read or wait (below): a new kind
// of step (a database seed, a helper that clicks) is then covered without a change here.
const QUIET = new Set(['count', 'isVisible', 'isHidden', 'isChecked', 'isDisabled', 'isEnabled', 'isEditable',
  'innerText', 'textContent', 'innerHTML', 'inputValue', 'getAttribute', 'allInnerTexts', 'allTextContents',
  'evaluate', 'evaluateAll', '$eval', '$$eval', 'boundingBox', 'screenshot', 'title', 'url', 'content',
  'waitFor', 'waitForSelector', 'waitForFunction', 'waitForURL', 'waitForResponse', 'waitForRequest',
  'waitForLoadState', 'waitForEvent', 'waitForTimeout', 'settle', 'shows', 'gone', 'until', 'part',
  'locator', 'first', 'last', 'nth', 'filter', 'getByRole', 'getByText', 'getByLabel', 'getByTitle',
  'getByPlaceholder', 'getByTestId', 'all', 'then', 'catch', 'finally', 'resolve', 'all', 'race',
  'allSettled', 'map', 'filter', 'push', 'join', 'slice', 'includes', 'trim', 'split', 'toLowerCase',
  'stringify', 'parse', 'log', 'record', 'frames', 'steps', 'pace', 'mark', 'watch', 'blinks', 'context', 'newPage',
  'close', 'on', 'off', 'text', 'json', 'ok', 'status', 'sleep', 'r', 'setTimeout', 'Number', 'String',
  'Boolean', 'from', 'keys', 'values', 'entries', 'replace', 'match', 'test', 'exec', 'some', 'every',
  'find', 'findIndex', 'reduce', 'sort', 'concat', 'abs', 'max', 'min', 'round', 'floor', 'ceil', 'now']);
// The calls of an awaited chain, left to right; calls inside an argument (an in-page function) are
// not steps of the test. Selectors and texts are blanked first, so `text-is(` is not a call.
const chain = (code) => {
  code = code.replace(/(['"`])(?:\\.|(?!\1)[^\\])*\1/g, (m) => ' '.repeat(m.length));
  const i = code.indexOf('await ');
  if (i < 0) return [];
  const calls = [];
  let depth = 0;
  for (let j = i + 6; j < code.length; j++) {
    const c = code[j];
    if (c === '(' || c === '[' || c === '{') {
      if (depth === 0 && c === '(') {
        const m = /([A-Za-z_$][\w$]*)\s*$/.exec(code.slice(i + 6, j));
        if (m) calls.push({ name: m[1], at: j - m[0].length });
      }
      depth += 1;
    } else if (c === ')' || c === ']' || c === '}') {
      if (depth === 0) break;
      depth -= 1;
    } else if (depth === 0 && /[;,]/.test(c)) break;
  }
  return calls;
};
const KEYWORD = /^(if|for|while|switch|function|return|typeof|await|async|new)$/;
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
// Strict files: every read of the page, of any kind, comes after settle() since the last step or
// inside a wait that reads again (until, waitForFunction); an absence check (gone) also comes after
// settle(), so it cannot pass before the page is drawn; a fixed wait is a fault. A file is added here
// when all its reads go through these waits.
const STRICT = new Set(['deep.js', 'dashboard.js', 'update_bar.js', 'replay.js', 'motion.js']);
// Every kind of read: place and size, presence, text, value, attribute, in-page code, address.
const ANY_READ = new RegExp(`${READS.source}|${PRESENCE.source}|\\.(innerText|textContent|innerHTML|inputValue|getAttribute|allInnerTexts|allTextContents|evaluate|evaluateAll|\\$eval|\\$\\$eval|title|boundingBox)\\(|\\b(page|tab)\\.url\\(\\)`);
// In-page code that changes the page is a step too (an attribute, a click, an open flag, a scroll).
const CHANGES = /\.(setAttribute|removeAttribute|click|focus|blur|dispatchEvent|scroll\w*|remove|append\w*|prepend|replaceWith)\(|\.(open|checked|value|innerHTML|textContent|hash|href)\s*=[^=>]/;
// Only these files may use frames: the shared recorder, the shared wait, the jump detector, and
// putback.js, which waits in the page for a drawn change and measures nothing.
const FRAMES_OK = new Set(['motion.js', 'settle.js', 'jumps.js', 'putback.js']);
// Rule 9: files that catch each step in a part of their own.
const OWN_PARTS = new Set(['setup.js', 'unsaved.js', 'replay.js']);

const faults = [];
for (const file of files) {
  const name = path.basename(file);
  if (name === 'settle.js' || name === 'jumps.js') continue; // these run inside the page
  const lines = fs.readFileSync(file, 'utf8').split('\n');
  if (!OWN_PARTS.has(name) && lines.some((l) => /\bfailed\.push\(/.test(l)) && !lines.some((l) => /\bpart\(/.test(l))) {
    faults.push(`${name}: collects fails but runs no step in part() from settle.js, so a step that throws loses them`);
  }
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
  // A helper whose body starts with settle() is a wait; one whose body starts with a read only reads.
  const settlers = [], quiet = new Set(QUIET);
  for (const text of lines) {
    const m = /\b([A-Za-z_$][\w$]*)\s*=\s*(?:async\s*)?\([^)]*\)\s*=>\s*(.*)$/.exec(text);
    if (!m) continue;
    const first = chain(`await ${m[2]}`)[0];
    if (/^settle\(/.test(m[2].trim())) { settlers.push(m[1]); quiet.add(m[1]); }
    else if (first && !/^(await|async)\b/.test(m[2].trim()) && QUIET.has(first.name)) quiet.add(m[1]);
  }
  const waits = settlers.length ? new RegExp(`${WAITS.source}|\\b(${settlers.join('|')})\\(`) : WAITS;
  const stepAt = (code) => { const c = chain(code).find((x) => !quiet.has(x.name) && !KEYWORD.test(x.name)); return c ? c.at : -1; };
  const reads = readers.length ? new RegExp(`${READS.source}|[(,]\\s*(${readers.join('|')})\\b`) : READS;
  let moved = null; // the line of the last step that moved the page, while no wait came after it
  let unseen = null; // the same, while no wait for a part came after it
  lines.forEach((text, i) => {
    const code = text.replace(/^\s*\/\/.*$/, '');
    if (!code.trim() || /e2e-lint:/.test(text)) return;
    // A new top-level function or value starts fresh: the steps of the one before do not run into it.
    if (/^(const|let|function|async function)\b/.test(code)) moved = unseen = null;
    if (/\.newContext\(/.test(code)) {
      faults.push(`${name}:${i + 1}: makes a window with newContext(); use context() from tests/e2e/settle.js, which counts its requests for settle()`);
    }
    if (/\bforce:\s*true\b/.test(code)) {
      faults.push(`${name}:${i + 1}: forces a click, so a bar over the target catches it with no error; scroll it to the middle first (press in deep.js), or give the reason with e2e-lint: on the line`);
    }
    if (!FRAMES_OK.has(name) && /requestAnimationFrame/.test(code)) {
      faults.push(`${name}:${i + 1}: records frames itself; use tests/e2e/motion.js (speeds per second, end states)`);
    }
    // In one line, the order counts: a read before the step that moves is not after it.
    const at = (re) => { const m = re.exec(code); return m ? m.index : -1; };
    const wait = at(waits);
    const strict = STRICT.has(name);
    if (strict && /\.waitForTimeout\(/.test(code)) {
      faults.push(`${name}:${i + 1}: waits a fixed time; use settle() or a wait that reads again (until, waitForFunction)`);
    }
    if (strict && !/\.on\(/.test(code)) {
      // A read inside until() or waitForFunction() reads again; any other read needs settle() since the step.
      // A read chained on a waitForSelector() reads the part that wait found.
      const again = Math.min(...[at(/\buntil\(/), at(/\.waitForFunction\(/), at(/\.waitForSelector\(/)].filter((x) => x >= 0), Infinity);
      // In-page code that changes the page is a step (below), not a read.
      const raw = /\.evaluate(All)?\(/.test(code) && CHANGES.test(code) ? -1 : at(ANY_READ), absent = at(/\bgone\(/);
      const settled = moved === null || (wait >= 0 && (raw < 0 || wait < raw));
      if (raw >= 0 && !(again < raw) && !settled) {
        faults.push(`${name}:${i + 1}: reads the page after the step on line ${moved} with no settle() between; settle() first, or read inside until()`);
      } else if (absent >= 0 && !settled) {
        faults.push(`${name}:${i + 1}: checks that a part is gone after the step on line ${moved} with no settle() between, so it can pass before the page is drawn`);
      }
    }
    const known = at(MOVES) >= 0 ? at(MOVES) : (strict && /\.evaluate(All)?\(/.test(code) && CHANGES.test(code) ? at(/\.evaluate/) : -1), other = stepAt(code);
    const read = at(reads), move = known >= 0 ? known : other;
    if (read >= 0 && moved !== null && !(wait >= 0 && wait < read)) {
      faults.push(`${name}:${i + 1}: reads the page after the step on line ${moved} with no settle() between`);
    }
    const shown = Math.max(at(SHOWN), at(waits) >= 0 && at(SHOWN) < 0 ? at(waits) : -1), here = at(PRESENCE);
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
// The timers of the web app (6). A pause under 1 s is a part of a motion or waits for the end of typing.
const TIMER = /(?<!fn )\b(set_interval\w*|set_timeout\w*|later|pause)\(|\bev::(focus|visibilitychange|pageshow|online)\b|\b(EventSource|WebSocket)::new/g;
const SHORT = /,\s*([\w:]*Duration::(ZERO|from_millis\(\d{1,3}\))|GROW\b[^,;{}]*),?\s*\)$/;
const followed = new Set([...fs.readFileSync(path.join(dir, 'replay.js'), 'utf8').matchAll(/^  '([^']+)': \{ at:|^ *\/\/ replay: (.+)$/gm)].map((m) => m[1] || m[2]));
const src = path.join(root, 'crates/dashboard/ui/src');
if (process.argv.length <= 2) for (const name of fs.readdirSync(src).filter((f) => f.endsWith('.rs'))) {
  const code = fs.readFileSync(path.join(src, name), 'utf8'), lines = code.split('\n');
  for (const m of code.matchAll(TIMER)) {
    const n = code.slice(0, m.index).split('\n').length;
    if (/^\s*(\/\/|use )/.test(lines[n - 1])) continue;
    // The whole call, to its closing bracket.
    let end = m.index + m[0].length;
    for (let depth = 1; depth && end < code.length; end++) depth += code[end] === '(' ? 1 : code[end] === ')' ? -1 : 0;
    if (m[1] === 'set_timeout' && SHORT.test(code.slice(m.index, end))) continue;
    const mark = /\/\/ replay: (.+)$/.exec(lines[n - 2] || '')?.[1];
    if (!mark) faults.push(`${name}:${n}: a timer or a repeated read that tests/e2e/replay.js does not follow; add it to READS there and write \`// replay: <its name>\` on the line above (or \`none, <reason>\` when it reads no data)`);
    else if (!/^none, \S/.test(mark) && !followed.has(mark)) faults.push(`${name}:${n}: "${mark}" is no entry of READS in tests/e2e/replay.js`);
  }
}
// The reads of the setup page (7): its own, and those of the parts it takes from other files.
if (process.argv.length <= 2) {
  const test = fs.readFileSync(path.join(dir, 'setup.js'), 'utf8');
  const lists = (/^const LIVE = [^;]*;/m.exec(test)?.[0] || '') + (/^const SAVED = \{[\s\S]*?^\};/m.exec(test)?.[0] || '');
  const answered = new Set([...lists.matchAll(/^ {2}'?([\w/-]+)'?: \{|\[?'([\w/-]+)'[,\]]/gm), ...test.matchAll(/\bwhat [!=]== '([\w/-]+)'/g)].map((m) => m[1] || m[2]));
  const page = fs.readFileSync(path.join(src, 'setup.rs'), 'utf8');
  const parts = [['setup.rs', page]];
  for (const [, file, many, one] of page.matchAll(/crate::(\w+)::(?:\{([^}]*)\}|(\w+))/g)) {
    const code = fs.existsSync(path.join(src, `${file}.rs`)) ? fs.readFileSync(path.join(src, `${file}.rs`), 'utf8') : '';
    for (const name of (many || one).split(',').map((x) => x.trim())) {
      const body = new RegExp(`^(?:pub(?:\\([^)]*\\))? )?(?:async )?fn ${name}\\b[\\s\\S]*?^\\}`, 'm').exec(code);
      if (body) parts.push([`${file}.rs`, body[0]]);
    }
  }
  let seen = 0;
  for (const [name, code] of parts) for (const m of code.matchAll(/"GET",\s*&(?:format!\("([^"]*)"|url\b)/g)) {
    const url = m[1] || [...code.slice(0, m.index).matchAll(/let url = format!\("([^"]*)"/g)].pop()?.[1] || '';
    const what = /^\/api\/guilds\/\{\w*\}\/([\w/-]+)/.exec(url)?.[1];
    if (!what) continue;
    seen += 1;
    if (answered.has(what)) continue;
    answered.add(what); // said once
    faults.push(`${name}: the setup page reads "${what}", and tests/e2e/setup.js has no answer for it; add it to SAVED there (or to LIVE when no test changes it)`);
  }
  if (!seen) faults.push('setup.rs: found no read of the setup page, so rule 7 checks nothing');
}
if (faults.length) {
  console.log(`e2e-lint: ${faults.length} faults (see pitfalls/tests/read-before-the-page-was-ready.md):\n` + faults.join('\n'));
  process.exit(1);
}
console.log(`e2e-lint: ok (${files.length} files)`);
