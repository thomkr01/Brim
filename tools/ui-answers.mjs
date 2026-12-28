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
// - A write that reads again reads after a refusal too: the thing can have changed meanwhile. The write goes
//   through `or_read`, or its error arm says `msg.refused(e)` (the read keeps it) and reads. Else it needs a
//   line in ONE_WAY with the reason (crates/dashboard/ui/pitfalls/part-not-told.md).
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

// Writes that read again in another way, by file and a part of the text of the write.
const ONE_WAY = {
  'colorpick.rs': { 'saved-colours': 'reads the list of the server after a refusal' },
  'form.rs': { '/config/{s}': 'a read would replace the edits of the form; the message says to reload' },
  'lockdown.rs': { '{path}", g.get_value());': 'one read after all the answers, good or not' },
  'modules.rs': { '/config/{section}': 'reads the config after every answer but the 2FA question' },
  'pages.rs': { 'let res =': 'Fix all: a refusal is noted, and one read follows all of them' },
  'permits.rs': { '/permits"': 'a refused save keeps the edits, and the message says to reload' },
  'pick_here.rs': { '&url, Some(body)': 'reads the config just before it writes' },
  'profile.rs': { '{base}/': 'reads the profile after every answer', '/api/bot-presence': 'reads the profile after every answer' },
  'rollback.rs': { '/rollback"': 'reads the history after every answer' },
  'settings_import.rs': { '/import"': 'a read would replace the edits of the form; the message says to reload' },
  'setup.rs': {
    '/config/{sec}': 'reads the version again and goes on',
    'Some(asked())': 'reads the run itself after a refusal',
  },
};
// Helpers that send the request they are given (recovery.rs).
const SENDERS = ['queued'];

// Signals that live as long as the app, by file.
const APP = {
  'common.rs': ['need', 'reset'], // the 2FA question
  'main.rs': ['seq', 'guilds_note', 'main_ref', 'route'],
};

const READ = /\b(\w+)(?:\.\w+)?\.(?:get|get_untracked|get_value|with_untracked|with_value)\((?=\s*(?:\)|\||move))/g;
const GONE = /is_disposed\(\)|text_disposed\(\)|\.try_(?:get|with)\w*\(|read_page\(|\b(?:mine|me|this)\(\)/;

// The brackets around `i`, the innermost first, as [open, after the close].
const around = (bare, i) => {
  const open = [];
  for (let j = 0; j < i; j++) {
    if ('({['.includes(bare[j])) open.push(j);
    else if (')}]'.includes(bare[j])) open.pop();
  }
  return open.reverse().map((o) => [o, close(bare, o)]);
};

/** The writes of one file whose good answer reads again and whose refusal does not. */
function one_way(code, bare) {
  const closures = [...bare.matchAll(/\blet (\w+)(?:: [^=;]+)? =\s*(?:Callback::new\(\s*)?(?:move )?\|/g)].map((m) => {
    let to = m.index + m[0].length;
    while (to < bare.length && bare[to] !== ';') to = '({['.includes(bare[to]) ? close(bare, to) : to + 1;
    return { name: m[1], from: m.index, to };
  });
  const getters = new Set(['load', 'reload', 'refresh', 'changed', 'done', 'check', 'saved']);
  for (const c of closures) if (/api\(\s*"GET"|read_page\(|fetch(?:_page)?\(/.test(code.slice(c.from, c.to))) getters.add(c.name);
  // The other names of a reader: `let l = load.clone()`, also in a tuple.
  for (const m of bare.matchAll(/\blet \(([\w, ]+)\) = \(([^;]*)\);|\blet (\w+) = (\w+)\.clone\(\);/g)) {
    const names = (m[1] ?? m[3]).split(',').map((n) => n.trim()), from = (m[2] ?? m[4]).split(',').map((v) => v.trim().replace(/\.clone\(\)$/, ''));
    names.forEach((n, i) => { if (getters.has(from[i])) getters.add(n); });
  }
  const call = [...getters].join('|');
  // A call of a reader or of a callback, a counter that a read follows, or a read in place.
  const READS = new RegExp(`(?<![\\w.])(?:${call})\\(|\\b(?:${call})(?:\\.try_run|\\.run)\\(|\\b(?:self\\.load|Cfg::reload|load_\\w+)\\(|\\.update\\(\\|(\\w+)\\| \\*\\w+ \\+= 1\\)|api\\(\\s*"GET"`);
  const reads = (from, to) => READS.test(code.slice(from, to));
  const handled = (from, to) => {
    const s = code.slice(from, to);
    if (/\bor_read\(/.test(s)) return true;
    for (const m of s.matchAll(/\bis_err(?:_and)?\(|\bif let Err\(/g)) {
      const open = bare.indexOf('{', from + m.index);
      if (reads(open, close(bare, open))) return true;
    }
    return [...s.matchAll(/\.refused\(/g)].some((m) => {
      const braces = around(bare, from + m.index).filter(([o]) => bare[o] === '{');
      let [b, after] = braces;
      if (/=>\s*$/.test(bare.slice(0, b[0]))) {
        if (reads(...b)) return true;
      } else after = b;
      return reads(after[1], to);
    });
  };

  // Functions that send the request they are given: they read after a refusal, or every caller is at fault.
  const helpers = SENDERS.map((name) => {
    const m = bare.match(new RegExp(`\\bfn ${name}\\b[^{]*\\{`));
    return m && { name, reads: /\bor_read\(/.test(bare.slice(m.index, close(bare, m.index + m[0].length - 1))) };
  }).filter(Boolean);

  const found = [];
  const seen = new Set();
  // `at` is where the write is, or where a closure that writes is used; `again`: that closure reads.
  const judge = (at, write, again = false) => {
    for (const [o] of around(bare, at)) {
      const helper = bare[o] === '(' && helpers.find((h) => new RegExp(`\\b${h.name}$`).test(bare.slice(Math.max(0, o - 40), o)));
      if (helper) {
        if (!helper.reads) found.push(write);
        return;
      }
    }
    const own = closures.filter((c) => c.from < at && at < c.to).at(-1);
    if (own && !/\b(?:run_\w+|spawn_local)\(/.test(bare.slice(own.from, own.to))) {
      if (handled(own.from, own.to)) return;
      const fn = around(bare, own.from).filter(([o]) => bare[o] === '{').find(([o]) => /\bfn \w+[^{};]*$/.test(bare.slice(0, o)));
      for (const u of bare.slice(own.to, fn?.[1]).matchAll(new RegExp(`(?<![\\w.])${own.name}\\b(?!\\s*[:=])`, 'g'))) judge(own.to + u.index, write, again || reads(own.from, own.to));
      return;
    }
    for (const [o, end] of around(bare, at)) {
      const before = bare.slice(Math.max(0, o - 40), o);
      const is = bare[o] === '(' ? /\b(?:run_\w+|spawn_local)$/.test(before) : bare[o] === '{' && /\b(?:run_\w+|spawn_local)\(/.test(bare.slice(o, end));
      if (!is) continue;
      if (!seen.has(`${o} ${write}`) && (again || reads(o, end)) && !handled(o, end)) found.push(write);
      seen.add(`${o} ${write}`);
      return;
    }
  };
  for (const m of code.matchAll(/(?<![\w.])(?:(?:api|api_file)\(\s*(?!"GET")(?=["\w])|post_fresh\(|api_post\()/g)) {
    if (/\bfn\s+$/.test(code.slice(0, m.index))) continue;
    const end = close(bare, code.indexOf('(', m.index));
    // A question sent as a POST changes nothing.
    if (!/\/(?:check|preview|try|batch)"/.test(code.slice(m.index, end))) judge(m.index, m.index);
  }
  return found;
}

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

  for (const at of new Set(one_way(code, bare))) {
    // The write and the line before it, which builds its address.
    const text = code.slice(code.lastIndexOf('\n', code.lastIndexOf('\n', at) - 1) + 1, close(bare, code.indexOf('(', at)));
    const known = Object.keys(ONE_WAY[file] || {}).find((k) => text.includes(k));
    if (known) used.add(`${file} ${known}`);
    else bad.push(`${rel}:${line(at)}: this write reads again only after a good answer. Use or_read, or msg.refused and read, or give the reason in ONE_WAY: ${code.slice(at, close(bare, code.indexOf('(', at))).replace(/\s+/g, ' ').slice(0, 90)}`);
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
for (const [name, list] of Object.entries({ SILENT, ONE_WAY })) {
  for (const [file, places] of Object.entries(list)) for (const k of Object.keys(places)) if (!used.has(`${file} ${k}`)) bad.push(`tools/ui-answers.mjs: ${name} names ${file} ${k}, which is gone`);
}

if (bad.length) {
  console.error(bad.join('\n'));
  console.error(`\n${bad.length} answer(s) lost or read too late.`);
  process.exit(1);
}
console.log('ui-answers: ok');
