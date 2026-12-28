// Fails when the web app loses the answer of a read, or reads a page that is gone.
//   node tools/ui-answers.mjs
// - A failed GET says so: `if let Ok(..) = api("GET", ..)` with no else, `.await.ok()`, `unwrap_or..` and
//   `let Ok(..) = .. else { return }` need a line in SILENT with the reason
//   (crates/dashboard/ui/pitfalls/shown-before-the-first-answer.md).
//   The same when the answer goes through a variable: `let r = api(..)` then `if let Ok(..) = r` with no
//   else, `let Ok(..) = r else { return }`, or an arm `Err(_) => {}`, with no other look at the error.
// - After an await the page can be gone, and `get`, `get_value`, a closure that reads or `Callback::run` then stops
//   the app. A callback there is called with `try_run`.
//   Between the last `.await` and such a read stands a question that a gone page answers with no: `is_disposed()`,
//   `text_disposed()`, a `try_get..` or `Newest` (crates/dashboard/ui/pitfalls/signal-read-after-the-page-is-gone.md).
// - A read that went well calls `msg.clear_error()`, never `msg.clear()`: that wipes what an action just said.
// A double press and an older answer need no check: `inflight.rs` handles them for every request.
import { close, sources } from './rust-code.mjs';

const root = process.env.UI_CHECK_ROOT || new URL('..', import.meta.url).pathname;

// Reads that may fail with no word, by file and a part of the address.
const SILENT = {
  'channels.rs': {
    '&get, None': 'after a refused edit, which has its own error; the draft of the page stays',
    '&p, None': 'after a refused push, which has its own error',
  },
  'colorpick.rs': { 'saved-colours': 'the row of saved colours stays hidden, and nothing can be saved over it' },
  'common.rs': { '/api/limits': 'no counter shows; the server still holds each limit' },
  'discord.rs': {
    '/api/previews': 'asked again up to five times',
    '&url': "the preview shows Brim's own text",
  },
  'formedit.rs': { '&url': 'the preview keeps the last question; the next edit asks again' },
  'main.rs': {
    '/api/appeal/notifications': 'only the number at the bell',
    '/schema': 'the comparison shows the keys of the settings',
    '/discord': 'the comparison shows the IDs',
    '/access': '`joining` takes a failure as its own state',
    '/config': 'a failure is stored as {"failed"}, which every page reads',
  },
  'modules.rs': { '/config': 'the next save says that the settings changed' },
  'pages.rs': {
    '/score/lose': 'the question says that Brim could not count',
    '/catch/count': 'the row keeps its dash',
  },
  'records.rs': { '&path, None': 'a member with no name shows the ID' },
  'rollback.rs': { '/schema': 'the parts show their short names' },
  'settings_import.rs': { '/schema': 'the parts show their short names' },
  'setup.rs': {
    '&url': 'the check before the start asks the same and says it',
    '/wizard/auto-setup': 'asked again every few seconds',
  },
};

// Signals that live as long as the app, by file.
const APP = {
  'common.rs': ['need', 'reset'], // the 2FA question
  'main.rs': ['seq', 'guilds_note', 'main_ref', 'route'],
};

const READ = /\b(\w+)(?:\.\w+)?\.(?:get|get_untracked|get_value|with_untracked|with_value)\((?=\s*(?:\)|\||move))/g;
const GONE = /is_disposed\(\)|text_disposed\(\)|\.try_(?:get|with)\w*\(|read_page\(|\b(?:mine|me|this)\(\)/;

const bad = [];
const used = new Set();
for (const { rel, code, bare, fns } of sources(root, ['dashboard/ui'])) {
  const file = rel.split('/').pop();
  const line = (i) => bare.slice(0, i).split('\n').length;

  const report = (at, call) => {
    const known = Object.keys(SILENT[file] || {}).find((k) => call.includes(k));
    if (known) used.add(`${file} ${known}`);
    else bad.push(`${rel}:${line(at)}: a failed read is lost. Show it (msg.err, read_failed), or give the reason in SILENT: ${call.slice(0, 100)}`);
  };

  // The arms of the `match` that opens at `at`: an empty `Err(_)` loses the answer, unless an arm names the error.
  const arms = (s, at) => s.slice(at, close(s, at));
  const empty = (a) => /\bErr\(_\)\s*=>\s*(?:\{\s*\}|\(\))/.test(a);
  const named_error = (a) => /\bErr\([a-z]\w*\)/.test(a);
  // The answer of a read in a variable, and what becomes of it up to the end of the block that holds it.
  for (const m of bare.matchAll(/\blet (?:mut )?(\w+)(?:: [^=;]+)? = /g)) {
    const name = m[1];
    let end = m.index + m[0].length;
    while (end < bare.length && !';})]'.includes(bare[end])) end = '({['.includes(bare[end]) ? close(bare, end) : end + 1;
    const stmt = code.slice(m.index + m[0].length, end);
    const get = stmt.search(/(?<!\w)api(?:_quiet)?\(\s*"GET"/);
    // A block on the right side does its own reads: what comes out of it is checked there.
    if (bare[end] !== ';' || get < 0 || /^\s*(?:\{|match\b|if\b)/.test(stmt)) continue;
    let to = end + 1;
    while (to < bare.length && !'})]'.includes(bare[to])) to = '({['.includes(bare[to]) ? close(bare, to) : to + 1;
    const rest = bare.slice(end + 1, to);
    const is = `&?${name}\\b(?!\\.)`;
    let lost = false;
    for (const u of rest.matchAll(new RegExp(`\\bif let Ok\\([^=]*=\\s*${is}\\s*(?=\\{)`, 'g'))) lost ||= !/^\s*else/.test(rest.slice(close(rest, u.index + u[0].length)));
    lost ||= new RegExp(`\\blet Ok\\([^=]*=\\s*${is}\\s*else\\s*\\{\\s*(?:return|break|continue)\\s*;?\\s*\\}`).test(rest);
    const matches = [...rest.matchAll(new RegExp(`\\bmatch\\s+${is}\\s*(?=\\{)`, 'g'))].map((u) => arms(rest, u.index + u[0].length));
    lost ||= matches.some(empty);
    // An error that is read somewhere else is not lost.
    const told = matches.some(named_error) || new RegExp(`\\bif let Err\\([^=]*=\\s*${is}|(?<![\\w.])${name}(?:\\.as_ref\\(\\))?\\.err\\(\\)`).test(rest);
    if (lost && !told) report(m.index, stmt.slice(get).replace(/\s+/g, ' '));
  }

  for (const m of code.matchAll(/(?<!\w)api(?:_quiet)?\(\s*"GET"/g)) {
    const end = close(bare, bare.indexOf('(', m.index));
    const before = code.slice(0, m.index).trimEnd();
    const after = code.slice(end).replace(/^\s*\.await\s*/, '');
    let lost = /^\.\s*(?:ok|unwrap_or|unwrap_or_else|unwrap_or_default)\((?!\s*\|e\|)/.test(after);
    if (/if let Ok\([^=]*=\s*(?:crate::)?(?:common::)?$/.test(before.slice(-90))) {
      const shut = close(bare, bare.indexOf('{', end));
      lost = !/^\s*else/.test(bare.slice(shut));
    } else if (/let Ok\([^=]*=\s*(?:crate::)?(?:common::)?$/.test(before.slice(-90))) lost = /^else\s*\{\s*(?:return|break|continue)\s*;?\s*\}/.test(after);
    else if (/\bmatch\s+(?:crate::)?(?:common::)?$/.test(before.slice(-90))) {
      const a = arms(bare, bare.indexOf('{', end));
      lost = empty(a) && !named_error(a);
    }
    if (lost) report(m.index, code.slice(m.index, end).replace(/\s+/g, ' '));
  }

  const blocks = [];
  for (const m of bare.matchAll(/\basync (?:move )?\{|\basync fn/g)) {
    let o = m.index;
    while (bare[o] !== '{') o = '(['.includes(bare[o]) ? close(bare, o) : o + 1;
    blocks.push([o, close(bare, o)]);
  }
  // A read takes away an old error, never what an action just said.
  for (const [from, to] of blocks) {
    const s = code.slice(from, to);
    const get = s.search(/(?<!\w)(?:api|api_quiet)\(\s*"GET"|read_page\(/);
    if (get < 0 || /(?<!\w)(?:api|api_file)\(\s*"(?:POST|PUT|DELETE)"/.test(s)) continue;
    for (const m of s.slice(get).matchAll(/\bmsg\.clear\(\)/g)) bad.push(`${rel}:${line(from + get + m.index)}: a read clears the message of an action. Use msg.clear_error()`);
  }

  // Closures that read before any await of their own: `load()`, `base()`.
  const named = [...bare.matchAll(/\blet (\w+)(?:: [^=;]+)? =\s*(?:Callback::new\()?(?:move )?\|[^|]*\|/g)].map((m) => {
    const from = m.index + m[0].length;
    let to = from;
    while (to < bare.length && bare[to] !== ';') to = '({['.includes(bare[to]) ? close(bare, to) : to + 1;
    const fn = fns.filter((f) => f.from < m.index && m.index < f.to).at(-1);
    return { name: m[1], from, to, end: fn?.to ?? bare.length, reads: false };
  });
  // The calls of such closures in `s`, which starts at `at`, inside the function that holds the closure.
  const calls = (s, at, not) => named.filter((c) => c.reads && c !== not && c.name !== not?.name).flatMap((c) =>
    [...s.matchAll(new RegExp(`(?<![\\w.])${c.name}\\(`, 'g'))].filter((m) => at + m.index > c.from && at + m.index < c.end));
  const app = APP[file] || [];
  const signals = (s) => [...s.matchAll(READ)].filter((r) => !app.includes(r[1]));
  for (let more = true; more;) {
    more = false;
    for (const c of named.filter((c) => !c.reads)) {
      const s = bare.slice(c.from, c.to);
      const own = (i) => !blocks.some(([a, b]) => a >= c.from && a < c.from + i && c.from + i < b);
      if ([...signals(s), ...calls(s, c.from, c)].some((r) => own(r.index) && !GONE.test(s.slice(0, r.index)))) c.reads = more = true;
    }
  }
  const seen = new Set();
  for (const [from, to] of blocks) {
    const s = bare.slice(from, to);
    for (const r of s.matchAll(/(?<![\w.])(\w+)\.run\(/g)) {
      const last = s.lastIndexOf('.await', r.index);
      if (last < 0 || GONE.test(s.slice(last, r.index)) || seen.has(from + r.index)) continue;
      seen.add(from + r.index);
      bad.push(`${rel}:${line(from + r.index)}: \`${r[1]}.run\` after an await with no question if the page is still there. Use try_run`);
    }
    for (const r of [...signals(s), ...calls(s, from)]) {
      const last = s.lastIndexOf('.await', r.index);
      if (last < 0 || GONE.test(s.slice(last, r.index)) || GONE.test(s.slice(s.lastIndexOf('\n', last), last)) || seen.has(from + r.index)) continue;
      seen.add(from + r.index);
      bad.push(`${rel}:${line(from + r.index)}: \`${r[0]}\` after an await with no question if the page is still there`);
    }
  }
}
for (const [file, places] of Object.entries(SILENT)) for (const k of Object.keys(places)) if (!used.has(`${file} ${k}`)) bad.push(`tools/ui-answers.mjs: SILENT names ${file} ${k}, which is gone`);

if (bad.length) {
  console.error(bad.join('\n'));
  console.error(`\n${bad.length} answer(s) lost or read too late.`);
  process.exit(1);
}
console.log('ui-answers: ok');
