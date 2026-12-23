// Fails when the dashboard can drop a choice before it is saved without a question
// (crates/dashboard/ui/pitfalls/setup-closed-with-no-question.md).
//   node tools/ui-guard.mjs
// - src/*.rs with a Save, Create, Apply or Send button registers with the leave guard (guard.rs).
// - A Cancel or Close button, and a window's `close`, does not only switch a signal off: it goes
//   through the guard's `Editor::close` (or a function that does).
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
  'giveaways.rs': ['people'], // the list of entrants
  'layout_file.rs': ['preview'], // loading a layout file: an action
  'lockdown.rs': ['hide', 'picking'], // a question, and a list of rule kinds: nothing is chosen yet
  'main.rs': ['diff'], // a comparison to read
  'pages.rs': ['open'], // delete server data: an action
  'permits.rs': ['deleting'], // the delete question
  'recovery.rs': ['preview'],
  'rollback.rs': ['open'], // roll back: an action
  'botmsgs.rs': ['kit_plan'], // import a kit: an action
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
// A listed place that is gone leaves no hole for a new one.
for (const file of Object.keys(NO_GUARD)) if (!used.has(file)) bad.push(`tools/ui-guard.mjs: NO_GUARD lists ${file}, which no longer needs it`);
for (const [file, signals] of Object.entries(PLAIN)) for (const s of signals) if (!used.has(`${file} ${s}`)) bad.push(`tools/ui-guard.mjs: PLAIN lists ${file} \`${s}\`, which is gone`);

if (bad.length) {
  console.error(bad.join('\n'));
  console.error(`\n${bad.length} place(s) can drop a choice with no question.`);
  process.exit(1);
}
console.log('ui-guard: ok');
