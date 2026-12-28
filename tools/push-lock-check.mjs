// Fails when the dashboard writes channel permissions without the Channel Setup draft lock: a push that read
// the channel before then writes the old access back.
//   node tools/push-lock-check.mjs
// Each function that writes an overwrite, and each function that calls it, is followed up to one that takes the
// lock (`hold_shared`, `hold_pushes`, `hold`, `log_lock`, `run_locks`). A way up that ends without one is a fault.
// Why: pitfalls/channels/draft-and-push-out-of-step.md
import { sources } from './rust-code.mjs';

const root = process.env.CHECK_ROOT || new URL('..', import.meta.url).pathname;

// The tops that run inside a holder this check cannot see: the function with its file, and who holds the lock.
const INSIDE = {
  'auto_setup.rs channels': 'a step of the setup run, which holds `run_locks`',
  'auto_setup.rs lock_holds': 'a step of the setup run, which holds `run_locks`',
  'plan.rs one': 'a step of the setup run, which holds `run_locks`',
};

const LOCK = /\b(?:hold_shared|hold_pushes|log_lock|run_locks)\(|\bhold\(&?st\b/;
const all = [];
for (const f of sources(root, ['dashboard'])) {
  const file = f.rel.replace('crates/dashboard/src/', '');
  for (const x of f.fns) all.push({ file, name: x.name, line: f.bare.slice(0, x.from).split('\n').length, bare: f.bare.slice(x.from, x.to), code: f.code.slice(x.from, x.to) });
}
const writers = all.filter(({ code }) => (/\/permissions\//.test(code) && /Method::(?:PUT|DELETE)/.test(code)) || (/permission_overwrites/.test(code) && /Method::PATCH/.test(code)));
const own = (file) => file.replace(/(?:\/mod)?\.rs$/, '').split('/').pop();
const callers = (g) => {
  const near = new RegExp(`(?<![\\w.:]|fn )(?:self::)?${g.name}\\(`);
  const far = new RegExp(`\\b(?:${own(g.file)}|ca)::${g.name}\\(`);
  return all.filter((h) => h !== g && (h.file === g.file && near.test(h.bare) || far.test(h.bare)));
};

const bad = [];
const used = new Set();
const seen = new Set();
const up = (g, way) => {
  const at = `${g.file} ${g.name}`;
  if (LOCK.test(g.bare) || seen.has(at)) return;
  seen.add(at);
  if (INSIDE[at]) return used.add(at);
  const from = callers(g);
  if (!from.length) bad.push(`crates/dashboard/src/${g.file}:${g.line}: writes channel permissions with no draft lock: ${way.join(' <- ')}`);
  for (const h of from) up(h, [...way, h.name]);
};
for (const w of writers) up(w, [w.name]);
if (writers.length < 8) bad.push(`only ${writers.length} functions that write permissions were found: the check no longer reads the code right`);
for (const k of Object.keys(INSIDE)) if (!used.has(k)) bad.push(`INSIDE names ${k}, which is gone or holds the lock itself`);

if (bad.length) {
  console.error(bad.join('\n'));
  process.exit(1);
}
console.log(`push-lock-check: ok (${writers.length} functions write channel permissions)`);
