// Every kind of editor asks before it drops a change, and only then: a card in the page, a window,
// a row with its own Save, and text that only a Send button sends. An untouched editor closes at
// once, a value set back is no change, and a refused save keeps the editor open.
// `node tests/e2e/unsaved.js` runs it alone; it needs the access levels of levels.sql, as run.sh does.
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const out = process.env.E2E_SHOTS;
const { context, settle, shows, gone, until } = require('./settle');
const G = '100000000000000001';
const psql = (q) => require('child_process').execSync('psql "$DATABASE_URL" -qAt', { input: q }).toString().trim();

const run = async (browser) => {
  const failed = [];
  const check = (ok, what) => { if (!ok) failed.push(`unsaved: ${what}`); };
  psql(`delete from notes where guild_id = ${G} and text like 'e2e unsaved%'; delete from embeds where guild_id = ${G} and name = 'e2e unsaved'`);
  // The command page lists what the bot published; this database has no bot.
  psql(`insert into bot_previews (messages) values (jsonb_build_object('commands', jsonb_build_object('commands', jsonb_build_array(jsonb_build_object('name', 'ping', 'what', 'e2e', 'usage', 'ping', 'category', 'Other', 'aliases', '[]'::jsonb, 'slash', '[]'::jsonb)), 'safety', '[]'::jsonb))) on conflict (id) do update set messages = bot_previews.messages || excluded.messages`);
  const ctx = await context(browser, { viewport: { width: 1280, height: 900 } });
  await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
  const page = await ctx.newPage();
  const writes = [];
  page.on('request', (r) => { if (r.method() !== 'GET' && r.url().includes('/api/')) writes.push(`${r.method()} ${new URL(r.url()).pathname}`); });
  page.on('pageerror', (e) => failed.push(`unsaved: page error: ${e.message}`));
  await page.goto(`${base}/auth/callback?code=x&state=s`);
  const open = async (hash) => { await page.goto(`${base}/#/${hash}`); await settle(page); };
  const button = (name) => page.getByRole('button', { name, exact: true });
  const question = page.locator('.modal .card.ask', { hasText: /Unsaved changes|Not (sent|started|added) yet/ });
  const asks = async (what) => check(await shows(question, 3000), `${what} did not ask`);
  const quiet = async (what) => { await settle(page); check(await gone(question, 1000), `${what} asked with nothing changed`); };
  const answer = async (name) => { await question.getByRole('button', { name, exact: true }).click(); await settle(page); };
  const shot = async (name) => { if (out) { await settle(page); await page.screenshot({ path: `${out}/${name}.png` }); } };
  // Buttons side by side in the open window keep a gap between them.
  const apart = async (what) => {
    await settle(page);
    const touching = await page.evaluate(() => [...document.querySelectorAll('.modal button')].flatMap((a) => {
      const b = a.nextElementSibling;
      if (!b?.matches('button') || a.closest('.seg, .tabs')) return [];
      const x = a.getBoundingClientRect(), y = b.getBoundingClientRect();
      const side = y.top < x.bottom && x.top < y.bottom;
      return (side ? y.left - x.right : y.top - x.bottom) < 1 ? [`${a.textContent} | ${b.textContent}`] : [];
    }));
    check(!touching.length, `${what}: buttons touch: ${touching.join('; ')}`);
  };
  const part = async (name, f) => {
    try { await f(); } catch (e) { failed.push(`unsaved: ${name}: ${e.message.split('\n').slice(0, 3).join(' ')}`); }
    // A question left open would fail the next part too.
    await page.goto(`${base}/#/${G}`);
    await settle(page);
    if (await question.count()) await answer(await question.getByRole('button', { name: 'Discard changes' }).count() ? 'Discard changes' : 'Discard');
  };

  // A window: the settings of one command.
  await part('a window', async () => {
    await open(G);
    // The command page works on the server opened last; the name is kept once the page knows it.
    await page.waitForFunction(() => localStorage.getItem('last_guild'));
    await open('commands');
    const win = page.locator('.modal .card.cmdset');
    const gear = page.locator('button[aria-label^="settings for"]').first();
    const reply = () => win.locator('input[aria-label="Answer as a reply"]');
    await gear.click();
    await win.waitFor();
    await apart('the command window');
    await button('Cancel').click();
    await quiet('Cancel of an untouched window');
    check(await gone(win), 'an untouched window did not close');
    await gear.click();
    await reply().click();
    await reply().click();
    await page.keyboard.press('Escape');
    await quiet('Escape after a value was set back');
    check(await gone(win), 'a window with a value set back did not close');
    await gear.click();
    await reply().click();
    await page.keyboard.press('Escape');
    await asks('Escape on a changed window');
    await shot('unsaved-window');
    await answer('Cancel');
    check(await win.isVisible(), 'Cancel on the question closed the window');
    await button('Cancel').click();
    await asks('Cancel on a changed window');
    writes.length = 0;
    await answer('Discard changes');
    check(await gone(win), 'Discard left the window open');
    check(!writes.length, `Discard saved: ${writes}`);
    await gear.click();
    await reply().click();
    await page.route('**/config/commands', (r) => r.fulfill({ status: 500, json: { error: 'e2e refused' } }));
    await button('Cancel').click();
    await answer('Save changes');
    check(await win.isVisible(), 'a refused save closed the window');
    // A real save of this section asks for the 2FA code, so the test takes the save itself.
    await page.unroute('**/config/commands');
    await page.route('**/config/commands', (r) => r.fulfill({ json: { version: 1 } }));
    await button('Cancel').click();
    writes.length = 0;
    await answer('Save changes');
    check(await gone(win), 'Save changes left the window open');
    check(writes.join() === `PUT /api/guilds/${G}/config/commands`, `Save changes sent ${writes}`);
    await gear.click();
    await reply().click();
    await win.getByRole('button', { name: 'Save', exact: true }).click();
    await quiet('Save');
    check(await gone(win), 'Save left the window open');
    await page.unroute('**/config/commands');
  });

  // A card in the page, under tabs: a schedule of a custom message.
  await part('a card', async () => {
    psql(`insert into embeds (guild_id, name, updated_by, saved_at, message) values (${G}, 'e2e unsaved', 200000000000000001, now(), jsonb_build_object('content', 'Hello'))`);
    await open(`${G}/embeds`);
    await page.getByText('e2e unsaved').first().click();
    await button('Automation').click();
    const card = page.locator('.card.rule');
    const add = page.getByRole('button', { name: /new schedule|add schedule/i }).first();
    await add.click();
    await card.waitFor();
    await card.getByRole('button', { name: 'Cancel', exact: true }).click();
    await quiet('Cancel of an untouched card');
    check(await gone(card), 'an untouched card did not close');
    await add.click();
    await card.getByRole('button', { name: 'Off', exact: true }).click();
    await button('Send').click();
    await asks('another tab');
    await answer('Cancel');
    check(await card.isVisible(), 'Cancel on the question dropped the card');
    await page.goBack();
    await asks('Back in the browser');
    await answer('Cancel');
    await card.getByRole('button', { name: 'Cancel', exact: true }).click();
    await asks('Cancel on a changed card');
    await answer('Discard changes');
    check(await gone(card), 'Discard left the card open');
    await button('Send').click();
    await quiet('a tab after Discard');
  });

  // A row with its own Save, and a new one.
  await part('a row', async () => {
    psql(`insert into notes (guild_id, user_id, author_id, text) values (${G}, 200000000000000009, 200000000000000001, 'e2e unsaved note')`);
    await open(`${G}/notes`);
    const row = page.locator('input[aria-label="note text"]').first();
    await row.waitFor();
    await page.goto(`${base}/#/${G}`);
    await quiet('leaving untouched notes');
    await open(`${G}/notes`);
    await row.fill('e2e unsaved note changed');
    await page.goto(`${base}/#/${G}`);
    await asks('leaving a changed note');
    writes.length = 0;
    await answer('Save changes');
    await until(() => page.url(), (u) => !u.endsWith('/notes'), 5000);
    check(!page.url().endsWith('/notes'), 'Save changes did not leave the notes');
    check(writes.some((w) => /^POST .*\/notes\/\w+$/.test(w)), `the note was not saved: ${writes}`);
    // Two changed rows: one Save changes saves both.
    psql(`insert into notes (guild_id, user_id, author_id, text) values (${G}, 200000000000000009, 200000000000000001, 'e2e unsaved second')`);
    await open(`${G}/notes`);
    await row.fill('e2e unsaved one');
    await page.locator('input[aria-label="note text"]').nth(1).fill('e2e unsaved two');
    await page.goto(`${base}/#/${G}`);
    writes.length = 0;
    await answer('Save changes');
    await until(() => page.url(), (u) => !u.endsWith('/notes'), 5000);
    check(writes.filter((w) => /^POST .*\/notes\/\w+$/.test(w)).length === 2, `two changed notes, saved ${writes}`);
    await open(`${G}/notes`);
    await page.locator('input[aria-label="new note"]').fill('e2e unsaved new note');
    await page.goto(`${base}/#/${G}`);
    await asks('leaving a typed new note');
    await answer('Discard changes');
  });

  // A new giveaway: its Save starts it, so the question offers no save.
  await part('a new giveaway', async () => {
    // Start is off while giveaways are off, so they are on for this part.
    psql(`insert into guild_config (guild_id, version, config, changed_by) select ${G}, coalesce(max(version), 0) + 1, coalesce((select config from guild_config where guild_id = ${G} order by version desc limit 1), '{}') || jsonb_build_object('giveaways', coalesce((select config->'giveaways' from guild_config where guild_id = ${G} order by version desc limit 1), '{}') || '{"enabled": true}'), 200000000000000001 from guild_config where guild_id = ${G}`);
    await open(`${G}/giveaways`);
    const start = button('Start a giveaway');
    const win = page.locator('.modal', { has: page.locator('#gw-prize') });
    await start.click();
    await apart('the giveaway window');
    await win.locator('#gw-prize').fill('e2e prize');
    await page.keyboard.press('Escape');
    check(await shows(question.filter({ hasText: 'Not started yet' }), 3000), 'a typed giveaway closed with no question');
    check(await gone(question.getByRole('button', { name: 'Save changes' })), 'the question offers to start the giveaway');
    await answer('Discard');
    check(await gone(win), 'Discard left the giveaway window open');
  });

  // A tab press drops what is under the row, so it asks first.
  await part('another tab', async () => {
    await open(`${G}/giveaways`);
    const tab = (name) => page.locator('main .tabs button', { hasText: name });
    const box = page.locator('main input[type=checkbox]').first();
    await tab('Settings').click();
    await box.waitFor();
    const was = await box.isChecked();
    await box.click();
    await tab('Settings').click();
    await quiet('the open tab again');
    check((await box.isChecked()) !== was, 'the open tab again dropped the change');
    await tab('Giveaways').click();
    await asks('a tab with a changed setting');
    await answer('Cancel');
    check((await box.isChecked()) !== was, 'Cancel on the question dropped the setting');
    await tab('Giveaways').click();
    await answer('Discard changes');
    check(await shows(button('Start a giveaway'), 3000), 'Discard did not open the tab');
  });

  // Text that only Send sends: the question offers no send.
  await part('text to send', async () => {
    psql('delete from raider_appeals where user_id = 200000000000000001');
    psql(`insert into raiders (user_id, status, category, verified, public_note) values (200000000000000001, 'confirmed', 'raid', false, 'e2e unsaved') on conflict (user_id) do nothing`);
    try {
      await open('raider-appeal');
      await page.locator('#raider-appeal').fill('e2e unsaved appeal');
      writes.length = 0;
      await page.goto(`${base}/#/commands`);
      await asks('leaving a typed appeal');
      check(await gone(question.getByRole('button', { name: 'Save changes' })), 'the question offers to save an unsent appeal');
      await shot('unsaved-send');
      await answer('Cancel');
      check(await page.locator('#raider-appeal').inputValue() === 'e2e unsaved appeal', 'Cancel lost the typed appeal');
      await page.goto(`${base}/#/commands`);
      await answer('Discard');
      check(!writes.length, `the appeal was sent: ${writes}`);
    } finally {
      psql("delete from raiders where user_id = 200000000000000001 and public_note = 'e2e unsaved'");
    }
  });

  psql(`delete from notes where guild_id = ${G} and text like 'e2e unsaved%'; delete from embeds where guild_id = ${G} and name = 'e2e unsaved'`);
  await ctx.close();
  return failed;
};
module.exports = run;

if (require.main === module) {
  (async () => {
    const browser = await require('playwright').chromium.launch();
    const failed = await run(browser);
    await browser.close();
    console.log(failed.length ? failed.join('\n') : 'unsaved.js ok');
    process.exit(failed.length ? 1 : 0);
  })();
}
