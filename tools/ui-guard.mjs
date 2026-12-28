// Fails when the dashboard can drop a choice before it is saved without a question
// (crates/dashboard/ui/pitfalls/typed-text-lost.md).
//   node tools/ui-guard.mjs
// - src/*.rs with a Save, Create, Apply or Send button registers with the leave guard (guard.rs).
// - A Cancel or Close button, and a window's `close`, does not only switch a signal off: it goes
//   through the guard's `Editor::close` (or a function that does).
// - A press on a tab of a `PageTabs` row (common.rs) goes through `guard::tab`, which asks first.
// - What counts as unsaved is asked of same.rs (`same`, `same_draft`), never of a plain `!=`: that calls
//   a list in another order or a value set back a change (crates/dashboard/ui/pitfalls/unsaved-shown-wrong.md).
// A place with nothing to lose is listed below with the reason.
import { readFileSync, readdirSync } from 'node:fs';

const UI = process.env.UI_ROOT ? new URL(`file://${process.env.UI_ROOT.replace(/\/?$/, '/')}`) : new URL('../crates/dashboard/ui/', import.meta.url);

// Files with such a button and no guard.
const NO_GUARD = {
  'discord_edit.rs': 'Edit in Discord keeps the work in Discord; the window confirms the save',
  'recovery.rs': 'action buttons; the preview holds no choice of its own',
  'pages.rs': 'action buttons only',
};

// Cancel, Close and window `close` that switch a signal off, by file and the signal.
const PLAIN = {
  'channels.rs': ['dialog', 'moving'], // Push to Discord and the question after a move: actions
  'discord_edit.rs': ['saving'], // the confirm step of Edit in Discord
  'embeds.rs': ['pop'], // the popups of the builder write into the message at once
  'feeds.rs': ['setup'], // the address to copy after a feed is made
  'formresp.rs': ['read'], // a response to read
  'lockdown.rs': ['hide', 'picking'], // a question, and a list of rule kinds: nothing is chosen yet
  'main.rs': ['diff'], // a comparison to read
  'pages.rs': ['open'], // delete server data: an action
  'permits.rs': ['deleting'], // the delete question
  'recovery.rs': ['preview'],
  'rollback.rs': ['open'], // roll back: an action
  'botmsgs.rs': ['kit_plan'], // import a kit: an action
};

// The compares of plain texts, ids and switches, where equal means the same, by file.
const PLAIN_TEXT = {
  'giveaways.rs': 'start_side.try_get_value().flatten() != Some(side())', // the typed channel, dates and ids
  'msgtags.rs': 't.trim().to_lowercase() != *s', // the tag
  'pick_here.rs': 'd != c', // one channel id
  'records.rs': ['open.try_get_untracked()) != case_start.try_get_value()', 'b != s'], // a reason, a note
  'stats_page.rs': 's != e', // one name and its number
};

// The text of the first argument of the call that opens at `at` (its opening parenthesis).
const firstArgument = (text, at) => {
  let depth = 0;
  for (let i = at; i < text.length; i++) {
    if ('([{'.includes(text[i])) depth += 1;
    if (')]}'.includes(text[i])) depth -= 1;
    if (!depth || (depth === 1 && text[i] === ',' && !/\|[^|]*$/.test(text.slice(at + 1, i).replace(/\|[^|]*\|/g, '')))) return text.slice(at + 1, i);
  }
  return '';
};

const bad = [];
const used = new Set();
const src = new URL('src/', UI);
for (const file of readdirSync(src).filter((f) => f.endsWith('.rs') && !['common.rs', 'guard.rs', 'styleguide.rs', 'xss_tests.rs'].includes(f))) {
  const text = readFileSync(new URL(file, src), 'utf8');
  const lines = text.split('\n');
  const saves = lines.findIndex((l) => /(<button\b.*>|busy_label\(.*, (if [^{]*\{ )?)\{?"(Save|Create|Apply|Send)\b/.test(l));
  if (saves >= 0 && !/guard::guard\(|\.guarded\(/.test(text)) {
    if (NO_GUARD[file]) used.add(file);
    else bad.push(`src/${file}:${saves + 1}: a Save button, but the page does not register with the leave guard (guard.rs)`);
  }
  // The first argument of the guard and the memo behind a save bar say what is unsaved.
  for (const m of text.matchAll(/guard::guard\(|\.guarded\(|let (?:dirty|changed) =\s*Memo::new\(/g)) {
    let what = firstArgument(text, m.index + m[0].length - 1);
    for (const plain of [PLAIN_TEXT[file] || []].flat()) {
      if (!what.includes(plain)) continue;
      used.add(`${file} ${plain}`);
      what = what.replace(plain, '');
    }
    // Two values compared; a fixed one (Some(true), None, a word, a number) is a plain question.
    if (!/[!=]=(?! *(?:Some\((?:Some\()?(?:true|false)|None|true|false|"|\d))/.test(what)) continue;
    bad.push(`src/${file}:${text.slice(0, m.index).split('\n').length}: the unsaved check compares with == or !=. Use same::same or same::same_draft (same.rs)`);
  }
  lines.forEach((l, i) => {
    const off = [
      ...l.matchAll(/on:click=move \|_\| (\w+)\.set\((?:None|false)\)>"(?:Cancel|Close)"/g),
      ...l.matchAll(/(?<![\w-])close=Callback::new\(move \|_\| (?:\{\s*)?(\w+)\.set\((?:None|false)\)/g),
    ].map((m) => m[1]);
    // `let close = move || x.set(None);` used by a Cancel or a window.
    const named = l.match(/let close = move \|\| (\w+)\.set\((?:None|false)\);/);
    if (named) off.push(named[1]);
    for (const signal of off) {
      if ((PLAIN[file] || []).includes(signal)) used.add(`${file} ${signal}`);
      else bad.push(`src/${file}:${i + 1}: Cancel or Close drops \`${signal}\` with no question. Close it through the editor's guard (guard.rs, Editor::close)`);
    }
  });
}
// The one tab row: what is under it is built anew by a press.
const common = readFileSync(new URL('common.rs', src), 'utf8');
const row = common.slice(common.indexOf('pub fn PageTabs(')).split('\n}\n')[0];
if (!/guard::tab\(.*\.run\(key\)/.test(row) || row.split('.run(').length !== 2) bad.push('src/common.rs: a press on a PageTabs tab does not ask before it drops unsaved edits (guard::tab)');
// A listed place that is gone leaves no hole for a new one.
for (const file of Object.keys(NO_GUARD)) if (!used.has(file)) bad.push(`tools/ui-guard.mjs: NO_GUARD lists ${file}, which no longer needs it`);
for (const [file, places] of [...Object.entries(PLAIN), ...Object.entries(PLAIN_TEXT)]) for (const s of [places].flat()) if (!used.has(`${file} ${s}`)) bad.push(`tools/ui-guard.mjs: the list for ${file} \`${s}\`, which is gone`);

if (bad.length) {
  console.error(bad.join('\n'));
  console.error(`\n${bad.length} place(s) break the rules of the leave guard.`);
  process.exit(1);
}
console.log('ui-guard: ok');
