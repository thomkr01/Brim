// Keeps every new pitfalls entry in a file of its own, so that two branches never change the same
// pitfalls file and never stop a join (pitfalls/ci-release.md, "Two new pitfalls entries stopped a join").
//  1. The old area files (pitfalls/<area>.md and crates/dashboard/ui/PITFALLS.md) take no new entries:
//     each has at most the number of entries in OLD. An entry may be changed or removed there.
//  2. A new entry is one file: pitfalls/<area>/<name>.md (the folder has the name of an area file) or
//     crates/dashboard/ui/pitfalls/<name>.md. Its first line is "# <title>", and it has an "*Avoid:*"
//     and a "*Check:*" line.
//  3. A new area is a folder in pitfalls/ with a row in PITFALLS.md, not a new pitfalls/<area>.md.
// Usage: node tools/pitfalls-check.mjs
import fs from 'node:fs';
import path from 'node:path';

const root = path.join(path.dirname(new URL(import.meta.url).pathname), '..');
const read = (f) => fs.readFileSync(path.join(root, f), 'utf8');
const ENTRY = /^(\*\*[^*].*\*\*\s*$|## )/;

const OLD = new Map([
  ['pitfalls/anti-nuke-guards.md', 25],
  ['pitfalls/anti-nuke-panic.md', 15],
  ['pitfalls/anti-nuke-restore.md', 44],
  ['pitfalls/automod-links.md', 20],
  ['pitfalls/automod-raids-filters.md', 37],
  ['pitfalls/automod-raids-join.md', 50],
  ['pitfalls/ci-release.md', 56],
  ['pitfalls/dashboard-server-channels.md', 35],
  ['pitfalls/dashboard-server-config.md', 29],
  ['pitfalls/dashboard-ui.md', 6],
  ['pitfalls/database.md', 33],
  ['pitfalls/discord-api.md', 38],
  ['pitfalls/jobs-concurrency.md', 64],
  ['pitfalls/messages-emoji-builder.md', 7],
  ['pitfalls/messages-emoji-literals.md', 1],
  ['pitfalls/messages-emoji-safety.md', 26],
  ['pitfalls/moderation.md', 32],
  ['pitfalls/modules-other.md', 12],
  ['pitfalls/permits-access-levels.md', 29],
  ['pitfalls/permits-access-sessions-mcp.md', 27],
  ['pitfalls/tests.md', 29],
  ['pitfalls/tickets.md', 12],
  ['crates/dashboard/ui/PITFALLS.md', 174],
]);

const faults = [];
const folderOf = (f) => f === 'crates/dashboard/ui/PITFALLS.md' ? 'crates/dashboard/ui/pitfalls/' : f.replace(/\.md$/, '/');

for (const [f, max] of OLD) {
  const n = read(f).split('\n').filter((l) => ENTRY.test(l)).length;
  if (n > max) faults.push(`${f}: ${n} entries, ${max} before. A new entry is a file of its own in ${folderOf(f)}.`);
}

const entryDirs = ['crates/dashboard/ui/pitfalls'];
for (const e of fs.readdirSync(path.join(root, 'pitfalls'), { withFileTypes: true })) {
  const rel = `pitfalls/${e.name}`;
  if (e.isDirectory()) entryDirs.push(rel);
  else if (!OLD.has(rel)) faults.push(`${rel}: a new area is a folder pitfalls/<area>/ with a row in PITFALLS.md.`);
}

for (const dir of entryDirs) {
  if (!fs.existsSync(path.join(root, dir))) continue;
  for (const e of fs.readdirSync(path.join(root, dir), { withFileTypes: true })) {
    const rel = `${dir}/${e.name}`;
    if (!e.isFile() || !e.name.endsWith('.md')) { faults.push(`${rel}: an entry is one .md file, not a folder or other file.`); continue; }
    const lines = read(rel).split('\n');
    if (!/^# \S/.test(lines[0])) faults.push(`${rel}: the first line is "# <title>".`);
    if (!lines.some((l) => l.startsWith('*Avoid:*'))) faults.push(`${rel}: no "*Avoid:*" line.`);
    if (!lines.some((l) => l.startsWith('*Check:*'))) faults.push(`${rel}: no "*Check:*" line.`);
  }
}

if (faults.length) {
  console.log(`pitfalls-check: ${faults.length} faults:\n` + faults.join('\n'));
  process.exit(1);
}
console.log('pitfalls-check: OK');
