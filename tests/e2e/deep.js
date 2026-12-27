// Deep dashboard test: every write route for every access level, then every page as every level
// (greying, info boxes, no writes from read-only pages), then the owner's controls one by one.
// Run through tests/e2e/run.sh DEEP=1, after levels.sql. Findings print as FAIL lines; screenshots go to $E2E_OUT.
const { chromium } = require('playwright');
const { execSync } = require('child_process');
const fs = require('fs');
// The one wait before a read of a place, a size or a style (tools/e2e-lint.mjs checks it).
const { context, settle, shows, gone, until } = require('./settle');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const mock = process.env.DISCORD_API_BASE || 'http://127.0.0.1:9100';
const out = process.env.E2E_OUT || '/tmp/e2e-deep';
const db = process.env.DATABASE_URL;
const only = (process.env.DEEP_ONLY || 'matrix,proofs,fixall,pages,owner,extras,contrast,overflow').split(',');
fs.mkdirSync(out, { recursive: true });
const G = '100000000000000001', G2 = '100000000000000002';
const sql = (q) => execSync(`psql "${db}" -qAtc "${q.replace(/"/g, '\\"')}"`).toString().trim();
const RANK = { none: 0, viewer: 1, editor: 2, admin: 3, owner: 4, nobody: 9 };
// code -> [user id, level, permit perms]; mirrors mock_discord.py and levels.sql
const USERS = {
  none: ['200000000000000007', 'none', []],
  viewer: ['200000000000000005', 'viewer', ['dashboard_view']],
  cases: ['200000000000000006', 'viewer', ['dashboard_view', 'cases', 'notes_view']],
  editor: ['200000000000000004', 'editor', ['dashboard_view', 'dashboard_edit']],
  ta: ['200000000000000003', 'admin', []],
  eo: ['200000000000000002', 'owner', []],
  x: ['200000000000000001', 'owner', []],
};
const fails = [], notes = [];
const fail = (area, msg) => { fails.push(`${area}: ${msg}`); console.log(`FAIL ${area}: ${msg}`); };
const note = (area, msg) => { notes.push(`${area}: ${msg}`); console.log(`NOTE ${area}: ${msg}`); };
// A step-up counts for the one server it was done in (security review): here always G.
const stepUp = (uid, on) => sql(`update dash_session set step_up_until = ${on ? "now() + interval '1 hour'" : 'null'}, step_up_guild = ${G} where user_id = ${uid}`);

async function login(browser, code, opts = {}) {
  const ctx = await context(browser, { viewport: { width: 1400, height: 900 }, ...opts });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  page.errs = [];
  page.writes = [];
  page.on('pageerror', (e) => page.errs.push(`pageerror: ${e.message}`));
  // A refused request logs "Failed to load resource ... 403"; the write log below judges those.
  page.on('console', (m) => m.type() === 'error' && !/status of 4\d\d|net::ERR_NETWORK_CHANGED/.test(m.text()) && page.errs.push(`console: ${m.text()}`));
  page.on('crash', () => console.log(`page crashed at ${page.url()}`));
  page.on('close', () => console.log(`page closed at ${page.url()}`));
  page.on('dialog', (d) => d.accept().catch(() => {}));
  page.on('response', (r) => {
    const q = r.request();
    if (q.method() !== 'GET' && r.url().includes('/api/') && !r.url().includes('/api/appeal/notifications') && !READ_POSTS.test(r.url().split('?')[0])) page.writes.push({ m: q.method(), url: r.url().replace(base, ''), s: r.status(), body: q.postData() });
    if (r.status() >= 500) page.errs.push(`${r.status()} ${q.method()} ${r.url().replace(base, '')}`);
  });
  await page.goto(`${base}/auth/callback?code=${code}&state=s`);
  await settle(page);
  return { ctx, page };
}

// The dashboard allows 20 requests a second per session; wait and retry on 429. The session's csrf
// token is read once and kept in the page; a refusal for a bad token reads it again and tries once more.
const call = (page, m, path, body) => page.evaluate(async ([m, p, b]) => {
  const go = async (f) => { for (let i = 0; ; i++) { const r = await f(); if (r.status !== 429 || i > 20) return r; await new Promise((ok) => setTimeout(ok, 300)); } };
  const send = async () => {
    window.__csrf ??= (await (await go(() => fetch('/api/me'))).json()).csrf;
    const r = await go(() => fetch(p, { method: m, headers: { 'content-type': 'application/json', 'x-csrf-token': window.__csrf }, body: b === undefined ? undefined : JSON.stringify(b) }));
    return { s: r.status, t: (await r.text()).slice(0, 160) };
  };
  let r = await send();
  if (r.s === 403 && r.t.includes('bad csrf token')) { window.__csrf = undefined; r = await send(); }
  return r;
}, [m, path, body]);
const getJson = (page, path) => page.evaluate(async (p) => {
  for (let i = 0; i < 20; i++) { const r = await fetch(p); if (r.status !== 429) return r.ok ? r.json() : null; await new Promise((ok) => setTimeout(ok, 300)); }
  return null;
}, path);

// ---------- 1. API matrix: nobody may change what their level does not allow ----------
async function matrix(browser) {
  const g = `/api/guilds/${G}`;
  const SECT = { misc: ['owner', true], tickets: ['admin', false], antinuke: ['owner', true], panic: ['owner', true], backups: ['owner', true], whitelist: ['admin', true], catch: ['admin', true], raider_list: ['owner', true], commands: ['owner', true], modules: ['admin', true] };
  const sections = ['wizard', 'whitelist', 'antinuke', 'panic', 'backups', 'automod', 'filters', 'discord_automod', 'joingate', 'joinraid', 'verification', 'tickets', 'lockdown', 'catch', 'appeals', 'misc', 'logging', 'raider_list', 'commands', 'modules'];
  // [method, path, body(v) or null, min level, step-up, staff perms]
  const routes = () => [
    ...sections.map((s) => ['PUT', `${g}/config/${s}`, (v, cfg) => ({ expected_version: v, value: cfg[s] ?? {} }), ...(SECT[s] || ['editor', false])]),
    ['PUT', `${g}/permits`, (v, cfg) => ({ expected_version: v, value: cfg.permits ?? {} }), 'admin', true],
    // only owners change the TA list, and only the Discord owner the Extra Owners
    ['PUT', `${g}/permits`, (v, cfg) => ({ expected_version: v, value: { ...cfg.permits, ta: [...(cfg.permits?.ta || []), '999'] } }), 'owner', true],
    ['PUT', `${g}/permits`, (v, cfg) => ({ expected_version: v, value: { ...cfg.permits, eo: [...(cfg.permits?.eo || []), '999'] } }), 'discord', true],
    ['POST', `${g}/import`, (v, cfg) => ({ expected_version: v, config: { automod: cfg.automod }, apply: false }), 'editor', false],
    // The route's first bar: trusted admins after 2FA. No version is certain to exist here (the oldest
    // are removed), so this one never does: a 404 counts as allowed. What a rollback changes can raise
    // the bar (owner-only sections, the TA and EO lists); the Rust tests in api.rs cover that.
    ['POST', `${g}/history/999999/rollback`, (v) => ({ expected_version: v }), 'admin', true],
    ['GET', `${g}/history/actions`, () => undefined, 'viewer', false],
    // The check changes nothing, so it needs no 2FA. The stop ends the run that the start before it made.
    ['POST', `${g}/wizard/auto-setup/check`, (v) => ({ expected_version: v }), 'admin', false],
    ['POST', `${g}/wizard/auto-setup`, (v) => ({ expected_version: v }), 'admin', true],
    ['POST', `${g}/wizard/auto-setup/stop`, () => ({}), 'admin', false],
    ['POST', `${g}/verification/captcha-preview`, () => ({}), 'viewer', false],
    ['POST', `${g}/logging/setup`, (v) => ({ expected_version: v }), 'admin', true],
    ['POST', `${g}/catch/setup`, (v) => ({ expected_version: v }), 'admin', true],
    ['POST', `${g}/tickets/setup`, (v) => ({ expected_version: v }), 'admin', true],
    ['GET', `${g}/channel-setup`, () => undefined, 'admin', false],
    ['PUT', `${g}/channel-setup`, () => ({ draft: { items: {} } }), 'owner', false],
    ['DELETE', `${g}/channel-setup`, () => undefined, 'owner', false],
    ['POST', `${g}/channel-setup/push`, () => ({ version: '' }), 'owner', true],
    // Give a role to everyone (Channel Setup > Roles > Advanced): the bar of every role Brim gives.
    // Role 1 is no role of the server: an allowed start is refused by the role rule, never run.
    ['GET', `${g}/give-role`, () => undefined, 'admin', false],
    ['POST', `${g}/give-role`, () => ({ role: '1', who: 'all' }), 'admin', true],
    ['POST', `${g}/give-role/stop`, () => ({}), 'admin', false],
    // Layout Guard history: trusted admins up read the versions, only owners roll the layout back
    ['GET', `${g}/layout/versions`, () => undefined, 'admin', false],
    ['POST', `${g}/layout/1/rollback`, () => ({ expected_version: 1 }), 'owner', true],
    // Below Trusted Admin, a lock needs the chat command's permits (no fixture user holds them)
    ['POST', `${g}/lockdown/lock`, () => ({ kind: 'server' }), 'editor', false, ['lockdown']],
    ['POST', `${g}/lockdown/update`, () => ({ text: 'e2e' }), 'editor', false, ['lock_updates']],
    ['POST', `${g}/lockdown/unlock`, () => ({}), 'editor', false, ['lockdown']],
    ['POST', `${g}/lockdown/fix`, () => ({}), 'admin', true],
    ['POST', `${g}/discord-rules`, () => ({ name: 'e2e', words: ['zzz'] }), 'editor', false],
    ['POST', `${g}/discord-rules-migrate-words`, () => ({}), 'editor', false],
    // A backup: the Owner and Extra Owners only
    ['POST', `${g}/backups`, () => ({}), 'owner', false],
    ['POST', `${g}/backups/999999/load`, () => ({}), 'owner', true],
    ['POST', `${g}/backups/999999/delete`, () => ({}), 'owner', true],
    ['POST', `${g}/panic/start`, () => ({}), 'admin', true],
    ['POST', `${g}/panic/end`, () => ({}), 'admin', true],
    ['POST', `${g}/score/fix`, () => ({ setting: 'none' }), 'admin', true],
    ['POST', `${g}/revert`, () => ({ ids: [] }), 'admin', true],
    ['POST', `${g}/rescue/regenerate`, () => ({}), 'discord', true],
    // Raider List: matches for trusted admins up; a report needs an owner after 2FA (the mock's 7
    // members get a 400, which still counts as allowed)
    ['GET', `${g}/raider_matches`, () => undefined, 'admin', false],
    ['POST', `${g}/cases/999999/raider_report`, () => ({ category: 'raid' }), 'owner', true],
    ['GET', `${g}/cases/999999`, () => undefined, 'viewer', false, ['cases']],
    ['POST', `${g}/cases/999999`, () => ({ reason: 'x', active: true }), 'viewer', false, ['cases']],
    ['POST', `${g}/cases/999999/proofs`, () => ({ text: 'e2e matrix' }), 'viewer', false, ['cases']],
    ['POST', `${g}/cases/999999/proofs/1/delete`, () => ({}), 'viewer', false, ['cases']],
    ['POST', `${g}/cases/999999/delete`, () => ({}), 'admin', true],
    // Mod stats: owners only here, since no fixture user holds View Staff Activity (trusted admins are refused)
    ['GET', `${g}/mod_stats?days=30`, () => undefined, 'owner', false],
    ['GET', `${g}/mod_stats/42`, () => undefined, 'owner', false],
    // Statistics: every staff member reads, Trusted Admins and above change the graph cards
    ['GET', `${g}/stats?range=30d`, () => undefined, 'viewer', false],
    ['GET', `${g}/stats/recent`, () => undefined, 'viewer', false],
    ['GET', `${g}/stats/layout`, () => undefined, 'viewer', false],
    ['POST', `${g}/stats/batch`, () => ({ cards: [{ range: '30d' }] }), 'viewer', false],
    ['PUT', `${g}/stats/layout`, () => ({}), 'admin', false],
    ['DELETE', `${g}/stats/layout`, () => undefined, 'admin', false],
    ['POST', `${g}/notes`, () => ({ user_id: '42', text: 'e2e matrix' }), 'viewer', false, ['notes_manage']],
    ['POST', `${g}/notes/999999`, () => ({ text: 'x' }), 'viewer', false, ['notes_manage']],
    ['POST', `${g}/notes/999999/delete`, () => ({}), 'viewer', false, ['notes_manage']],
    ['POST', `${g}/notes/sweep`, () => ({ text: 'zzz' }), 'viewer', false, ['notes_manage']],
    ['POST', `${g}/reports/999999/status`, () => ({ open: false }), 'viewer', false, ['reports']],
    ['POST', `${g}/reports/blacklist`, () => ({ user_id: '43' }), 'viewer', false, ['reports']],
    ['POST', `${g}/reports/blacklist/43/remove`, () => ({}), 'viewer', false, ['reports']],
    ['POST', `${g}/appeals/999999/decide`, () => ({ accept: false }), 'viewer', false, ['appeals']],
    ['POST', `${g}/appeals/blacklist`, () => ({ user_id: '44' }), 'viewer', false, ['appeals']],
    ['POST', `${g}/appeals/blacklist/44/remove`, () => ({}), 'viewer', false, ['appeals']],
    ['POST', `${g}/appeals/blacklist/purge`, () => ({}), 'admin', true],
    ['POST', `${g}/embeds`, () => ({ name: 'e2e matrix', embed: { title: 'x' }, channel: null }), 'editor', false],
    ['POST', `${g}/embeds/999999/post`, () => ({}), 'editor', false],
    ['POST', `${g}/embeds/999999/delete`, () => ({}), 'editor', false],
    ['GET', `${g}/embeds/channels`, () => undefined, 'viewer', false],
    ['GET', `${g}/message-categories`, () => undefined, 'viewer', false],
    ['POST', `${g}/message-categories`, () => ({ name: `e2e matrix ${Date.now()}` }), 'editor', false],
    ['POST', `${g}/message-categories/order`, () => ({ reset: true }), 'editor', false],
    ['POST', `${g}/message-categories/999999/rename`, () => ({ name: 'e2e' }), 'editor', false],
    ['POST', `${g}/message-categories/999999/delete`, () => ({}), 'editor', false],
    // bot messages: anyone may look; Owner, Extra Owners and Trusted Admins change them
    ['GET', `${g}/bot-messages`, () => undefined, 'viewer', false],
    ['POST', `${g}/bot-messages/dm.punish.ban`, () => ({ message: { content: 'e2e {mod_reason}', embeds: [] } }), 'admin', false],
    ['POST', `${g}/bot-messages/dm.punish.ban/revert`, () => ({}), 'admin', false],
    ['POST', `${g}/bot-messages/dm.punish.ban/undo`, () => ({}), 'admin', false],
    ['POST', `${g}/bot-messages/revert-all`, () => ({}), 'admin', false],
    // security texts: Trusted Admins and above change them, after 2FA (owner decision 2026-11-21)
    ['POST', `${g}/bot-messages/dm.security`, () => ({ message: { content: '', embeds: [{ description: 'e2e {text}' }] } }), 'admin', true],
    ['POST', `${g}/bot-messages/dm.security/revert`, () => ({}), 'admin', true],
    ['POST', `${g}/bot-messages/dm.security/undo`, () => ({}), 'admin', true],
    // recovery texts: nobody changes them, the Owner with 2FA included
    ['POST', `${g}/bot-messages/dm.dashboard_2fa`, () => ({ message: { content: '{code}', embeds: [] } }), 'nobody', true],
    // Message Kits: Trusted Admins export; only Owner and Extra Owners import (a preview saves nothing)
    ['GET', `${g}/bot-messages/kit`, () => undefined, 'admin', false],
    ['POST', `${g}/bot-messages/import`, () => ({ kit: { kit: 'brim-messages', version: 1, messages: {} }, apply: false }), 'owner', false],
    ['POST', `${g}/bot-messages/dm.punish.ban/test`, () => ({}), 'admin', false],
    // a webhook message and picture uploads: Owner, Extra Owners and Trusted Admins only
    ['POST', `${g}/embeds`, () => ({ name: 'e2e hook', body: { content: 'hi' }, channel: null, webhook: { name: 'Desk' } }), 'admin', false],
    ['PUT', `${g}/embeds/media`, () => ({ not: 'an image' }), 'admin', false],
    // a message that pings: Owner, Extra Owners and Trusted Admins only
    ['POST', `${g}/embeds`, () => ({ name: 'e2e pings', body: { content: '<@&400000000000000001> hi' }, channel: null, pings: 'named' }), 'admin', false],
    ['GET', `${g}/embeds/999999/sends`, () => undefined, 'viewer', false],
    ['POST', `${g}/embeds/999999/sends/999999/edit`, () => ({}), 'editor', false],
    // Message Builder schedules: anyone may read, trusted admins up make or delete them
    ['GET', `${g}/embeds/999999/rules`, () => undefined, 'viewer', false],
    ['POST', `${g}/embeds/999999/rules/preview`, () => ({ spec: { tz: 'UTC', lines: [{ kind: 'daily', time: '09:00' }] } }), 'viewer', false],
    ['POST', `${g}/embeds/999999/rules`, () => ({ rule: null, channel: '1', spec: { tz: 'UTC', lines: [{ kind: 'daily', time: '09:00' }] }, enabled: false }), 'admin', false],
    ['POST', `${g}/embeds/999999/rules/999999/delete`, () => ({}), 'admin', false],
    ['GET', `${g}/embeds/999999/triggers`, () => undefined, 'viewer', false],
    ['POST', `${g}/embeds/999999/triggers/try`, () => ({ spec: { channels: [], words: [{ text: 'hi' }] }, text: 'hi' }), 'viewer', false],
    ['POST', `${g}/embeds/999999/triggers`, () => ({ rule: null, spec: { channels: ['300000000000000001'], words: [{ text: 'hi' }] }, enabled: false }), 'admin', false],
    ['POST', `${g}/embeds/999999/triggers/999999/delete`, () => ({}), 'admin', false],
    ['GET', `${g}/embeds/999999/stickies`, () => undefined, 'viewer', false],
    ['POST', `${g}/embeds/999999/stickies`, () => ({ sticky: null, channel: '300000000000000001', position: 1, bots: false, enabled: false }), 'admin', false],
    ['POST', `${g}/embeds/999999/stickies/999999/delete`, () => ({}), 'admin', false],
    // a new channel from the picker: trusted admins up, after 2FA (an empty name gives 400)
    ['POST', `${g}/embeds/channels`, () => ({ name: '', staff_only: true }), 'admin', true],
    // MCP tokens: the bot owner (the mock's app owner is x) after 2FA only
    ['POST', '/api/mcp-tokens', () => ({ name: 'e2e matrix' }), 'discord', true],
    // Revoking only takes power away: no 2FA step (owner decision 2026-12-09).
    ['POST', '/api/mcp-tokens/999999/revoke', () => ({}), 'discord', false],
    // Secure my account: the bot owner only (the press itself would log every test user out)
    ['GET', '/api/secure-account', () => undefined, 'discord', false],
    // Raider List review: the bot owner only, every decision after 2FA (unknown ids give 404/409)
    ['GET', '/api/raiders/queue', () => undefined, 'discord', false],
    ['GET', '/api/raiders/listed', () => undefined, 'discord', false],
    ['GET', '/api/raiders/appeals', () => undefined, 'discord', false],
    ...['confirm', 'verify', 'reject', 'remove'].map((d) => ['POST', `/api/raiders/999999/${d}`, () => ({ category: 'raid', note: '' }), 'discord', true]),
    ...['accept', 'deny'].map((d) => ['POST', `/api/raiders/appeals/999999/${d}`, () => ({}), 'discord', true]),
    // The own appeal page: anyone signed in (not listed gives 400)
    ['GET', '/api/raider-appeal', () => undefined, 'none', false],
    ['POST', '/api/raider-appeal', () => ({ text: 'e2e matrix' }), 'none', false],
    // Forms: every route needs Manage Forms (or a trusted admin and up); unknown ids give 404
    ['GET', `${g}/forms`, () => undefined, 'viewer', false, ['forms']],
    ['POST', `${g}/forms`, () => ({ kind: 'form', name: 'e2e matrix', body: { questions: [{ id: 'q1', kind: 'short', title: 'Why?' }] } }), 'viewer', false, ['forms']],
    ['GET', `${g}/forms/999999`, () => undefined, 'viewer', false, ['forms']],
    ['POST', `${g}/forms/999999`, () => ({ kind: 'form', name: 'e2e matrix', body: { questions: [{ id: 'q1', kind: 'short', title: 'Why?' }] } }), 'viewer', false, ['forms']],
    ['POST', `${g}/forms/999999/accepting`, () => ({ open: false }), 'viewer', false, ['forms']],
    ['GET', `${g}/forms/999999/responses`, () => undefined, 'viewer', false, ['forms']],
    ['POST', `${g}/forms/999999/responses/1`, () => ({ accept: true, reason: '' }), 'viewer', false, ['forms']],
    ['POST', `${g}/forms/999999/delete`, () => ({}), 'viewer', false, ['forms']],
    ['POST', `${g}/form-templates`, () => ({ kind: 'form', name: 'e2e matrix', body: { questions: [{ id: 'q1', kind: 'short', title: 'Why?' }] } }), 'viewer', false, ['forms']],
    ['POST', `${g}/form-templates/999999/delete`, () => ({}), 'viewer', false, ['forms']],
    ['POST', `${g}/forms/999999/responses/1/ticket`, () => ({}), 'viewer', false, ['forms']],
    ['GET', `${g}/form-panels`, () => undefined, 'viewer', false, ['forms']],
    ['POST', `${g}/form-panels`, () => ({ buttons: [{ form: 999999, label: '', emoji: '' }] }), 'viewer', false, ['forms']],
    ['POST', `${g}/form-panels/preview`, () => ({ buttons: [] }), 'viewer', false, ['forms']],
    ['POST', `${g}/form-panels/999999`, () => ({ buttons: [{ form: 999999, label: '', emoji: '' }] }), 'viewer', false, ['forms']],
    ['POST', `${g}/form-panels/999999/post`, () => ({ channel: '1' }), 'viewer', false, ['forms']],
    ['POST', `${g}/form-panels/999999/delete`, () => ({}), 'viewer', false, ['forms']],
    // Edit in Discord: Trusted Admin and up, or the permit; nothing is on, so an allowed call answers 400.
    ['GET', `${g}/discord-edit`, () => undefined, 'admin', false, ['edit_in_discord']],
    ['POST', `${g}/discord-edit/end`, () => ({}), 'admin', false, ['edit_in_discord']],
    ['POST', `${g}/discord-edit/save`, () => ({ picks: {} }), 'admin', true, ['edit_in_discord']],
    ['POST', `${g}/discord-edit/discard`, () => ({}), 'admin', true, ['edit_in_discord']],
    // last: wipes the server's data
    ['POST', `${g}/purge`, () => ({}), 'owner', true],
  ];
  const rows = [];
  for (const [code, [uid, lvl, perms]] of Object.entries(USERS)) {
    const { ctx, page } = await login(browser, code);
    for (const up of [false, true]) {
      stepUp(uid, up);
      for (const [m, path, body, min, step, staff] of routes()) {
        // the owner's purge would wipe the data the later phases use
        if (path.endsWith('/purge') && !path.includes('blacklist') && RANK[lvl] >= RANK.owner && up) continue;
        // Only a body made from the config needs it read first.
        const cfgRes = body.length ? await getJson(page, `${g}/config`) : null;
        const v = cfgRes?.version ?? 0;
        // A dropped request names its route here; before, one network error ended the whole matrix and said nothing about which call it was.
        let r;
        try { r = await call(page, m, path, body(v, cfgRes?.config || {})); } catch (e) { fail('matrix', `${code}${up ? '+2FA' : ''} ${m} ${path.replace(g, '')} -> no answer (${String(e.message).split('\n')[0]})`); continue; }
        const want = (min === 'discord' ? code === 'x' : RANK[lvl] >= RANK[min]) && (!step || up) && (!staff || RANK[lvl] >= RANK.admin || staff.some((p) => perms.includes(p)));
        const denied = r.s === 401 || r.s === 403;
        rows.push(`${code}\t${up ? 'step' : '-'}\t${m} ${path.replace(g, '')}\t${r.s}\t${want ? 'allow' : 'deny'}`);
        // Any answer but 401/403 to a refused user fails: a 400 or 404 means the route read or
        // validated before it checked access, and a 5xx that it crashed.
        if (!want && !denied) fail('matrix', `${code}${up ? '+2FA' : ''} ${m} ${path.replace(g, '')} -> ${r.s} (expected refusal) ${r.t}`);
        if (want && r.s >= 500) fail('matrix', `${code}${up ? '+2FA' : ''} ${m} ${path.replace(g, '')} -> ${r.s} (server error) ${r.t}`);
        if (want && denied) fail('matrix', `${code}${up ? '+2FA' : ''} ${m} ${path.replace(g, '')} -> ${r.s} (expected allowed) ${r.t}`);
        // Undo what an allowed call changed for the next user.
        // The rollback also wrote v1's empty TA/EO lists and permits back.
        if (r.s < 300 && path.endsWith('/rollback')) execSync(`psql "${db}" -q -f tests/e2e/levels.sql`);
        if (r.s < 300 && path.endsWith('/permits')) { sql('delete from trusted_admins where user_id = 999; delete from extra_owners where user_id = 999'); }
        if (r.s < 300 && path === '/api/mcp-tokens') sql('delete from mcp_tokens');
        if (r.s < 300 && (path.endsWith('/forms') || path.endsWith('/form-templates'))) sql("delete from forms where name = 'e2e matrix'; delete from form_templates where name = 'e2e matrix'");
        if (r.s < 300 && path.endsWith('/lockdown/lock')) await call(page, 'POST', `${g}/lockdown/unlock`, {});
        if (r.s < 300 && path.endsWith('/panic/start')) await call(page, 'POST', `${g}/panic/end`, {});
      }
    }
    stepUp(uid, false);
    // The second server: the mock makes everyone but the owner a stranger there.
    const r = await call(page, 'PUT', `/api/guilds/${G2}/config/automod`, { expected_version: 0, value: {} });
    if (code !== 'x' && r.s < 300) fail('matrix', `${code} changed the second server (${r.s})`);
    await ctx.close();
  }
  fs.writeFileSync(`${out}/matrix.tsv`, rows.join('\n'));
}

// ---------- 2. Every page as every level ----------
const ALL_PAGES = ['overview', 'wizard', 'misc', 'permits', 'logging', 'backups', 'channel_setup', 'lockdown', 'lockdown_settings', 'appeal_list', 'appeals', 'appeal_blacklist', 'automod', 'filters', ...['spam_text', 'spam_mentions', 'spam_attach', 'invites', 'malicious', 'nsfw', 'words', 'links'].map((f) => `filters/${f}`), 'discord_automod', 'whitelist', 'panic', 'antinuke', 'antinuke_filters', 'quarantine', 'joingate', 'joingate_log', 'verification_log', 'joinraid', 'raid_log', 'verification', 'cases', 'mod_stats', 'mod_settings', 'stats', 'stats/recent', 'raider_list', 'raider_matches', 'notes', 'report_list', 'report_blacklist', 'tickets', 'catch', 'revert', 'history', 'embeds', 'automation', 'bot_messages', 'feeds', 'giveaways', 'bot_profile', 'rescue'];
const PAGES = process.env.DEEP_PAGES ? process.env.DEEP_PAGES.split(',') : ALL_PAGES;
// Buttons that only read, switch view, open a dialog or copy.
// Routes that read with POST (the body is too large for an address) at the Viewer level and store
// nothing: a captcha or ticket panel preview, the stats cards of one page (sections.rs, tickets.rs, stats.rs).
const READ_POSTS = /\/api\/guilds\/\d+\/(verification\/captcha-preview|tickets\/preview|stats\/batch)$/;
// A click on a switch scrolls it to the middle of the window first. An element that is already "in view"
// is not scrolled by the click itself, so it can sit under the sticky top bar, and the click hits the bar.
// A click that something else catches is a fail of `area`, not a silent miss.
const press = async (loc, area, what) => {
  try {
    await loc.evaluate((e) => e.scrollIntoView({ block: 'center' }));
    await loc.click({ timeout: 5000 });
  } catch (e) {
    fail(area, `${what}: could not be pressed: ${String(e.message).split('\n')[0]}`);
  }
};
// The dashboard asks in its own dialog before some changes: say yes.
const yesToAsk = async (page) => {
  await settle(page);
  const yes = page.locator('.modal .card.ask .acts button:last-child');
  if (await yes.isVisible().catch(() => false)) { await yes.click({ timeout: 2000 }).catch(() => {}); await settle(page); }
};
const HARMLESS = /^(refresh|show|hide|view|preview|copy|next|back|previous|prev|close|cancel|export|download|search|filter|load more|more|less|details|open|test|check|reset view|history|\d+|‹|›|«|»|<|>|←|→)$/i;

async function pages(browser) {
  for (const code of Object.keys(USERS)) {
    const [uid, lvl] = USERS[code];
    stepUp(uid, true); // so a refused write is down to the level, not 2FA
    const { ctx, page } = await login(browser, code);
    const acc = await getJson(page, `/api/guilds/${G}/access`);
    if (lvl === 'none') {
      // A member without a permit must not see the server at all.
      await settle(page);
      const list = await page.innerText('body');
      if (/E2E Server/.test(list) && !/no access|not have access|permit/i.test(list)) note('pages', `none-user sees "E2E Server" in the server list`);
    }
    for (const p of PAGES) {
      page.errs.length = 0;
      page.writes.length = 0;
      await page.goto(`${base}/#/${G}/${p}`);
      await settle(page);
      const want = acc?.pages?.[p.split('/')[0]] || 'hidden'; // a Filters sub-page has the access of Filters
      const main = page.locator('.shell > main, main').last();
      const text = await page.innerText('body');
      const shot = `${out}/${code}_${p.replace('/', '_')}.png`;
      if (/move \||on:\w+=/i.test(text)) fail('pages', `${code} ${p}: source code shown as text`);
      // The read-only box (main.rs: "You can view this page."), not any other note: a page in full
      // can say who may change a part of it (Backups, a protection only an owner turns off, Bot profile).
      const info = await page.locator('p.info[role="note"]', { hasText: 'You can view this page.' }).count();
      const ro = await page.locator('fieldset.ro[disabled]').count();
      const noAccess = /No access/i.test(text);
      if (want === 'read' && !(info && ro)) fail('pages', `${code} ${p}: read-only but no info box/greyed fieldset`);
      if (want === 'hidden' && !noAccess) fail('pages', `${code} ${p}: hidden but content shown`);
      if (want === 'full' && (info || noAccess)) fail('pages', `${code} ${p}: full access but shown as ${noAccess ? 'no access' : 'read-only'}`);
      // The sidebar link follows the access.
      const link = await page.locator(`nav a[href="#/${G}/${p}"]`).count();
      if (want === 'hidden' && link) fail('pages', `${code} ${p}: hidden page still in the menu`);
      // Read-only and hidden pages: any control still enabled is clicked, and no write may succeed.
      if (want !== 'full' || RANK[lvl] < RANK.editor) {
        const ctrls = main.locator('button:enabled, input:enabled:not([type=hidden]), select:enabled, textarea:enabled, [role=button], [contenteditable=true]');
        const n = await ctrls.count();
        const live = [];
        for (let i = 0; i < n; i++) {
          const c = ctrls.nth(i);
          if (!(await c.isVisible().catch(() => false))) continue;
          const inRo = await c.evaluate((e) => !!e.closest('fieldset.ro'));
          const label = ((await c.innerText().catch(() => '')) || (await c.getAttribute('aria-label')) || (await c.getAttribute('placeholder')) || (await c.evaluate((e) => e.tagName))).trim().slice(0, 40);
          if (!HARMLESS.test(label)) live.push(`${label}${inRo ? '' : ' (outside greyed area)'}`);
          await c.click({ timeout: 800, trial: false }).catch(() => {});
          await settle(page);
          // The dashboard asks in its own dialog: say yes, so the write is really tried.
          const yes = page.locator('.modal .card.ask .acts button:last-child');
          if (await yes.isVisible().catch(() => false)) { await yes.click({ timeout: 800 }).catch(() => {}); await settle(page); }
          if (!page.url().includes(`/${p}`)) { await page.goto(`${base}/#/${G}/${p}`); await settle(page); }
        }
        await settle(page);
        if (want === 'read' && live.length) note('pages', `${code} ${p}: still clickable on a read-only page: ${[...new Set(live)].slice(0, 8).join(', ')}`);
        const done = page.writes.filter((w) => w.s < 300);
        if (done.length) fail('pages', `${code} ${p}: a write succeeded from a ${want} page: ${done.map((w) => `${w.m} ${w.url} ${w.s}`).join(', ')}`);
        const tried = page.writes.filter((w) => w.s >= 300);
        if (tried.length) note('pages', `${code} ${p}: UI sent a write the server refused: ${tried.map((w) => `${w.m} ${w.url.replace(/\/api\/guilds\/\d+/, '')} ${w.s}`).join(', ')}`);
      }
      if (page.errs.length) fail('pages', `${code} ${p}: ${[...new Set(page.errs)].slice(0, 3).join(' | ')}`);
      await page.screenshot({ path: shot, fullPage: true });
    }
    stepUp(uid, false);
    await ctx.close();
  }
}

// ---------- 3. Owner: every number field, toggle, select and save on every settings page ----------
async function owner(browser) {
  const [uid] = USERS.x;
  const { ctx, page } = await login(browser, 'x');
  stepUp(uid, true); // after login: it marks existing sessions only
  for (const p of PAGES) {
    page.errs.length = 0;
    await page.goto(`${base}/#/${G}/${p}`);
    await settle(page);
    const main = page.locator('main').last();
    // Number fields: + raises the value, - lowers it again.
    const steps = main.locator('.step');
    const ns = await steps.count();
    for (let i = 0; i < ns; i++) {
      const s = steps.nth(i);
      if (!(await s.isVisible().catch(() => false))) continue;
      const inp = s.locator('input').first();
      const before = await inp.inputValue().catch(() => null);
      const plus = s.locator('button[aria-label="more"]');
      const minus = s.locator('button[aria-label="less"]');
      if (await plus.isEnabled().catch(() => false)) {
        await plus.click();
        const up = await until(() => inp.inputValue(), (v) => v !== before);
        if (up === before) fail('owner', `${p}: number field #${i} + did not change ${before}`);
        await settle(page);
        if (await minus.isEnabled().catch(() => false)) {
          await minus.click();
          // A field without a default stored as 0 (empty means off) may come back empty.
          const after = await until(() => inp.inputValue(), (v) => v === before || (before === '0' && v === ''));
          if (after !== before && !(before === '0' && after === '')) fail('owner', `${p}: number field #${i} + then - gave ${after}, not ${before}`);
        } else fail('owner', `${p}: number field #${i} - disabled after +`);
      }
      // Typing out of range must be refused or clamped, never kept silently (first 3 fields per page).
      await settle(page);
      if (i < 3 && await inp.isEditable().catch(() => false)) {
        await inp.fill('999999999');
        await inp.press('Tab');
        await settle(page);
        const v = await inp.inputValue();
        const shown = await s.locator('xpath=following-sibling::span[contains(@class,"err")]').count();
        if (v === '999999999' && !shown) note('owner', `${p}: number field #${i} kept 999999999 without a message`);
        await inp.fill(before ?? '');
        await inp.press('Tab');
      }
    }
    // The values above are back to the start: a save bar left over means the form compares badly.
    // Toggles: flip one, see the save bar, save, reload, check it stayed.
    await settle(page);
    // A switch of the settings form (each field sits in fieldset.lock). The Staff role switch (Setup
    // wizard, Permits) and the Edit in Discord switch (Channel Setup) ask first and save at once, with no bar.
    const sw = main.locator('fieldset.lock input.sw:enabled');
    const nsw = await sw.count();
    // Overview toggles save at once, without the save bar (by design).
    if (nsw && p !== 'overview') {
      const t = sw.first();
      const was = await t.isChecked();
      await press(t, 'owner', `${p}: first switch`);
      await yesToAsk(page);
      const bar = page.locator('.bar', { hasText: 'Unsaved changes' });
      if (!(await until(() => bar.isVisible().catch(() => false), Boolean))) { fail('owner', `${p}: toggle gave no "Unsaved changes" bar`); }
      else {
        await bar.locator('button', { hasText: 'Save' }).click();
        await settle(page);
        const toast = await page.locator('.toast').innerText().catch(() => '');
        const bad = await page.locator('.toast.bad').count();
        if (bad) fail('owner', `${p}: saving one toggle was refused: ${toast}`);
        else {
          await page.reload();
          await settle(page);
          const now = await sw.first().isChecked().catch(() => null);
          if (now === was) fail('owner', `${p}: toggle change was not kept after reload`);
          // put it back
          await press(sw.first(), 'owner', `${p}: first switch, put back`);
          await settle(page);
          const b2 = page.locator('.bar', { hasText: 'Unsaved changes' });
          if (await b2.isVisible().catch(() => false)) { await b2.locator('button', { hasText: 'Save' }).click(); await settle(page); }
        }
      }
      // Cancel puts every toggle back.
      const all = await sw.evaluateAll((es) => es.map((e) => e.checked));
      // A switch that removes something asks first ("Turn this off?" on Tickets): say yes, so its change
      // waits in the save bar like the others. An open dialog covers the bar.
      for (let i = 0; i < Math.min(nsw, 6); i++) { await press(sw.nth(i), 'owner', `${p}: switch #${i}`); await yesToAsk(page); }
      await settle(page);
      const bar2 = page.locator('.bar', { hasText: 'Unsaved changes' });
      if (await bar2.isVisible().catch(() => false)) {
        // A Cancel that cannot be pressed is a fail of this page with its picture, not the end of the part.
        const cancel = await bar2.locator('button', { hasText: 'Cancel' }).click({ timeout: 5000 }).then(() => true, (e) => e);
        if (cancel !== true) {
          fail('owner', `${p}: Cancel on the save bar could not be pressed: ${String(cancel.message).split('\n')[0]}`);
          await page.screenshot({ path: `${out}/owner_cancel_${p.replace(/\W+/g, '_')}.png`, fullPage: true });
          // A dialog left open would cover the next page too.
          await page.keyboard.press('Escape');
          await settle(page);
          continue;
        }
        await settle(page); // the bar slides out
        const back = await sw.evaluateAll((es) => es.map((e) => e.checked));
        if (JSON.stringify(back) !== JSON.stringify(all)) fail('owner', `${p}: Cancel did not restore the toggles`);
        if (await until(() => bar2.isVisible().catch(() => false), (v) => !v)) fail('owner', `${p}: save bar2 still up after Cancel`);
      }
    }
    await settle(page);
    // Leftover bar with no change = dirty check broken.
    if (await until(() => page.locator('.bar', { hasText: 'Unsaved changes' }).isVisible().catch(() => false), (v) => !v)) fail('owner', `${p}: "Unsaved changes" with nothing changed`);
    if (page.errs.length) fail('owner', `${p}: ${[...new Set(page.errs)].slice(0, 3).join(' | ')}`);
  }
  stepUp(uid, false);
  await ctx.close();
}


// Text contrast of every link/button, at rest and under the mouse (WCAG ratio; under 3 is unreadable).
const contrastOf = (el) => {
  const rgb = (c) => { const m = c.match(/[\d.]+/g) || []; return m.map(Number); };
  const lum = ([r, g, b]) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const cs = getComputedStyle(el);
  const fg = rgb(cs.color);
  // Blend the backgrounds from the element down to the first solid one; a gradient counts as the body colour.
  const layers = [];
  let bg = null;
  for (let e = el; e; e = e.parentElement) {
    const s = getComputedStyle(e);
    if (s.backgroundImage !== 'none' && e === el) return null;
    if (s.backgroundImage !== 'none') { bg = rgb(getComputedStyle(document.body).backgroundColor).slice(0, 3); break; }
    const c = rgb(s.backgroundColor);
    const a = c.length === 3 ? 1 : c[3];
    if (a >= 0.99) { bg = c.slice(0, 3); break; }
    if (a > 0) layers.push([c.slice(0, 3), a]);
  }
  if (!bg) bg = [255, 255, 255];
  for (const [c, a] of layers.reverse()) bg = bg.map((v, i) => v * (1 - a) + c[i] * a);
  if (!bg || !el.innerText.trim()) return null;
  const [a, b] = [lum(fg) + 0.05, lum(bg) + 0.05];
  return Math.round((Math.max(a, b) / Math.min(a, b)) * 10) / 10;
};
async function hoverContrast(page, where) {
  const bad = new Set();
  const els = page.locator('nav a, nav summary, header a, header button, header summary, main a, main button:visible, main summary, main .card');
  const n = Math.min(await els.count(), 45);
  for (let i = 0; i < n; i++) {
    const e = els.nth(i);
    if (!(await e.isVisible().catch(() => false))) continue;
    const label = (await e.innerText().catch(() => '')).trim().split('\n')[0].slice(0, 30);
    const rest = await e.evaluate(contrastOf).catch(() => null);
    await e.hover({ timeout: 500 }).catch(() => {});
    await settle(page); // the hover colour fades in
    const hov = await e.evaluate(contrastOf).catch(() => null);
    if (rest !== null && rest < 3) bad.add(`"${label}" ${rest}:1`);
    if (hov !== null && hov < 3) bad.add(`"${label}" on hover ${hov}:1`);
  }
  await page.mouse.move(0, 0);
  if (bad.size) fail('contrast', `${where}: ${[...bad].slice(0, 6).join(', ')}`);
}

// ---------- 4. Server switcher, Auto Setup, toasts, 2FA prompt, theme, mobile ----------
async function extras(browser) {
  const [uid] = USERS.x;
  {
    const { ctx, page } = await login(browser, 'x');
    // Server switcher: the server card in the menu leads to the list, and the second server opens.
    await page.goto(`${base}/#/${G}/automod`);
    await settle(page);
    await page.locator('nav a.srv').click();
    await settle(page);
    if (!page.url().endsWith('#/')) fail('switcher', `server card did not open the server list (${page.url()})`);
    const cards = await page.locator('a.gcard', { hasText: 'Second Server' }).count();
    if (!cards) fail('switcher', 'second server missing from the list');
    else {
      await page.locator('a.gcard', { hasText: 'Second Server' }).first().click();
      await settle(page);
      if (!page.url().includes(G2)) fail('switcher', `clicking Second Server opened ${page.url()}`);
      const name = await page.locator('nav a.srv').innerText().catch(() => '');
      if (!/Second Server/.test(name)) fail('switcher', `menu still names "${name}" after switching`);
      await page.screenshot({ path: `${out}/switch_second.png` });
    }
    // The refresh button next to the server name stays on the page and loads the page's data again.
    await page.goto(`${base}/#/${G}/automod`);
    await settle(page);
    const seen = [];
    const onReq = (q) => { if (q.url().includes('/api/')) seen.push(new URL(q.url()).pathname); };
    page.on('request', onReq);
    await page.locator('nav .srv-row button.refresh').click().catch(() => fail('switcher', 'no refresh button'));
    await settle(page);
    page.off('request', onReq);
    if (!page.url().includes('/automod')) fail('switcher', 'refresh server navigated away');
    if (!seen.some((u) => u !== '/api/guilds')) fail('switcher', `refresh loaded only ${seen.join(', ') || 'nothing'}, not the page's data`);

    // 2FA prompt: a sensitive save without step-up asks for the code.
    stepUp(uid, false);
    await page.goto(`${base}/#/${G}/antinuke`);
    await settle(page);
    const t = page.locator('main input.sw:enabled').first();
    if (await t.count()) {
      await press(t, '2fa', 'antinuke first switch');
      await page.locator('.bar button', { hasText: 'Save' }).click().catch(() => {});
      await settle(page);
      const dlg = await page.getByText("Confirm it's you").count();
      if (!dlg) fail('2fa', 'sensitive save without 2FA gave no code prompt');
      await page.screenshot({ path: `${out}/stepup_prompt.png` });
      await page.keyboard.press('Escape');
      await page.locator('.bar button', { hasText: 'Cancel' }).click().catch(() => {});
    }
    // 1-click setup from the wizard, stepped up: Auto Setup runs and the result screen follows.
    stepUp(uid, true);
    await page.goto(`${base}/#/${G}/wizard`);
    await settle(page);
    await page.evaluate((g) => localStorage.removeItem(`setup:${g}`), G);
    await page.reload();
    await settle(page);
    const one = page.locator('button.setup-way', { hasText: '1-click setup' });
    if (!(await shows(one))) fail('auto setup', 'no 1-click setup on the wizard');
    else {
      // The dangerous-roles warning comes first when that protection is not on yet.
      const warned = () => page.locator('.modal button', { hasText: 'Turn on and continue' }).click({ timeout: 3000 }).catch(() => {});
      // The mock's Brim has a role without permissions, which stops the setup. The owner gives it Administrator.
      await fetch(`${mock}/_strict/as_owner`, { method: 'POST', body: JSON.stringify({ method: 'PATCH', path: `/guilds/${G}/roles/400000000000000009`, body: { permissions: '8' } }) });
      // A new Member role has only what @everyone has, so the setup stops where @everyone sees no channel.
      // @everyone here sees, reads and writes in the channels, as on most servers.
      await fetch(`${mock}/_strict/as_owner`, { method: 'POST', body: JSON.stringify({ method: 'PATCH', path: `/guilds/${G}/roles/${G}`, body: { permissions: String(1024 | 2048 | 65536) } }) });
      // The role Boss is above Brim's: the page says so first, and goes on when the person knows.
      const known = async () => {
        const go = page.locator('.setup button', { hasText: 'Set up anyway' }), asked = page.locator('.modal button').first();
        if (!(await shows(go.or(asked).first(), 20000))) return;
        await settle(page);
        if (!(await asked.isVisible())) await go.click();
      };
      // Cancel in the "Create channels?" warning runs nothing.
      const before = (await (await fetch(`${mock}/sent`)).json()).length;
      await one.click();
      await known();
      await warned();
      await page.locator('.modal button', { hasText: 'Cancel' }).click();
      await settle(page);
      const after = (await (await fetch(`${mock}/sent`)).json()).length;
      if (after !== before) fail('auto setup', `Cancel still sent ${after - before} Discord calls`);
      page.errs.length = 0;
      if (await shows(one, 1500)) await one.click();
      await known();
      await warned();
      // It warns that it creates channels (Cancel or Create Channels).
      await page.locator('.modal button', { hasText: 'Create Channels' }).click();
      // Channels outside a category: it asks before it moves them (owner decision 2026-12-09, question 10).
      await page.locator('.modal button', { hasText: 'Leave them' }).click({ timeout: 3000 }).catch(() => {});
      // It runs in the background and saves the settings itself; the page reads its steps and shows the
      // result. No bot runs here, so the test does its part: everyone gets the role, the button is posted.
      const isDone = page.locator('.setup h1', { hasText: 'is protected' });
      for (let i = 0; i < 40 && !(await shows(isDone, 750)); i += 1) {
        sql(`update verify_started v set granted = true, pass_roles = r.ids, roles = r.ids from (select array(select jsonb_array_elements_text(config->'verification'->'roles')::bigint) ids from guild_config where guild_id = ${G} order by version desc limit 1) r where v.guild_id = ${G};
          insert into config_handled (guild_id, verify_panel) select ${G}, (config->'verification'->>'channel')::bigint from (select config from guild_config where guild_id = ${G} order by version desc limit 1) c on conflict (guild_id) do update set verify_panel = excluded.verify_panel`);
      }
      await settle(page);
      const done = await page.locator('.setup h1').innerText().catch(() => '');
      const bad = await page.locator('.toast.bad').count();
      await page.screenshot({ path: `${out}/auto_setup.png`, fullPage: true });
      if (bad || !done.includes('is protected')) fail('auto setup', `result: "${done}"${bad ? ' (error toast)' : ''}`);
      else note('auto setup', (await page.locator('.setup').innerText()).replace(/\s+/g, ' ').slice(0, 160));
      if (page.errs.length) fail('auto setup', page.errs.join(' | '));
      // A role above Brim's with Administrator, as on many servers: the later parts measure the
      // Compatibility check and the Overview with an issue that Brim cannot fix.
      await fetch(`${mock}/_strict/as_owner`, { method: 'POST', body: JSON.stringify({ method: 'PATCH', path: `/guilds/${G}/roles/400000000000000008`, body: { permissions: '8' } }) });
    }
    // Error toast stays until clicked (ui/pitfalls/button-with-nothing-to-do.md).
    await page.goto(`${base}/#/${G}/notes`);
    await settle(page);
    // No member picked: the server refuses the note.
    await page.fill('input[aria-label="new note"]', 'x');
    await page.click('text=Add note');
    if (!(await shows(page.locator('.toast.bad')))) note('toast', 'no error toast for a note with no member');
    else {
      await page.waitForTimeout(6500); // e2e-lint: an error toast must still show 6.5 s after it came
      await settle(page);
      if (!(await page.locator('.toast.bad').isVisible())) note('toast', 'an error toast for a note with no member was gone after 6.5 s');
    }
    await page.screenshot({ path: `${out}/toast_error.png` });
    // Dark slate only (owner decision 2026-11-18): no theme toggle in the top bar.
    if (!(await gone(page.locator('button[aria-label="toggle light and dark theme"]')))) fail('theme', 'the removed light/dark toggle is back');
    await ctx.close();
  }
  // Mobile: no sideways scroll on any page, the menu button opens and closes the menu.
  {
    const { ctx, page } = await login(browser, 'x', { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
    stepUp(uid, true);
    const wide = [];
    for (const p of PAGES) {
      await page.goto(`${base}/#/${G}/${p}`);
      await settle(page);
      await settle(page);
      const [sw, w] = await page.evaluate(() => [document.documentElement.scrollWidth, window.innerWidth]);
      if (sw > w + 1) {
        const culprit = await page.evaluate(() => { const w = window.innerWidth; const e = [...document.querySelectorAll('main *')].find((x) => x.getBoundingClientRect().right > w + 1); return e ? `${e.tagName.toLowerCase()}.${e.className}`.slice(0, 60) : '?'; });
        wide.push(`${p} (${sw}px, ${culprit})`);
        await page.screenshot({ path: `${out}/mobile_wide_${p.replace('/', '_')}.png`, fullPage: true });
      }
    }
    if (wide.length) fail('mobile', `sideways scroll at 390px: ${wide.join(', ')}`);
    await page.goto(`${base}/#/${G}/automod`);
    await settle(page);
    await page.click('button.menu-btn');
    await settle(page);
    if (!(await shows(page.locator('nav.open')))) fail('mobile', 'menu button did not open the menu');
    await page.screenshot({ path: `${out}/mobile_menu.png` });
    await page.locator('nav.open a[href$="/antinuke"]').click().catch(() => {});
    await settle(page);
    if (!(await gone(page.locator('nav.open')))) fail('mobile', 'menu stayed open after picking a page');
    if (!page.url().endsWith('/antinuke')) fail('mobile', 'menu link did not open the page');
    await ctx.close();
  }
}

async function contrast(browser) {
  stepUp(USERS.x[0], true);
  const { ctx, page } = await login(browser, 'x');
  await page.goto(`${base}/#/${G}/overview`);
  await settle(page);
    for (const th of ['dark']) {
      for (const h of ['#/update', '#/commands', '#/raiders', '#/raider-appeal', '#/']) {
        await page.goto(`${base}/${h}`);
        await settle(page);
        await page.evaluate((t) => document.documentElement.setAttribute('data-theme', t), th);
        await hoverContrast(page, `${th} ${h}`);
      }
      await page.evaluate((t) => document.documentElement.setAttribute('data-theme', t), th);
      for (const p of PAGES) {
        await page.goto(`${base}/#/${G}/${p}`);
        await settle(page);
        await page.evaluate((t) => document.documentElement.setAttribute('data-theme', t), th);
        await page.screenshot({ path: `${out}/theme_${th}_${p.replace('/', '_')}.png` });
        await hoverContrast(page, `${th} ${p}`);
      }
    }
  await ctx.close();
}

// Text that leaves its box, is cut off, or lies on top of other text. Returns one line per problem.
const findOverflow = () => {
  const vis = (el) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  const checkVis = vis;
  const isBox = (el) => {
    const c = getComputedStyle(el);
    const bg = c.backgroundColor !== 'rgba(0, 0, 0, 0)' && c.backgroundColor !== 'transparent';
    return el === document.body || bg || parseFloat(c.borderTopWidth) > 0 || parseFloat(c.borderLeftWidth) > 0 || c.backgroundImage !== 'none';
  };
  const name = (el) => `${el.tagName.toLowerCase()}${el.className && typeof el.className === 'string' ? '.' + el.className.trim().split(/\s+/).join('.') : ''}`;
  const bad = [], seen = [], rects = [];
  const pinned = (el) => { for (let e = el; e && e !== document.body; e = e.parentElement) if (/fixed|sticky/.test(getComputedStyle(e).position)) return e; return null; };
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = w.nextNode());) {
    const t = n.textContent.trim();
    const el = n.parentElement;
    // `.sr`: text for screen readers only, hidden on purpose by a 1 px clip
    if (!t || !el || el.closest('script,style,svg,option,select,[aria-hidden=true],.sr') || !vis(el)) continue;
    const r = document.createRange(); r.selectNodeContents(n);
    const rs = [...r.getClientRects()].filter((x) => x.width > 1 && x.height > 1);
    // skip text that is off screen on purpose (closed mobile menu) or scrolled inside a scroll box
    if (!rs.length || rs.every((x) => x.right <= 0 || x.left >= innerWidth)) continue;
    let box = el; while (box !== document.body && !isBox(box)) box = box.parentElement;
    const b = box.getBoundingClientRect();
    const out = rs.some((x) => x.left < b.left - 1 || x.right > b.right + 1 || x.top < b.top - 2 || x.bottom > b.bottom + 2);
    const scrolls = (e) => /auto|scroll/.test(getComputedStyle(e).overflowY + getComputedStyle(e).overflowX);
    if (out && box !== document.body && !scrolls(box)) bad.push(`out of ${name(box)}: "${t.slice(0, 40)}"`);
    // A wide table scrolls inside its card (.card.scroll): text the box scrolls out of view is not cut off.
    const hs = el.closest('.card.scroll');
    if (hs && rs.some((x) => x.right > hs.getBoundingClientRect().right + 1)) continue;
    if (rs.some((x) => x.right > innerWidth + 1)) bad.push(`past screen edge: "${t.slice(0, 40)}"`);
    // cut off by an ancestor with overflow hidden (no ellipsis on purpose)
    for (let a = el; a && a !== document.body; a = a.parentElement) {
      const c = getComputedStyle(a);
      if (c.overflowX !== 'visible' && c.overflowX !== 'auto' && c.overflowX !== 'scroll' && c.textOverflow !== 'ellipsis') {
        const ab = a.getBoundingClientRect();
        if (rs.some((x) => x.right > ab.right + 1 || x.left < ab.left - 1)) { bad.push(`cut off by ${name(a)}: "${t.slice(0, 40)}"`); break; }
      }
    }
    // squeezed: text wrapped into a thin column of many lines inside a much wider box
    if (rs.length >= 4 && box !== document.body && el.getBoundingClientRect().width < 0.3 * b.width && t.split(/\s+/).length > rs.length) bad.push(`squeezed in ${name(box)}: "${t.slice(0, 40)}"`);
    rs.forEach((x) => rects.push({ x, t, el }));
  }
  // boxes (buttons, fields, cards) that stick out of the box around them
  for (const el of document.querySelectorAll('main *')) {
    if (!vis(el) || !isBox(el) || /fixed|absolute|sticky/.test(getComputedStyle(el).position)) continue;
    const r = el.getBoundingClientRect();
    if (r.width < 2 || r.right <= 0 || r.left >= innerWidth) continue;
    let p = el.parentElement; while (p && p !== document.body && !isBox(p)) p = p.parentElement;
    if (!p || p === document.body || /auto|scroll/.test(getComputedStyle(p).overflowX)) continue;
    const pr = p.getBoundingClientRect();
    if (r.left < pr.left - 1 || r.right > pr.right + 1) bad.push(`${name(el)} sticks out of ${name(p)}${el.textContent.trim() ? ` ("${el.textContent.trim().slice(0, 30)}")` : ''}`);
    // A card keeps the same space on both sides: a box in it stays inside its padding.
    else if (p.matches('.card')) {
      const pc = getComputedStyle(p), il = pr.left + parseFloat(pc.borderLeftWidth) + parseFloat(pc.paddingLeft), ir = pr.right - parseFloat(pc.borderRightWidth) - parseFloat(pc.paddingRight);
      if (r.left < il - 1 || r.right > ir + 1) bad.push(`${name(el)} runs into the padding of ${name(p)}${el.textContent.trim() ? ` ("${el.textContent.trim().slice(0, 30)}")` : ''}`);
    }
  }
  // Every line of a warning row starts at one edge (the sign has its own place at the side).
  for (const li of document.querySelectorAll('main ul.checks.warn li')) {
    if (!vis(li)) continue;
    const r = document.createRange(); r.selectNodeContents(li);
    // a line that holds a bold part and plain text has one rect for each: only the first of each line counts
    const firsts = [...r.getClientRects()].filter((x) => x.width > 1).reduce((a, x) => (a.length && Math.abs(a[a.length - 1].top - x.top) < 2 ? a : [...a, x]), []);
    const edges = [...new Set(firsts.map((x) => Math.round(x.left)))];
    if (edges.length > 1) bad.push(`lines of a list row start at ${edges.join(' and ')}: "${li.textContent.trim().slice(0, 30)}"`);
  }
  // An icon is drawn inside its own box, so the box centres it: a larger drawing hangs out and stands off centre.
  for (const svg of document.querySelectorAll('main .i > svg')) {
    if (!vis(svg)) continue;
    const r = svg.getBoundingClientRect(), b = svg.parentElement.getBoundingClientRect();
    if (r.width > b.width + 1 || r.height > b.height + 1) bad.push(`icon drawn outside its box in ${name(svg.parentElement.parentElement)}${svg.closest('[aria-label]') ? ` ("${svg.closest('[aria-label]').getAttribute('aria-label').slice(0, 30)}")` : ''}`);
  }
  // A hidden part takes no room in a row: an invisible item of a flex row leaves a hole between the parts around it.
  for (const el of document.querySelectorAll('main *')) {
    const c = getComputedStyle(el), p = el.parentElement && getComputedStyle(el.parentElement);
    if (!p || !/flex/.test(p.display) || /absolute|fixed/.test(c.position) || el.closest('[aria-hidden=true]')) continue;
    if (!(c.visibility === 'hidden' || c.opacity === '0')) continue;
    const r = el.getBoundingClientRect();
    if (r.width > 4 && r.height > 4 && checkVis(el.parentElement)) bad.push(`hidden ${name(el)} takes room in ${name(el.parentElement)}`);
  }
  // A floating bar or message stands centred over the content beside the menu, not over the window.
  const mainBox = document.querySelector('main')?.getBoundingClientRect();
  for (const f of document.querySelectorAll('.bar, .toast')) {
    if (!vis(f) || !mainBox) continue;
    const r = f.getBoundingClientRect();
    if (Math.abs((r.left + r.right) / 2 - (mainBox.left + mainBox.right) / 2) > 2) bad.push(`${name(f)} not centred over the content: "${f.textContent.trim().slice(0, 30)}"`);
  }
  // The end of every channel row is one slot: the Undo of a deleted row stands where the ⋮ of the others stands.
  const ends = [...document.querySelectorAll('main .cs .tr')].filter(vis).map((t) => t.querySelector(':scope > .rowmenu > summary, :scope.del > .acts > button')).filter(Boolean).map((e) => e.getBoundingClientRect());
  const mid = (e) => (e.left + e.right) / 2;
  if (ends.some((e) => Math.abs(mid(e) - mid(ends[0])) > 1)) bad.push('the ends of the channel rows do not stand in one column');
  // A feed row: the source icon and the switch stand centred on the line of the feed name when they share it (the phone's top line; on a wide screen they centre on the whole row).
  for (const row of document.querySelectorAll('main .frow')) {
    if (!vis(row) || getComputedStyle(row).display !== 'grid') continue;
    const t = row.querySelector('.ftitle')?.getBoundingClientRect();
    for (const e of row.querySelectorAll(':scope > .ico, :scope > .sw')) {
      const r = e.getBoundingClientRect();
      if (t && r.top < t.bottom && r.bottom > t.top && t.height < 2 * r.height && Math.abs((r.top + r.bottom) / 2 - (t.top + t.bottom) / 2) > 1) bad.push(`${name(e)} not centred on the feed name line`);
    }
  }
  // A channel row's badges stand next to its menu, and go under the name only when the line is full.
  for (const tr of document.querySelectorAll('main .cs .tr')) {
    const menu = tr.querySelector(':scope > .rowmenu'), minis = [...tr.querySelectorAll('.nmline > .mini')].filter(vis);
    const nm = tr.querySelector('.nmw > .nm');
    if (!menu || !minis.length || !nm || !vis(tr)) continue;
    const m = menu.getBoundingClientRect(), last = minis[minis.length - 1].getBoundingClientRect(), first = minis[0].getBoundingClientRect();
    const gap = parseFloat(getComputedStyle(tr).columnGap) || 0, label = `"${tr.textContent.trim().slice(0, 30)}"`;
    const rr = document.createRange(); rr.selectNodeContents(nm); const lines = [...rr.getClientRects()].filter((x) => x.width > 1);
    if (!lines.length) continue;
    const nameRight = Math.max(...lines.filter((x) => Math.abs(x.top - lines[0].top) < 2).map((x) => x.right));
    if (first.top > lines[0].bottom - 2) {
      const width = minis.reduce((w, e) => w + e.getBoundingClientRect().width + gap, 0);
      if (m.left - gap - nameRight >= width + gap) bad.push(`badge under the name while the line has room: ${label}`);
    } else if (m.left - last.right > 2 * gap + 2) bad.push(`badge stands away from the row menu: ${label}`);
  }
  // text on top of other text
  for (let i = 0; i < rects.length; i++) for (let j = i + 1; j < rects.length; j++) {
    const a = rects[i], c = rects[j];
    if (a.el === c.el || a.el.contains(c.el) || c.el.contains(a.el)) continue;
    // A fixed or sticky bar (the page header) lies over the page on purpose once the page scrolls.
    if (pinned(a.el) !== pinned(c.el)) continue;
    const ox = Math.min(a.x.right, c.x.right) - Math.max(a.x.left, c.x.left), oy = Math.min(a.x.bottom, c.x.bottom) - Math.max(a.x.top, c.x.top);
    // line boxes include leading, so only count a real overlap of the glyphs
    if (ox > 3 && oy > 0.4 * Math.min(a.x.height, c.x.height)) bad.push(`overlaps: "${a.t.slice(0, 30)}" / "${c.t.slice(0, 30)}"`);
  }
  return [...new Set(bad)];
};

async function overflow(browser) {
  stepUp(USERS.x[0], true);
  for (const [vw, vh] of [[1400, 900], [1024, 800], [390, 844]]) {
    const { ctx, page } = await login(browser, 'x', { viewport: { width: vw, height: vh } });
    for (const h of ['#/', '#/update', '#/commands', '#/raiders', '#/raider-appeal', ...PAGES.map((p) => `#/${G}/${p}`)]) {
      await page.goto(`${base}/${h}`);
      await settle(page);
      // open collapsed parts so their text is measured too; a popup menu (a row's menu) opens one at a time
      // for a person, so all of them open at once only cover each other
      await page.evaluate(() => document.querySelectorAll('main details:not(.ico):not(.rowmenu):not(.menu):not(header details)').forEach((d) => (d.open = true)));
      await settle(page);
      const bad = await page.evaluate(findOverflow);
      // Every info card opens on focus and stays inside the page area and the screen.
      const tips = page.locator('main .tip');
      for (let i = 0, n = await tips.count(); i < n; i++) {
        const t = tips.nth(i);
        if (!(await t.isVisible().catch(() => false))) continue;
        await t.focus();
        await settle(page);
        const r = await t.evaluate((e) => { const b = e.querySelector('.bubble').getBoundingClientRect(), m = e.closest('main').getBoundingClientRect(); return { ok: +getComputedStyle(e.querySelector('.bubble')).opacity > 0.9 && b.left >= m.left - 1 && b.right <= Math.min(m.right, innerWidth) + 1 && b.top >= 0, text: e.textContent.trim().slice(0, 30) }; });
        if (!r.ok) bad.push(`info card off the page or not shown: "${r.text}"`);
      }
      if (bad.length) {
        fail('overflow', `${vw}px ${h}: ${bad.slice(0, 8).join(' | ')}${bad.length > 8 ? ` (+${bad.length - 8})` : ''}`);
        await page.screenshot({ path: `${out}/overflow_${vw}_${h.replace(/\W+/g, '_')}.png`, fullPage: true });
      }
    }
    // Once more with a pending change: a channel marked deleted, with the push bar shown.
    const cs = `#/${G}/channel_setup`;
    if (PAGES.includes('channel_setup')) {
      await page.goto(`${base}/${cs}`);
      await settle(page);
      const row = page.locator('main .cs .tr:not(.cat):has(.rowmenu)').first();
      await row.locator('summary').click().catch(() => {});
      await page.locator('main .cs .rowmenu[open] button', { hasText: 'Delete' }).click().catch(() => {});
      await settle(page);
      const bad = await page.evaluate(findOverflow);
      if (!(await page.locator('main .cs .tr.del').count())) bad.push('no row could be marked deleted');
      if (bad.length) {
        fail('overflow', `${vw}px ${cs} with a pending change: ${bad.slice(0, 8).join(' | ')}${bad.length > 8 ? ` (+${bad.length - 8})` : ''}`);
        await page.screenshot({ path: `${out}/overflow_${vw}_pending.png`, fullPage: true });
      }
      // Undo, so the next width starts from the same server.
      await page.locator('main .cs .tr.del button[aria-label="undo delete"]').click().catch(() => {});
      await settle(page);
    }
    await ctx.close();
  }
}

// A verified proof (the copy of a member's message) is removed only by an owner, EO or TA. Staff
// with the Cases permit remove what staff added, and nobody changes a case about themselves.
async function proofs(browser) {
  // The matrix changes permits and ends on a rollback; the fixture people are listed again here.
  execSync(`psql "${db}" -q -f tests/e2e/levels.sql`);
  sql(`insert into cases (guild_id, case_no, kind, user_id, mod_id) values (${G}, 900001, 'warn', 42, 1), (${G}, 900002, 'warn', ${USERS.cases[0]}, 1); insert into case_proofs (id, guild_id, case_no, kind, body, verified, added_by) values (900001, ${G}, 900001, 'text', 'e2e', true, 1), (900002, ${G}, 900001, 'text', 'e2e', false, 1)`);
  const { ctx, page } = await login(browser, 'cases');
  for (const [path, body, want] of [['900001/proofs/900001/delete', {}, 403], ['900001/proofs/900002/delete', {}, 200], ['900002', { reason: 'x', active: true }, 403]]) {
    const r = await call(page, 'POST', `/api/guilds/${G}/cases/${path}`, body);
    if (r.s !== want) fail('proofs', `Cases permit POST cases/${path} -> ${r.s} (expected ${want}) ${r.t}`);
  }
  await ctx.close();
  sql(`delete from cases where guild_id = ${G} and case_no >= 900001`);
}

// One Fix all press per level on the Overview: it says what it did, and no fix is refused.
async function fixall(browser) {
  for (const code of ['ta', 'x']) {
    execSync(`psql "${db}" -q -f tests/e2e/levels.sql`);
    // The matrix starts panic mode and locks; with no bot their jobs and lock rows stay, and Brim
    // counts as protecting (`protect::why`), which refuses every Fix.
    sql(`delete from scheduled_jobs where guild_id = ${G} and kind in ('panic_start', 'panic_end', 'nuke_revert', 'backup_load', 'lock', 'raid_end', 'voice_raid_end'); delete from lock_snapshots where guild_id = ${G}; delete from nuke_incidents where guild_id = ${G}`);
    // Fix all shows only once the wizard has run.
    sql(`insert into guild_setup_done (guild_id, done_by) values (${G}, ${USERS.x[0]}) on conflict do nothing`);
    const { ctx, page } = await login(browser, code);
    stepUp(USERS[code][0], true);
    await page.goto(`${base}/#/${G}/overview`);
    const all = page.locator('.fixall button.go');
    if (!(await all.first().waitFor({ timeout: 20000 }).then(() => true, () => false))) {
      note('fixall', `${code}: Overview offers no Fix all (nothing to fix)`);
      await ctx.close();
      continue;
    }
    await all.first().click();
    await page.locator('.card.ask button:text-is("Fix all")').click({ timeout: 5000 }).catch(() => fail('fixall', `${code}: no confirm for Fix all`));
    // A Fix of verification waits for the button. No bot runs here, so the test says that it is posted.
    const done = page.locator('text=/Done\\. \\d+ issues? ha(s|ve) been fixed/').first();
    let said = false;
    for (let i = 0; i < 80 && !said; i += 1) {
      said = await shows(done, 750);
      if (!said) sql(`update config_handled h set verify_panel = (config->'verification'->>'channel')::bigint from (select config from guild_config where guild_id = ${G} order by version desc limit 1) c where h.guild_id = ${G} and h.verify_panel = 0`);
    }
    await settle(page);
    const body = await page.evaluate(() => document.body.innerText);
    if (!said) fail('fixall', `${code}: Fix all gave no "Done" message`);
    if (/These failed/.test(body)) fail('fixall', `${code}: ${body.match(/These failed[^\n]*/)[0]} [${page.writes.filter((w) => w.s >= 400).map((w) => `${w.s} ${w.url} ${w.body}`).join(' | ')}]`);
    // No bot runs here, so rows that need its work stay listed: only a refusal fails here.
    await ctx.close();
  }
}

(async () => {
  const browser = await chromium.launch();
  for (const [n, f] of Object.entries({ matrix, proofs, fixall, pages, owner, extras, contrast, overflow })) {
    if (!only.includes(n)) continue;
    console.log(`== ${n}`);
    try { await f(browser); } catch (e) { fail(n, `crashed: ${e.stack.split('\n').slice(0, 3).join(' ')}`); }
  }
  await browser.close();
  fs.writeFileSync(`${out}/result.txt`, [...fails.map((f) => `FAIL ${f}`), ...notes.map((n) => `NOTE ${n}`)].join('\n'));
  console.log(`${fails.length} FAIL, ${notes.length} NOTE`);
  process.exit(fails.length ? 1 : 0);
})();
