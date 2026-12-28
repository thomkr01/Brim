// Fails when a shell script with `pipefail` reads a command through a reader that stops early (`grep -q`, `head`):
// the command that still writes then ends with an error, and the whole line fails by chance.
//   node tools/pipe-check.mjs
// Text that `printf` or `echo` gives is allowed, and a line that ends with `|| true`.
// Why: pitfalls/tests/pipe-closed-before-the-command-ended.md
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';

const root = process.env.CHECK_ROOT || new URL('..', import.meta.url).pathname;
const files = execFileSync('git', ['ls-files', '*.sh', '.github/workflows/*.yml'], { cwd: root, encoding: 'utf8' }).split('\n').filter(Boolean);
const EARLY = /(?<!\|)\|\s*(?:grep\s+(?:-\S+\s+)*(?:-[a-zA-Z]*q|--quiet|-m\s*\d)|head\b)/;
const faults = [];
let seen = 0;
for (const file of files) {
  const text = readFileSync(`${root}/${file}`, 'utf8');
  // Each step of a workflow is a script of its own.
  let line = 1;
  for (const part of file.endsWith('.yml') ? text.split(/^(?=\s*- (?:name|uses|run|id|if):)/m) : [text]) {
    const first = line;
    line += part.split('\n').length - 1;
    if (!/^\s*set\s.*pipefail/m.test(part)) continue;
    seen++;
    // A line that goes on after `\` or `|` is one line.
    part.replace(/(\\|\|)\n/g, (_, end) => (end === '|' ? '|' : ' ') + '\u0000').split('\n').reduce((at, l) => {
      const hit = l.match(EARLY);
      const by = hit && l.slice(0, hit.index).split(/&&|\|\||;|\$\(|\bif\b/).pop().trim();
      if (hit && !/^\s*#/.test(l) && !/^(?:!\s*)?(?:printf|echo)\b[^|]*$/.test(by) && !/\|\| true\b/.test(l)) faults.push(`${file}:${at}: ${l.replaceAll('\u0000', ' ').trim()}`);
      return at + 1 + (l.match(/\u0000/g) || []).length;
    }, first);
  }
}
if (faults.length) {
  console.error(`pipe-check: ${faults.length} faults. Write \`| grep 'text' > /dev/null\` or \`| sed -n 1p\`:\n${faults.join('\n')}`);
  process.exit(1);
}
console.log(`pipe-check: ok (${seen} scripts with pipefail)`);
