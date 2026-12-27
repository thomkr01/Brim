// The setup wizard from the start to its result, in a real browser. The settings come from the real
// dashboard; the run on the server is played by the test, so each state of it (a block, a wait, a
// failed step, a stop) shows when the test wants it. It needs the access levels of levels.sql, so run.sh
// runs it on the database that has them; `node tests/e2e/setup.js` runs it alone. The real run is followed by deep.js.
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const { context, settle, shows, gone, until } = require('./settle');
const { record, frames, watch, blinks } = require('./motion');
const psql = (q) => require('child_process').execSync('psql "$DATABASE_URL" -qAt', { input: q }).toString().trim();

const NAMES = ['Roles', 'Logs', 'Staff channels', 'Information', 'Verification channel', 'Quarantine', 'Member-only channels'];
const RAW = /\{"|code\b.{0,3}\d{5}|"message"/;

// What the setup page reads of a server. LIVE: the test server itself, which no test changes. SAVED: what
// an earlier test may have saved, so the test answers it and runs the same alone and after the others.
// tools/e2e-lint.mjs fails when the code of the page reads something that has no answer here.
const LIVE = ['access', 'discord', 'schema'];
const SAVED = {
  rescue: { has_key: false, expired: false, no_code: false, opens_at: null, paused_owner: null },
  'staff-role': { on: false, role: null, made: false, alive: false, members: 0, warned: false, can_change: true },
  'enforce-permits': { count: 0, members: [], more: false },
};

// One server's run, shared by every window of a test: what the checks answer and what the page sent.
const server = (more = {}) => ({ state: 'none', step: 0, blocks: [], left: [], on: ['verification', 'antinuke', 'automod', 'catch'], loose: 0, refuse: null, sent: [], saves: [], checks: 0, wait: null, giving: null, stopping: false, note: null, config: {}, version: 0, conflicts: 0, weaker: [], asked: [], members: null, roles: null, began: null, lame: null, web: false, real: false, saved: {}, ...more });
const answer = (s) => ({ names: NAMES, state: s.state, step: s.step, steps: NAMES.slice(0, s.state === 'done' ? 7 : s.step).map((step) => ({ step, ok: true, note: null })), note: s.note, stopping: s.stopping, wait_until: s.wait, giving: s.giving, on: s.on, left: s.left, began: s.began });
const play = async (page, gid, s) => {
  await page.route((u) => u.pathname.startsWith(`/api/guilds/${gid}/`), async (r) => {
    const q = r.request(), what = new URL(q.url()).pathname.split(`/${gid}/`)[1];
    if (q.method() !== 'GET' && !what.startsWith('wizard/auto-setup')) s.saves.push(`${q.method()} ${what}`);
    // A save without a run: the real server takes or refuses it, and says what is on after it.
    if (s.real && (q.method() !== 'GET' || what === 'config' || what === 'wizard/on') && what !== 'wizard/auto-setup') return r.continue();
    if (what === 'wizard/auto-setup/check') { s.checks += 1; s.asked.push(q.method() === 'POST' ? q.postDataJSON() : null); const json = { blocks: s.blocks, says: s.says || [], weaker: Array.isArray(s.weaker) ? s.weaker : [] }; if (s.lame) await s.lame; return s.refuse === 'check' ? r.fulfill({ status: 502, json: { error: 'Discord did not answer.' } }) : r.fulfill({ json }).catch(() => {}); }
    if (what === 'wizard/auto-setup/stop') { s.stopping = true; return r.fulfill({ json: { ok: true } }); }
    if (what === 'wizard/discord-settings') return s.weaker === 'fails' ? r.fulfill({ status: 502, json: { error: 'Discord did not answer.' } }) : r.fulfill({ json: { weaker: s.weaker } });
    // A server where nothing was set up yet, whatever the tests before this one saved.
    if (what === 'config' && q.method() === 'GET') { const real = await r.fetch(), j = await real.json(); return r.fulfill({ json: { ...j, config: s.config, version: s.version } }); }
    if (what === 'discord' && (s.members || s.roles)) { const j = await (await r.fetch()).json(); return r.fulfill({ json: { ...j, members: s.members ?? j.members, roles: [...(s.roles || []), ...j.roles] } }); }
    if (what === 'schema' && s.web) {
      // As on a Brim with captcha keys.
      const j = await (await r.fetch()).json(), mode = j.find((x) => x.name === 'verification').fields.find((f) => f.path === 'mode');
      if (!mode.options.includes('Web')) mode.options.push('Web');
      return r.fulfill({ json: j });
    }
    if (what !== 'wizard/auto-setup') {
      const saved = { ...SAVED, ...s.saved }[what];
      if (saved && q.method() === 'GET') return r.fulfill({ json: saved });
      if (q.method() === 'GET' && !LIVE.includes(what) && q.frame().url().endsWith('/wizard')) page.errs.push(`the page reads ${what}, and the test has no answer for it (SAVED)`);
      return r.continue();
    }
    if (q.method() === 'GET') return r.fulfill({ json: answer(s) });
    const body = q.postDataJSON();
    s.sent.push(body);
    if (s.conflicts) { s.conflicts -= 1; s.version += 1; Object.assign(s.config, s.theirs); return r.fulfill({ status: 409, json: { error: 'config changed, reload' } }); }
    if (s.refuse) return r.fulfill({ status: 403, json: { error: s.refuse } });
    if (s.loose && body.move_loose === null) return r.fulfill({ json: { ask_loose: s.loose } });
    Object.assign(s, { state: 'running', step: 0, stopping: false, began: `run ${s.sent.length}`, ...s.next });
    return r.fulfill({ json: { started: true, began: s.began } });
  });
};

const run = async (browser, gid, { shots, only } = {}) => {
  const failed = [];
  const login = async (code = 'x', opts = {}) => {
    const ctx = await context(browser, { viewport: { width: 1280, height: 900 }, ...opts });
    await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
    const page = await ctx.newPage();
    page.errs = [];
    page.on('pageerror', (e) => page.errs.push(e.message));
    await page.goto(`${base}/auth/callback?code=${code}&state=s`);
    return page;
  };
  const open = async (page, s, draft) => {
    await play(page, gid, s);
    await page.evaluate(([g, d]) => (d ? localStorage.setItem(`setup:${g}`, JSON.stringify(d)) : localStorage.removeItem(`setup:${g}`)), [gid, draft]);
    await page.goto(`${base}/#/${gid}/wizard`);
    await page.waitForSelector('.setup h1', { timeout: 10000 });
    await settle(page);
  };
  const h1 = (page) => page.locator('.setup h1').innerText();
  const head = async (page, want, what) => {
    const v = await until(() => h1(page).catch(() => ''), (t) => want.test(t), 8000);
    if (!want.test(v)) failed.push(`setup: ${what}: the headline is "${v}"`);
  };
  const button = (page, name) => page.locator('.setup button', { hasText: name });
  const modal = (page, name) => page.locator('.modal button', { hasText: name }).click({ timeout: 5000 });
  // The answers of the person: dangerous roles (only while that protection is off), then the channels.
  const agree = async (page, ms = 1500) => {
    if (await shows(page.locator('.modal button', { hasText: 'Turn on and continue' }), ms)) await modal(page, 'Turn on and continue');
    await modal(page, 'Create Channels');
  };
  const shot = async (page, name) => { if (shots) { await settle(page); await page.screenshot({ path: `${shots}/${name}.png`, fullPage: true }); } };
  const part = async (name, f) => {
    if (only && !name.includes(only)) return;
    const pages = [];
    try {
      await f(async (...a) => { const p = await login(...a); pages.push(p); return p; });
    } catch (e) { failed.push(`setup: ${name}: ${e.message.split('\n')[0]}`); }
    for (const p of pages) { if (p.errs.length) failed.push(`setup: ${name}: ${p.errs.join(' | ')}`); await p.unrouteAll({ behavior: 'ignoreErrors' }); await p.context().close(); }
  };

  await part('1-click', async (person) => {
    const s = server(), page = await person();
    await open(page, s);
    await button(page, '1-click setup').click();
    await agree(page);
    await head(page, /^Setting up /, 'after the start');
    const b = s.sent[0] || {};
    if (s.sent.length !== 1) failed.push(`setup: 1-click sent ${s.sent.length} starts`);
    for (const k of ['set', 'discord', 'chosen', 'skip_above', 'expected_version']) if (!(k in b)) failed.push(`setup: the start has no "${k}"`);
    if (!(b.set || []).some(([p]) => p === 'verification.enabled' || p === 'verification')) failed.push(`setup: the start does not turn verification on: ${JSON.stringify(b.set).slice(0, 200)}`);
    // The check gets the same choices as the start, so what stops one stops the other.
    const same = (x) => JSON.stringify({ ...x, expected_version: 0, skip_above: false });
    if (!s.asked[0]?.set || same(s.asked[0]) !== same(b)) failed.push(`setup: the check was asked about ${JSON.stringify(s.asked[0]).slice(0, 200)}`);
    await settle(page);
    s.step = 3;
    await page.waitForFunction(() => document.querySelectorAll('.setup-run li.ok').length === 3, null, { timeout: 8000 });
    await settle(page);
    // From here to the result nothing leaves the page, comes back or fades in, and the page is never empty.
    await watch(page);
    await record(page, () => { const e = document.querySelector('.setup'); return [e ? Number(getComputedStyle(e).opacity) * e.innerText.trim().length : 0]; });
    s.step = 5;
    await page.waitForFunction(() => document.querySelectorAll('.setup-run li.ok').length === 5, null, { timeout: 8000 });
    s.state = 'done';
    await head(page, / is protected$/, 'a run that did all');
    await settle(page);
    const saw = (await blinks(page)).filter((x) => !/Working/.test(x));
    if (saw.length) failed.push(`setup: the end of a run: ${saw.slice(0, 5).join('; ')}`);
    const empty = (await frames(page)).filter((f) => f[1] < 1);
    if (empty.length) failed.push(`setup: the page was empty for ${empty.length} frames at the end of a run`);
    const chips = await page.locator('.setup-chips .chip').allInnerTexts();
    if (chips.join() !== 'Verification,Anti Nuke,Auto Mod,Golden channel') failed.push(`setup: the result names ${chips.join()}`);
    if (s.saves.length) failed.push(`setup: the page saved beside the run: ${s.saves.join()}`);
    await shot(page, 'result');
    await button(page, 'Next: rescue key').click();
    await head(page, /rescue key/, 'after the result');
    await shot(page, 'rescue');
    // A reload comes back to this step, also when someone else starts a setup meanwhile.
    s.state = 'running';
    await page.reload();
    await head(page, /rescue key/, 'the rescue step after a reload');
    await settle(page);
    await head(page, /rescue key/, 'the rescue step while another setup runs');
    s.state = 'done';
    await page.locator('.setup a.btn', { hasText: 'Skip for now' }).click();
    await page.waitForFunction(() => location.hash.endsWith('/overview') && !document.querySelector('.setup'), null, { timeout: 8000 });
    if (await page.evaluate((g) => localStorage.getItem(`setup:${g}`), gid)) failed.push('setup: a finished setup left its draft in the browser');
  });

  await part('a server with a rescue key', async (person) => {
    const page = await person('x');
    await open(page, server({ state: 'done', saved: { rescue: { ...SAVED.rescue, has_key: true } } }), { screen: 7, set: [] });
    await head(page, /rescue key/, 'the rescue step with a key');
    if (!(await shows(page.locator('.setup a.btn', { hasText: 'Finish' })))) failed.push('setup: a server with a rescue key has no Finish');
    if (!(await gone(page.locator('.setup a.btn', { hasText: 'Skip for now' })))) failed.push('setup: a server with a rescue key is asked to skip it');
  });

  await part('a block', async (person) => {
    const s = server({ blocks: [
      { kind: 'place', text: 'Two roles are above Brim’s role, so Brim cannot manage them.', fix: 'In Server Settings, Roles, drag Brim’s role to the top.', url: null, may_skip: true },
      { kind: 'permissions', text: 'Brim has no permission to manage roles and channels.', fix: 'Add Brim again and leave every permission ticked.', url: 'https://discord.com/oauth2/authorize?client_id=1', may_skip: false }] });
    const page = await person();
    await open(page, s);
    await button(page, '1-click setup').click();
    await head(page, /^One thing to do first$/, 'a block');
    await settle(page);
    // The one that must be solved comes first, alone, with its link and no way past it.
    const text = await page.locator('.setup').innerText();
    if (!text.includes('no permission') || text.includes('above Brim')) failed.push(`setup: a block shows "${text.replace(/\s+/g, ' ').slice(0, 200)}"`);
    if ((await page.locator('.setup a.btn').getAttribute('href')) !== 'https://discord.com/oauth2/authorize?client_id=1') failed.push('setup: the block has no button to Discord');
    if (await button(page, 'Set up anyway').count()) failed.push('setup: a block that must be solved can be skipped');
    await shot(page, 'block_permissions');
    // Solved in Discord: the page finds it by itself.
    s.blocks = s.blocks.slice(0, 1);
    if (!(await shows(page.locator('.setup-block', { hasText: 'above Brim' }), 15000))) failed.push('setup: the block screen does not look again by itself');
    await settle(page);
    await shot(page, 'block_place');
    await button(page, 'Set up anyway').click();
    await agree(page);
    await head(page, /^Setting up /, 'after "Set up anyway"');
    if (s.sent[0]?.skip_above !== true) failed.push('setup: "Set up anyway" does not send skip_above');
    s.state = 'done';
    await head(page, / is protected$/, 'after a skipped block');
  });

  await part('a block that goes', async (person) => {
    const s = server({ blocks: [{ kind: 'channels_full', text: 'The server has 500 channels, and Discord allows no more.', fix: 'Delete 8 channels.', url: null, may_skip: false }] });
    const page = await person();
    await open(page, s);
    await button(page, '1-click setup').click();
    await head(page, /^One thing/, 'a full server');
    s.blocks = [];
    await agree(page, 15000);
    await head(page, /^Setting up /, 'a solved block goes on by itself');
  });

  await part('a server with members', async (person) => {
    // What the check says that people lose stands in the question.
    const says = ['About 2,998 people who are here now get the role Member first, because your channels close to everyone without it. On a big server this takes longer.', 'What @everyone may do moves to the Member role, so a lockdown can stop members.', 'Members lose: Mention @everyone.', 'These roles can no longer mention @everyone: Gamer, Blue.'];
    const raises = ['verification_level', 'explicit_content_filter'];
    const s = server({ members: 3000, says, weaker: 'fails' }), page = await person();
    await open(page, s);
    // The first read of Discord's settings failed: it is read again before the start.
    s.weaker = raises;
    await button(page, '1-click setup').click();
    if (await shows(page.locator('.modal button', { hasText: 'Turn on and continue' }), 1500)) await modal(page, 'Turn on and continue');
    const ask = page.locator('.modal', { hasText: 'Create channels?' });
    if (!(await shows(ask.getByText(/2,998 people.*takes longer/)))) failed.push('setup: the question before the start says nothing about the members here');
    for (const x of [...says, 'the verification level goes to Medium and images from all members are scanned']) if (!(await ask.innerText()).includes(x)) failed.push(`setup: the question before the start does not say "${x}"`);
    await shot(page, 'question');
    await page.setViewportSize({ width: 390, height: 844 });
    await shot(page, 'phone_question');
    await page.setViewportSize({ width: 1280, height: 900 });
    await modal(page, 'Create Channels');
    await head(page, /^Setting up /, 'after the start');
    if (s.sent[0]?.discord !== true) failed.push('setup: Discord’s own settings are not sent');
    Object.assign(s, { step: 6, giving: { done: 120, total: 3000 } });
    if (!(await shows(page.locator('.setup [role=status]', { hasText: 'Giving the Member role: 120 of 3,000' }), 8000))) failed.push('setup: the page does not show how many members have the role');
    await shot(page, 'giving');
    // Why a run ended stands there whole.
    const note = 'Brim began protecting the server, so the setup stopped. What it made stays and is saved. Run it again when that is over.';
    Object.assign(s, { state: 'failed', giving: null, note });
    await head(page, /^Setup is not finished yet$/, 'a run that a protection ended');
    if (!(await shows(page.locator('.setup', { hasText: note })))) failed.push('setup: the result does not say why the run ended');
    await shot(page, 'failed');
  });

  await part('Website', async (person) => {
    const s = server({ web: true }), page = await person();
    await open(page, s);
    await button(page, 'Choose myself').click();
    await head(page, /join/, 'the first step');
    await page.locator('.setup-adv > summary').click();
    const pick = page.locator('.setup-adv select').filter({ has: page.locator('option[value="Web"]') });
    await pick.selectOption('Web');
    const action = page.locator('.setup-adv select').filter({ has: page.locator('option[value="Kick"]') });
    const is = (want, what) => until(() => action.first().inputValue(), (v) => v === want, 4000).then((v) => { if (v !== want) failed.push(`setup: ${what} has the Action ${v}`); });
    await is('Nothing', 'Website');
    await pick.selectOption('Captcha');
    await is('Kick', 'another way after Website');
    // The same when the page was opened again in between.
    await pick.selectOption('Web');
    await is('Nothing', 'Website');
    await settle(page);
    await page.reload();
    await head(page, /join/, 'the first step after a reload');
    await page.locator('.setup-adv > summary').click();
    await until(() => pick.inputValue(), (v) => v === 'Web', 4000);
    await pick.selectOption('Captcha');
    await is('Kick', 'another way after Website and a reload');
  });

  await part('a wait and a second person', async (person) => {
    const s = server({ state: 'running', step: 1, wait: Math.floor(Date.now() / 1000) + 40 });
    const [page, other] = [await person(), await person('ta')];
    await open(page, s);
    await open(other, s);
    for (const p of [page, other]) {
      await head(p, /^Setting up /, 'a run that goes on');
      if (!(await shows(p.locator('.setup [role=status]', { hasText: /Discord asked Brim to wait\. Setup goes on by itself in \d+ seconds/ })))) failed.push('setup: a wait for Discord is not named');
    }
    await shot(page, 'wait');
    // Closed while it goes on, opened again after its end: the result. A blank page closes the app, so
    // one load reads the ended run: a second load after a shown result starts at the first screen.
    await page.goto('about:blank');
    Object.assign(s, { state: 'done', step: 7, wait: null });
    // Only the Owner can turn some parts on, so for a Trusted Admin the server is not "protected".
    await head(other, / is set up$/, 'the result for a Trusted Admin');
    if (!(await shows(other.locator('.setup', { hasText: 'Only the Owner and Extra Owners can turn on Raider List, Anti Nuke, Panic mode and Backups.' })))) failed.push('setup: the result does not name what only the Owner can turn on');
    await page.goto(`${base}/#/${gid}/wizard`);
    await head(page, / is protected$/, 'a page opened again after the end');
  });

  await part('leaving with a change', async (person) => {
    const s = server({ real: true }), page = await person();
    // The settings are kept by version: a change for the test is the next one.
    const now = () => psql(`select config from guild_config where guild_id = ${gid} order by version desc limit 1`) || '{}';
    const put = (config) => psql(`insert into guild_config (guild_id, version, config) select ${gid}, coalesce(max(version), 0) + 1, '${config.replace(/'/g, "''")}' from guild_config where guild_id = ${gid}`);
    const raid = (on) => { const c = JSON.parse(now()); c.joinraid = { ...c.joinraid, enabled: on }; put(JSON.stringify(c)); };
    const saved = () => String(JSON.parse(now()).joinraid?.enabled);
    const before = now();
    raid(true);
    const card = page.locator('.setup .pickcard', { hasText: 'Join Raid' });
    const question = page.locator('.modal', { hasText: 'Unsaved changes' });
    const asks = async (how, leave) => {
      await leave();
      if (!(await shows(question.getByText('Join Raid goes off. Your server loses this protection.'), 3000))) { failed.push(`setup: ${how} asks nothing about Join Raid`); return false; }
      return true;
    };
    const off = async () => { await button(page, 'Choose myself').click(); await card.click(); };
    const close = () => page.locator('header .setup-close').click();
    await open(page, s);
    await off();
    for (const [how, leave] of [['Back in the browser', () => page.goBack()], ['Close setup', close], ['the logo', () => page.locator('header .logo').click()]]) {
      if (!(await asks(how, leave))) return;
      await shot(page, 'leave_question');
      await modal(page, 'Cancel');
      if (!(await gone(question))) failed.push('setup: Cancel left the question open');
      if (!page.url().endsWith('/wizard') || (await card.getAttribute('aria-pressed')) !== 'false') failed.push(`setup: Cancel after ${how} did not keep the setup as it was`);
    }
    // A reload keeps the choice and says that it is not saved.
    await page.reload();
    await head(page, /join/, 'the step after a reload');
    await settle(page);
    if (!(await shows(card.locator('.pickunsaved')))) failed.push('setup: a kept choice does not say that it is not saved');
    if (!(await page.locator('.setup-progress').innerText()).includes('Not saved yet')) failed.push('setup: a step with a kept choice does not say "Not saved yet"');
    await shot(page, 'not_saved');
    // Discard: the next visit shows what is on.
    if (!(await asks('Close setup after a reload', close))) return;
    await modal(page, 'Discard changes');
    await page.waitForFunction(() => !document.querySelector('.setup'), null, { timeout: 8000 });
    if (await page.evaluate((g) => (localStorage.getItem(`setup:${g}`) || '').includes('joinraid'), gid)) failed.push('setup: Discard changes kept the draft');
    await settle(page); // the Overview has all its answers before the setup opens again
    await page.goto(`${base}/#/${gid}/wizard`);
    await page.waitForSelector('.setup h1');
    await button(page, 'Choose myself').click();
    await settle(page);
    if ((await card.getAttribute('aria-pressed')) !== 'true') failed.push('setup: after Discard changes the card does not show what is on');
    // Turning a protection off keeps its 2FA code: without it nothing is saved and the person stays.
    await card.click();
    if (!(await asks('Close setup', close))) return;
    await modal(page, 'Save changes');
    const code = page.locator('.modal', { hasText: 'Confirm it' });
    if (!(await shows(code, 8000))) failed.push('setup: Save changes turns Join Raid off without the 2FA code');
    else await modal(page, 'Cancel');
    if (!page.url().endsWith('/wizard') || saved() !== 'true') failed.push('setup: a save with no 2FA code left the setup or saved');
    // Save changes saves the one part that was changed, and starts no setup.
    // Set up with the recommended values and off: turning it on asks no code.
    const c = JSON.parse(now());
    c.joinraid = { count: 10, span_ms: 10800000, suspicious_only: true, active_ms: 1800000, action: 'Ban', enabled: false, voice: { ...c.joinraid?.voice, enabled: false } };
    put(JSON.stringify(c));
    await page.reload();
    await head(page, /join/, 'the step after a reload');
    await settle(page);
    if ((await card.getAttribute('aria-pressed')) !== 'true') await card.click();
    else failed.push('setup: a part that is off shows as on');
    await close();
    if (!(await shows(question.getByText('Join Raid goes on.'), 3000))) return failed.push('setup: Close setup does not say that Join Raid goes on');
    s.saves.length = 0;
    await modal(page, 'Save changes');
    if (!(await shows(page.locator('.toast.saved', { hasText: 'Saved!' }), 8000))) failed.push('setup: Save changes shows no "Saved!"');
    await page.waitForFunction(() => !document.querySelector('.setup'), null, { timeout: 8000 }).catch(() => failed.push('setup: Save changes did not leave the setup'));
    if (s.saves.join() !== 'PUT config/joinraid' || s.sent.length) failed.push(`setup: Save changes sent ${s.saves.join() || 'nothing'} and ${s.sent.length} starts`);
    if (saved() !== 'true') failed.push('setup: Save changes did not turn Join Raid on');
    put(before);
  });

  await part('leaving a new server with no change', async (person) => {
    const page = await person();
    await open(page, server());
    await button(page, 'Choose myself').click();
    await page.locator('header .setup-close').click();
    await page.waitForFunction(() => !document.querySelector('.setup'), null, { timeout: 8000 }).catch(() => failed.push('setup: a new server with no change does not close'));
    if (await page.locator('.modal').count()) failed.push('setup: a new server with no change asks a question');
  });

  await part('a second tab', async (person) => {
    const s = server(), page = await person();
    await open(page, s);
    await button(page, 'Choose myself').click();
    await head(page, /join/, 'the first step');
    s.state = 'running';
    await head(page, /^Setting up /, 'a run that another tab started');
    await button(page, 'Stop').click();
    if (!(await shows(page.locator('.setup [role=status]', { hasText: 'Setup stops after this step' })))) failed.push('setup: Stop shows nothing');
    s.state = 'stopped';
    await head(page, /^Setup was stopped$/, 'a stopped run');
    if (!(await shows(button(page, 'Go on with setup')))) failed.push('setup: a stopped run has no way on');
    await shot(page, 'stopped');
  });

  await part('something left', async (person) => {
    const s = server({ left: [
      { step: 'Quarantine', text: 'The Quarantine role was not set on 2 channels.', action: { kind: 'again', label: 'Try again', url: null } },
      { step: 'Information', text: 'The category Text Channels is full.', action: { kind: 'again', label: 'Try again', url: null } },
      { step: 'Roles', text: 'Brim’s role is below 2 other roles.', action: { kind: 'overview', label: 'See it in the Overview', url: null } }] });
    const page = await person();
    await open(page, s);
    await button(page, '1-click setup').click();
    await agree(page);
    await head(page, /^Setting up /, 'after the start');
    s.state = 'done';
    await head(page, /^Setup is not finished yet$/, 'a run with something left');
    await settle(page);
    const text = await page.locator('.setup').innerText();
    if (/protected/.test(text) || RAW.test(text)) failed.push(`setup: a result with something left says "${text.replace(/\s+/g, ' ').slice(0, 300)}"`);
    if ((await page.locator('.setup-left > .card').count()) !== 2) failed.push('setup: things left with the same button are not together');
    await shot(page, 'left');
    // It stays for the next visit, and "Try again" starts again without the questions.
    await page.reload();
    await head(page, /^Setup is not finished yet$/, 'an unfinished result opened again');
    s.next = { left: [] };
    await button(page, 'Try again').click();
    await head(page, /^Setting up /, '"Try again"');
    s.state = 'done';
    await head(page, / is protected$/, 'the second try');
    if (s.sent.length !== 2) failed.push(`setup: "Try again" sent ${s.sent.length - 1} starts`);
  });

  await part('a run of another person', async (person) => {
    // Nobody answered the questions here, so "Try again" asks them, and only the first time.
    const again = [{ step: 'Roles', text: 'Discord did not answer.', action: { kind: 'again', label: 'Try again', url: null } }];
    const s = server({ state: 'done', began: 'theirs', left: again, says: ['Members lose: Mention @everyone.'], next: { left: again } }), page = await person();
    await open(page, s, { screen: 5, set: [] });
    await head(page, /^Setup is not finished yet$/, 'the result of another person');
    await button(page, 'Try again').click();
    if (await shows(page.locator('.modal button', { hasText: 'Turn on and continue' }), 3000)) await modal(page, 'Turn on and continue');
    if (!(await shows(page.locator('.modal', { hasText: 'Members lose: Mention @everyone.' })))) failed.push('setup: "Try again" after the run of another person shows no list of what changes');
    if (s.sent.length) failed.push('setup: "Try again" after the run of another person starts with no question');
    await modal(page, 'Create Channels');
    await head(page, /^Setting up /, 'after the questions');
    s.state = 'done';
    await head(page, /^Setup is not finished yet$/, 'the own result');
    await button(page, 'Try again').click();
    await head(page, /^Setting up /, '"Try again" after the own run');
    if (s.sent.length !== 2) failed.push(`setup: "Try again" after the own run made ${s.sent.length} starts`);
  });

  await part('a press while the page checks by itself', async (person) => {
    const s = server({ blocks: [{ kind: 'channels_full', text: 'The server has 500 channels, and Discord allows no more.', fix: 'Delete 8 channels.', url: null, may_skip: false }] });
    const page = await person();
    await open(page, s);
    await button(page, '1-click setup').click();
    await head(page, /^One thing/, 'a block');
    // The page's own check hangs, and the person goes back and presses again.
    let answer;
    s.lame = new Promise((done) => { answer = done; });
    if ((await until(() => s.checks, (n) => n > 1, 15000)) < 2) failed.push('setup: the block screen does not look again by itself');
    Object.assign(s, { lame: null, blocks: [] });
    await button(page, 'Back').click();
    await head(page, /^Let’s protect /, 'back from a block');
    await settle(page, 1000);
    await button(page, '1-click setup').click();
    await agree(page, 5000);
    answer();
    await head(page, /^Setting up /, 'a press while the page checks by itself');
  });

  await part('names of a run', async (person) => {
    // The run made a role: the steps name it without a reload.
    const s = server({ left: [{ step: 'Roles', text: 'Discord did not answer.', action: { kind: 'again', label: 'Try again', url: null } }] }), page = await person();
    await open(page, s);
    await button(page, '1-click setup').click();
    await agree(page);
    await head(page, /^Setting up /, 'after the start');
    Object.assign(s, { state: 'done', version: 1, config: { lockdown: { main_roles: ['300000000000000777'] } }, roles: [{ id: '300000000000000777', name: 'Fresh Member', managed: false, position: 1, permissions: '0', color: 0 }] });
    await head(page, /^Setup is not finished yet$/, 'the result');
    await settle(page);
    await button(page, 'Back').click();
    await head(page, /^Let’s protect /, 'back from the result');
    await button(page, 'Choose myself').click();
    await head(page, /join/, 'the first step');
    await page.locator('.setup-adv > summary').click();
    if (!(await shows(page.locator('.setup-adv', { hasText: 'Fresh Member' })))) failed.push('setup: the role that a run made has no name in the steps');
    if (await page.locator('.setup-adv', { hasText: 'not found' }).count()) failed.push('setup: the role that a run made shows as not found');
  });

  await part('an old list', async (person) => {
    const s = server({ says: ['Members lose: Embed Links.'] }), page = await person();
    await open(page, s);
    const ask = page.locator('.modal', { hasText: 'Create channels?' });
    const press = async () => { await button(page, '1-click setup').click(); if (await shows(page.locator('.modal button', { hasText: 'Turn on and continue' }), 1500)) await modal(page, 'Turn on and continue'); };
    await press();
    if (!(await shows(ask.getByText('Members lose: Embed Links.')))) failed.push('setup: the question does not say what members lose');
    await modal(page, 'Cancel');
    await settle(page);
    // A check that fails: nobody is asked with the list from before.
    s.refuse = 'check';
    await press();
    if (!(await shows(page.locator('.toast.bad', { hasText: 'Discord did not answer' })))) failed.push('setup: a check that failed says nothing');
    await settle(page);
    if (await page.locator('.modal').count()) failed.push('setup: a check that failed asks with an old list');
    if (await page.locator('.modal').count()) await modal(page, 'Cancel');
    // The server changed since: the list is the one of now, Discord's own settings too.
    Object.assign(s, { refuse: null, says: ['Members lose: Attach Files.'], weaker: ['explicit_content_filter'] });
    await settle(page);
    await press();
    await shows(ask);
    const text = await ask.innerText();
    for (const x of ['Members lose: Attach Files.', 'images from all members are scanned']) if (!text.includes(x)) failed.push(`setup: the question does not say "${x}"`);
    if (text.includes('Embed Links')) failed.push('setup: the question says what was true before');
    await modal(page, 'Create Channels');
    await head(page, /^Setting up /, 'after the start');
    if (s.sent[0]?.discord !== true) failed.push('setup: a setting of Discord that got weaker is not sent');
  });

  await part('a rescue key and a lost connection', async (person) => {
    // The key is shown once: a read that fails right after it was made leaves it on the page.
    const page = await person();
    await open(page, server({ state: 'done' }), { screen: 7, set: [] });
    await head(page, /rescue key/, 'the rescue step');
    await page.route('**/rescue/regenerate', (r) => r.fulfill({ json: { key: 'only-shown-once', uri: 'otpauth://totp/Brim?secret=ABC' } }));
    let lost = 0;
    await page.route('**/access*', (r) => { lost += 1; return r.fulfill({ status: 502, json: { error: 'lost' } }); });
    await button(page, 'Make rescue key').click();
    if (!(await until(() => lost, Boolean))) failed.push('setup: the access is not read again after a new key');
    await settle(page);
    if (!(await page.locator('.setup-rescue pre', { hasText: 'only-shown-once' }).count())) failed.push('setup: a failed read took the new rescue key away');
  });

  await part('a save in between', async (person) => {
    // Another person saves while the questions are open: the choices go on top of that save.
    const s = server({ conflicts: 2, theirs: { raider_list: { enabled: true }, tickets: { enabled: true } } }), page = await person();
    await open(page, s, { screen: 4, set: [['raider_list.enabled', false, null]], discord: false, staff: true, picks: [] });
    await head(page, /else/, 'the last step');
    await button(page, 'Set up').click();
    await agree(page);
    await head(page, /^Setting up /, 'a start against an older version');
    if (s.sent.map((b) => b.expected_version).join() !== '0,1,2') failed.push(`setup: the starts named the versions ${s.sent.map((b) => b.expected_version).join()}`);
    const set = Object.fromEntries(s.sent.at(-1).set);
    if (set['raider_list.enabled'] !== false) failed.push('setup: a save in between dropped a choice');
    if ('tickets.enabled' in set) failed.push('setup: the start undoes what another person saved');
    if (s.sent[0].discord !== false) failed.push('setup: Discord’s own settings are sent without the choice');
  });

  await part('an Extra Owner', async (person) => {
    const s = server(), page = await person('eo');
    await open(page, s, { screen: 7, set: [] });
    await head(page, /^Let’s protect /, 'a kept rescue step that is not theirs');
    await button(page, '1-click setup').click();
    await agree(page);
    await head(page, /^Setting up /, 'after the start');
    s.state = 'done';
    await head(page, / is protected$/, 'the result for an Extra Owner');
    if (!(await shows(page.locator('.setup a.btn', { hasText: 'Go to Overview' }))) || await button(page, 'Next: rescue key').count()) failed.push('setup: an Extra Owner is sent to a rescue key they cannot make');
  });

  await part('questions and refusals', async (person) => {
    const s = server({ loose: 3, refuse: 'step_up_required' }), page = await person();
    await open(page, s);
    // The 2FA prompt cancelled: nothing runs and the button works again.
    await button(page, '1-click setup').click();
    await agree(page);
    await page.waitForSelector('.modal[aria-label="Confirm it\'s you"]', { timeout: 8000 });
    await modal(page, 'Cancel');
    await settle(page);
    if (!(await until(() => button(page, '1-click setup').isEnabled(), Boolean))) failed.push('setup: 1-click stays off after a cancelled 2FA prompt');
    // A refusal is said, and the button works again.
    s.refuse = 'Brim is protecting the server now (raid).';
    await button(page, '1-click setup').click();
    await agree(page);
    if (!(await shows(page.locator('.toast.bad', { hasText: 'Brim is protecting' })))) failed.push('setup: a refused start says nothing');
    s.refuse = null;
    await settle(page);
    await button(page, '1-click setup').click();
    await agree(page);
    await modal(page, 'Leave them');
    await head(page, /^Setting up /, 'after the question about loose channels');
    if (s.sent.at(-1).move_loose !== false) failed.push('setup: "Leave them" is not sent');
  });

  await part('chosen in the steps', async (person) => {
    // A draft that an older page left behind loads with its choice, on its step.
    const old = { screen: 1, set: [['raider_list.enabled', false, null]], started: 0, discord: true, admin: false, owner: false, staff: true, picks: [], name: 'Folk', turned: null };
    const s = server(), page = await person();
    await open(page, s, old);
    await head(page, /join/, 'an older draft');
    if ((await page.locator('.pickcard', { hasText: 'Raider List' }).getAttribute('aria-pressed')) !== 'false') failed.push('setup: an older draft lost its choice');
    // The 1-click way leaves the choices alone when it is cancelled.
    await button(page, 'Back').click();
    await settle(page);
    await button(page, '1-click setup').click();
    if (await shows(page.locator('.modal button', { hasText: 'Turn on and continue' }), 1500)) await modal(page, 'Turn on and continue');
    await modal(page, 'Cancel');
    await settle(page);
    // By the keyboard alone: each step begins at its headline.
    await button(page, 'Choose myself').focus();
    await page.keyboard.press('Enter');
    await head(page, /join/, 'the first step by the keyboard');
    await settle(page);
    if ((await page.evaluate(() => document.activeElement.tagName)) !== 'H1') failed.push('setup: a new screen loses the place of the keyboard');
    if ((await page.locator('.pickcard', { hasText: 'Raider List' }).getAttribute('aria-pressed')) !== 'false') failed.push('setup: a cancelled 1-click setup dropped the choices');
    for (const name of [/staff/, /posted/, /else/]) { await button(page, 'Next').click(); await head(page, name, 'the next step'); await settle(page); }
    await button(page, 'Set up').click();
    await agree(page);
    await head(page, /^Setting up /, 'after "Set up"');
    const b = s.sent[0];
    // The end of a run that this page started is its result, also with the draft of an older page.
    s.state = 'done';
    await head(page, / is protected$/, 'the end of a run from an older draft');
    if (b.member_name !== 'Folk') failed.push('setup: the name of the member role is not sent');
    if (b.set.some(([p, v]) => p.startsWith('raider_list') && (v === true || v?.enabled === true))) failed.push('setup: a part switched off is sent as on');
  });

  await part('below Trusted Admin', async (person) => {
    // On the real server, which refuses what this level may not save. The config from before comes back.
    const stored = () => psql(`select config from guild_config where guild_id = ${gid} order by version desc limit 1`) || '{}';
    const store = (c) => psql(`insert into guild_config (guild_id, version, config, changed_by) select ${gid}, coalesce(max(version), 0) + 1, $c$${c}$c$::jsonb, 200000000000000001 from guild_config where guild_id = ${gid}`);
    const before = stored();
    try {
      store(JSON.stringify({ joinraid: { enabled: true, count: 40 } }));
      const s = server({ real: true }), page = await person('editor'), refused = [];
      page.on('response', (r) => { if (r.request().method() === 'PUT' && r.status() >= 400) refused.push(`${r.status()} ${new URL(r.url()).pathname}`); });
      await open(page, s);
      await button(page, 'Choose myself').click();
      await head(page, /join/, 'the first step');
      await settle(page);
      const card = (name) => page.locator('.pickcard', { hasText: name });
      for (const [name, why] of [['Join Raid', 'can turn this off'], ['Verification', 'can change this']]) {
        if (await card(name).isEnabled() || !(await card(name).innerText()).includes(why)) failed.push(`setup: the ${name} card of an editor: ${await card(name).innerText()}`);
      }
      if ((await card('Verification').getAttribute('aria-pressed')) !== 'false') failed.push('setup: an editor’s setup turns on a verification without a role');
      if (await page.locator('.setup-adv').count()) failed.push('setup: Advanced offers an editor a value they cannot save');
      await shot(page, 'editor_step');
      await button(page, 'Back').click();
      // Signed in again in another tab: this page goes on with the new sign-in.
      const tab = await page.context().newPage();
      await page.context().addCookies([{ name: 'oauth_state', value: 's', url: base }]);
      await tab.goto(`${base}/auth/callback?code=editor&state=s`);
      await tab.close();
      await settle(page);
      await button(page, '1-click setup').click();
      await head(page, / is set up$/, 'an editor’s setup');
      if (s.sent.length || s.checks) failed.push('setup: an editor started a run');
      if (refused.some((r) => !r.startsWith('403')) || refused.length > 1) failed.push(`setup: an editor’s setup was refused: ${refused.join()}`);
      const now = JSON.parse(stored());
      for (const sec of ['automod', 'joingate']) if (now[sec]?.enabled !== true) failed.push(`setup: an editor’s setup did not turn ${sec} on`);
      if (now.verification?.enabled) failed.push('setup: an editor’s setup turned verification on');
      const chips = await page.locator('.setup-chips .chip').allInnerTexts();
      if (!chips.includes('Auto Mod') || chips.includes('Verification') || chips.includes('Panic mode')) failed.push(`setup: an editor’s result names ${chips.join()}`);
      if (!(await shows(page.locator('.setup', { hasText: /Only Trusted Admins and up can turn on Verification/ })))) failed.push('setup: an editor’s result does not say who can turn verification on');
      await settle(page);
      await shot(page, 'editor');
      // A role that Brim can give: verification goes on, but only a run makes its channel.
      store(JSON.stringify({ lockdown: { main_roles: ['400000000000000004'] } }));
      const half = await person('editor');
      await open(half, server({ real: true }));
      await button(half, '1-click setup').click();
      await head(half, /^Setup is not finished yet$/, 'an editor’s setup with a verification that lacks its channel');
      if (JSON.parse(stored()).verification?.enabled !== true) failed.push('setup: an editor’s setup did not turn verification on');
      if (!(await shows(half.locator('.setup-left', { hasText: 'Verification is on, but it does not work yet.' })))) failed.push('setup: an editor’s result does not say that verification does not work yet');
      const viewer = await person('viewer');
      await open(viewer, server({ real: true }));
      await settle(viewer);
      if (await button(viewer, '1-click setup').isEnabled()) failed.push('setup: a viewer can press 1-click setup');
    } finally { store(before); }
  });

  await part('Advanced for a Trusted Admin', async (person) => {
    // A value that only the Owner may change would make the server refuse the whole setup.
    const page = await person('ta');
    await open(page, server());
    await button(page, 'Choose myself').click();
    await button(page, 'Next').click();
    await head(page, /staff/, 'the second step');
    await page.locator('.setup-adv > summary').click();
    if (!(await shows(page.locator('.setup-adv', { hasText: 'Staff chats' })))) failed.push('setup: Advanced has no staff chats for a Trusted Admin');
    await settle(page);
    if (await page.locator('.setup-adv', { hasText: 'Quarantines that start' }).count()) failed.push('setup: Advanced offers a value of the Owner to a Trusted Admin');
  });

  await part('phone', async (person) => {
    const s = server({ state: 'running', step: 2, left: [{ step: 'Roles', text: 'Brim’s role is below 2 other roles, so it cannot manage the members who have them.', action: { kind: 'url', label: 'Open Discord', url: 'https://discord.com' } }] });
    const page = await person('x', { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2 });
    await page.route((u) => u.pathname === '/api/guilds', async (r) => {
      const list = await (await r.fetch()).json();
      return r.fulfill({ json: list.map((g) => (g.id === gid ? { ...g, name: 'The Official Community of Everyone Who Likes Long Names' } : g)) });
    });
    await open(page, s);
    const wide = async (what) => { await settle(page); const w = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth); if (w > 0) failed.push(`setup: ${what} is ${w} px wider than a phone`); };
    await wide('the run');
    // A long server name gives way to the button beside it, which stays on one line.
    await settle(page);
    const bar = await page.evaluate(() => {
      const name = document.querySelector('header .setup-server'), close = document.querySelector('header .setup-close');
      const text = document.createRange();
      text.selectNodeContents(close);
      return { lines: new Set([...text.getClientRects()].map((r) => Math.round(r.top))).size, cut: name.scrollWidth > name.clientWidth, over: name.getBoundingClientRect().right - close.getBoundingClientRect().left };
    });
    if (bar.lines !== 1 || !bar.cut || bar.over > 0) failed.push(`setup: the top bar on a phone: ${JSON.stringify(bar)}`);
    await shot(page, 'phone_run');
    s.state = 'done';
    await head(page, /^Setup is not finished yet$/, 'the result on a phone');
    await wide('the result');
    await shot(page, 'phone_left');
  });
  return failed;
};

module.exports = { run, server, play };
if (require.main === module) {
  (async () => {
    const browser = await require('playwright').chromium.launch();
    const failed = await run(browser, process.env.E2E_GUILD || '100000000000000001', { shots: process.env.E2E_SHOTS, only: process.env.E2E_ONLY });
    await browser.close();
    console.log(failed.length ? `setup.js FAILED:\n${failed.join('\n')}` : 'setup.js ok');
    process.exit(failed.length ? 1 : 0);
  })();
}
