// Roles and channels are made right in their first call, and role places come from Discord's own
// positions (pitfalls/discord-api/role-places-from-ranks.md). Four rules on the Rust code, tests
// left out:
//  1. The twilight calls that make a role or a channel, or send places, stand only in the shared
//     functions of crates/bot/src/make.rs.
//  2. A raw POST of a role or channel, or PATCH of the role list, takes its body from
//     brim_core::make, brim_core::shapes or brim_core::roles::order_body: in the same function, or
//     through a function that returns such a body. No body of a role or channel is written by hand.
//  3. A list of channel places is sent only from the functions in PLACES (Discord takes one change
//     of category in a list), and a function that works out role places does not read the dashboard's
//     role list, whose positions are ranks.
//  4. The bot puts a permission overwrite on a channel, or takes one off, only through
//     crates/bot/src/live.rs, so its own copy of the server has the change at once
//     (pitfalls/discord-api/a-lock-waited-for-the-channel-list.md).
// Usage: node tools/make-check.mjs [root]
import path from 'node:path';
import { close, sources } from './rust-code.mjs';

const root = process.argv[2] ?? path.join(path.dirname(new URL(import.meta.url).pathname), '..');
// The shared code itself.
const SHARED = ['crates/bot/src/make.rs', 'crates/core/src/make.rs', 'crates/core/src/shapes.rs', 'crates/core/src/roles.rs'];
// Who sends a list of channel places, and why its list changes one category at most.
const PLACES = new Map([
  ['crates/core/src/push/run.rs request', 'the lists come from place_steps, one change each'],
  ['crates/bot/src/catch.rs', 'one channel only'],
  ['crates/dashboard/src/channel_access.rs send_moves', 'one call for each change'],
  ['crates/dashboard/src/plan.rs one', 'places only: each change of category is a call of its own'],
]);
// Who sends a body that another function wrote: rules 2 and 3 hold where it is written.
const SENDERS = new Set(['crates/dashboard/src/sections.rs create', 'crates/dashboard/src/plan.rs make_one']);
const CALLS = /\.(create_role|create_guild_channel|update_role_positions)\s*\(/g;
const OVERWRITE = /\.(update_channel_permission|delete_channel_permission)\s*\(/g;
const PLACE_CALL = /\.update_guild_channel_positions\s*\(/g;
const PATH = /guilds\/\{[^}"]*\}\/(roles|channels|\{\w+\})"/g;
const BODY = /\b(make::role|make::channel|order_body|shapes::\w*body)\s*\(|\bOrder::Send\b/;

const all = sources(root);

// The functions that return a body of the shared code, also through one another.
const body = new Set();
for (let grown = true; grown;) {
  grown = false;
  for (const f of all) {
    for (const fn of f.fns) {
      if (body.has(fn.name) || !/->.*\bValue\b/s.test(fn.sig)) continue;
      const t = f.bare.slice(fn.from, fn.to);
      if (BODY.test(t) || [...body].some((b) => new RegExp(`\\b${b}\\s*\\(`).test(t.slice(fn.sig.length)))) {
        body.add(fn.name);
        grown = true;
      }
    }
  }
}
const shared = (t) => BODY.test(t) || [...body].some((b) => new RegExp(`\\b${b}\\s*\\(`).test(t));

const faults = [];
for (const f of all) {
  if (SHARED.includes(f.rel)) continue;
  const fault = (i, text) => faults.push(`${f.rel}:${f.code.slice(0, i).split('\n').length}: ${text}`);
  const inner = (i) => f.fns.filter((x) => x.from <= i && i < x.to).at(-1);
  const place = (i) => PLACES.has(f.rel) || PLACES.has(`${f.rel} ${inner(i)?.name}`);
  /** The statement around `i`, or the whole function when it only names the path. */
  const around = (i) => {
    let a = i, b = i;
    while (a > 0 && !';{}'.includes(f.bare[a - 1])) a--;
    while (b < f.bare.length && !';{}'.includes(f.bare[b])) b++;
    const fn = inner(i);
    const own = f.code.slice(a, b);
    return /^\s*let\s/.test(own) && !/method::|\bVerb::/i.test(own) && fn ? f.code.slice(fn.from, fn.to) : own;
  };

  for (const m of f.bare.matchAll(CALLS)) fault(m.index, `${m[1]} outside crates/bot/src/make.rs: use make::role, make::channel or make::role_places.`);
  if (f.rel !== 'crates/bot/src/live.rs') for (const m of f.bare.matchAll(OVERWRITE)) fault(m.index, `${m[1]} outside crates/bot/src/live.rs: use live::put_overwrite or live::drop_overwrite.`);
  for (const m of f.bare.matchAll(PLACE_CALL)) if (!place(m.index)) fault(m.index, 'a list of channel places: see PLACES in tools/make-check.mjs.');

  for (const m of f.code.matchAll(PATH)) {
    const fn = inner(m.index);
    const said = around(m.index);
    const post = /\b(POST|Post)\b/.test(said), patch = /\b(PATCH|Patch)\b/.test(said);
    if (SENDERS.has(`${f.rel} ${fn?.name}`)) continue;
    const text = fn ? f.bare.slice(fn.from, fn.to) : '';
    if (patch && m[1] === 'channels' && !place(m.index)) fault(m.index, 'a list of channel places: see PLACES in tools/make-check.mjs.');
    if ((post || (patch && m[1] === 'roles')) && !shared(text)) fault(m.index, `${post ? 'makes a role or channel' : 'sends role places'} with a body of its own: use brim_core::make, shapes or roles::order_body.`);
  }
  // A create through the dashboard's one sender.
  for (const m of f.code.matchAll(/\bcreate\s*\(/g)) {
    const args = f.code.slice(m.index, close(f.bare, m.index + m[0].length - 1));
    const fn = inner(m.index);
    if (/"(roles|channels)"/.test(args) && !shared(fn ? f.bare.slice(fn.from, fn.to) : args)) {
      fault(m.index, 'makes a role or channel with a body of its own: use brim_core::make or shapes.');
    }
  }
  // A body by hand: a role is a name with permissions, a channel a name with overwrites. A list for
  // the page also has an id or the permissions in words.
  for (const m of f.bare.matchAll(/\bjson!\s*\(/g)) {
    const t = f.code.slice(m.index, close(f.bare, m.index + m[0].length - 1));
    if (/^json!\s*\(\s*\{/.test(t) && /"name"\s*:/.test(t) && !/"(id|managed|perm_names)"\s*:/.test(t.replace(/"permission_overwrites"[^]*/, '')) && /"(permission_overwrites|permissions)"\s*:/.test(t)) {
      fault(m.index, 'a role or channel body by hand: use brim_core::make.');
    }
  }
  for (const fn of f.fns) {
    const t = f.bare.slice(fn.from, fn.to);
    const at = t.search(/\broles::order\s*\(|\border_body\s*\(/);
    if (at < 0 && !/\bOrder::Send\b/.test(t)) continue;
    if (/\broles_of\s*\(|\broles_and_bot_pos\s*\(/.test(t)) fault(fn.from, `${fn.name} works out role places and reads ranks: take Discord's own positions.`);
  }
}

if (faults.length) {
  console.log(`make-check: ${faults.length} faults:\n` + faults.join('\n'));
  process.exit(1);
}
console.log('make-check: OK');
