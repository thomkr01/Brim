// Keeps the form of the pitfalls, so that a mistake is found by what somebody is about to do.
//  1. One file holds one kind of mistake: pitfalls/<area>/<kind>.md, for the web app
//     crates/dashboard/ui/pitfalls/<kind>.md. No other files stand there.
//  2. A file begins with "# <title>" and has one line each, in this order, of When, Do, Why, Check and Seen.
//     When has at most 20 words, because everybody reads the When lines of all kinds. No two kinds have the
//     same title or the same When.
//  3. Check names a check, or says "none" with "because". A file that it names in backticks exists.
//  4. "## Cases" holds the cases, each under "### <title>", in alphabetical order. Two branches that add a
//     case to the same kind then seldom change the same lines, so a join does not stop on them.
// Usage: node tools/pitfalls-check.mjs [root]
import fs from 'node:fs';
import path from 'node:path';

const root = process.argv[2] ?? path.join(path.dirname(new URL(import.meta.url).pathname), '..');
const FIELDS = ['When', 'Do', 'Why', 'Check', 'Seen'];
const faults = [];
const seen = new Map();

const list = (dir) => fs.readdirSync(path.join(root, dir), { withFileTypes: true });
const files = [];
const take = (dir) => {
  for (const e of list(dir)) {
    const rel = `${dir}/${e.name}`;
    if (e.isFile() && e.name.endsWith('.md')) files.push(rel);
    else faults.push(`${rel}: a kind is one .md file, not a folder or other file.`);
  }
};
for (const e of list('pitfalls')) {
  if (e.isDirectory()) take(`pitfalls/${e.name}`);
  else faults.push(`pitfalls/${e.name}: a kind stands in the folder of its area, pitfalls/<area>/<kind>.md.`);
}
take('crates/dashboard/ui/pitfalls');

const once = (what, text, rel) => {
  const key = `${what} ${text.toLowerCase()}`;
  if (seen.has(key)) faults.push(`${rel}: the same ${what} as ${seen.get(key)}. Put the case in that file.`);
  else seen.set(key, rel);
};

for (const rel of files) {
  const lines = fs.readFileSync(path.join(root, rel), 'utf8').split('\n');
  const cases = lines.indexOf('## Cases');
  const head = lines.slice(0, cases < 0 ? lines.length : cases).filter((l) => l.trim());
  if (!/^# \S/.test(head[0] ?? '')) faults.push(`${rel}: the first line is "# <title>".`);
  else once('title', head[0], rel);

  const names = head.slice(1).map((l) => /^([A-Z][a-z]+): \S/.exec(l)?.[1] ?? l.slice(0, 30));
  if (names.join() !== FIELDS.join()) {
    faults.push(`${rel}: after the title comes one line each of ${FIELDS.join(', ')}. Found: ${names.join(', ')}.`);
    continue;
  }
  const [when, , , check] = head.slice(1).map((l) => l.slice(l.indexOf(':') + 1).trim());
  const words = when.split(/\s+/).length;
  if (words > 20) faults.push(`${rel}: When has ${words} words, 20 at most.`);
  once('When', when, rel);
  if (/^none\b/.test(check) && !check.includes('because')) faults.push(`${rel}: Check says "none" with no "because".`);
  for (const [, f] of check.matchAll(/`((?:tools|tests|scripts|crates|\.cargo)\/[\w./-]+)`/g)) {
    if (!fs.existsSync(path.join(root, f))) faults.push(`${rel}: Check names ${f}, which does not exist.`);
  }

  if (cases < 0) { faults.push(`${rel}: no "## Cases".`); continue; }
  const titles = lines.slice(cases).filter((l) => l.startsWith('### ')).map((l) => l.slice(4).toLowerCase());
  if (!titles.length) faults.push(`${rel}: no case. A case begins with "### <title>".`);
  const late = titles.findIndex((t, i) => i && t < titles[i - 1]);
  if (late > 0) faults.push(`${rel}: "${titles[late]}" comes before "${titles[late - 1]}" in the alphabet.`);
}

if (faults.length) {
  console.log(`pitfalls-check: ${faults.length} faults:\n` + faults.join('\n'));
  process.exit(1);
}
console.log(`pitfalls-check: OK, ${files.length} kinds`);
