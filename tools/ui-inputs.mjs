// Prints one hash of every file the web app build reads, so CI can reuse a built web app when none of them changed.
//   node tools/ui-inputs.mjs
// The files: crates/dashboard/ui (without dist and target), plus every file or folder outside it that a
// source names with include_str!, include_bytes! or #[path], and every trunk copy-file or copy-dir link of
// index.html. A new reference is found on its own: there is no list to keep.
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';

const root = resolve(dirname(new URL(import.meta.url).pathname), '..');
const ui = join(root, 'crates/dashboard/ui');
const files = new Set();
const walk = (p) => {
  if (statSync(p).isDirectory()) {
    for (const e of readdirSync(p)) {
      if (p === ui && (e === 'dist' || e === 'target')) continue;
      walk(join(p, e));
    }
  } else files.add(p);
};
walk(ui);
for (const f of [...files]) {
  const text = f.endsWith('.rs') || f.endsWith('.html') ? readFileSync(f, 'utf8') : '';
  const refs = [
    ...text.matchAll(/include_(?:str|bytes)!\(\s*(?:concat!\(\s*)?"([^"]+)"/g),
    ...text.matchAll(/#\[path\s*=\s*"([^"]+)"\]/g),
    ...text.matchAll(/rel="copy-(?:file|dir)"\s+href="([^"]+)"/g),
  ];
  for (const [, ref] of refs) {
    const p = resolve(dirname(f), ref);
    try {
      walk(p);
    } catch {
      // A path built with concat! names only its folder ("assets/icons/"); a missing file fails the build itself.
      walk(p.endsWith('/') ? p : dirname(p));
    }
  }
}
const hash = createHash('sha256');
for (const f of [...files].sort()) {
  hash.update(relative(root, f)).update('\0').update(readFileSync(f)).update('\0');
}
console.log(hash.digest('hex'));
