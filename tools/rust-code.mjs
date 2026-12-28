// The Rust code of the crates for the checks beside this file: tests left out, and each function
// with its name and its place.
import fs from 'node:fs';
import path from 'node:path';

const CRATES = ['antinuke', 'automod', 'bot', 'core', 'dashboard', 'logging', 'mcp'];

/** The text with comments blanked, and with comments and strings blanked: same length as `s`. */
function masks(s) {
  // By UTF-16 unit, as the index: an emoji is two.
  const code = s.split(''), bare = s.split('');
  const blank = (a, i) => { if (a[i] !== '\n') a[i] = ' '; };
  for (let i = 0; i < s.length; i++) {
    if (s.startsWith('//', i)) {
      while (i < s.length && s[i] !== '\n') { blank(code, i); blank(bare, i); i++; }
    } else if (s.startsWith('/*', i)) {
      const end = s.indexOf('*/', i) + 1 || s.length;
      for (; i <= end; i++) { blank(code, i); blank(bare, i); }
      i--;
    } else if (/^b?r#*"/.test(s.slice(i, i + 8)) && !/\w/.test(s[i - 1] ?? '')) {
      const h = s.slice(i).match(/^b?r(#*)"/);
      const end = s.indexOf('"' + h[1], i + h[0].length);
      for (i += h[0].length; i < end; i++) blank(bare, i);
      i += h[1].length;
    } else if (s[i] === '"') {
      for (i++; i < s.length && s[i] !== '"'; i++) {
        if (s[i] === '\\') { blank(bare, i); i++; }
        blank(bare, i);
      }
    } else if (/^'(\\.[^']*|[^\\'])'/.test(s.slice(i, i + 12))) {
      const end = i + s.slice(i).match(/^'(\\.[^']*|[^\\'])'/)[0].length - 1;
      for (i++; i < end; i++) blank(bare, i);
    }
  }
  return [code.join(''), bare.join('')];
}

/** The index after the bracket that closes the one at `i`. */
export function close(bare, i) {
  let n = 0;
  for (; i < bare.length; i++) {
    if ('({['.includes(bare[i])) n++;
    else if (')}]'.includes(bare[i]) && --n === 0) return i + 1;
  }
  return bare.length;
}

function* files(dir) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const f = path.join(dir, e.name);
    if (e.isDirectory()) { if (e.name !== 'tests') yield* files(f); }
    else if (e.name.endsWith('.rs') && !/(^|_)tests?\.rs$|^test_support\.rs$|^strict_discord\.rs$/.test(e.name)) yield f;
  }
}

/** Each source file as { rel, code, bare, fns }: `code` has comments and test modules blanked, `bare` strings too. */
export function sources(root, crates = CRATES) {
  const read = crates.flatMap((c) => [...files(path.join(root, 'crates', c, 'src'))]).map((f) => [f, fs.readFileSync(f, 'utf8')]);
  // A file that is a test module by its declaration: `#[cfg(test)] mod x;`.
  const testFiles = new Set();
  for (const [f, s] of read) {
    const own = /^(main|lib|mod)\.rs$/.test(path.basename(f)) ? path.dirname(f) : f.replace(/\.rs$/, '');
    for (const m of s.matchAll(/#\[cfg\(test\)\]\s*(?:#\[path = "([^"]+)"\]\s*)?(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g)) {
      testFiles.add(m[1] ? path.join(path.dirname(f), m[1]) : path.join(own, `${m[2]}.rs`));
    }
  }

  const all = [];
  for (const [f, s] of read) {
    if (testFiles.has(f)) continue;
    let [code, bare] = masks(s);
    // Test modules are blanked.
    for (const m of [...bare.matchAll(/#\[cfg\((?:all\()?test[^\]]*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/g)]) {
      const end = close(bare, m.index + m[0].length - 1);
      const gap = s.slice(m.index, end).replace(/[^\n]/g, ' ');
      code = code.slice(0, m.index) + gap + code.slice(end);
      bare = bare.slice(0, m.index) + gap + bare.slice(end);
    }
    const fns = [];
    for (const m of bare.matchAll(/\bfn\s+(\w+)/g)) {
      // The body starts at the first { outside the brackets of the arguments and types.
      let open = m.index;
      while (open < bare.length && !'{;'.includes(bare[open])) open = '(['.includes(bare[open]) ? close(bare, open) : open + 1;
      if (bare[open] === '{') fns.push({ name: m[1], sig: bare.slice(m.index, open), from: m.index, to: close(bare, open) });
    }
    all.push({ rel: path.relative(root, f), code, bare, fns });
  }
  return all;
}
