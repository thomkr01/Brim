// Fails when a new place in the bot takes a role from a member and nobody said if it is for good.
//   node tools/role-take-check.mjs
// A role taken for good also leaves the lists that a release from quarantine and a rejoin give back
// (`antinuke::forget_saved_role`). A place that needs no such call is listed with the reason.
// Why: pitfalls/restore/undo-of-something-newer.md
import { sources } from './rust-code.mjs';

const root = process.env.CHECK_ROOT || new URL('..', import.meta.url).pathname;
const LISTS_FOLLOW = 'the member is here and not held, so the saved list follows the member update';
const PERMIT = 'a permit role that comes back is taken again: only the members of the permit hold it';

// File and function, and why nothing has to be forgotten.
const FINE = {
  'timeout_roles.rs on_member_update': 'the roles come back when the timeout ends',
  'modstats.rs guard_stats_role': PERMIT,
  'reaction_roles.rs change_role': 'its callers forget the role, or the member pressed the button',
  'permit_sync.rs roles': PERMIT,
  'permit_sync.rs undo_if_held': 'the give is undone; the list of the quarantine was made before it',
  'permit_sync.rs on_member_update': PERMIT,
  'verify/given.rs remove_roles': LISTS_FOLLOW,
  'antinuke/permit_roles.rs guard_permit_roles': PERMIT,
  'antinuke/guards.rs member_roles': LISTS_FOLLOW,
  'antinuke/quarantine.rs move_step': 'the quarantine role itself',
  'antinuke/quarantine.rs free_released': 'the quarantine role itself',
  'antinuke/enforce.rs enforce_one': 'a dangerous role that comes back is taken again',
};

const bad = [];
const used = new Set();
for (const { rel, bare, fns } of sources(root, ['bot'])) {
  const file = rel.replace('crates/bot/src/', '');
  for (const m of bare.matchAll(/\.remove_guild_member_role\(/g)) {
    const fn = fns.filter((f) => f.from < m.index && m.index < f.to).at(-1);
    if (fn && /forget_saved_role\(/.test(bare.slice(fn.from, m.index))) continue;
    const at = `${file} ${fn?.name}`;
    if (FINE[at]) used.add(at);
    else bad.push(`${rel}:${bare.slice(0, m.index).split('\n').length}: ${fn?.name} takes a role. For good: call antinuke::forget_saved_role before it. If not, name it in FINE with the reason`);
  }
}
for (const k of Object.keys(FINE)) if (!used.has(k)) bad.push(`tools/role-take-check.mjs: FINE names ${k}, which is gone`);
if (bad.length) {
  console.error(bad.join('\n'));
  process.exit(1);
}
console.log('role-take-check: ok');
