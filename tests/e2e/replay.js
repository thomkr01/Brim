// A page that reads live data again (a poll, a new step) changes only what changed: nothing in it fades
// in again, and a loading sign keeps its pace. The Update page reads the run every second; here its
// answers are made by the test, with a new step in the middle. The check is in the page: every part
// that gets an entry fade (`motion::enter`, classes mv-a and mv-b) or starts an entry animation is
// noted, and every running loading dot must be at the clock's place in its round
// (common.rs `keep_pace`). A dot drawn again from the start of its round is out of step.
// Then every other page that reads its data again (READS) is watched the same way: by a timer, when the
// window comes back, after a save and with the Refresh button. tools/e2e-lint.mjs fails when a timer of the web app is not
// in that list.
const { chromium } = require('playwright');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const { context, settle, until } = require('./settle');
const { watch, blinks } = require('./motion');

// The entry animations of style.css: a part that plays one of these comes into the page.
const ENTRY = ['enter', 'fade', 'slide-in', 'slide-back', 'pop', 'bar-in'];

const psql = (q) => require('child_process').execSync(`psql "${process.env.DATABASE_URL}" -qAtc "${q}"`).toString().trim();
const now = () => Math.floor(Date.now() / 1000);
// How long Discord makes the setup wait: one moment, as in a real answer.
const WAIT = now() + 300;
// A press that leaves the scroll place alone (the click of the test tool scrolls to the button).
const press = (button) => button.first().evaluate((b) => b.click());
// The names of new members come later than the list that holds them.
const slowNames = (p) => p.route((u) => u.pathname.endsWith('/members'), async (r) => { await sleep(500); await r.continue(); });
// Each read of data that the page shows already: the page, the request it repeats, the answer the test makes of the
// real one (`n` counts the answers), and how many answers it waits for. `act` starts a read that no timer starts.
const READS = {
  'the push of Channel Setup': { at: 'channel_setup', path: '/channel-setup', times: 3,
    answer: (j, n) => ({ ...j, push: { running: true, phase: 'pushing', done: n, total: 9, queued: 0 } }) },
  'Channel Setup when the window comes back': { at: 'channel_setup', path: '/channel-setup', times: 1, act: (p) => p.evaluate(() => window.dispatchEvent(new Event('focus'))) },
  'the changes of Edit in Discord': { at: 'channel_setup', path: '/discord-edit', times: 1,
    answer: (j, n) => ({ ...j, mode: { ...j.mode, state: 'on', started_by: j.you, left: 1500 - n, ends: now() + 1500 }, changes: Array.from({ length: n }, (_, i) => ({ what: 'renamed', id: String(100 + i), name: `channel ${i}`, was: 'x' })) }) },
  'the run of Give a role': { at: 'channel_setup', path: '/give-role', times: 2, before: (p) => p.locator('.cs-tabs button', { hasText: 'Roles' }).click(),
    answer: (j, n) => ({ ...j, run: { state: 'running', role: '1', done: n * 10, total: 100, changed: n } }) },
  'the run of a layout file': { at: 'backups', path: '/layout-file/state', times: 2, answer: (_, n) => ({ state: 'running', done: n, total: 9, step: `Roles ${n}` }) },
  'the run of the setup': { at: 'wizard', path: '/wizard/auto-setup', times: 4,
    answer: (_, n) => { const names = ['Roles', 'Logs', 'Staff channels', 'Information', 'Quarantine'], step = Math.min(4, Math.floor(n / 2)); return { state: 'running', step, names, steps: names.slice(0, step).map((name) => ({ step: name, ok: true, note: null })), note: null, stopping: false, wait_until: n > 2 ? WAIT : null, on: [], left: [] }; } },
  // One answer for the run and the check: the entry above leaves a run in the storage that these pages share.
  'the check before the setup': { at: 'wizard', path: '/wizard/auto-setup', times: 1, before: (p) => press(p.locator('button.setup-way', { hasText: '1-click' })),
    answer: () => ({ state: 'none', blocks: [{ kind: 'place', text: 'Two roles are above the role of Brim.', fix: 'Drag the role of Brim to the top.', url: null, may_skip: true }] }) },
  'the state of the feeds': { at: 'feeds', path: '/feeds', times: 1,
    answer: (j, n) => ({ ...j, feeds: [1, 2, 3].map((id) => ({ id, kind: 'rss', name: `Feed ${id}`, source_name: `Feed ${id}`, target: `https://example.org/${id}`, channel: '1', on: true, events: [], asked: n < 2 ? 'check' : null })) }) },
  'the score of the Overview': { at: 'overview', path: '/score', times: 2, answer: (j) => ({ ...j, fresh: false }) },
  'the locks after a press': { at: 'lockdown', path: '/lockdown', times: 2, act: (p) => press(p.locator('.lockrow button.danger').last()), answer: (j) => j },
  'the backups after a press': { at: 'backups', path: '/backups', times: 1, before: slowNames, act: (p) => press(p.locator('main .row:has(h2:text-is("Backups")) button')),
    answer: (_, n) => (n > 1 ? [3, 2, 1] : [2, 1]).map((id) => ({ id, code: `c${id}`, by: `90000000000000000${id}`, at: 1790000000 + id, roles: 3, channels: 4 })) },
  'the giveaways after a press': { at: 'giveaways', path: '/giveaways', times: 2,
    before: (p) => press(p.locator('li.card button', { hasText: 'Reroll' })), act: (p) => press(p.locator('.card.ask button', { hasText: 'Reroll' })),
    answer: (j, n) => ({ ...j, giveaways: [{ id: 1, status: 'ended', prize: 'Prize', channel: '1', winners: 1, entries: 3, ended_at: 1790000000, winner_ids: [n > 2 ? '900000000000000002' : '900000000000000001'], replaced: [], claims: [], extras: {} }] }) },
  'the members in quarantine': { at: 'quarantine', path: '/quarantined', times: 1,
    answer: (_, n) => [2, 1].slice(n > 1 ? 1 : 0).map((id) => ({ user_id: `90000000000000000${id}`, since: '2026-11-20', on_join: false, case_no: id, reason: 'Spam', releasing: id === 2 })) },
  // A table: a name that comes into it later changes the width of its columns.
  'a table with a new member': { at: 'tickets/cases', path: '/tickets/cases', times: 1, before: slowNames, act: (p) => press(p.locator('main .chips button', { hasText: 'Open' })),
    answer: (_, n) => ({ more: false, rows: (n > 1 ? [3, 2, 1] : [2, 1]).map((id) => ({ id, number: id, user: `90000000000000000${id}`, claimed_by: '200000000000000001', panel: 'Help', priority: 'normal', last_activity_at: 1790000000 })) }) },
  // The answer that brings the new note holds a member whose name the page has to look up.
  'a list with a new member after a save': { at: 'notes', path: '/notes', times: 1,
    before: slowNames,
    act: (p) => press(p.locator('main .card button', { hasText: 'Save' })),
    answer: (_, n) => (n > 1 ? [4, 3, 2, 1] : [2, 1]).map((id) => ({ id, user_id: `90000000000000000${id}`, author_id: '200000000000000001', text: `Note ${id}`, at: '2026-11-20', edits: [] })) },
  'a save with a working sign on its button': { at: () => `embeds/${psql("insert into embeds (guild_id, name, updated_by, saved_at, message) values (100000000000000001, 'steady', 200000000000000001, now(), jsonb_build_object('content', 'Hello')) returning id")}`,
    path: '/tag', times: 1, before: async (p) => { await p.locator('.tabs button', { hasText: 'Automation' }).click(); await settle(p); await p.locator('#mbtag').fill('steady'); },
    act: (p) => press(p.locator('button', { hasText: 'Save tag' })) },
  // The line of the ticket comes into the open response without drawing it again.
  'the ticket of a response': { at: () => {
      psql("with f as (insert into forms (guild_id, kind, name, body, created_by, next_number) values (100000000000000001, 'application', 'steady', '{}', 200000000000000001, 2) returning id) insert into form_responses (form_id, guild_id, number, user_id, status, answers, via) select id, 100000000000000001, 1, 900000000000000001, 'open', '{}', 'web' from f");
      return 'forms';
    }, path: '/responses', times: 1,
    before: async (p) => { await press(p.locator('li.card', { hasText: 'steady' }).locator('button', { hasText: 'Responses' })); await settle(p); await press(p.locator('tr.click')); },
    act: (p) => press(p.locator('button', { hasText: 'Open ticket' })),
    answer: (j, n) => ({ ...j, tickets: { enabled: true }, responses: (j.responses || []).map((r) => (n > 1 ? { ...r, ticket: 1 } : r)) }) },
  'the Refresh button': { at: 'overview', path: '/score', times: 1, act: (p) => press(p.locator('button.refresh:visible')) },
};

// Opens the page of one read, waits for its answers and gives what blinked, faded in or moved meanwhile.
const follow = async (ctx, guild, name, { at, path, times, answer, before, act }) => {
  const page = await ctx.newPage(), failed = [];
  let n = 0;
  await page.route((u) => u.pathname.startsWith(`/api/guilds/${guild}/`) && u.pathname.includes(path), async (r) => {
    if (r.request().method() !== 'GET' && answer) return r.fulfill({ json: {} });
    n += 1;
    if (!answer) return r.continue();
    const real = await r.fetch();
    await r.fulfill({ json: answer(await real.json().catch(() => ({})), n) });
  });
  await page.goto(`${base}/#/${guild}/${typeof at === 'function' ? at() : at}`);
  await page.waitForSelector('main:not([data-load]) .head, main:not([data-load]) .setup', { timeout: 15000 });
  await settle(page);
  if (before) await before(page);
  await settle(page);
  await page.evaluate(() => window.scrollTo(0, 300));
  await settle(page);
  const top = await page.evaluate(() => window.scrollY);
  await watch(page);
  const from = n;
  if (act) await act(page);
  if ((await until(() => n - from, (k) => k >= times, 14000)) < times) failed.push(`replay: ${name}: the page did not read again`);
  await settle(page);
  const saw = await blinks(page);
  if (saw.length) failed.push(`replay: ${name}: ${saw.length} parts blinked or faded in again: ${saw.slice(0, 5).join('; ')}`);
  const moved = Math.abs((await page.evaluate(() => window.scrollY)) - top);
  if (moved > 2) failed.push(`replay: ${name}: the page moved by ${moved} px`);
  await page.close();
  return failed;
};

(async () => {
  const browser = await chromium.launch();
  const ctx = await context(browser, { viewport: { width: 1280, height: 900 } });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  const failed = [];
  await page.goto(`${base}/auth/callback?code=x&state=s`);
  const a = 'a'.repeat(40), b = 'b'.repeat(40);
  // The Update page itself is followed below.
  // replay: the Update page
  const state = { began: Date.now(), step: 1, status: 'running' };
  await page.route('**/api/update', (r) => {
    const elapsed = Math.floor((Date.now() - state.began) / 1000);
    r.fulfill({ json: { current: a, latest: { sha: b, title: 'x' }, newer: true, updater: true, estimate: [2, 60, 10, 10, 20], changes: [], more: 0,
      builds: [{ sha: b, version: 'v1.1.0', at: '2026-11-21T18:00:00Z' }, { sha: a, version: 'v1.0.0', at: '2026-11-20T18:00:00Z' }],
      run: { status: state.status, step: state.step, step_times: [2, 5, 3].slice(0, state.step), step_elapsed: elapsed, to_sha: b, error: null } } });
  });
  await page.addInitScript((entry) => {
    document.addEventListener('DOMContentLoaded', () => {
      window.__replays = [];
      const name = (e) => `${e.tagName.toLowerCase()}${e.className && typeof e.className === 'string' ? '.' + e.className.trim().split(/\s+/).join('.') : ''}`;
      new MutationObserver((recs) => {
        for (const r of recs) {
          const was = (r.oldValue || '').split(/\s+/);
          const now = r.target.classList;
          for (const c of ['mv-a', 'mv-b']) if (now.contains(c) && !was.includes(c)) window.__replays.push(`fade in of ${name(r.target)}`);
        }
      }).observe(document.body, { subtree: true, attributes: true, attributeFilter: ['class'], attributeOldValue: true });
      document.addEventListener('animationstart', (e) => {
        if (entry.includes(e.animationName)) window.__replays.push(`${e.animationName} on ${name(e.target)}`);
      }, true);
    });
  }, ENTRY);
  // A new document, so the recorder above is in it from the start.
  await page.goto(`${base}/#/update`);
  await page.reload();
  await page.waitForSelector('.upd .working .dots', { timeout: 8000 }).catch(() => failed.push('replay: the running update shows no Updating sign'));
  await settle(page);
  // The first load fades in (a part that held only the loading line went); then nothing may fade in again.
  const first = await page.evaluate(() => window.__replays.splice(0).length);
  if (!first) failed.push('replay: the Update page showed at once on its first load, with no fade');
  // Three poll answers with the same step, then a new step and three more.
  await sleep(3200);
  state.step = 2; state.began = Date.now();
  await sleep(3200);
  await settle(page);
  const replays = await page.evaluate(() => window.__replays);
  if (replays.length) failed.push(`replay: a refresh played an entry animation again: ${[...new Set(replays)].slice(0, 5).join('; ')}`);
  // Each loading dot is at the clock's place in its 2.4 s round (100 ms room).
  const off = await page.evaluate(() => document.getAnimations()
    .filter((x) => /^dot[1-4]$/.test(x.animationName) && x.playState === 'running')
    .map((x) => {
      const round = 2400, at = (x.currentTime - x.effect.getTiming().delay) % round, clock = Date.now() % round;
      const d = Math.abs(at - clock);
      return Math.min(d, round - d);
    })
    .filter((d) => d > 100));
  if (off.length) failed.push(`replay: ${off.length} loading dots started their round again (off the clock by ${Math.round(Math.max(...off))} ms)`);
  // When the run ends, the page shows its end state in place too.
  await watch(page);
  state.status = 'done';
  await page.waitForFunction(() => !document.querySelector('main .working'), null, { timeout: 8000 }).catch(() => failed.push('replay: the Update page did not show the end of the run'));
  await settle(page);
  const ended = await blinks(page);
  if (ended.length) failed.push(`replay: the end of an update: ${ended.length} parts blinked or faded in again: ${ended.slice(0, 5).join('; ')}`);
  await page.goto(`${base}/#/`);
  const guild = (await page.waitForSelector('a.gcard').then((c) => c.getAttribute('href'))).split('/')[1];
  // A few pages at a time: a read waits for its timer, and more pages at once only slow each other down.
  const left = Object.entries(READS);
  await Promise.all([0, 1, 2, 3].map(async () => {
    for (let next = left.shift(); next; next = left.shift()) failed.push(...await follow(ctx, guild, ...next).catch((e) => [`replay: ${next[0]}: ${e.message.split('\n')[0]}`]));
  }));
  psql("delete from embeds where name = 'steady'");
  psql("delete from forms where name = 'steady'");
  await browser.close();
  if (failed.length) { console.log('replay.js FAILED:\n' + failed.join('\n')); process.exit(1); }
  console.log('replay.js ok');
})();
