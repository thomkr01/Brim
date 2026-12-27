// A setting put back to its saved value leaves nothing to save: on every settings page each field is
// changed and set back, and the save bar must come and go. It runs twice: on a server with nothing
// saved, and on one where every list has saved entries in an order that is not the page's own.
// `node tests/e2e/putback.js` runs it alone; PUTBACK_PAGES=raider_list,misc runs only those pages. `editors` is the permits and custom messages, `drafts` the other editors.
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const { context, settle, shows, gone, part } = require('./settle');
const G = '100000000000000002';
const psql = (q) => require('child_process').execFileSync('psql', [process.env.DATABASE_URL, '-v', 'ON_ERROR_STOP=1', '-qAt'], { input: q }).toString().trim();

const FILTERS = ['spam_text', 'spam_mentions', 'spam_attach', 'invites', 'malicious', 'nsfw', 'words', 'links'].map((f) => `filters/${f}`);
const PAGES = ['raider_list', 'automod', ...FILTERS, 'antinuke', 'antinuke_filters', 'joingate', 'joinraid', 'verification', 'panic', 'lockdown_settings', 'catch', 'whitelist', 'whitelist/invites', 'whitelist/mentions', 'whitelist/everyone', 'tickets', 'appeals', 'mod_settings', 'misc', 'backups', 'logging/brim', 'logging/discord', 'voice', 'greetings', 'giveaways', 'reaction_roles'];

// Runs in the page. Changes each field of the kind `kind` and sets it back; gives what went wrong.
// `editor` names an editor that is not a settings page (a CSS selector): it has no save bar, so what
// counts there is if the browser would ask before the tab closes, which is the leave guard's answer.
const sweep = async (editor) => {
  const root = editor || 'main';
  const later = window.__e2eRawTimeout || setTimeout;
  const frame = () => new Promise((r) => requestAnimationFrame(() => r()));
  const draw = async () => { await frame(); await frame(); };
  const bar = () => (editor ? !window.dispatchEvent(new Event('beforeunload', { cancelable: true })) : [...document.querySelectorAll('main .bar')].some((b) => /Unsaved changes/.test(b.textContent) && !b.closest('.fade-wrap.out')));
  // Up to half a second for the bar to come or go: the page draws it a moment after the change.
  const until = async (want) => { for (let i = 0; i < 25; i++) { await draw(); if (bar() === want) return true; } return false; };
  // Parts that hold no setting: an export's own ticks, a panel to post, a preview to type in, a role to make.
  const noSetting = (e) => e.closest('.row')?.querySelector('label')?.textContent === 'New role' || /Server layout|Publish panels/.test(e.closest('.card')?.querySelector('h2')?.textContent) || e.getAttribute('aria-label') === 'Export custom messages too' || e.closest('[aria-label="ways to answer"], [aria-label="templates"], [aria-label="kind to add"], .row:has([aria-label="role with extra entries"])') || /^Preview/.test(e.closest('details')?.querySelector('summary')?.textContent);
  const all = (sel) => [...document.querySelectorAll(sel.split(', ').map((s) => `${root} ${s}`).join(', '))].filter((e) => !e.disabled && !e.closest('fieldset[disabled]') && !noSetting(e));
  const fire = (el, type) => el.dispatchEvent(new Event(type, { bubbles: true }));
  const type = (el, v) => { el.value = v; fire(el, 'input'); fire(el, 'change'); };
  const name = (el) => { const r = el.closest('[role="group"][aria-label]'), c = el.closest('.card'); return [c?.querySelector('h2,h3,summary')?.textContent, r?.getAttribute('aria-label'), el.closest('.row')?.querySelector('label')?.textContent, el.getAttribute('aria-label') || el.textContent.trim().slice(0, 30)].filter(Boolean).join(' > '); };
  const yes = async () => { await draw(); const b = document.querySelector('.modal .card.ask .acts button:last-child'); if (b) { b.click(); await draw(); } };
  const pick = async (lp, want) => {
    const input = lp.querySelector('input');
    input.click();
    await draw();
    const li = [...lp.querySelectorAll('.lpl li[role="option"]')].find(want);
    if (li) li.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true })); else fire(input, 'blur');
    input.blur();
    await draw();
    return li?.textContent;
  };
  // An editor has no button that puts all back, so one fault ends its sweep.
  const cancel = async () => { if (editor) throw new Error('the editor cannot be put back'); [...document.querySelectorAll('main .bar button')].find((b) => b.textContent === 'Cancel')?.click(); return until(false); };
  document.querySelectorAll(`${root} details`).forEach((d) => { d.open = true; });
  await draw();
  const bad = [];
  let done = 0;
  // `flip` changes the field, or gives false when it cannot; `back` sets it back.
  const check = async (what, flip, back) => {
    try { await tried(what, flip, back); } catch (e) { bad.push(`${what}: ${e.message}`); }
  };
  const tried = async (what, flip, back) => {
    if (await flip() === false) return;
    if (!(await until(true))) { bad.push(`${what}: a change shows no save bar`); return; }
    // `back` gives false when the field shows another value than before (a + and a - in another unit).
    const set = await back();
    if (set !== false) done += 1;
    if (await until(false) || set === false && await cancel()) return;
    bad.push(`${what}: set back, but the save bar stays`);
    await cancel();
  };
  // The nth element of a list, read again each time: a change can draw the field again.
  const each = async (sel, f) => {
    // A field that closes with its switch is still there while it slides.
    // An editor has one that never ends, so the wait there is a fixed one.
    if (editor) await new Promise((r) => later(r, 600));
    else await Promise.all(document.getAnimations().filter((a) => Number.isFinite(a.effect?.getComputedTiming().endTime)).map((a) => a.finished.catch(() => {})));
    // The page takes a closed part away 0.1 s after it slid shut (`Grow`): a list read before that loses an entry.
    if (!editor) await new Promise((r) => later(r, 150));
    await draw();
    for (let i = 0; i < all(sel).length; i++) await f(all(sel)[i], () => all(sel)[i], i);
  };
  await each('input[type="checkbox"]', async (el, now) => {
    // A tick that only picks rows for a button changes no setting.
    if (/^select /.test(el.getAttribute('aria-label') || '')) return;
    const n = name(el);
    await check(n, async () => { el.click(); await yes(); }, async () => { now().click(); await yes(); });
  });
  await each('select', async (el, now) => {
    if (el.getAttribute('aria-label') === 'unit') return;
    const was = el.value, other = [...el.options].find((o) => o.value !== was);
    await check(name(el), async () => { if (!other) return false; type(el, other.value); }, async () => type(now(), was));
  });
  await each('.step', async (el, now) => {
    const input = el.querySelector('input'), was = input.value, unit = el.querySelector('select')?.value;
    const n = `${name(el).slice(0, 80)} number`;
    // The unit follows the value; it is set back too.
    const same = () => { const s = now().querySelector('select'); if (s && s.value !== unit) type(s, unit); };
    await check(`${n} typed`, async () => type(input, `${(Number(was) || 0) + 1}`), async () => { same(); type(now().querySelector('input'), was); });
    const shown = () => now().querySelector('input').value === was && now().querySelector('select')?.value === unit;
    // + and - can leave another unit behind; an editor cannot cancel, so the number is typed again.
    const again = async () => { await draw(); if (editor && !shown()) { same(); type(now().querySelector('input'), was); await draw(); } return shown(); };
    const press = (l) => { const b = now().querySelector(`[aria-label="${l}"]`); if (b.disabled) return false; b.click(); };
    await check(`${n} + and -`, async () => press('more'), async () => { await draw(); press('less'); return again(); });
    await check(`${n} - and +`, async () => (was === '' ? false : press('less')), async () => { await draw(); press('more'); return again(); });
  });
  await each('input:not([type]), input[type="text"], input[type="number"], input[type="datetime-local"], textarea', async (el, now) => {
    if (el.closest('.step, .lp, .searchbar') || el.type === 'search' || el.readOnly || !editor && el.closest('[role="dialog"]')) return;
    if (/^(search a member|add )/i.test(el.getAttribute('aria-label') || '') || el.closest('.preview, .fmodal')) return;
    const was = el.value;
    let next = el.type === 'number' || /^(min|max) length/.test(el.getAttribute('aria-label')) ? `${(Number(was) || 0) + 1}` : `${was}x`;
    if (/1h/.test(el.placeholder)) next = was === '3h' ? '4h' : '3h';
    if (el.type === 'datetime-local') next = '2040-01-01T10:00';
    if (el.tagName === 'TEXTAREA') { try { next = JSON.stringify({ ...JSON.parse(was), e2e: 1 }); } catch { next = `${was}\nx`; } }
    await check(name(el), async () => type(el, next), async () => type(now(), was));
  });
  // In a group with one choice, the choice before is pressed again; in any other, the chip itself.
  await each('.chipset > button.chip', async (el, now) => {
    const on = () => [...now().parentElement.children].map((c) => c.classList.contains('on'));
    const was = on();
    await check(name(el), async () => { el.click(); await draw(); if (`${on()}` === `${was}`) return false; }, async () => {
      if (!now().classList.contains('on') || on().filter(Boolean).length !== 1 || !was.includes(true)) return now().click();
      now().parentElement.children[was.indexOf(true)].click();
    });
  });
  // A list of picked channels or roles: one more and off again, and each one off and picked again.
  await each('.pick', async (el, now) => {
    if (!el.querySelector('.lp') || el.querySelector('input[type="checkbox"]')) return;
    const n = name(el);
    const chips = () => [...now().querySelectorAll(':scope > .chip')];
    const count = chips().length;
    await check(`${n} one more`, async () => ((await pick(el.querySelector('.lp'), () => true)) ? undefined : false), async () => { chips().at(-1).querySelector('button').click(); });
    for (let i = 0; i < count; i++) {
      const label = chips()[i].textContent.trim();
      await check(`${n} entry ${i + 1} off and on`, async () => chips()[i].querySelector('button').click(), async () => { await draw(); await pick(now().querySelector('.lp'), (li) => li.textContent.trim() === label); });
    }
  });
  // One channel or role.
  await each('.lp', async (el, now) => {
    // The picker of a new row, and the channel to post in, are no settings of the draft.
    if (el.closest('.pick') || editor && (/^add /.test(el.querySelector('input').getAttribute('aria-label')) || name(el).startsWith('Post it'))) return;
    const was = el.querySelector('input').value || el.querySelector('input').placeholder;
    await check(name(el.querySelector('input')), async () => { const got = await pick(el, (li) => li.getAttribute('aria-selected') !== 'true'); return got ? undefined : false; }, async () => { await pick(now(), (li) => li.textContent === was); });
  });
  // A new row and off again.
  await each('.addf, button.add, button[class*="add"]', async (el, now) => {
    const box = el.closest('.voicepage, .fullrow, .rows');
    const rows = () => [...box.querySelectorAll('button')].filter((b) => /^Remove/.test(b.textContent));
    if (!box) return;
    const before = rows().length;
    await check(`${name(el)} and Remove`, async () => { el.click(); await draw(); await draw(); if (rows().length === before) return false; }, async () => rows().at(-1).click());
  });
  await new Promise((r) => later(r, 0));
  return { bad, done };
};

// The pages with an editor of their own: a value set back is no change there either, and a change is,
// a new order in a list that people order too.
const editors = async (page, failed, dc) => {
  const check = (ok, what) => { if (!ok) failed.push(`putback: ${what}`); };
  const open = async (hash) => { await page.goto(`${base}/#/${G}/${hash}`); await settle(page); };
  const bar = page.locator('main .bar:not(.fade-wrap.out .bar)', { hasText: 'Unsaved changes' });
  const ask = page.locator('.modal .card.ask');
  const roles = dc.roles.filter((r) => r.name !== '@everyone').slice(0, 2);
  const permit = (name, rank) => ({ name, rank, perms: ['ban', 'kick', 'timeout'], members: [], roles: roles.map((r) => r.id), whitelist: [], limits: {} });
  await page.route(`**/api/guilds/${G}/config`, async (r) => { const res = await r.fetch(); const v = await res.json(); v.config.permits = { eo: [], ta: [], custom: [permit('First', 1), { ...permit('Second', 0), roles: undefined, members: undefined }] }; await r.fulfill({ response: res, json: v }); });
  await open('permits');
  const row = (i) => page.locator(`.slist .srow[data-i="${i}"]`);
  await row(0).press('ArrowDown');
  check(await shows(bar, 2000), 'permits: a new order shows no save bar');
  await row(1).press('ArrowUp');
  check(await gone(bar, 2000), 'permits: the order set back, but the save bar stays');
  // A lost key press leaves another order: it is said here, and the steps below still open each permit by its name.
  const order = await page.$$eval('.slist .srow:not(.fixed) .sname b', (b) => b.map((x) => x.textContent));
  check(order.join() === 'First,Second', `permits: two arrow keys gave the order ${order.join(', ')}, not First, Second`);
  const win = page.getByRole('dialog', { name: 'Edit permit' });
  const start = async (name = 'First') => { await page.locator('.slist .srow:not(.fixed)', { has: page.locator('.sname b', { hasText: new RegExp(`^${name}$`) }) }).getByRole('button', { name: 'Edit' }).click(); await win.waitFor(); };
  const perms = async () => {
    await win.getByRole('button', { name: 'Permissions', exact: true }).click();
    const on = win.locator('input.sw:checked:not(:disabled)');
    for (let i = 0; i < await win.locator('button.menu').count(); i++) {
      await win.locator('button.menu').nth(i).click();
      await settle(page);
      if (await on.count()) break;
      await win.locator('.crumbline .link').click();
      await settle(page);
    }
    return on.first();
  };
  const close = async () => { await win.getByRole('button', { name: 'Cancel', exact: true }).click(); await settle(page); };
  await start();
  const chip = win.locator('.pick .chip').first();
  const label = (await chip.textContent()).trim();
  await chip.getByRole('button').click();
  await win.getByRole('combobox', { name: 'add a role' }).click();
  await win.getByRole('option', { name: label, exact: true }).dispatchEvent('mousedown');
  let sw = await perms();
  const name = await sw.getAttribute('aria-label');
  sw = win.getByRole('checkbox', { name, exact: true });
  await sw.click();
  await sw.click();
  await close();
  check(await gone(ask, 1000) && await gone(win, 1000), 'permits: the window asks after a role and a permission were set back');
  if (await win.count()) return;
  // A permit stored with no list of roles: one role on and off again.
  await start('Second');
  await win.getByRole('combobox', { name: 'add a role' }).click();
  await win.getByRole('option', { name: label, exact: true }).dispatchEvent('mousedown');
  await win.locator('.pick .chip').first().getByRole('button').click();
  await settle(page);
  await close();
  check(await gone(ask, 1000) && await gone(win, 1000), 'permits: the window asks after a first role was picked and removed');
  if (await win.count()) return;
  await start();
  await (await perms()).click();
  await close();
  check(await shows(ask, 2000), 'permits: the window drops a change with no question');
  await ask.getByRole('button', { name: 'Discard changes' }).click();
  await settle(page);
  await page.unroute(`**/api/guilds/${G}/config`);
  // A message with an emptied box: "" beside nothing stored.
  psql(`delete from embeds where guild_id = ${G} and name = 'e2e putback'; insert into embeds (guild_id, name, updated_by, saved_at, message) values (${G}, 'e2e putback', 200000000000000001, now(), jsonb_build_object('content', 'Hello', 'embeds', jsonb_build_array(jsonb_build_object('title', 'One'), jsonb_build_object('title', 'Two'))))`);
  await open('embeds');
  await page.getByText('e2e putback').first().click();
  await settle(page);
  check(await gone(bar, 1000), 'embeds: a message just opened shows the save bar');
  const boxes = page.locator('main [contenteditable="true"], main .card input:not([type]):not([role])');
  const n = await boxes.count();
  check(n > 0, 'embeds: no box to type in');
  for (let i = 0; i < n; i++) {
    const box = boxes.nth(i);
    if (!(await box.isVisible())) continue;
    const what = await box.evaluate((e) => e.getAttribute('aria-label') || e.placeholder || e.dataset.ph || e.className);
    if (/search/i.test(what)) continue;
    await box.click();
    await page.keyboard.press('End');
    await page.keyboard.type('x');
    if (!(await shows(bar, 1500))) { failed.push(`putback: embeds: ${what}: a change shows no save bar`); continue; }
    await page.keyboard.press('Backspace');
    check(await gone(bar, 1500), `embeds: ${what}: set back, but the save bar stays`);
  }
};

// The allowed channels and the allowed categories of a Discord AutoMod rule are one list in Discord: each
// shows by name in its own list only, and a change in one list saves the other too.
const exempt = async (page, failed, dc) => {
  const channels = [...dc.channels, { id: '300000000000000099', name: 'Lounge', kind: 'voice' }];
  const rule = { id: '900000000000000001', name: 'e2e putback', enabled: true, trigger: 'spam', block_message: true, bot_actions: [], exempt_roles: [], exempt_channels: channels.map((c) => c.id) };
  await page.route(`**/api/guilds/${G}/discord`, (r) => r.fulfill({ json: { ...dc, channels } }));
  await page.route('**/discord-rules', (r) => r.fulfill({ json: [rule] }));
  await page.goto(`${base}/#/${G}/discord_automod`);
  await settle(page);
  await page.getByRole('button', { name: 'Edit', exact: true }).first().click();
  await settle(page);
  const list = (label) => page.locator('main .row', { has: page.locator('.pick') }).filter({ hasText: label }).last();
  const chips = (label) => list(label).locator('.pick > .chip').allTextContents().then((l) => l.map((t) => t.trim()).sort().join());
  const kind = (id) => channels.find((c) => c.id === id);
  const names = (cat) => rule.exempt_channels.map(kind).filter((c) => (c.kind === 'category') === cat).map((c) => (['category', 'voice'].includes(c.kind) ? '' : '#') + c.name).sort().join();
  for (const [label, cat] of [['Allowed categories', true], ['Allowed channels', false]]) {
    const got = await chips(label);
    if (got !== names(cat)) failed.push(`putback: Discord AutoMod: ${label} shows "${got}", not "${names(cat)}"`);
    let sent;
    await page.route('**/discord-rules/*', (r) => { sent = r.request().postDataJSON(); return r.fulfill({ json: {} }); });
    await list(label).locator('.pick > .chip').first().getByRole('button').click();
    await page.locator('main .card:has(select)').getByRole('button', { name: 'Save', exact: true }).click();
    await settle(page);
    await page.unroute('**/discord-rules/*');
    const gone = rule.exempt_channels.filter((id) => !sent?.exempt_channels.includes(id));
    if (!sent || gone.length !== 1 || (kind(gone[0]).kind === 'category') !== cat) failed.push(`putback: Discord AutoMod: one entry taken off ${label} drops ${sent ? JSON.stringify(gone) : 'nothing, no save was sent'}`);
    await page.getByRole('button', { name: 'Edit', exact: true }).first().click();
    await settle(page);
  }
  await page.unroute('**/discord-rules');
  await page.unroute(`**/api/guilds/${G}/discord`);
};

// The editors that are not a settings page: each field changed and set back, as on those pages.
// Lists with two entries, so that one off and on again changes the order.
const drafts = async (page, failed, dc) => {
  let done = 0;
  const roles = dc.roles.filter((r) => r.name !== '@everyone').slice(0, 2).map((r) => r.id).reverse();
  const chans = dc.channels.filter((c) => c.kind === 'text').slice(0, 2).map((c) => c.id).reverse();
  const cats = dc.channels.filter((c) => c.kind === 'category').slice(0, 1).map((c) => c.id);
  const open = async (hash) => { await page.goto(`${base}/#/${G}/${hash}`); await settle(page); };
  const tried = async (name, root) => {
    await settle(page);
    if (!(await shows(page.locator(root).first(), 5000))) { failed.push(`putback: ${name}: the editor did not open`); return; }
    const got = await page.evaluate(sweep, root);
    done += got.done;
    if (!got.done) failed.push(`putback: ${name}: no field was tried`);
    failed.push(...got.bad.map((b) => `putback: ${name}: ${b}`));
  };
  const json = (v) => `$j$${JSON.stringify(v)}$j$::jsonb`;
  const clean = () => { for (const t of ['forms', 'reaction_posts', 'feeds']) psql(`delete from ${t} where guild_id = ${G}`); };
  clean();
  try {
    // Forms: the ready form for staff, with its three tabs.
    const { starters } = await page.evaluate((p) => fetch(p).then((r) => r.json()), `/api/guilds/${G}/forms`);
    const form = starters[0].setup;
    psql(`insert into forms (guild_id, kind, name, body, created_by) values (${G}, '${form.kind}', 'e2e putback', ${json(form.body)}, 1)`);
    for (const tab of ['Questions', 'Review', 'Advanced']) {
      await open('forms');
      await page.locator('li.card, .rcard', { hasText: 'e2e putback' }).getByRole('button', { name: 'Edit', exact: true }).first().click();
      await page.locator('.tabs').getByRole('button', { name: tab, exact: true }).click();
      if (tab === 'Questions') await page.locator('.fq .fqh button[aria-expanded="false"]').first().click();
      await tried(`forms, ${tab}`, 'main');
      await page.reload();
    }
    // A giveaway about to start.
    await open('giveaways');
    await page.getByRole('button', { name: 'Start a giveaway' }).first().click();
    await tried('giveaways', '.modal');
    await page.reload();
    // A webhook feed.
    psql(`insert into feeds (guild_id, channel_id, kind, target, created_by, events) values (${G}, ${chans[0]}, 'gitlab', 'https://gitlab.com/e2e/putback', 1, '{release,push}')`);
    await open('feeds');
    await page.locator('button[aria-label^="edit "]').first().click();
    await tried('feeds', '.modal');
    await page.reload();
    // Reaction roles: two menus.
    const items = roles.map((role) => ({ role, label: 'x' }));
    psql(`insert into reaction_posts (guild_id, name, menus) values (${G}, 'e2e putback', ${json([{ style: 'button', items }, { style: 'menu', items: [] }])})`);
    await open('reaction_roles');
    await page.locator('li.card', { hasText: 'e2e putback' }).getByRole('button', { name: 'Edit', exact: true }).click();
    await tried('reaction roles', '.fside');
    await page.reload();
    // A rule of Discord AutoMod, of each kind.
    for (const trigger of ['keyword', 'spam', 'mention', 'preset']) {
      const rule = { id: '900000000000000001', name: 'e2e putback', enabled: true, trigger, block_message: true, keywords: ['b', 'a'], allow: ['d', 'c'], presets: [3, 1], mention_limit: 20, scope: 'user', scope_triggers: 1, scope_duration_s: 5, custom_message: '', alert_channel: '', timeout_s: 0, exempt_roles: roles, exempt_channels: [...chans, ...cats], bot_actions: ['lock', 'ban'], lock: '' };
      await page.route('**/discord-rules', (r) => r.fulfill({ json: [rule] }));
      await open('discord_automod');
      await page.getByRole('button', { name: 'Edit', exact: true }).first().click();
      await tried(`Discord AutoMod, ${trigger}`, 'main .card:has(select)');
      await page.unroute('**/discord-rules');
      await page.reload();
    }
    await exempt(page, failed, dc);
  } finally {
    clean();
  }
  return done;
};

const run = async (browser) => {
  const failed = [];
  const only = process.env.PUTBACK_PAGES?.split(',');
  const login = async () => {
    const ctx = await context(browser, { viewport: { width: 1280, height: 900 } });
    await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
    const page = await ctx.newPage();
    page.setDefaultTimeout(10000);
    page.on('pageerror', (e) => failed.push(`putback: page error: ${e.message}`));
    await page.goto(`${base}/auth/callback?code=x&state=s`);
    await settle(page);
    return page;
  };
  const page = await login();
  const get = (path) => page.evaluate((p) => fetch(p).then((r) => r.json()), `/api/guilds/${G}/${path}`);
  const [schema, dc] = [await get('schema'), await get('discord')];
  const set = (c) => psql(`insert into guild_config (guild_id, version, config, changed_by) select ${G}, coalesce(max(version), 0) + 1, $j$${JSON.stringify(c)}$j$::jsonb, 200000000000000001 from guild_config where guild_id = ${G}`);
  const was = JSON.parse(psql(`select coalesce((select config from guild_config where guild_id = ${G} order by version desc limit 1), '{}'::jsonb)`));
  // Every list with two entries, the last first.
  const two = (l) => l.slice(0, 2).map((x) => x.id ?? x).reverse();
  // `put` writes at a dotted path; the choice that shows a hidden field is made too.
  const full = {};
  const put = (path, v) => { const p = path.split('.'); let at = full; for (const k of p.slice(0, -1)) at = at[k] ??= {}; at[p.at(-1)] = v; };
  for (const s of schema) {
    for (const f of s.fields) {
      if (f.only) put(f.only.path, f.only.in[0]);
      const v = { roles: () => two(dc.roles.filter((r) => r.name !== '@everyone')), channels: () => two(dc.channels.filter((c) => !['category', 'voice'].includes(c.kind))), categories: () => two(dc.channels.filter((c) => c.kind === 'category')), multi: () => two(f.options) }[f.kind]?.();
      if (!v?.length) continue;
      put(`${f.section || s.name}.${f.path}`, v);
    }
  }
  let total = 0;
  try {
    for (const [kind, config] of [['nothing saved', {}], ['lists saved', full]]) {
      set(config);
      // Side by side: the pages do not touch each other, and nothing is saved.
      const list = (only || PAGES).filter((p) => !['editors', 'drafts'].includes(p));
      await Promise.all([0, 1, 2, 3, 4].map(async () => {
        const p = await login();
        for (let name = list.shift(); name; name = list.shift()) await part(failed, `putback: ${name} (${kind})`, async () => {
          await p.goto(`${base}/#/${G}/${name}`);
          await settle(p);
          // These pages open on their list; the settings are a tab.
          if (['greetings', 'giveaways', 'reaction_roles'].includes(name)) { await p.locator('main').getByRole('button', { name: 'Settings', exact: true }).click(); await settle(p); }
          if (!(await shows(p.locator('main .card'), 5000))) { failed.push(`putback: ${name}: no page`); return; }
          const got = await p.evaluate(sweep);
          total += got.done;
          if (!got.done) failed.push(`putback: ${name} (${kind}): no field was tried`);
          failed.push(...got.bad.map((b) => `putback: ${name} (${kind}): ${b}`));
          // Nothing changed, so the page is left with no question.
          await p.goto(`${base}/#/${G}`);
          await settle(p);
          const ask = p.locator('.modal .card.ask');
          if (!(await gone(ask, 500))) { failed.push(`putback: ${name} (${kind}): leaving asks with nothing changed`); await ask.getByRole('button', { name: /^Discard/ }).click(); await settle(p); }
        });
        await p.context().close();
      }));
    }
    set({ ...full, giveaways: { ...full.giveaways, enabled: true } });
    if (!only || only.includes('editors')) await part(failed, 'putback: editors', async () => editors(await login(), failed, dc));
    if (!only || only.includes('drafts')) await part(failed, 'putback: drafts', async () => { total += await drafts(await login(), failed, dc); });
  } finally {
    set(was);
    psql(`delete from embeds where guild_id = ${G} and name = 'e2e putback'`);
  }
  await page.context().close();
  console.log(`putback.js: ${total} changes set back`);
  return failed;
};

(async () => {
  const browser = await require('playwright').chromium.launch();
  const failed = await run(browser);
  await browser.close();
  console.log(failed.length ? failed.join('\n') : 'putback.js ok');
  process.exit(failed.length ? 1 : 0);
})();
