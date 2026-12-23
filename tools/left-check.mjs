// Brim does nothing for a server it has left (pitfalls/jobs-concurrency/work-went-on-for-a-left-server.md).
// A query that reads rows of many servers either leaves out the servers in `guild_left`, or its
// function stands in WHY with the reason. A query reads many servers when it returns rows of a table
// with a `guild_id` and asks for no id. `top` in WHY: outside a function.
// Usage: node tools/left-check.mjs [root]
import fs from 'node:fs';
import path from 'node:path';
import { sources } from './rust-code.mjs';

const root = process.argv[2] ?? path.join(path.dirname(new URL(import.meta.url).pathname), '..');
const WHY = new Map([
  ['crates/bot/src/antinuke.rs seed_windows', 'counts read into memory at the start'],
  ['crates/bot/src/app.rs listen_config', 'saved versions read into memory'],
  ['crates/bot/src/appeals.rs load_accepted', 'read into memory at the start'],
  ['crates/bot/src/audit_catchup.rs load_audit_seen', 'read into memory at the start; READY takes the servers Brim is in'],
  ['crates/bot/src/confirm.rs handle_confirm', 'the one question of a button press'],
  ['crates/bot/src/data_purge.rs prune_catch_hits', 'deletes old rows'],
  ['crates/bot/src/giveaways.rs sync_reactions', 'read into memory'],
  ['crates/bot/src/msgrules.rs active', 'read into memory'],
  ['crates/bot/src/msgrun/sticky.rs repost_one', 'made by a message, and too old after two minutes'],
  ['crates/bot/src/msgrun/tag.rs run_one', 'made by a command, and too old after 20 seconds'],
  ['crates/bot/src/msgrun/trigger.rs answer_one', 'made by a message, and too old after two minutes'],
  ['crates/bot/src/raiders/review.rs expire', 'deletes old rows; the list belongs to no server'],
  ['crates/bot/src/slowmode.rs restore', 'read into memory at the start'],
  ['crates/core/src/forms/discord.rs top', 'the start of a query: each use names a response'],
  ['crates/core/src/giveaways.rs pause_states', 'only the database: a pause moves the end'],
  ['crates/core/src/jobs.rs pending', 'panic mode and raids read into memory at the start; their jobs wait'],
  ['crates/core/src/msgsend/msghook.rs seal_stored', 'only the database: seals tokens'],
  ['crates/core/src/msgsend/msghook.rs unseal_all', 'only the database: opens tokens for an older version'],
  ['crates/core/src/permits.rs staff_roles', 'the permits of one server'],
  ['crates/core/src/stats.rs fold', 'only the database: statistics'],
  ['crates/core/src/stats/backfill.rs backfill_to', 'only the database: statistics'],
  ['crates/core/src/temp_voice.rs top', 'the start of a query: each use names a channel or a server'],
  ['crates/dashboard/src/feedhooks.rs seal_old', 'only the database: seals tokens'],
  ['crates/dashboard/src/records.rs raid_page', 'the report of one raid, by its code'],
  ['crates/dashboard/src/secure.rs undo_jobs', 'the work of one person, everywhere'],
  ['crates/dashboard/src/stats.rs counts', 'statistics on a page'],
  ['crates/dashboard/src/stats.rs days', 'statistics on a page'],
  ['crates/dashboard/src/stats.rs top', 'statistics on a page'],
]);

// The tables with a guild_id, from the migrations.
const tables = new Set();
const dir = path.join(root, 'crates/core/migrations');
for (const f of fs.readdirSync(dir).filter((f) => f.endsWith('.sql'))) {
  const sql = fs.readFileSync(path.join(dir, f), 'utf8').replace(/--.*/g, '');
  for (const m of sql.matchAll(/(?:CREATE TABLE|ALTER TABLE)\s+(?:IF (?:NOT )?EXISTS\s+)?(\w+)([^;]*);/gi)) {
    if (/\bguild_id\b/.test(m[2])) tables.add(m[1].toLowerCase());
  }
}

// In `bare` a string is only its quotes and blanks.
const STRING = /"[^"]*"/g;
const ID = /\b(?:id|\w+_id|\w*guild|token|key_hash)\s*=\s*(?:any\s*\(\s*)?\$\d|\bctid\b/i;

/** Whether `q` hands back rows of many servers. A part of a query counts in the query it stands in. */
function many(q) {
  if (!/^\s*(?:select|with|insert|update|delete)\b/i.test(q)) return false;
  // `$1 IS NULL OR guild_id = $1` and `NOT (guild_id = ANY($1))` read many servers too.
  q = q.replace(/\bnot\s*\(\s*[\w.]+\s*=\s*any\s*\(\$\d\)\s*\)/gi, '').replace(/\$(\d)(?:::\w+)?\s+is\s+null\s+or\s+\w+\s*=\s*\$\1/gi, '');
  if (!/\bselect\b[^]*\bfrom\b|\breturning\b/i.test(q) || ID.test(q) || /\bguild_left\b/.test(q)) return false;
  // A change that returns nothing, and a plain count, stay in the database.
  if (/^\s*(?:with\b[^]*\)\s*)?(?:insert|update|delete)\b/i.test(q) && !/\breturning\b/i.test(q)) return false;
  if (/^\s*select\s+(?:count|exists|coalesce)\s*\(/i.test(q)) return false;
  return [...q.matchAll(/\b(?:from|join|update)\s+(\w+)/gi)].some((m) => tables.has(m[1].toLowerCase()));
}

const faults = [], used = new Set();
for (const f of sources(root)) {
  for (const m of f.bare.matchAll(STRING)) {
    if (!many(f.code.slice(m.index + 1, m.index + m[0].length - 1))) continue;
    const at = `${f.rel} ${f.fns.filter((x) => x.from <= m.index && m.index < x.to).at(-1)?.name ?? 'top'}`;
    if (WHY.has(at)) used.add(at);
    else faults.push(`${f.rel}:${f.code.slice(0, m.index).split('\n').length} (${at.split(' ')[1]}): reads many servers: leave out those in guild_left, or give the reason in WHY of tools/left-check.mjs.`);
  }
}
for (const at of WHY.keys()) if (!used.has(at)) faults.push(`${at}: in WHY, but it reads no many servers any more.`);

if (faults.length) {
  console.log(`left-check: ${faults.length} faults:\n` + faults.join('\n'));
  process.exit(1);
}
console.log(`left-check: OK (${WHY.size} with a reason)`);
