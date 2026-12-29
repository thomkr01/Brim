// Logs into the dashboard through the real OAuth callback (against mock_discord.py), then opens every
// sidebar page, failing on console errors/panics or blank pages. Screenshots go to $E2E_OUT.
const { chromium } = require('playwright');
const base = process.env.DASHBOARD_URL || 'http://127.0.0.1:8080';
const mock = process.env.DISCORD_API_BASE || 'http://127.0.0.1:9100';
const out = process.env.E2E_OUT || '/tmp/e2e';
const fs = require('fs');
const path = require('path');
// The jump detector, run through the browser's debugger so the page's script policy does not block it.
const jumps = fs.readFileSync(path.join(__dirname, 'jumps.js'), 'utf8');
// The one wait before a read of a place, a size or a style (tools/e2e-lint.mjs checks it).
const { context, settle, shows, gone, until, part: runPart } = require('./settle');
const { record, mark, frames, steps } = require('./motion');
fs.mkdirSync(out, { recursive: true });
// A load that failed because the runner's own network changed (net::ERR_NETWORK_CHANGED) is not a fault of
// the page: it is noted and not counted. A page that then shows nothing is still caught by the blank-page check.
const runnerNet = (text) => /net::ERR_NETWORK_CHANGED/.test(text) && (console.log(`note: the runner's network changed: ${text}`), true);

(async () => {
  const browser = await chromium.launch();
  // A logged-in window with its own session: its errors list, and a goto that keeps to the request limit.
  const openPage = async () => {
    const ctx = await context(browser, { viewport: { width: 1400, height: 900 } });
    await ctx.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(`pageerror: ${e.message}`));
    // The dashboard gives a session 40 API requests at once and 20 more each second (auth.rs BURST and
    // RATE) and answers 429 past that; a page whose first requests get a 429 stays empty. These steps
    // open pages faster than a person does, so every page load first waits exactly until the limit
    // has room for it (a count of this page's own requests, no fixed sleep).
    let tokens = 40, at = Date.now();
    const refill = () => { const now = Date.now(); tokens = Math.min(40, tokens + ((now - at) / 1000) * 20); at = now; };
    page.on('request', (q) => { if (q.url().includes('/api/')) { refill(); tokens -= 1; } });
    const goto = page.goto.bind(page);
    page.goto = async (...a) => {
      refill();
      // 15: a page load sends up to about 10 requests.
      if (tokens < 15) await page.waitForTimeout(Math.ceil(((15 - tokens) / 20) * 1000)); // e2e-lint: keeps to the request limit of the dashboard, not a wait for the page
      const r = await goto(...a);
      // A page with unsaved edits asks first (guard.rs); these steps never keep edits, so they discard.
      await page.locator('[role="dialog"] button:text-is("Discard changes")').click({ timeout: 600 }).catch(() => {});
      return r;
    };
    page.on('console', (m) => m.type() === 'error' && !runnerNet(m.text()) && errors.push(`console: ${m.text()}`));
    page.on('response', (r) => r.status() >= 500 && errors.push(`${r.status()} ${r.url()}`));
    await page.goto(`${base}/auth/callback?code=x&state=s`);
    return { ctx, page, errors };
  };
  const { ctx, page, errors } = await openPage();
  await page.waitForSelector('a.gcard', { timeout: 15000 });
  await page.screenshot({ path: `${out}/servers.png` });
  // The front page (the logo) and back to the server list: the server list stays the app's, so the card still opens its server.
  await page.evaluate(() => { location.hash = '#/front'; });
  await page.waitForFunction(() => !document.querySelector('a.gcard'), null, { timeout: 15000 });
  await page.evaluate(() => { location.hash = '#/'; });
  await page.waitForSelector('a.gcard', { timeout: 15000 });
  await page.locator('a.gcard').first().click();
  await page.waitForSelector('nav a, .side a, aside a', { timeout: 15000 });
  // Wait for the thing the test reads next: the sidebar's module links of this server. A count of all
  // "#/" links was met by the header's links alone, before the sidebar had rendered.
  await page.waitForFunction(() => [...document.querySelectorAll('a[href^="#/"]')].some((a) => /^#\/\d+\/module\//.test(a.getAttribute('href'))), null, { timeout: 15000 });

  // The orange line is as wide as the open tab's text and starts where it starts, within 1 px. The bar's own left and width are read (not the numbers the script set), so a wrong drawing shows too (ui/pitfalls/tab-line.md, "The tab line was wider than the text").
  // It reads the line after it stops: a window size change makes the line slide for 0.25 s, and a read during the slide is wrong.
  const lineOff = (p = page) => settle(p).then(() => p.evaluate(() => {
    for (const row of document.querySelectorAll('main .tabs[data-slide]')) {
      const on = row.querySelector(':scope > .on');
      if (!on) continue;
      const r = document.createRange();
      r.selectNodeContents(on);
      const t = r.getBoundingClientRect(), b = row.getBoundingClientRect();
      const k = b.width / row.offsetWidth || 1; // the screen scale
      const left = (t.left - b.left) / k + row.scrollLeft - row.clientLeft, width = t.width / k;
      const bar = getComputedStyle(row, '::after');
      // The bar stands at left 0 and moves with translateX (style.css `.tabs::after`).
      const bl = parseFloat(bar.left) + (bar.transform === 'none' ? 0 : new DOMMatrixReadOnly(bar.transform).m41), bw = parseFloat(bar.width);
      if (Math.abs(bl - left) > 1 || Math.abs(bl + bw - (left + width)) > 1) return `tab line of "${on.textContent.trim()}" is ${bl.toFixed(1)}..${(bl + bw).toFixed(1)}, the text is ${left.toFixed(1)}..${(left + width).toFixed(1)}`;
    }
    return '';
  }));
  const pageLinks = async () => [...new Set(await page.$$eval('a[href^="#/"]', (as) => as.map((a) => a.getAttribute('href'))))].filter((h) => /^#\/\d+\//.test(h));
  const failed = [];
  // Each part below runs on its own. A step that throws (a wait that times out on an old name, a read of a
  // part that is gone) is listed as a fail of its part, and the sweep goes on with the next part, so one
  // run lists every fail. The page is put back to its normal size and with no dialog open.
  const part = (name, fn) => runPart(failed, name, fn, async () => {
    await page.keyboard.press('Escape').catch(() => {});
    await page.setViewportSize({ width: 1400, height: 900 }).catch(() => {});
  });
  // The setup wizard from its first screen (it resumes where it was left). `step` 1-4 goes on into
  // "Choose myself"; nothing is saved until the setup runs.
  // A choice made in the setup asks before the setup is left.
  const discardSetup = async () => {
    const drop = page.locator('.modal .card.ask button:text-is("Discard changes")');
    if (await shows(drop, 1000)) await drop.click();
    await settle(page);
  };
  const openSetup = async (step = 0) => {
    await page.goto(`${base}/#/${gid}/wizard`);
    await page.evaluate((g) => { localStorage.removeItem(`setup:${g}`); location.hash = `#/${g}`; }, gid);
    await discardSetup();
    await page.goto(`${base}/#/${gid}/wizard`);
    if (!step) return page.waitForSelector('.setup-choice', { timeout: 8000 });
    await page.locator('button.setup-way', { hasText: 'Choose myself' }).click({ timeout: 8000 });
    for (let i = 1; i < step; i++) await page.locator('.setup-acts button:text-is("Next")').click({ timeout: 5000 });
    await page.waitForSelector('.setup .pickcard', { timeout: 8000 });
  };
  const links = await pageLinks();
  // The sidebar lists modules; each module page lists its parts (rows with a link).
  const stateHeights = [];
  for (const m of links.filter((h) => h.includes('/module/'))) {
    await page.goto(`${base}/${m}`);
    await page.waitForSelector('main a.card.link', { timeout: 8000 }).catch(() => failed.push(`${m}: module page shows no rows`));
    // The On/Off line has one height on every module page: a text that only one module has must not size it.
    await settle(page);
    const state = await page.$eval('main .mod-state', (e) => e.getBoundingClientRect().height).catch(() => null);
    if (state !== null) stateHeights.push([m, state]);
    for (const h of await pageLinks()) if (!links.includes(h)) links.push(h);
  }
  if (new Set(stateHeights.map(([, h]) => Math.round(h))).size > 1) failed.push(`module pages: the On/Off line differs in height: ${stateHeights.map(([m, h]) => `${m} ${h.toFixed(1)}`).join(', ')}`);
  // tabs that no sidebar link reaches
  links.push(links[0].replace(/^(#\/\d+\/).*/, '$1raid_log'));
  links.push(links[0].replace(/^(#\/\d+\/).*/, '$1raider_matches'));
  links.push(links[0].replace(/^(#\/\d+\/).*/, '$1mod_stats'));
  links.push(links[0].replace(/^(#\/\d+\/).*/, '$1stats/recent'));
  for (const p of ['antinuke_filters', 'tickets/publish', 'tickets/cases', 'tickets/stats', 'logging/discord/essential', 'logging/brim/customize']) links.push(links[0].replace(/^(#\/\d+\/).*/, `$1${p}`));
  links.push('#/commands', '#/update', '#/raiders', '#/raider-appeal');
  console.log(`${links.length} pages`);
  const check = async (page, errors, h) => {
    errors.length = 0;
    await page.goto(`${base}/${h}`);
    await page.waitForFunction(() => document.body.innerText.trim().length >= 40, null, { timeout: 5000 }).catch(() => {}); // the blank-page check below reports it
    await page.waitForTimeout(700); // e2e-lint: a window for late console errors of the page, not a wait for the page
    const text = (await page.innerText('body')).trim();
    const name = h.replace(/[^\w]+/g, '_');
    await page.screenshot({ path: `${out}/${name}.png` });
    // Tabs are fixed by the owner: the open tab has an orange bottom border and no filled background, on every page with tabs.
    const badTab = await page.evaluate(() => {
      const primary = getComputedStyle(document.documentElement).getPropertyValue('--primary').trim();
      // Computed lengths come back divided by the screen scale (style.css, --z); multiplied they are the CSS value.
      const z = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--z')) || 1;
      for (const el of document.querySelectorAll('main .tabs > .on')) {
        const c = getComputedStyle(el);
        // A row with the sliding bar draws the orange line as that bar (style.css, `.tabs::after`): the bar is the 2 px orange top border.
        const bar = el.parentElement.hasAttribute('data-slide') ? getComputedStyle(el.parentElement, '::after') : null;
        const ok = bar ? parseFloat(bar.borderTopWidth) * z >= 1.99 && bar.borderTopColor !== 'rgba(0, 0, 0, 0)' : parseFloat(c.borderBottomWidth) * z >= 1.99 && c.borderBottomColor !== 'rgba(0, 0, 0, 0)';
        if (!ok || c.backgroundColor !== 'rgba(0, 0, 0, 0)') return `open tab "${el.textContent}" lost the orange underline (primary ${primary})`;
      }
      return '';
    });
    if (badTab) failed.push(`${h}: ${badTab}`);
    // Shortest page (design README, Cards grid): at a phone, a laptop and a wide window, each settings card stands in the
    // column that makes the page as short as one move or swap can tell (common.rs `place`), in list order inside a column.
    if (await page.locator('main .cards[data-placed]').count()) {
      for (const width of [390, 1400, 2560]) {
        await page.setViewportSize({ width, height: 900 });
        await settle(page);
        const bad = await page.evaluate(() => {
          for (const root of document.querySelectorAll('main .cards[data-placed]')) { if (!root.getBoundingClientRect().width) continue;
            const n = parseInt(getComputedStyle(root).getPropertyValue('--cols'), 10) || 1;
            const cols = [...root.querySelectorAll(':scope > .col')];
            const gap = parseFloat(getComputedStyle(cols[0]).rowGap) || 0;
            const cards = cols.flatMap((c, k) => [...c.children].map((e) => ({ i: +e.dataset.i, k, h: e.getBoundingClientRect().height + gap }))).sort((a, b) => a.i - b.i);
            const sums = Array(n).fill(0);
            for (const c of cards) sums[c.k] += c.h;
            const top = Math.max(...sums);
            // No card stands outside the window's columns, and no move of one card or swap of two makes the page shorter.
            for (const c of cards) {
              if (c.i < n) continue; // the first card of each column stays
              if (c.k >= n) return `card ${c.i + 1} is in column ${c.k + 1}, the window has ${n}`;
              for (let k = 0; k < n; k++) {
                if (k === c.k) continue;
                const s = [...sums]; s[c.k] -= c.h; s[k] += c.h;
                if (Math.max(...s) < top - 1) return `card ${c.i + 1} in column ${k + 1} makes the page ${Math.round(top - Math.max(...s))} px shorter`;
                for (const d of cards.filter((x) => x.k === k && x.i >= n)) {
                  const t = [...sums]; t[c.k] += d.h - c.h; t[k] += c.h - d.h;
                  if (Math.max(...t) < top - 1) return `swapping cards ${c.i + 1} and ${d.i + 1} makes the page ${Math.round(top - Math.max(...t))} px shorter`;
                }
              }
            }
            // Inside a column the cards keep the list order.
            for (const col of cols) { const ids = [...col.children].map((e) => +e.dataset.i); if (ids.some((v, x) => x && v < ids[x - 1])) return 'a column is out of list order'; }
          }
          return '';
        });
        if (bad) failed.push(`${h} at ${width} px: ${bad}`);
      }
      await page.setViewportSize({ width: 1400, height: 900 });
    }
    const offTab = await lineOff(page);
    if (offTab) failed.push(`${h}: ${offTab}`);
    if (errors.length || text.length < 40) failed.push(`${h}: ${errors.join(' | ') || 'blank page'}`);
    // A ">" in an unbraced view! attribute ends the tag, and the rest of the code shows up as page text.
    if (/move \||on:\w+=/i.test(text)) failed.push(`${h}: source code shown as text`);
    // Password managers: no field may be offered to a manager (index.html quiet). A password field would be one.
    const pm = await page.evaluate(() => [...document.querySelectorAll('input,textarea')].filter((e) => e.type === 'password' || !e.hasAttribute('autocomplete') || (e.getAttribute('autocomplete') !== 'one-time-code' && !e.hasAttribute('data-1p-ignore'))).map((e) => e.outerHTML.slice(0, 80)));
    if (pm.length) failed.push(`${h}: fields open to password managers: ${pm.join(' ')}`);
  };
  // The pages are only opened and read, so four windows, each with its own session, share the list.
  const windows = [{ page, errors }, ...(await Promise.all([1, 2, 3].map(openPage)))];
  const queue = [...links];
  await Promise.all(windows.map(async (w) => { for (let h; (h = queue.shift()); ) await check(w.page, w.errors, h); }));
  for (const w of windows.slice(1)) await w.ctx.close();
  // Declared once for every part below (the parts share them).
  let capSrc, cap1, embeds, title, raw, mid, markW, keepTitle, desc, mention, png, pic, got, goneRow, left,
    rowsBefore, psql, sent, post, hooked, tag, card, gid, SW, navSw, partSw, commSw, protSw, sw, swWas,
    setup, after, permitAdds, rowNames, permitOrder, focused, rowBtns, staffSw, history, frame, a, b, upBox,
    topOf, base1, beforeTop, pub, all, listShut, noCut, search, here, find, cg, drop, was, other,
    pickGeneral, firstQ, dragQ, lines, before;
  // The helpers that several parts use are set before the first part, so a part that stops early never
  // leaves them unset for the parts after it.
  psql = (q) => require('child_process').execSync(`psql "${process.env.DATABASE_URL}" -qAtc "${q}"`).toString().trim();
  gid = links[0].match(/^#\/(\d+)\//)[1];
  // A dialog puts focus on its first field, and a picker there stays closed until a click or a key (ui pitfalls,
  // "Lists open by themselves"). `listShut` fails when a list is open, or when focus is not in the picker (then the step proves nothing).
  listShut = async (what) => {
    await settle(page);
    const r = await page.evaluate(() => ({ list: !!document.querySelector('.lpl'), focus: !!document.activeElement?.closest('.modal .lp') }));
    if (!r.focus) failed.push(`${what}: focus is not in the picker when the dialog opens`);
    if (r.list) failed.push(`${what}: a picker list is open before any click`);
  };
  await part('Verification', async () => {
    // Verification: the captcha preview is drawn from the page's settings and redrawn on a change.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1verification')}`);
    await settle(page);
    capSrc = () => page.$eval('.capprev img', (i) => i.src);
    // With the bot's samples loaded the preview is a pressable panel: Verify shows the captcha.
    await page.locator('.capprev [data-id="verify:start"]').click({ timeout: 3000 }).catch(() => {});
    cap1 = await page.waitForSelector('.capprev img', { timeout: 8000 }).then(capSrc).catch(() => failed.push('verification: no captcha preview'));
    await page.locator('.capprev').scrollIntoViewIfNeeded().catch(() => {});
    await page.screenshot({ path: `${out}/captcha_preview.png` });
    if (typeof cap1 === 'string') {
      await page.locator('.card:has(.capprev) button:text-is("+")').first().click();
      await settle(page);
      if ((await until(() => capSrc(), (v) => v !== cap1)) === cap1) failed.push('verification: captcha preview not redrawn after a change');
    }
  });
  await part('Colour picker', async () => {
    // Colour picker: one part for every colour box (here the captcha colour). Type RGB, save, remove, reset, clear, Escape.
    {
      const box = page.locator('button.cfield').first();
      const pop = page.locator('.cpop');
      const val = pop.locator('input[aria-label="colour value"]');
      await settle(page);
      const saved = () => page.evaluate(async (g) => (await fetch(`/api/guilds/${g}/saved-colours`)).json(), links[0].replace(/^#\/(\d+)\/.*/, '$1'));
      await box.scrollIntoViewIfNeeded();
      await settle(page);
      const first = (await box.innerText()).trim();
      await box.click();
      await pop.waitFor({ timeout: 3000 }).catch(() => failed.push('colour picker: did not open'));
      await settle(page);
      if (!(await pop.locator('button:text-is("Reset")').isDisabled())) failed.push('colour picker: Reset is not dimmed at the default colour');
      await pop.locator('button:text-is("RGB")').click();
      await val.fill('10, 20, 30');
      await val.press('Enter');
      await settle(page);
      if (!(await box.innerText()).includes('10, 20, 30')) failed.push('colour picker: a typed RGB colour was not taken');
      await pop.locator('button:text-is("Save")').click();
      await settle(page);
      if (!(await until(() => saved(), (v) => v.includes(0x0a141e))).includes(0x0a141e)) failed.push('colour picker: Save did not keep the colour on the server');
      await pop.locator('button:text-is("Remove")').click();
      await settle(page);
      if ((await until(() => saved(), (v) => !v.includes(0x0a141e))).includes(0x0a141e)) failed.push('colour picker: Remove did not take the colour off the server');
      await pop.locator('button:text-is("Reset")').click();
      await pop.locator('button:text-is("Hex")').click();
      await settle(page);
      if ((await box.innerText()).trim() !== first) failed.push(`colour picker: Reset did not bring back ${first} (${(await box.innerText()).trim()})`);
      await val.fill('10, 20, 30');
      await val.press('Enter');
      await val.fill('');
      await val.press('Enter');
      await settle(page);
      if ((await box.innerText()).trim() !== first) failed.push('colour picker: a cleared box did not bring back the default');
      // The popup lies inside the window at a desktop size and at a phone size.
      const inside = () => settle(page).then(() => page.evaluate(() => { const r = document.querySelector('.cpop')?.getBoundingClientRect(); return !!r && r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight && r.right <= innerWidth; }));
      const wide = page.viewportSize();
      for (const size of [wide, { width: 390, height: 844 }, { width: 1400, height: 700 }]) {
        await page.keyboard.press('Escape');
        await page.setViewportSize(size);
        await box.scrollIntoViewIfNeeded();
        await box.click();
        await pop.waitFor({ timeout: 3000 });
        if (!(await inside())) failed.push(`colour picker: the popup runs outside the window at ${size.width}x${size.height}`);
      }
      await page.setViewportSize(wide);
      await page.keyboard.press('Escape');
      await settle(page);
      if (!(await gone(pop))) failed.push('colour picker: Escape did not close it');
    }
  });
  await part('Message Builder', async () => {
    // Message Builder: a new message from the list, the bot posts it, then edits the same message.
    embeds = links[0].replace(/^(#\/\d+\/).*/, '$1embeds');
    await page.goto(`${base}/${embeds}`);
    await page.click('button.add:has-text("Add new message")');
    await page.fill('input[aria-label="message name"]', 'e2e');
    // Typed on the message itself. Ctrl+B on a selection wraps it in Discord's ** and the preview renders it bold.
    title = page.locator('.live .ed[aria-label="Title"]');
    await title.click();
    await page.keyboard.type('Hello');
    await page.keyboard.press('Control+a');
    await page.keyboard.press('Control+b');
    await settle(page);
    raw = () => title.evaluate((e) => e.textContent);
    if ((await raw()) !== '**Hello**') failed.push(`embeds: Ctrl+B did not bold (${await raw()})`);
    // The marks are not shown, so the same key again takes the format off, and the selection stays.
    await page.keyboard.press('Control+b');
    if ((await raw()) !== 'Hello') failed.push(`embeds: Ctrl+B again did not take the bold off (${await raw()})`);
    await page.keyboard.press('Control+b');
    if ((await raw()) !== '**Hello**') failed.push(`embeds: Ctrl+B a third time did not bold (${await raw()})`);
    await page.locator('.live .ed[aria-label="Description"]').click();
    await page.keyboard.type('Welcome to the **server**!\n> Read the *rules* first\n- be __nice__\n||secret|| and `code`');
    // The box draws the formatting as it is typed: bold is bold, its marks are collapsed unless the caret is in
    // that part, and a word with underscores is not italic. A `/` is typed into the box, not the search.
    mid = page.locator('.live .ed[aria-label="Description"]');
    await page.keyboard.type(' snake_case_word https://e.com/a');
    if (!(await shows(mid.locator('b', { hasText: 'server' })))) failed.push('embeds: **server** is not drawn bold');
    await settle(page);
    if (!(await gone(mid.locator('i', { hasText: 'case' })))) failed.push('embeds: snake_case_word drawn italic');
    if (!(await mid.evaluate((e) => e.textContent.endsWith('https://e.com/a')))) failed.push('embeds: a typed / did not stay in the box');
    await settle(page);
    markW = await mid.locator('.mk').first().evaluate((e) => e.getBoundingClientRect().width);
    if (markW !== 0) failed.push(`embeds: a mark is not collapsed away from the caret (${markW}px)`);
    // Typed into the middle of a bold word, the text and the caret stay where they are.
    await page.keyboard.press('Control+Home');
    for (let i = 0; i < 'Welcome to the **se'.length; i++) await page.keyboard.press('ArrowRight');
    await page.keyboard.type('X');
    await settle(page);
    if (!(await mid.evaluate((e) => e.textContent.includes('**seXrver**')))) failed.push(`embeds: typing inside bold went wrong (${await mid.evaluate((e) => e.textContent.slice(0, 40))})`);
    await page.keyboard.press('Backspace');
    // A link pasted over a selection with a variable chip keeps the variable; Italic on bold keeps the bold.
    keepTitle = await raw();
    await title.evaluate((e) => { e.innerHTML = 'Hi <span class="vchip" data-tok="{member.display_name}" contenteditable="false">member.display_name</span>'; e.dispatchEvent(new Event('input', { bubbles: true })); });
    await title.focus();
    await page.keyboard.press('Control+a');
    await title.evaluate((e) => { const dt = new DataTransfer(); dt.setData('text/plain', 'https://x.com'); e.dispatchEvent(new ClipboardEvent('paste', { clipboardData: dt, bubbles: true, cancelable: true })); });
    await title.locator('.lt [data-tok="{member.display_name}"]').waitFor({ timeout: 3000 }).catch(() => {});
    await settle(page);
    if (!(await title.locator('.lt [data-tok="{member.display_name}"]').count())) failed.push(`embeds: a link pasted over a variable lost it (${await title.evaluate((e) => e.innerHTML.slice(0, 200))})`);
    // The key comes in the same moment as the text, before the box drew it (the draw waits for the next frame).
    await title.evaluate((e) => {
      e.focus();
      e.textContent = '**bold**';
      e.dispatchEvent(new Event('input', { bubbles: true }));
      const r = document.createRange();
      r.selectNodeContents(e);
      const s = getSelection();
      s.removeAllRanges();
      s.addRange(r);
      e.dispatchEvent(new KeyboardEvent('keydown', { key: 'i', ctrlKey: true, bubbles: true, cancelable: true }));
    });
    if ((await raw()) !== '***bold***') failed.push(`embeds: Italic over bold lost the bold (${await raw()})`);
    // The link dialog takes the focus: an empty link slot elsewhere in the box must not move the saved selection.
    await title.evaluate((e, v) => { e.textContent = v; e.dispatchEvent(new Event('input', { bubbles: true })); }, '[](https://a.com) hello');
    await title.focus();
    await page.keyboard.press('Control+End');
    for (let i = 0; i < 5; i++) await page.keyboard.press('Shift+ArrowLeft');
    await page.keyboard.press('Control+k');
    await page.fill('.modal input', 'https://b.com');
    await page.click('.modal button:has-text("Add link")');
    if (!(await raw()).endsWith('[hello](https://b.com)')) failed.push(`embeds: the link dialog moved the text (${await raw()})`);
    await title.evaluate((e, v) => { e.textContent = v; e.dispatchEvent(new Event('input', { bubbles: true })); }, keepTitle);
    // Two inline fields share a row, as in Discord.
    for (const [n, v] of [['One', 'first'], ['Two', 'second']]) {
      await page.click('.live button.add:has-text("Add field")');
      await page.locator('.live .ed[aria-label="Field name"]').last().click();
      await page.keyboard.type(n);
      await page.locator('.live .ed[aria-label="Field value"]').last().click();
      await page.keyboard.type(v);
    }
    // Colour from the embed's edge, a link button, the footer time.
    await page.click('.live .embed .edge');
    await page.click('.cpop .sw10 button[title="#FF2445"]');
    await page.mouse.click(2, 2);
    await page.click('button.add:has-text("Add button row")');
    await page.click('.live .dbtn.link-b');
    await page.fill('input[aria-label="button label"]', 'Rules');
    await page.fill('input[aria-label="button link"]', 'https://example.com/rules');
    await page.click('.pop button:has-text("Done")');
    await page.click('.live .tsbtn');
    await page.click('.pop .seg button:has-text("When sent")');
    await page.mouse.click(2, 2);
    // Variables, a time tag and a server emoji go in as chips; Brim fills them in when it sends.
    desc = page.locator('.live .ed[aria-label="Description"]');
    await desc.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.type(' {');
    await page.click('.subpop .vitem:has-text("Server Name")');
    if (!(await shows(desc.locator('.vchip[data-tok="{guild.name}"]')))) failed.push('embeds: typing { did not add a variable');
    await desc.click();
    await page.keyboard.press('Control+End');
    await page.locator('.mcard .tools button[aria-label="Time"]').dispatchEvent('mousedown');
    await page.click('.subpop .vitem:has-text("Relative")');
    if (!(await shows(desc.locator('.vchip.ts')))) failed.push('embeds: Time did not add a time tag');
    await desc.click();
    await page.keyboard.press('Control+End');
    await page.locator('.mcard .tools button[aria-label="Emoji"]').dispatchEvent('mousedown');
    await page.click('.subpop .ecell[title="tb_wave"]');
    if (!(await shows(desc.locator('img.emo')))) failed.push('embeds: server emoji not added');
    // A select menu: one option, its private answer.
    await page.click('button.add:has-text("Add menu")');
    await page.locator('.live .ed[aria-label="Option name"]').click();
    await page.keyboard.type('Rules');
    await page.click('.dmenu .ans');
    await page.locator('.ansbox .ed').click();
    await page.keyboard.type('Thanks for picking, {');
    mention = page.locator('.subpop .vitem:has-text("Mention")').first();
    if (await until(() => mention.isDisabled(), (v) => !v)) failed.push('embeds: member variables are off in a menu answer');
    await mention.click();
    await page.click('.pop button:has-text("Done")');
    await page.locator('.mside .mcard').screenshot({ path: `${out}/embed_editor.png` });
    await page.click('.mcard .seg button:has-text("JSON")');
    await settle(page);
    if (!(await page.locator('textarea.json').inputValue()).includes('"components"')) failed.push('embeds: JSON view has no buttons');
    await page.click('.mcard .seg button:has-text("Visual")');
    if (!(await shows(page.locator('.dmsg .embed b', { hasText: 'Hello' })))) failed.push('embeds: preview did not render bold');
    if ((await until(() => page.locator('.pvwrap .embed .fields > div').count(), (n) => n === 2)) !== 2) failed.push('embeds: preview fields missing');
    await page.click('.pvwrap .spoiler');
    if (!(await shows(page.locator('.pvwrap .spoiler.rev')))) failed.push('embeds: spoiler did not open');
    // A link in the text asks before it opens; a click on any other part edits that part.
    await desc.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.insertText(' [site](https://example.com/a)');
    await page.locator('.pvwrap .embed a[href]').first().click();
    if (!(await shows(page.locator('text=Open this link?')))) failed.push('embeds: link did not ask before opening');
    await page.keyboard.press('Escape');
    await page.locator('.pvwrap .dbtn[data-b]').first().click();
    await settle(page);
    if ((await page.locator('input[aria-label="button label"]').inputValue()) !== 'Rules') failed.push('embeds: a click on the preview button did not open its settings');
    await page.keyboard.press('Escape');
    await page.locator('.pvwrap .embed [data-p$="/title"]').first().click();
    await page.waitForFunction(() => document.activeElement?.getAttribute('data-ptr')?.endsWith('/title'), null, { timeout: 3000 }).catch(() => failed.push('embeds: a click on the preview title did not focus the title'));
    await page.click('.pvwrap .dmenu .dsel');
    await page.click('.pvwrap .dopt');
    if (!(await shows(page.locator('.pvwrap', { hasText: 'Thanks for picking' }).locator('.eph')))) failed.push('embeds: menu pick shows no private answer');
    if (!(await shows(page.locator('.pvwrap', { hasText: 'My Server' })))) failed.push('embeds: preview shows no example for {guild.name}');
    if (!(await shows(page.locator('.pvwrap .eph', { hasText: 'Dismiss' }))) || !(await shows(page.locator('.pvwrap', { hasText: 'Thanks for picking, @Alex' })))) failed.push('embeds: answer has no example member');
    // A button that gives a private answer (Trusted Admin and up; the mock's owner is one): the
    // answer is typed in its popup and the preview shows it as only the presser sees it.
    await page.locator('.live .drow button.add:not(.ghost)').first().click();
    await page.locator('.live .dbtn.link-b').nth(1).click();
    await page.waitForFunction(() => [...document.querySelectorAll('select[aria-label="what the button does"] option')].some((o) => o.value === 'answer'), null, { timeout: 8000 }).catch(() => failed.push('embeds: the Does list has no private answer'));
    await page.selectOption('select[aria-label="what the button does"]', 'answer');
    if (!(await shows(page.locator('.dbtn.need')))) failed.push('embeds: an answer button with no answer is not marked red');
    await page.check('input[aria-label="count who pressed this button"]');
    await page.click('.pop button:has-text("Edit the answer")');
    await page.locator('.pop .ansbox .ed').first().click();
    await page.keyboard.type('Read the pinned rules');
    await page.click('.pop button:has-text("Add an embed")');
    await page.locator('.pop .ed[aria-label="Embed title"]').click();
    await page.keyboard.type('Rules in short');
    if (!(await shows(page.locator('.pvwrap', { hasText: 'Read the pinned rules' }).locator('.eph'))) || !(await shows(page.locator('.pvwrap', { hasText: 'Rules in short' })))) failed.push('embeds: the preview shows no private answer of the button');
    await page.click('.pop button:has-text("Done")');
    await settle(page);
    if (!(await gone(page.locator('.dbtn.need')))) failed.push('embeds: an answer button with an answer is still marked red');
    // Several steps: a chain starts with two steps, takes more, and keeps at least two.
    await page.locator('.live .drow button.add:not(.ghost)').first().click();
    await page.locator('.live .dbtn.link-b').nth(2).click();
    await page.selectOption('select[aria-label="what the button does"]', 'chain');
    if ((await until(() => page.locator('.pop .opts .fo').count(), (n) => n === 2)) !== 2) failed.push('embeds: a chain does not start with two steps');
    if (!(await until(() => page.locator('.pop button[aria-label="remove this step"]').first().isDisabled(), Boolean))) failed.push('embeds: a chain of two steps can lose a step');
    await page.click('.pop button:has-text("Add a step")');
    if ((await until(() => page.locator('.pop .opts .fo').count(), (n) => n === 3)) !== 3) failed.push('embeds: Add a step adds no step');
    // A step with no answer is marked, and the message could not be sent.
    for (const i of [0, 1, 2]) {
      if (!(await shows(page.locator('.pop .opts .fo').nth(i).locator('input.need')))) failed.push(`embeds: step ${i + 1} with no answer is not marked red`);
      await page.fill(`.pop .opts .fo >> nth=${i} >> input[aria-label="what this step says"]`, `Step ${i + 1}`);
    }
    await settle(page);
    if (!(await gone(page.locator('.dbtn.need')))) failed.push('embeds: a chain with its answers is still marked red');
    await page.click('.pop button:has-text("Done")');
    await page.locator('.mside .mcard').screenshot({ path: `${out}/embed_builder.png` });
    await page.click('.tabs button:has-text("Send")');
    if (!(await shows(page.locator('.chbtn.need')))) failed.push('embeds: no channel is not marked red');
    if (!(await until(() => page.locator('.card.send button:text-is("Send")').isDisabled(), Boolean))) failed.push('embeds: Send works without a channel');
    await page.click('.chbtn');
    await page.fill('input[aria-label="search channels"]', 'gen');
    await page.click('.chrow:has-text("general")');
    await page.click('.send .seg[aria-label="pings"] button:has-text("Users and roles it names")');
    await page.click('.card.send button:text-is("Send")');
    await page.waitForSelector('text=Sent. The new copy is in the Sent log.', { timeout: 5000 }).catch(() => failed.push('embeds: send failed'));
    await page.waitForSelector('.sentlog li', { timeout: 5000 }).catch(() => failed.push('embeds: Sent log is empty after a send'));
    await page.screenshot({ path: `${out}/embed_send.png` });
    await page.click('.sentlog li button:has-text("Edit message")');
    await page.waitForSelector('text=That copy now shows this version.', { timeout: 5000 }).catch(() => failed.push('embeds: edit failed'));
    // Send as a webhook: a name and an uploaded picture; the token never reaches the page.
    await page.click('.send .seg[aria-label="send as"] button:has-text("Webhook")');
    if (!(await until(() => page.locator('.card.send button:text-is("Send")').isDisabled(), Boolean))) failed.push('embeds: webhook without a name can be sent');
    await page.fill('input[aria-label="webhook name"]', 'News Desk');
    png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');
    await page.setInputFiles('input[aria-label="webhook picture file"]', { name: 'a.png', mimeType: 'image/png', buffer: png });
    await page.waitForFunction(() => /\/media\/[A-Za-z0-9_-]{43}\.png$/.test(document.querySelector('input[aria-label="webhook picture link"]')?.value || ''), null, { timeout: 5000 }).catch(() => failed.push('embeds: picture upload failed'));
    pic = await page.inputValue('input[aria-label="webhook picture link"]');
    got = await page.evaluate(async (u) => { const r = await fetch(new URL(u).pathname); return [r.status, r.headers.get('content-type'), r.headers.get('x-content-type-options')]; }, pic).catch(() => []);
    if (got[0] !== 200 || got[1] !== 'image/png' || got[2] !== 'nosniff') failed.push(`embeds: uploaded picture not served right: ${got}`);
    await page.click('.card.send button:text-is("Send")');
    await page.waitForSelector('text=Sent. The new copy is in the Sent log.', { timeout: 5000 }).catch(() => failed.push('embeds: webhook send failed'));
    await page.waitForSelector('.sentlog li:has-text("as the webhook")', { timeout: 5000 }).catch(() => failed.push('embeds: Sent log does not say webhook'));
    await page.screenshot({ path: `${out}/embed_webhook.png` });
    if ((await page.content()).includes('mock-webhook-token')) failed.push('embeds: webhook token reached the page');
    // A webhook deleted in Discord: Overview warns and links to the message, whose Sent log offers
    // "Send again here" (a normal send to the same channel with the same settings).
    require('child_process').execSync(`psql "${process.env.DATABASE_URL}" -qc "update message_sends set hook_gone_at = now() where webhook_id is not null"`);
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+)\/.*/, '$1/overview')}`);
    goneRow = page.locator('.chk', { hasText: 'Custom message webhook deleted' }).first();
    await goneRow.waitFor({ timeout: 8000 }).catch(() => failed.push('embeds: Overview has no deleted-webhook warning'));
    await settle(page);
    if (!(await goneRow.count()) || !(await goneRow.innerText()).includes('Send again here')) failed.push('embeds: deleted-webhook warning does not say how to resend');
    await page.screenshot({ path: `${out}/overview_webhook_gone.png` });
    await goneRow.locator('button:text-is("Open message")').click().catch(() => failed.push('embeds: deleted-webhook warning has no link'));
    await page.waitForSelector('.sentlog button:text-is("Send again here")', { timeout: 8000 }).catch(() => failed.push('embeds: link does not open the Sent log with Send again here'));
    await page.screenshot({ path: `${out}/embed_send_again.png` });
    await settle(page);
    if (!(await page.locator('.sentlog li', { hasText: 'can no longer be edited' }).locator('button:text-is("Edit message")').isDisabled())) failed.push('embeds: Edit message stays on for a copy whose webhook is gone');
    await page.click('.sentlog button:text-is("Send again here")');
    await page.waitForSelector('text=Sent. The new copy is in the Sent log.', { timeout: 5000 }).catch(() => failed.push('embeds: Send again here failed'));
    left = require('child_process').execSync(`psql "${process.env.DATABASE_URL}" -qAtc "select count(*) from message_sends s where hook_gone_at is null and webhook_id is not null"`).toString().trim();
    if (left !== '1') failed.push(`embeds: Send again here made ${left} new webhook copies, not 1`);
    // Sent log delete: the copy whose webhook is gone is deleted (as the bot) after a confirm, and its row goes.
    await settle(page);
    rowsBefore = await page.locator('.sentlog li').count();
    await page.locator('.sentlog li', { hasText: 'can no longer be edited' }).first().locator('button[aria-label="delete this copy"]').click();
    await page.screenshot({ path: `${out}/sent_delete_confirm.png` });
    await page.click('.modal button:text-is("Delete")');
    await page.waitForSelector('text=Copy deleted in Discord and removed from the Sent log.', { timeout: 8000 }).catch(() => failed.push('embeds: Sent log delete failed'));
    await page.waitForFunction((n) => document.querySelectorAll('.sentlog li').length === n - 1, rowsBefore, { timeout: 5000 }).catch(() => failed.push('embeds: deleted row still in the Sent log'));
    await page.screenshot({ path: `${out}/sent_delete_done.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/sent_delete_done_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
  });
  await part('Schedules', async () => {
    // Schedules: a weekly time, shown with its next runs, saved with its next run (the bot runs it).
    await page.click('.tabs button:has-text("Automation")');
    await page.click('button.add:has-text("Add new schedule")');
    if (!(await until(() => page.locator('.rule button:text-is("Save schedule")').isDisabled(), Boolean))) failed.push('schedules: a schedule without a channel can be saved');
    await page.click('.rule .chbtn');
    await page.fill('input[aria-label="search channels"]', 'gen');
    await page.click('.chrow:has-text("general")');
    await page.fill('.rule input[aria-label="time zone"]', 'Europe/Oslo');
    await page.dispatchEvent('.rule input[aria-label="time zone"]', 'change');
    await page.selectOption('.rule select[aria-label="kind of time"]', 'weekly');
    // Monday is picked from the start. The first click must count, also right after typing the zone.
    await page.click('.rule .chipset button:text-is("Fri")');
    await page.waitForSelector('.rule .nexts:has-text("Mon")', { timeout: 5000 }).catch(() => failed.push('schedules: no next runs shown'));
    await page.screenshot({ path: `${out}/schedule_edit.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/schedule_edit_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.click('.rule button:text-is("Save schedule")');
    await page.waitForSelector('text=Schedule saved.', { timeout: 5000 }).catch(() => failed.push('schedules: save failed'));
    await page.waitForSelector('.rcard:has-text("Mon, Fri")', { timeout: 5000 }).catch(() => failed.push('schedules: saved schedule not listed'));
    await page.screenshot({ path: `${out}/schedule_list.png` });
    if (psql("select count(*) from message_rules where kind = 'schedule' and enabled and next_at > now()") !== '1') failed.push('schedules: the save did not queue the next run');
    await page.click('.rcard button[aria-label="delete schedule"]');
    await page.click('.modal button:text-is("Delete")');
    await page.waitForSelector('text=Schedule deleted.', { timeout: 5000 }).catch(() => failed.push('schedules: delete failed'));
  });
  await part('Triggers', async () => {
    // Triggers: a word in #general, tried, saved; a queued answer goes out as a reply that never
    // pings, then deletes itself.
    await page.click('button.add:has-text("Add new trigger")');
    if (!(await until(() => page.locator('.trig button:text-is("Save trigger")').isDisabled(), Boolean))) failed.push('triggers: a trigger without a channel can be saved');
    await page.click('.trig .chbtn');
    await page.fill('input[aria-label="search channels"]', 'gen');
    await page.click('.chrow:has-text("general")');
    await page.fill('.trig input[aria-label="word, phrase or pattern"]', 'hello');
    await page.click('.trig button.add:has-text("Add word")');
    await page.fill('.trig input[aria-label="try a message"]', 'well Hello there');
    await page.waitForSelector('.trig p:has-text("Matches “hello”")', { timeout: 5000 }).catch(() => failed.push('triggers: Try a message did not match'));
    await page.fill('.trig input[aria-label="try a message"]', 'othello');
    await page.waitForSelector('.trig p:has-text("No trigger matches")', { timeout: 5000 }).catch(() => failed.push('triggers: whole words did not hold'));
    await page.screenshot({ path: `${out}/trigger_edit.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/trigger_edit_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.click('.trig button:text-is("Save trigger")');
    await page.waitForSelector('text=Trigger saved.', { timeout: 5000 }).catch(() => failed.push('triggers: save failed'));
    await page.waitForSelector('.rcard:has-text("“hello” in #general")', { timeout: 5000 }).catch(() => failed.push('triggers: saved trigger not listed'));
    if (psql("select count(*) from message_rules where kind = 'trigger' and enabled") !== '1') failed.push('triggers: the saved trigger is not on');
    await page.screenshot({ path: `${out}/trigger_list.png` });
    await page.click('.rcard button[aria-label="delete trigger"]');
    await page.click('.modal button:text-is("Delete")');
    await page.waitForSelector('text=Trigger deleted.', { timeout: 5000 }).catch(() => failed.push('triggers: delete failed'));
  });
  await part('Sticky', async () => {
    // Sticky: made in #general; the save queues the first post for the bot.
    await page.click('.tabs button:has-text("Automation")');
    await page.click('button.add:has-text("Add channel")');
    if (!(await until(() => page.locator('button:text-is("Save sticky")').isDisabled(), Boolean))) failed.push('sticky: a sticky without a channel can be saved');
    await page.click('.rule .chbtn');
    await page.fill('input[aria-label="search channels"]', 'gen');
    await page.click('.chrow:has-text("general")');
    await page.screenshot({ path: `${out}/sticky_edit.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/sticky_edit_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.click('button:text-is("Save sticky")');
    await page.waitForSelector('text=Sticky message saved.', { timeout: 5000 }).catch(() => failed.push('sticky: save failed'));
    await page.waitForSelector('.rcard:has-text("#general")', { timeout: 5000 }).catch(() => failed.push('sticky: saved sticky not listed'));
    if (psql("select count(*) from sticky_runs") !== '1') failed.push('sticky: the save did not queue a post');
    await page.screenshot({ path: `${out}/sticky_list.png` });
    // Its webhook deleted in Discord: the card says so (it clears at the next repost).
    psql("with s as (insert into message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail, source, hook_gone_at) select embed_id, guild_id, channel_id, 1, '{}', 0, '', 'sticky', now() from sticky_msgs returning id, channel_id) update sticky_msgs k set send_id = s.id, posted_id = 1 from s where k.channel_id = s.channel_id");
    await page.click('.tabs button:has-text("Send")');
    await page.click('.tabs button:has-text("Automation")');
    await page.waitForSelector('.rcard .err:has-text("webhook for this copy was deleted")', { timeout: 5000 }).catch(() => failed.push('sticky: no notice for a deleted webhook'));
    await page.screenshot({ path: `${out}/sticky_hook_gone.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/sticky_hook_gone_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.click('.rcard button[aria-label="remove sticky"]');
    await page.click('.modal button:text-is("Remove")');
    await page.waitForSelector('text=Sticky message removed.', { timeout: 5000 }).catch(() => failed.push('sticky: remove failed'));
  });
  await part('Tag', async () => {
    // Tag: set in the Automation tab (the bot posts it on /tag).
    await page.fill('#mbtag', 'Rules');
    await page.click('button:text-is("Save tag")');
    await page.waitForSelector('text=Tag saved.', { timeout: 5000 }).catch(() => failed.push('tag: save failed'));
    if (psql("select count(*) from embeds where tag = 'rules'") !== '1') failed.push('tag: not stored lower case');
    await page.screenshot({ path: `${out}/tag_card.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/tag_card_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.click('button:text-is("Remove tag")');
    await page.waitForSelector('text=Tag removed.', { timeout: 5000 }).catch(() => failed.push('tag: remove failed'));
    await page.click('button.back:has-text("Custom messages")');
    if (!(await shows(page.locator('.mrow', { hasText: 'e2e' }).locator('.states .tip[aria-label^="Sent:"]')))) failed.push('embeds: list shows no Sent icon');
    sent = await (await fetch(`${mock}/sent`)).json();
    if (!sent.some((m) => m.method === 'PATCH' && /\/messages\/\d+$/.test(m.path) && m.body.includes('Hello'))) failed.push('embeds: no edit reached Discord');
    post = sent.find((m) => /\/messages$/.test(m.path) && m.body.includes('Hello'));
    hooked = sent.find((m) => /^\/webhooks\/500000000000000001\/mock-webhook-token\?wait=true&with_components=true$/.test(m.path));
    if (!hooked || !hooked.body.includes('"username":"News Desk"') || !/"avatar_url":"http[^"]*\/media\/[A-Za-z0-9_-]{43}\.png"/.test(hooked.body)) failed.push(`embeds: webhook send is wrong: ${hooked && hooked.body}`);
    if (!post || !post.body.includes('"allowed_mentions":{"parse":[],"roles":[],"users":[]}') && !post.body.includes('"allowed_mentions":{"parse":[],"users":[],"roles":[]}')) failed.push(`embeds: pings setting not sent: ${post && post.body}`);
    if (!post || !post.body.includes('example.com/rules') || /"timestamp":"now"/.test(post.body)) failed.push(`embeds: posted body is wrong: ${post && post.body}`);
    if (!post || !post.body.includes('"custom_id":"mb:') || post.body.includes('"answer"') || post.body.includes('{guild.name}') || !/<t:\d+:R>/.test(post.body) || !post.body.includes('<:tb_wave:400000000000000001>')) failed.push(`embeds: menu, variable, time or emoji not sent right: ${post && post.body}`);
  });
  await part('Notes', async () => {
    // Notes: an edit keeps the created time and shows up in the note's history.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1notes')}`);
    // The page rebuilds its form when its data arrives; a fill before that is lost and Add note answers 400.
    await page.waitForLoadState('networkidle');
    await page.fill('input[aria-label="search a member or paste an ID"]', '200000000000000042');
    await page.keyboard.press('Enter');
    tag = Date.now();
    await page.fill('input[aria-label="new note"]', `first note ${tag}`);
    await page.click('text=Add note');
    // Newest note first; earlier runs may have left notes behind.
    // Wait for this run's note: older notes are listed at once, and the reload that adds the new one on top would swap the card under the fill.
    await page.waitForFunction((t) => document.querySelector('input[aria-label="note text"]')?.value === t, `first note ${tag}`, { timeout: 5000 }).catch(() => failed.push('notes: added note not listed'));
    card = page.locator('.card:has(input[aria-label="note text"])').first();
    await card.locator('input[aria-label="note text"]').fill(`edited note ${tag}`);
    await card.locator('button', { hasText: 'Save' }).click();
    await card.locator('summary', { hasText: 'History (1)' }).click({ timeout: 5000 }).catch(() => failed.push('notes: no history after edit'));
    if (!(await shows(card.locator('li', { hasText: `first note ${tag} → edited note ${tag}` })))) failed.push('notes: history misses the change');
    await page.screenshot({ path: `${out}/notes_history.png` });
  });
  await part('Log setup', async () => {
    // Log setup reuses the public "Logs" category and makes it private (hides it from @everyone).
    // Setup is a sensitive action; mark the session as stepped up instead of driving TOTP.
    require('child_process').execSync(`psql "${process.env.DATABASE_URL}" -qc "update dash_session set step_up_until = now() + interval '1 hour', step_up_guild = ${gid}"`);
  });
  await part('A message on another page', async () => {
    // A message on another page: Edit this message opens that message on Default messages, and Back returns to the page.
    for (const [pg, key] of [['tickets', 'ticket.greeting'], ['joingate', 'dm.join_gate']]) {
      await page.goto(`${base}/#/${gid}/${pg}`);
      const edit = page.locator('main .msgprev button', { hasText: 'Edit this message' }).first();
      await edit.waitFor({ timeout: 8000 }).catch(() => failed.push(`${pg}: no message preview with Edit this message`));
      await settle(page);
      if (!(await edit.count())) continue;
      await edit.click();
      await page.waitForFunction((k) => location.hash.includes(`/bot_messages/${k}/from/`), key, { timeout: 8000 }).catch(() => failed.push(`${pg}: Edit this message did not open ${key}`));
      await page.locator('main button.back').last().click({ timeout: 8000 }).catch(() => failed.push(`${pg}: the message editor has no Back to the page`));
      await page.waitForFunction((p) => location.hash.endsWith(`/${p}`), pg, { timeout: 8000 }).catch(() => failed.push(`${pg}: Back did not return to the page`));
    }
  });
  await part('Module switches', async () => {
    // The sidebar module switch: turning off asks first, turning on does not; both save through the section's PUT.
    await page.goto(`${base}/#/${gid}/module/anti_nuke`);
    SW = 'nav input.sw[aria-label="Anti Nuke on or off"]';
    // Every module shows its master switch, open or not.
    await page.waitForSelector(SW, { timeout: 8000 }).catch(() => {});
    await settle(page);
    navSw = await page.$$eval('nav input.sw', (l) => l.map((e) => e.getAttribute('aria-label')).sort().join());
    if (navSw !== 'Anti Nuke on or off,Auto Mod on or off,Community on or off,Logging on or off,Messages on or off,Moderation on or off,Protection on or off,Server Joins on or off,Tickets on or off') failed.push(`module switch: sidebar shows ${navSw}`);
    // The side menu sections: a title closes and opens its rows, a closed one stays closed after a reload, and a page inside it opens it.
    const modTitle = () => page.locator('nav button.nav-label', { hasText: 'Modules' });
    await modTitle().click();
    const shut = await page.waitForFunction(() => document.querySelector('nav button.nav-label[aria-expanded=false]') && !document.querySelector('nav input.sw'), null, { timeout: 5000 }).then(() => true).catch(() => false);
    if (!shut) failed.push('menu sections: Modules does not close');
    // The one fold arrow (FoldArrow): up on an open section, down on a closed one.
    const arrows = await page.$$eval('nav button.nav-label', (l) => l.map((b) => `${b.textContent.trim()}:${b.querySelector('.fold.open') ? 'up' : 'down'}`).join());
    if (arrows !== 'General:up,Modules:down,Tools:up') failed.push(`menu sections: fold arrows are ${arrows}`);
    await page.goto(`${base}/#/${gid}/permits`);
    await page.reload();
    await page.waitForSelector('nav button.nav-label', { timeout: 8000 }).catch(() => {});
    await settle(page);
    if ((await modTitle().getAttribute('aria-expanded')) !== 'false') failed.push('menu sections: a closed section opens again after a reload');
    await page.goto(`${base}/#/${gid}/module/anti_nuke`);
    await page.waitForSelector(SW, { timeout: 8000 }).catch(() => failed.push('menu sections: a page inside a closed section does not open it'));
    // A part with its own on/off shows its switch on the module page.
    await page.goto(`${base}/#/${gid}/module/server_joins`);
    partSw = await page.waitForFunction(() => document.querySelectorAll('main a.card.link input.sw').length === 4, null, { timeout: 8000 }).then(() => true).catch(() => false);
    if (!partSw) failed.push('part switch: Server Joins does not show 4 part switches');
    // Community: Greetings, Giveaways, Reaction roles, Sticky roles and Temporary channels have a switch, Forms only an arrow.
    await page.goto(`${base}/#/${gid}/module/community`);
    commSw = await page.waitForFunction(() => document.querySelectorAll('main a.card.link').length >= 6 && document.querySelectorAll('main a.card.link input.sw').length === 5, null, { timeout: 8000 }).then(() => true).catch(() => false);
    if (!commSw) failed.push('part switch: Community does not show its cards with 5 part switches');
    // Protection: the Golden Channel has its own switch, with no module switch above it.
    await page.goto(`${base}/#/${gid}/module/protection`);
    protSw = await page.waitForFunction(() => document.querySelectorAll('main a.card.link').length >= 4 && document.querySelectorAll('main a.card.link input.sw').length === 1, null, { timeout: 8000 }).then(() => true).catch(() => false);
    if (!protSw) failed.push('part switch: Protection does not show its 4 cards with the Golden Channel switch');
    await page.goto(`${base}/#/${gid}/module/anti_nuke`);
    sw = page.locator(SW);
    await sw.waitFor({ timeout: 8000 }).catch(() => failed.push('module switch: none in the sidebar'));
    await settle(page);
    swWas = await sw.isChecked().catch(() => null);
    if (swWas !== null) {
      if (!swWas) await sw.click(); // make sure it starts On
      await page.waitForFunction((SW) => document.querySelector(SW)?.checked, SW, { timeout: 8000 }).catch(() => failed.push('module switch: did not turn on'));
      await sw.click();
      if (!(await page.locator('.modal').waitFor({ timeout: 3000 }).then(() => true).catch(() => false))) failed.push('module switch: no confirm before turning off');
      await page.locator('.modal button.danger').click();
      await page.waitForFunction((SW) => document.querySelector(SW) && !document.querySelector(SW).checked, SW, { timeout: 8000 }).catch(() => failed.push('module switch: did not turn off'));
      await sw.click(); // On again: no dialog
      await page.waitForFunction((SW) => document.querySelector(SW)?.checked, SW, { timeout: 8000 }).catch(() => failed.push('module switch: did not turn back on'));
      if (await page.locator('.modal').count()) failed.push('module switch: asked before turning on');
      if (!swWas) { await sw.click(); await page.locator('.modal button.danger').click(); }
    }
    await settle(page);
    setup = await page.evaluate(async (g) => {
      const csrf = (await (await fetch('/api/me')).json()).csrf;
      // The switch above saves in the background, so its save can land after this read: read again then.
      let r;
      for (let i = 0; i < 5; i++) {
        const { version } = await (await fetch(`/api/guilds/${g}/config`)).json();
        r = await fetch(`/api/guilds/${g}/logging/setup`, {
          method: 'POST', headers: { 'content-type': 'application/json', 'x-csrf-token': csrf },
          body: JSON.stringify({ expected_version: version }),
        });
        if (r.status !== 409) break;
        await new Promise((ok) => setTimeout(ok, 500));
      }
      return `${r.status} ${await r.text()}`;
    }, gid);
    after = await (await fetch(`${mock}/sent`)).json();
    if (!after.some((m) => m.path === `/channels/300000000000000002/permissions/${gid}`)) failed.push(`log setup: public Logs category not made private (${setup})`);
  });
  await part('Pages that are off', async () => {
    // One line at the top says it, with a button that turns the page on; the cards say nothing.
    const at = (p) => page.goto(`${base}/#/${gid}/${p}`);
    const saved = (k) => psql(`select coalesce(config #>> '{${k}}', 'null') from guild_config where guild_id = ${gid} order by version desc limit 1`);
    const line = page.locator('main .note.offline');
    for (const p of ['raider_list', 'joinraid']) {
      if (saved(`${p},enabled`) === 'true') { failed.push(`off line: ${p} is on already`); continue; }
      await at(p);
      const name = p === 'joinraid' ? 'Join Raid' : 'Raider List';
      await line.waitFor({ timeout: 8000 }).catch(() => failed.push(`off line: none on ${p}`));
      await settle(page);
      const text = await line.innerText().catch(() => '');
      if (!text.includes(`${name} is off, so nothing here runs.`)) failed.push(`off line: ${p} says ${text}`);
      if (await page.locator('main .cards .offnote:visible').count()) failed.push(`off line: a card of ${p} says it too`);
      await line.locator('button').click({ timeout: 5000 }).catch(() => failed.push(`off line: ${p} has no button`));
      await settle(page);
      if (!(await gone(line))) failed.push(`off line: ${p} keeps its line after the button`);
      if (saved(`${p},enabled`) !== 'true') failed.push(`off line: the button did not turn ${p} on`);
    }
    // "Share what Brim catches here" is the saved key no_collect the other way round.
    await at('raider_list');
    const share = page.locator('main [role=group][aria-label="Share what Brim catches here"] input.sw');
    await share.waitFor({ timeout: 8000 }).catch(() => failed.push('raider list: no sharing switch'));
    await settle(page);
    if (!(await share.isChecked().catch(() => false))) failed.push('raider list: sharing shows off while it is on');
    await share.click();
    await page.locator('main .bar').getByRole('button', { name: 'Save', exact: true }).click();
    await until(() => saved('raider_list,no_collect'), (v) => v === 'true');
    if (saved('raider_list,no_collect') !== 'true') failed.push(`raider list: sharing off saved no_collect = ${saved('raider_list,no_collect')}`);
    // One choice writes the three numbers; other numbers show as Custom, and Custom puts them back.
    await at('joinraid');
    const strict = page.locator('main [role=group][aria-label="How strict"] select');
    await strict.waitFor({ timeout: 8000 }).catch(() => failed.push('join raid: no How strict choice'));
    await settle(page);
    if ((await strict.inputValue()) !== 'Normal') failed.push(`join raid: a new server shows ${await strict.inputValue()}`);
    await strict.selectOption('Loose');
    await page.locator('main .bar').getByRole('button', { name: 'Save', exact: true }).click();
    await until(() => saved('joinraid,id_flag_min'), (v) => v === '6');
    if (saved('joinraid,id_flag_min') !== '6' || saved('joinraid,id_granularity') !== 'Hour') failed.push('join raid: Loose did not save its numbers');
    await page.locator('details.adv > summary').click();
    const min = page.locator('main [role=group][aria-label="Minimum matches"] .step input');
    await min.fill('9');
    await min.press('Tab');
    if (!(await until(() => strict.inputValue(), (v) => v === 'Custom'))) failed.push('join raid: other numbers do not show as Custom');
    await page.locator('main .bar').getByRole('button', { name: 'Save', exact: true }).click();
    await until(() => saved('joinraid,id_flag_min'), (v) => v === '9');
    await settle(page);
    await strict.selectOption('Strict');
    await strict.selectOption('Custom');
    await settle(page);
    if ((await min.inputValue()) !== '9') failed.push('join raid: Custom does not put the saved numbers back');
    if (!(await gone(page.locator('main .fade-wrap:not(.out) > .bar')))) failed.push('join raid: Custom again leaves something to save');
    // An old link to the page of rows opens the page itself, and its menu row is marked.
    for (const [old, h1] of [['module/tickets', 'Tickets'], ['module/logging', 'Logging'], ['module/anti_nuke', 'Anti Nuke']]) {
      await at(old);
      await page.locator('main .head h1', { hasText: h1 }).waitFor({ timeout: 8000 }).catch(() => failed.push(`${old}: does not open ${h1}`));
      if (!(await shows(page.locator('main .tabs a.on')))) failed.push(`${old}: shows no open tab`);
      if (!(await shows(page.locator('nav a.on', { hasText: h1 })))) failed.push(`${old}: the menu does not mark ${h1}`);
    }
  });
  await part('Permits', async () => {
    // Permits: a sortable list and one add button, also with no permits of your own. Extra Owner and Trusted Admin are
    // fixed rows with a lock; a permit row moves with the arrow keys; Delete is in Edit, not on the row.
    await page.goto(`${base}/#/${gid}/permits`);
    await page.waitForSelector('.card.slist', { timeout: 8000 }).catch(() => failed.push('permits: no sortable list'));
    await settle(page);
    permitAdds = await page.locator('button.add:has-text("Add new permit")').count();
    if (permitAdds !== 1) failed.push(`permits: ${permitAdds} Add new permit buttons, want 1`);
    if ((await page.locator('.slist .srow.fixed .grip').count()) !== 2) failed.push('permits: Extra Owner / Trusted Admin rows have no lock');
    for (const nm of ['P1', 'P2']) {
      await page.click('button.add:has-text("Add new permit")');
      await page.fill('.modal input[aria-label="permit name"]', nm);
      await page.press('.modal input[aria-label="permit name"]', 'Tab');
      if (nm === 'P1' && !(await shows(page.locator('.modal button.danger:has-text("Delete")')))) failed.push('permits: no Delete in the Edit dialog');
      await page.click('.modal button:has-text("Apply")');
      await page.waitForSelector('.modal', { state: 'detached' }).catch(() => {});
    }
    await settle(page);
    rowNames = () => page.$$eval('.slist .srow:not(.fixed) .sname b', (b) => b.map((x) => x.textContent));
    await page.focus('.slist .srow[data-i="0"]');
    await page.keyboard.press('ArrowDown');
    await settle(page);
    permitOrder = await rowNames();
    if (permitOrder.join() !== 'P2,P1') failed.push(`permits: ArrowDown did not move the row (${permitOrder})`);
    focused = await page.evaluate(() => document.activeElement?.getAttribute('aria-label'));
    if (focused !== 'P1') failed.push(`permits: focus left the moved row (${focused})`);
    rowBtns = await page.$$eval('.slist .srow button', (b) => b.map((x) => x.textContent.trim()).filter((t) => t !== 'Edit'));
    if (rowBtns.length) failed.push(`permits: row buttons other than Edit: ${rowBtns}`);
    // A mouse drags the row from its grip (the shared drag); Delete is in Edit and asks first.
    {
      await settle(page);
      const g = await page.locator('.slist .srow[data-i="1"] .grip').boundingBox(), t = await page.locator('.slist .srow[data-i="0"]').boundingBox();
      await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
      await page.mouse.down();
      await page.mouse.move(g.x + 10, t.y + 4, { steps: 20 });
      await page.mouse.up();
    }
    await settle(page);
    if ((await rowNames()).join() !== 'P1,P2') failed.push(`permits: drag did not move the row (${await rowNames()})`);
    await page.click('.slist .srow[data-i="0"] button:has-text("Edit")');
    await page.click('.modal button.danger:has-text("Delete")');
    await page.click('.modal[aria-label="Delete permit"] button.danger:has-text("Delete")');
    await page.waitForSelector('.modal', { state: 'detached' }).catch(() => failed.push('permits: a dialog stayed open after Delete'));
    if ((await rowNames()).join() !== 'P2') failed.push(`permits: Delete in Edit did not remove the permit (${await rowNames()})`);
    await page.click('.bar button:has-text("Cancel")');
  });
  await part('Staff role', async () => {
    // Staff role (owner decision 2026-11-25): one switch card, off by default. On makes the role;
    // off asks first and names what changes; the setup wizard shows the same card.
    staffSw = page.locator('.card.staffrole input[role="switch"]');
    await staffSw.waitFor({ timeout: 8000 }).catch(() => failed.push('permits: no Staff role card'));
    await settle(page);
    if (await staffSw.isChecked().catch(() => true)) failed.push('permits: the Staff role is on by default');
    await staffSw.click().catch(() => {});
    await page.waitForSelector('.card.staffrole input[role="switch"]:checked', { timeout: 8000 }).catch(() => failed.push('permits: the Staff role did not turn on'));
    await staffSw.click().catch(() => {});
    await page.waitForSelector('.modal[aria-label="Turn the Staff role off?"]', { timeout: 5000 }).catch(() => failed.push('permits: no confirm before turning the Staff role off'));
    await settle(page);
    if (!(await page.locator('.modal', { hasText: 'the Staff role. Brim deletes the Staff role' }).count())) failed.push('permits: the Staff role popup does not say what changes');
    await page.locator('.modal button.danger:has-text("Turn off")').click().catch(() => {});
    await page.waitForSelector('.card.staffrole input[role="switch"]:not(:checked)', { timeout: 8000 }).catch(() => failed.push('permits: the Staff role did not turn off'));
    // A picked role: the next sync takes it from members who are not staff, so it asks first with the count.
    await page.locator('.card.staffrole .lp input').click().catch(() => {});
    await page.locator('.lpl li[role=option]', { hasText: 'Viewers' }).click().catch(() => failed.push('permits: the Staff role picker lists no Viewers role'));
    await staffSw.click().catch(() => {});
    await page.waitForSelector('.modal[aria-label="Use this role as the Staff role?"]', { timeout: 8000 }).catch(() => failed.push('permits: no confirm before using a picked role'));
    await settle(page);
    if (!(await page.locator('.modal', { hasText: '1 member holds @Viewers now and is not staff' }).count())) failed.push('permits: the pick confirm does not count who loses the role');
    await page.locator('.modal button:has-text("Cancel")').click().catch(() => {});
    if (await until(() => staffSw.isChecked().catch(() => true), (v) => !v)) failed.push('permits: Cancel still turned the Staff role on');
    await openSetup(2);
    await page.locator('.setup-adv > summary').click();
    await page.waitForSelector('.setup .card.staffrole input[role="switch"]', { timeout: 8000 }).catch(() => failed.push('wizard: no Staff role switch under Advanced in the staff step'));
  });
  await part('History', async () => {
    // History: Roll back opens a box with a switch for each part that differs; the Permits switch starts off.
    // Cancel closes it and changes nothing.
    await page.goto(`${base}/#/${gid}/history`);
    await page.waitForSelector('button:text-is("Roll back")', { timeout: 8000 }).catch(() => failed.push('history: no Roll back button'));
    await settle(page);
    if (await page.locator('main button:text-is("Export settings")').count()) failed.push('history: the settings export is still here, not on Backups');
    history = await page.locator('button:text-is("Roll back")').count();
    if (!(await page.locator('main h3:text-is("Other changes")').count())) failed.push('history: no list of the other changes');
    if (history && !/^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d/.test(await page.locator('.caselist .card b').first().innerText())) failed.push('history: a version is not named by its time');
    if (history) {
      await page.locator('button:text-is("Roll back")').last().click();
      await page.waitForSelector('[role="dialog"][aria-label="Roll back"]', { timeout: 5000 }).catch(() => failed.push('history: Roll back opened no box'));
      await settle(page);
      const permitsOn = await page.locator('[role="dialog"] .row.tog:has(label:text-is("Permits")) input.sw').evaluateAll((e) => e.map((x) => x.checked)).catch(() => []);
      if (permitsOn.includes(true)) failed.push('history: the Permits switch starts on');
      await page.locator('[role="dialog"] button:text-is("Cancel")').click().catch(() => failed.push('history: no Cancel in the Roll back box'));
      await page.waitForSelector('[role="dialog"][aria-label="Roll back"]', { state: 'detached', timeout: 3000 }).catch(() => failed.push('history: Cancel did not close the box'));
    }
    // An ordinary change shows only here, so the lines past the first 50 are on the next page.
    psql(`insert into dashboard_audit (guild_id, user_id, text, at) select ${gid}, 0, 'e2e old line ' || n, now() - interval '80 days' from generate_series(1, 60) n`);
    await page.reload();
    const lines = page.locator('main .actionlist .card');
    await lines.first().waitFor({ timeout: 8000 }).catch(() => failed.push('history: the other changes did not load'));
    await settle(page);
    if ((await lines.count()) !== 50) failed.push(`history: ${await lines.count()} other changes on the first page, not 50`);
    const first = await lines.first().innerText().catch(() => '');
    const next = page.locator('main .pager button[aria-label="next page"]').last();
    if (await next.isEnabled().catch(() => false)) {
      await next.click();
      await page.waitForFunction((t) => document.querySelector('main .actionlist .card')?.innerText !== t, first, { timeout: 5000 }).catch(() => failed.push('history: the next page shows the same other changes'));
    } else failed.push('history: no next page of the other changes');
    psql(`delete from dashboard_audit where guild_id = ${gid} and text like 'e2e old line %'`);
  });
  await part('Backups', async () => {
    // Backups (layout PR 6): no browser frame around the settings; a backup's own page is a route with a crumb
    // ("Backups › Backup #code"), no "Go back" button. An unknown code shows the list and says so.
    await page.goto(`${base}/#/${gid}/backups`);
    await page.waitForSelector('#grp-general', { timeout: 8000 }).catch(() => failed.push('backups: no settings cards'));
    // Recovery: the settings export and import sit on Backups, and each Recovery page links the other two.
    await settle(page);
    if (!(await page.locator('main button:text-is("Export settings")').count())) failed.push('backups: no settings export');
    if ((await page.locator('main p.muted:has-text("Other ways back") a').count()) !== 2) failed.push('backups: the line to History and Revert Center is missing');
    await settle(page);
    frame = await page.evaluate(() => [...document.querySelectorAll('main fieldset')].map((f) => getComputedStyle(f).borderTopStyle).filter((b) => b !== 'none'));
    if (frame.length) failed.push(`backups: fieldset frame ${frame}`);
    await page.goto(`${base}/#/${gid}/backups/zzzzzz`);
    await page.waitForSelector('text=There is no backup #zzzzzz', { timeout: 8000 }).catch(() => failed.push('backups: unknown code not reported'));
    await settle(page);
    if (!(await page.locator('.head small a:has-text("Backups")').count())) failed.push('backups: detail crumb has no link back to Backups');
    if (await page.locator('main button:has-text("Go back")').count()) failed.push('backups: a Go back button is left');
    if (!(await page.locator('button:has-text("Create backup")').isVisible())) failed.push('backups: list hidden after an unknown code');
  });
  await part('Update page', async () => {
    // Update page: the mock user owns the app; no updater runs here, so the page says how to start it.
    await page.goto(`${base}/#/update`);
    await page.waitForSelector('text=The updater is not running', { timeout: 5000 }).catch(() => failed.push('update: no updater notice'));
    await settle(page);
    if (!(await page.locator('header a[href="#/update"]').count())) failed.push('update: no header link for the bot owner');
    // An update found: each merged pull request's line shows under Newest, as plain text (GitHub is not reachable here).
    a = 'a'.repeat(40), b = 'b'.repeat(40);
    await page.route('**/api/update', (r) => r.fulfill({ json: { current: a, latest: { sha: b, title: 'Merge pull request #244 from x/y' }, newer: true, updater: true, updater_sha: 'a'.repeat(40), run: null, estimate: [2, 60, 10, 10, 20],
      changes: [{ pr: 244, what: 'Message Builder phase 8: drop the old embed column' }, { pr: 243, what: '<b>Setup wizard</b> redesign' }, { pr: 242, what: '' }], more: 2,
      builds: [{ sha: b, version: 'v1.1.0', at: '2026-11-21T18:00:00Z' }, { sha: a, version: 'v1.0.0', at: '2026-11-20T18:00:00Z', changes: Array.from({ length: 12 }, (_, i) => ({ what: `Running change ${i + 1}` })) }, { sha: 'c'.repeat(40), version: 'v0.9.0', at: '2026-11-19T18:00:00Z', changes: [{ what: 'Older change' }], notes: '## Brim v0.9.0\n\n### Feeds\n- **New:** An older note.' }] } }));
    await page.reload();
    // Releases show by version: the update box names v1.1.0 with its button on the right, the Running box v1.0.0.
    await page.waitForSelector('.card:has(h3:text-is("New update available")) code:text-is("v1.1.0")', { timeout: 5000 }).catch(() => failed.push('update: the update box does not name the release'));
    await settle(page);
    if (!(await page.locator('.card:has(h3:text-is("Running")) code:text-is("v1.0.0")').count())) failed.push('update: Running does not name the release');
    // The running version is a link like the versions in the lists, with the changes it brought under it (10, then "and N more").
    if (!(await page.locator(`.card:has(h3:text-is("Running")) a[href$="/releases/tag/v1.0.0"] code:text-is("v1.0.0")`).count())) failed.push('update: the running version does not link to its release');
    if (await page.locator('main a[href*="/commit/"]:has(code)').count()) failed.push('update: a version links to a commit, not its release');
    if (!(await page.locator('.card:has(h3:text-is("New update available")) a code:text-is("v1.1.0")').count())) failed.push('update: the new version is not a link');
    // The line above the list of changes reads "See what's new in v1.1.0:", with a colon because the list follows.
    await page.locator('.card:has(h3:text-is("New update available")) p', { hasText: /^See what's new in v1\.1\.0:$/ }).waitFor({ timeout: 5000 }).catch(() => failed.push('update: the update box does not say "See what\'s new in v1.1.0:"'));
    if ((await page.locator('.card:has(h3:text-is("Running")) li', { hasText: /^Running change/ }).count()) !== 10) failed.push('update: Running does not show 10 change lines of the running release');
    if (!(await page.locator('.card:has(h3:text-is("Running")) li', { hasText: 'and 2 more' }).count())) failed.push('update: Running has no "and N more"');
    // Older releases list no changes: only the new update and the running version do.
    if (await page.locator('.card:has(h3:text-is("Older releases")) li', { hasText: /Older change|An older note/ }).count()) failed.push('update: an older release shows its changes');
    if ((await page.locator('main .card').first().locator('h3').first().innerText()) !== 'New update available') failed.push('update: the update box is not the first card');
    await settle(page);
    upBox = await page.evaluate(() => { const c = document.querySelector('main .card'); const h = c.querySelector('h3').getBoundingClientRect(), b = c.querySelector('button.go').getBoundingClientRect(), k = c.getBoundingClientRect(); return { right: b.right > k.left + k.width / 2, level: b.top < h.bottom && b.bottom > h.top }; });
    if (!upBox.right || !upBox.level) failed.push('update: Update now is not on the right, level with the title');
    await page.waitForSelector('li:has-text("Message Builder phase 8")', { timeout: 5000 }).catch(() => failed.push('update: no change lines'));
    if (!(await page.locator('li', { hasText: '<b>Setup wizard</b>' }).count())) failed.push('update: a change line is not shown as plain text');
    if (!(await page.locator('li', { hasText: 'and 2 more' }).count())) failed.push('update: no "and N more"');
    // Older releases hold only releases that are older: not the newest (the Update button offers it) and not the one that runs.
    await page.waitForSelector('.card:has(h3:text-is("Older releases")) li:has-text("v0.9.0")', { timeout: 5000 }).catch(() => failed.push('update: Older releases lacks v0.9.0'));
    if (await page.locator('.card:has(h3:text-is("Older releases")) li', { hasText: /v1\.1\.0|v1\.0\.0/ }).count()) failed.push('update: Older releases lists the newest or the running release');
    await page.screenshot({ path: `${out}/update.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/update_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    // A run: queued and running show in the update box (it says Updating), a finished one under Running; the first card never moves.
    topOf = () => settle(page).then(() => page.evaluate(() => { const c = document.querySelector('main .card'); return { text: c.innerText, top: Math.round(c.getBoundingClientRect().top), cards: document.querySelectorAll('main .card').length }; }));
    base1 = { current: a, latest: { sha: b }, newer: true, updater: true, updater_sha: 'a'.repeat(40), estimate: [2, 60, 10, 10, 20], changes: [], more: 0, builds: [{ sha: b, version: 'v1.1.0', at: '2026-11-21T18:00:00Z', notes: '## Brim v1.1.0\n\nIntro.\n\n### Feeds\n- **New:** A feed for *Releases*. <img src=x onerror=alert(1)> (#9)' }, { sha: a, version: 'v1.0.0', at: '2026-11-20T18:00:00Z' }] };
    beforeTop = null;
    for (const run of [{ status: 'queued', step: 0 }, { status: 'running', step: 1, step_elapsed: 3, step_times: [2] }, { status: 'done', step: 4, to_sha: b, step_times: [2, 5, 5, 5, 5] }]) {
      await page.route('**/api/update', (r) => r.fulfill({ json: { ...base1, current: run.status === 'done' ? b : a, newer: run.status !== 'done', run } }));
      await page.reload();
      await page.waitForSelector('main .card h3:text-is("Running")', { timeout: 5000 }).catch(() => failed.push(`update: no Running box in the ${run.status} state`));
      const c = await topOf();
      if (run.status !== 'done' && c.cards < 3) failed.push(`update: the update box is missing in the ${run.status} state`);
      if (run.status === 'done' && c.text.includes('New update available')) failed.push('update: the update box shows after the update');
      if (await page.locator('h3:text-is("Last update")').count()) failed.push('update: a Last update card is shown');
      if (beforeTop !== null && c.top !== beforeTop) failed.push(`update: the top card moved from ${beforeTop} to ${c.top} in the ${run.status} state`);
      beforeTop = c.top;
      if (run.status !== 'done' && !c.text.includes('Updating')) failed.push(`update: no Updating title in the ${run.status} state`);
      if (run.status === 'running' && !(await page.locator('main .card .wizprog').count())) failed.push('update: no progress bar while running');
      if (run.status !== 'done' && c.text.includes('up to date')) failed.push('update: shows up to date before the update is done');
      if (run.status === 'done' && c.text.includes('Updated to')) failed.push('update: an Updated to line is shown');
      // A release text shows as the list of changes: its bullets only (no headings), escaped, with the kind word in bold.
      const box = page.locator(run.status === 'done' ? '.card:has(h3:text-is("Running"))' : 'main .card >> nth=0');
      if (!(await box.locator('ul.small li b:text-is("New:")').count())) failed.push(`update: the release text is not the list of changes in the ${run.status} state`);
      if (await box.locator('h3:text-is("Feeds")').count() || (await box.innerText()).includes('Intro.')) failed.push(`update: the release text shows more than its bullets in the ${run.status} state`);
      if (await page.locator('main li img').count()) failed.push('update: a release text drew raw HTML');
      await page.unroute('**/api/update');
    }
    // A new release whose images are not out yet: Running says where they are, and no update is offered.
    for (const [images, text, cls] of [['checks', 'v1.2.0 is out.', 'muted'], ['building', 'The images of v1.2.0 are being built.', 'muted'], ['failed', 'The images of v1.2.0 could not be built', 'warn']]) {
      await page.route('**/api/update', (r) => r.fulfill({ json: { ...base1, current: b, newer: false, run: null, release: { version: 'v1.2.0', images } } }));
      await page.reload();
      await page.waitForSelector(`.card:has(h3:text-is("Running")) p.${cls}:has-text("${text}")`, { timeout: 5000 }).catch(() => failed.push(`update: no ${images} line for the new release`));
      await settle(page);
      if (await page.locator('h3:text-is("New update available")').count()) failed.push(`update: an update is offered while the images are ${images}`);
      if (images === 'building') await page.screenshot({ path: `${out}/update_release.png` });
      await page.unroute('**/api/update');
    }
  });
  await part('2FA reset with a Rescue Key', async () => {
    // The 2FA prompt offers a reset with a Rescue Key to an account that has 2FA: the key step, then the new authenticator step.
    // The server side has its own test (secure.rs); here the two answers come from routes.
    await page.route('**/api/me', async (r) => { const res = await r.fetch(); r.fulfill({ response: res, json: { ...(await res.json()), totp_enrolled: true } }); });
    await page.route('**/api/totp/reset', (r) => r.fulfill({ json: { secret: 'JBSWY3DPEHPK3PXP', uri: 'otpauth://totp/Brim:e2e?secret=JBSWY3DPEHPK3PXP&issuer=Brim' } }));
    await page.route('**/api/totp/reset/confirm', (r) => r.fulfill({ json: { ok: true } }));
    await page.goto(`${base}/#/`);
    await page.reload();
    await page.locator('details.menu summary').click();
    await page.locator('details.menu button', { hasText: 'Confirm 2FA' }).click();
    const dlg = page.locator('.modal[aria-label="Confirm it\'s you"]');
    const link = dlg.locator('p:has-text("Lost your authenticator?") > button.link.info', { hasText: 'Reset it with a Rescue Key' });
    await link.waitFor({ timeout: 5000 }).catch(() => failed.push('2fa reset: no reset link on the 2FA prompt'));
    await settle(page);
    await page.screenshot({ path: `${out}/totp_reset_link.png` });
    await link.click();
    await dlg.locator('input[aria-label="Rescue Key"]').waitFor({ timeout: 5000 }).catch(() => failed.push('2fa reset: no Rescue Key field'));
    // Empty fields show their grey hint.
    await settle(page);
    if (await dlg.locator('input[aria-label="Rescue Key"]').getAttribute('placeholder') !== 'Rescue Key') failed.push('2fa reset: the empty Rescue Key field has no hint');
    await settle(page);
    await page.screenshot({ path: `${out}/totp_reset_key_empty.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await settle(page);
    await page.screenshot({ path: `${out}/totp_reset_key_phone.png` });
    await page.setViewportSize({ width: 1400, height: 900 });
    await dlg.locator('input[aria-label="Rescue Key"]').fill('rescue-key-e2e');
    await dlg.locator('input[aria-label="Brim Rescue code"]').fill('123456');
    await settle(page);
    if (!(await shows(dlg.locator('h2:text-is("Reset your dashboard 2FA")')))) failed.push('2fa reset: the key step has no title');
    await page.screenshot({ path: `${out}/totp_reset_key.png` });
    await dlg.locator('button', { hasText: 'Continue' }).click();
    await dlg.locator('.qr').waitFor({ timeout: 5000 }).catch(() => failed.push('2fa reset: no QR code after the key step'));
    // The blurred QR code has its Show button in its middle: one grid cell (QrReveal).
    await settle(page);
    if (!(await shows(dlg.locator('.qrbox > button', { hasText: 'Show QR code' })))) failed.push('2fa reset: no Show QR code button on the QR code');
    await dlg.locator('input.code').fill('654321');
    await settle(page);
    if (await dlg.locator('input[placeholder="Discord DM code"]').count()) failed.push('2fa reset: the new authenticator step asks for a DM code');
    await page.screenshot({ path: `${out}/totp_reset_new.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await settle(page);
    await page.screenshot({ path: `${out}/totp_reset_new_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1400, height: 900 });
    await dlg.locator('button', { hasText: 'Reset 2FA' }).click();
    if (!(await shows(dlg.locator('p.info', { hasText: 'Your dashboard 2FA is reset.' })))) failed.push('2fa reset: no done line after the reset');
    if (!(await shows(dlg.locator('h2:text-is("Confirm it\'s you")')))) failed.push('2fa reset: the prompt did not go back to the code step');
    await dlg.locator('button', { hasText: 'Cancel' }).click();
    // The same QR part on the Rescue Key page.
    await page.route('**/rescue/regenerate', (r) => r.fulfill({ json: { key: 'e2e-rescue-key', uri: 'otpauth://totp/Brim%20Rescue:e2e?secret=JBSWY3DPEHPK3PXP&issuer=Brim%20Rescue' } }));
    await page.goto(`${base}/#/${gid}/rescue`);
    await page.locator('main button.warn').first().click({ timeout: 8000 });
    await page.locator('[role="dialog"] .acts button:not(.ghost)').click({ timeout: 2000 }).catch(() => {});
    if (!(await shows(page.locator('main .qrbox > button', { hasText: 'Show QR code' })))) failed.push('rescue key: no Show QR code button on the QR code');
    await settle(page);
    await page.locator('main .qrbox').scrollIntoViewIfNeeded();
    await settle(page);
    await page.screenshot({ path: `${out}/rescue_qr.png` });
    await page.unroute('**/rescue/regenerate');
    await page.unroute('**/api/totp/reset/confirm');
    await page.unroute('**/api/totp/reset');
    await page.unroute('**/api/me');
  });
  await part('Channel Setup', async () => {
    // Channel Setup tabs switch: the Channels grid is gone under Roles and Server, and back again.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1channel_setup')}`);
    await page.waitForSelector('.cs-tabs button', { timeout: 5000 }).catch(() => failed.push('channel setup: no tabs'));
    for (const t of ['Roles', 'Server']) {
      await page.locator('.cs-tabs button', { hasText: t }).click();
      if (await until(() => page.locator('.cs-grid:has(select.addch)').isVisible(), (v) => !v)) failed.push(`channel setup: Channels still shows under ${t}`);
    }
    await page.locator('.cs-tabs button', { hasText: 'Channels' }).click();
    if (!(await until(() => page.locator('.cs-grid:has(select.addch)').isVisible(), Boolean))) failed.push('channel setup: Channels did not come back');
    // The right panel asks who can see and who can write; an Advanced switch turned off sets the channel's limits in the draft.
    {
      const sql = (q) => require('child_process').execFileSync('psql', [process.env.DATABASE_URL, '-q', '-A', '-t', '-c', q]).toString().trim();
      await page.locator('.cs-grid .tr:has-text("general")').first().click();
      await page.locator('.cs-panel .seg[aria-label="who can see it"]').waitFor({ timeout: 5000 }).catch(() => failed.push('channel setup: no "Who can see it" in the panel'));
      await settle(page);
      if (!(await page.locator('.cs-panel .seg[aria-label="who can write"] button[aria-pressed="true"]').count())) failed.push('channel setup: no "Who can write" answer for an open text channel');
      await page.locator('.cs-panel details.adv summary').click();
      await page.locator('.cs-panel input[aria-label="Attach Files"]').click({ timeout: 5000 }).catch(() => failed.push('channel setup: no Attach Files switch under Advanced'));
      await page.waitForFunction(() => document.querySelector('.cs-panel input[aria-label="Attach Files"]') && !document.querySelector('.cs-panel input[aria-label="Attach Files"]').checked, null, { timeout: 5000 }).catch(() => failed.push('channel setup: the Attach Files switch did not turn off at once'));
      await settle(page);
      if (!(await until(() => sql(`select draft::text from channel_drafts where guild_id = ${gid}`), (v) => v.includes('"limits": 32768'))).includes('"limits": 32768')) failed.push('channel setup: the switch did not save limits in the draft');
      sql(`delete from channel_drafts where guild_id = ${gid}`);
    }
  });
  await part('Queued push', async () => {
    // Queued push: the bot runs the push (the e2e has none), so the rows it writes are seeded here. A page that was
    // away reads the server again when it is shown (the stale-page fix), the bar shows each state, Stop and Cancel work.
    {
      const db = process.env.DATABASE_URL;
      const sql = (q) => require('child_process').execFileSync('psql', [db, '-q', '-A', '-t', '-c', q]).toString();
      const comeBack = () => page.evaluate(() => window.dispatchEvent(new Event('focus')));
      const bar = (t) => page.waitForSelector(`.cs-bar b:text-is("${t}")`, { timeout: 6000 }).catch(() => failed.push(`queued push: the bar never said "${t}"`));
      await settle(page);
      const uid = await page.evaluate(() => fetch('/api/me').then((r) => r.json()).then((m) => m.user_id));
      sql(`delete from scheduled_jobs where kind = 'channel_push' and guild_id = ${gid}; delete from channel_drafts where guild_id = ${gid}`);
      await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1channel_setup')}`);
      await page.waitForSelector('.cs-grid button[aria-label="add it"]:not([disabled])', { timeout: 8000 });
      await page.click('.cs-grid button[aria-label="add it"]');
      await page.waitForSelector('.cs-bar button:text-is("Push"):not([disabled])', { timeout: 5000 }).catch(() => failed.push('queued push: no Push button after an edit'));
      // A push runs: 3 of 10 steps. The page was not told, it reads again when it is shown.
      sql(`update channel_drafts set pushing = draft, push_state = '{"phase":"pushing","done":3,"total":10,"job":1}'::jsonb where guild_id = ${gid}`);
      await comeBack();
      await bar('Pushing: 3 of 10 changes.');
      // The rows the push sends show "Pushing"; the page reads it from its own poll.
      await page.waitForSelector('.cs-grid .chip:text-is("Pushing")', { timeout: 6000 }).catch(() => failed.push('queued push: no "Pushing" chip on the row being sent'));
      await settle(page);
      if (!(await page.locator('.cs-bar .wizprog .line[role=progressbar]').count())) failed.push('queued push: no progress bar while a push runs');
      if (!(await page.locator('.cs-bar button:text-is("Push")').isDisabled())) failed.push('queued push: Push is on while nothing is beyond the running push');
      // The bar moves forward and never back, over 1.5 s.
      const seen = [];
      for (let i = 0; i < 6; i++) { seen.push(await page.$eval('.cs-bar .wizprog', (e) => parseFloat(getComputedStyle(e).getPropertyValue('--s')))); await page.waitForTimeout(250); } // e2e-lint: reads the bar while it moves, on purpose
      if (seen.some((v, i) => i && v < seen[i - 1]) || seen[5] <= seen[0]) failed.push(`queued push: the bar did not move forward only (${seen.join(', ')})`);
      // Discord asks Brim to wait.
      sql(`update channel_drafts set push_state = push_state || jsonb_build_object('phase', 'wait', 'until', extract(epoch from now())::bigint + 120) where guild_id = ${gid}`);
      await bar('Discord asks Brim to wait.');
      // Cancelled changes are listed with their reason.
      sql(`update channel_drafts set push_state = push_state || '{"phase":"pushing","cancelled":["#news was deleted in Discord"]}'::jsonb where guild_id = ${gid}`);
      await page.waitForSelector('.card:has-text("#news was deleted in Discord")', { timeout: 6000 }).catch(() => failed.push('queued push: a cancelled change is not listed'));
      // Stop asks first; after it the push is stopped and the changes stay.
      await page.click('.cs-bar button:text-is("Stop")');
      await page.click('.modal button:text-is("Stop")');
      await bar('Push stopped');
      if (await until(() => page.locator('.cs-bar button:text-is("Push")').isDisabled(), (v) => !v)) failed.push('queued push: Push is off after Stop');
      // A push waits: Cancel takes it back and the changes stay.
      sql(`update channel_drafts set push_state = '{}'::jsonb where guild_id = ${gid}; insert into scheduled_jobs (guild_id, kind, payload, run_at) values (${gid}, 'channel_push', '{"by": "${uid}", "also": [], "twofa_at": 0}', now())`);
      await comeBack();
      await bar('Waiting to push.');
      if (!(await until(() => page.locator('.cs-bar button:text-is("Push")').isDisabled(), Boolean))) failed.push('queued push: Push is on while the same person already waits');
      await page.click('.cs-bar button:text-is("Cancel")');
      await page.waitForSelector('.cs-bar b:text-is("1 change")', { timeout: 6000 }).catch(() => failed.push('queued push: Cancel did not bring the changes back'));
      if (sql(`select count(*) from scheduled_jobs where kind = 'channel_push' and guild_id = ${gid}`).trim() !== '0') failed.push('queued push: Cancel left the job');
      // The Update page says a push goes on after the update.
      sql(`update channel_drafts set pushing = draft where guild_id = ${gid}`);
      await page.goto(`${base}/#/update`);
      await page.waitForSelector('text=A Channel Setup push is running. It goes on after the update.', { timeout: 6000 }).catch(() => failed.push('queued push: the Update page does not say a push is running'));
      // A page that missed that everything was sent shows the empty draft when it is shown again.
      await page.goBack();
      await page.waitForSelector('.cs-bar', { timeout: 5000 });
      sql(`delete from channel_drafts where guild_id = ${gid}`);
      await comeBack();
      await page.waitForSelector('.cs-bar', { state: 'detached', timeout: 6000 }).catch(() => failed.push('queued push: a page left open shows changes the server no longer has'));
    }
  });
  await part('Edit in Discord', async () => {
    // Edit in Discord: the switch asks first, the card then says who has it and until when, End now turns it off.
    {
      const sql = (q) => require('child_process').execFileSync('psql', [process.env.DATABASE_URL, '-q', '-A', '-t', '-c', q]).toString().trim();
      sql(`delete from discord_edit where guild_id = ${gid}`);
      await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1channel_setup')}`);
      const card = page.locator('.card:has(h2:text-is("Edit in Discord"))');
      await card.locator('#de-on').click({ timeout: 6000 }).catch(() => failed.push('edit in discord: no switch on Channel Setup'));
      await page.click('.modal button:text-is("Turn on")', { timeout: 5000 }).catch(() => failed.push('edit in discord: the switch did not ask first'));
      await card.locator('p:has-text("On for you until")').waitFor({ timeout: 8000 }).catch(() => failed.push('edit in discord: the card does not say it is on'));
      if (sql(`select state from discord_edit where guild_id = ${gid}`) !== 'on') failed.push('edit in discord: the mode is not on in the database');
      if (sql(`select count(*) from scheduled_jobs where kind = 'discord_edit_end' and guild_id = ${gid}`) === '0') failed.push('edit in discord: no end job');
      await page.screenshot({ path: `${out}/edit_in_discord_on.png` });
      await card.locator('button:text-is("End now")').click();
      await card.locator('#de-on').waitFor({ timeout: 8000 }).catch(() => failed.push('edit in discord: End now did not turn it off'));
      if (sql(`select state from discord_edit where guild_id = ${gid}`) !== 'done') failed.push('edit in discord: End now with no change did not end it');
      sql(`delete from scheduled_jobs where kind = 'discord_edit_end' and guild_id = ${gid}`);
    }
  });
  await part('Route tabs', async () => {
    // A route tab click keeps its tab row: the page is not built again, so nothing blanks, fades twice or jumps (ui/pitfalls/view-made-again-on-every-change.md, "A route tab built the whole page again").
    for (const [from, tab] of [['tickets', 'Panels'], ['logging/brim/essential', 'discord'], ['lockdown', 'Settings']]) {
      await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, `$1${from}`)}`);
      await page.locator('main .tabs > .on').first().waitFor({ timeout: 5000 }).catch(() => failed.push(`route tabs: no open tab on ${from}`));
      await settle(page);
      await page.evaluate(() => document.querySelectorAll('main .tabs').forEach((e) => { e.dataset.kept = '1'; }));
      await page.evaluate(jumps);
      await page.evaluate(() => window.__mon.start());
      await page.locator('main .tabs > a', { hasText: tab }).first().click({ timeout: 5000 }).catch(() => failed.push(`route tabs: no ${tab} tab on ${from}`));
      await page.waitForFunction((t) => [...document.querySelectorAll('main .tabs > .on')].some((e) => e.textContent.trim() === t), tab, { timeout: 5000 }).catch(() => failed.push(`route tabs: ${tab} did not open on ${from}`));
      const { faults } = await page.evaluate(() => window.__mon.stop(900));
      const offTab = await lineOff();
      if (offTab) failed.push(`route tabs: ${from} -> ${tab}: ${offTab}`);
      if (faults.length) failed.push(`route tabs: ${from} -> ${tab} jumped: ${JSON.stringify(faults)}`);
      if (!(await page.locator('main .tabs[data-kept]').count())) failed.push(`route tabs: ${from} built its tab row again on a tab click`);
    }
    // Two tab clicks right after each other: a part that moves in again while its first move runs goes on to the end
    // (ui/pitfalls/shared-fade-and-grow.md, "A part that moved in twice lost its second move"). The second click comes
    // from the start of the first move, so the speed of the runner does not decide. The part can also be told to move
    // again before its first move started; then the two clicks are made again.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1tickets')}`);
    await page.locator('main .tabs > .on').first().waitFor({ timeout: 5000 });
    await settle(page);
    await page.evaluate(() => {
      const tab = (t) => [...document.querySelectorAll('main .tabs > a')].find((e) => e.textContent.trim() === t).click();
      for (const kind of ['animationstart', 'animationcancel', 'animationend']) {
        document.addEventListener(kind, (e) => {
          if (!/^mv-/.test(e.animationName) || !e.target.closest('main')) return;
          if (!window.__moves.size) tab('All tickets');
          window.__moves.set(e.target, [...(window.__moves.get(e.target) || []), kind.slice(9)]);
        }, true);
      }
      window.__quick = () => { window.__moves = new Map(); tab('Panels'); };
    });
    await settle(page);
    let moves = [];
    for (let i = 0; i < 12 && !moves.some((m) => m.length > 2 || m.at(-1) === 'cancel'); i++) {
      await page.evaluate(() => window.__quick());
      await page.waitForFunction(() => location.hash.endsWith('/tickets/cases') && window.__moves.size, null, { timeout: 5000 });
      await settle(page);
      moves = await page.evaluate(() => [...window.__moves].filter(([e]) => e.getClientRects().length).map(([, m]) => m)); // a part of the first tab is hidden by now
    }
    if (!moves.some((m) => m.length > 2 || m.at(-1) === 'cancel')) failed.push('route tabs: two quick tab clicks moved no part in twice, so the check saw nothing');
    if (moves.some((m) => m.at(-1) !== 'end')) failed.push(`route tabs: two quick tab clicks stopped a part before its move ended: ${JSON.stringify(moves)}`);
  });
  await part('Cards load', async () => {
    // A card that grows when its content comes (a message preview) once moved other cards to new columns after the page showed (ui/pitfalls/shown-before-the-first-answer.md, "Cards moved to other columns when a preview loaded").
    // The column of each card is kept when the grid first shows and read again when the page is still; they must be the same.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1overview')}`);
    await settle(page);
    await page.evaluate((to) => {
      window.__cardCols = '';
      const cols = (g) => [...g.querySelectorAll(':scope > .col')].map((c) => [...c.children].map((e) => e.dataset.i).join(',')).join('|');
      const mo = new MutationObserver(() => {
        const g = document.querySelector('main .cards[data-placed]:not([data-wait])');
        if (g) { window.__cardCols = cols(g); mo.disconnect(); }
      });
      mo.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ['data-wait'] });
      location.hash = to;
    }, links[0].replace(/^(#\/\d+\/).*/, '$1tickets'));
    await page.waitForSelector('main .cards[data-placed]', { timeout: 8000 }).catch(() => failed.push('cards load: the tickets cards were not placed'));
    await settle(page);
    const moved = await page.evaluate(() => {
      const g = document.querySelector('main .cards[data-placed]');
      if (!g || !g.querySelector('.dmsg')) return 'the tickets settings show no message preview';
      const now = [...g.querySelectorAll(':scope > .col')].map((c) => [...c.children].map((e) => e.dataset.i).join(',')).join('|');
      return now === window.__cardCols ? '' : `cards moved after the page showed: ${window.__cardCols} -> ${now}`;
    });
    if (moved) failed.push(`cards load: ${moved}`);
  });
  await part('Folds and loads', async () => {
    // Every part that opens or closes eases with the one shared ease, and what a page shows after it loads comes in
    // smoothly (ui/pitfalls/shared-fade-and-grow.md): no step at the start or the end, nothing below it jumps. The side menu is
    // checked in a short window, where its rows do not fit and the menu scrolls: there it eased to the room that was
    // left and snapped to its full length at the end.
    const was = page.viewportSize();
    await page.setViewportSize({ width: 1070, height: 700 });
    await settle(page);
    // `edge` reads, in the page, the place of what moves with the fold (the part under it, or its own bottom): it must
    // glide to its new place over several frames, never step there.
    // The browser does not report layout shifts in the half second after a click, so the jump detector alone misses this.
    // One frame recorder per document: it reads whatever `window.__edge` reads now.
    const follow = async (edge) => {
      if (!(await page.evaluate(() => Array.isArray(window.__frames)))) await record(page, () => { const v = window.__edge && window.__edge(); return v === undefined || v === null ? null : [v]; });
      await page.evaluate((e) => { window.__edge = new Function(`return ${e}`); }, edge);
      return mark(page);
    };
    const watch = async (what, edge, act) => {
      await page.evaluate(jumps);
      const from = await follow(edge);
      await settle(page);
      await page.evaluate(() => window.__mon.start());
      await act();
      await settle(page);
      const { faults } = await page.evaluate(() => window.__mon.stop(400));
      if (faults.length) failed.push(`folds: ${what} jumped: ${JSON.stringify(faults)}`);
      const fs = await frames(page, from);
      const way = fs.length ? Math.abs(fs[fs.length - 1][1] - fs[0][1]) : 0;
      if (way < 8) failed.push(`folds: ${what} did not move what is under it (${way.toFixed(1)} px)`);
      const step = steps(fs).find((x) => Math.abs(x.d) > way / 2 && x.ms < 100);
      if (step) failed.push(`folds: ${what}: ${edge} stepped ${Math.round(step.d)} of ${Math.round(way)} px in one frame of ${Math.round(step.ms)} ms`);
      // A move that comes after the ease has stood still for 100 ms is a space that went at once at its end (the side menu gap, 2026-12-26).
      const [prev, end] = steps(fs).filter((x) => x.d).slice(-2);
      if (prev && end.at - end.ms - prev.at > 100) failed.push(`folds: ${what}: ${edge} stepped ${Math.round(end.d)} px after the ease had ended`);
    };
    await page.goto(`${base}/#/${gid}/overview`);
    await page.waitForSelector('nav button.nav-label', { timeout: 8000 }).catch(() => {});
    await settle(page);
    const title = page.locator('nav button.nav-label', { hasText: 'Modules' });
    const tools = "document.querySelector('nav > .nav-group:last-of-type > button.nav-label')?.getBoundingClientRect().top";
    await watch('the side menu Modules, first click', tools, () => title.click());
    await watch('the side menu Modules, second click', tools, () => title.click());
    // A section closed with the menu scrolled to its end: the menu gets shorter, and the rows above must glide down
    // with the ease, not stand at their new place at once (the browser moved the scroll at the first size read).
    const last = page.locator('nav > .nav-group > button.nav-label').last();
    await settle(page);
    await page.evaluate(() => { const n = document.querySelector('nav'); n.scrollTop = n.scrollHeight; });
    await settle(page);
    await watch('the side menu last section, closed at the end of the menu', tools, () => last.click());
    // Open again for the parts below; it grows below the view, so nothing in view moves.
    await last.click();
    await settle(page);
    // A folded part with the fold arrow (Advanced on a settings page).
    await page.goto(`${base}/#/${gid}/automod`);
    const adv = page.locator('main details.adv > summary').first();
    await adv.waitFor({ timeout: 8000 }).catch(() => failed.push('folds: automod shows no Advanced fold'));
    await settle(page);
    await adv.scrollIntoViewIfNeeded().catch(() => {});
    await settle(page);
    const under = "document.querySelector('main details.adv')?.getBoundingClientRect().bottom";
    await watch('Advanced, open', under, () => adv.click());
    await watch('Advanced, close', under, () => adv.click());
    // The cards of a settings page fade in when they are placed: the first frame they show in is not at full strength.
    await page.goto(`${base}/#/${gid}`);
    await settle(page);
    const from = await follow("(() => { const g = document.querySelector('main:not([data-load]) .cards:not([data-wait])'); if (!g) return null; let o = 1; for (let e = g; e.tagName !== 'MAIN'; e = e.parentElement) o *= +getComputedStyle(e).opacity; return o; })()");
    await page.evaluate((to) => { location.hash = to; }, `#/${gid}/tickets`);
    await page.waitForSelector('main .cards[data-placed]', { timeout: 8000 }).catch(() => failed.push('loads: the tickets cards were not placed'));
    await settle(page);
    const fs1 = await frames(page, from);
    if (!fs1.length || fs1[0][1] >= 0.99) failed.push(`loads: the tickets cards showed at once, not with a fade (first opacity ${fs1[0] && fs1[0][1]})`);
    await page.setViewportSize(was);
  });
  await part('Page open', async () => {
    // No page jumps when it opens (ui/pitfalls/shown-before-the-first-answer.md, "Pages jumped when they opened"): a line, a counter or a font that came
    // after the page showed pushed the page down or aside. Every page is opened from the page before by its address,
    // as a menu click does, with the jump detector on; then six pages are opened fresh, as a reload or a shared link
    // does, with the detector on from the first frame.
    const all = [...links];
    for (const m of links.filter((h) => h.includes('/module/'))) {
      await page.goto(`${base}/${m}`);
      await settle(page);
      all.push(...(await page.$$eval('main a[href^="#/"]', (as) => as.map((a) => a.getAttribute('href')))));
    }
    const pages = [...new Set(all)].filter((h) => /^#\/\d+\//.test(h));
    await page.evaluate(jumps);
    let wizard = false;
    for (const h of pages) {
      await page.evaluate(() => window.__mon.start());
      await page.evaluate((to) => { location.hash = to; }, h);
      await settle(page);
      let { faults } = await page.evaluate(() => window.__mon.stop(600));
      // The setup wizard has no side menu: into it and out of it the page area takes another width.
      const was = wizard;
      wizard = h.endsWith('/wizard');
      if (wizard || was) faults = faults.filter((f) => !(f.kind === 'shift' && f.el === 'div.shell > main'));
      if (faults.length) failed.push(`page open: ${h} jumped: ${JSON.stringify(faults)}`);
    }
    const fresh = await openPage();
    await fresh.page.waitForSelector('a.gcard', { timeout: 15000 });
    await fresh.ctx.addInitScript({ content: `${jumps};window.__mon.start();` });
    for (const p of ['overview', 'tickets', 'module/auto_mod', 'logging/brim', 'mod_settings', 'backups', 'channel_setup']) {
      const h = links[0].replace(/^(#\/\d+\/).*/, `$1${p}`);
      await fresh.page.goto(`${base}/${h}`);
      await fresh.page.reload(); // a new document: an address that differs only after the # keeps the open one
      await fresh.page.locator('main .head').first().waitFor({ timeout: 8000 }).catch(() => failed.push(`page open: ${h} opened fresh shows no page head`));
      await settle(fresh.page);
      const { faults } = await fresh.page.evaluate(() => window.__mon.stop(600));
      if (faults.length) failed.push(`page open: ${h} opened fresh jumped: ${JSON.stringify(faults)}`);
    }
    await fresh.ctx.close();
  });
  await part('Switch rows', async () => {
    // A switch opens and closes rows, and a card that is not in use gets its line, with an ease: the cards below must not jump.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1automod')}`);
    await page.locator('main input[type=checkbox].sw:not([disabled])').first().waitFor({ timeout: 5000 }).catch(() => failed.push('switch rows: no switch on automod'));
    await settle(page);
    await page.evaluate(jumps);
    for (const step of ['off', 'on']) {
      await page.evaluate(() => window.__mon.start());
      await page.locator('main input[type=checkbox].sw:not([disabled])').first().click({ timeout: 5000 }).catch(() => {});
      await settle(page);
      const { faults } = await page.evaluate(() => window.__mon.stop(900));
      if (faults.length) failed.push(`switch rows: automod switch ${step} jumped: ${JSON.stringify(faults)}`);
    }
    await page.click('.bar >> text=Cancel', { timeout: 3000 }).catch(() => {});
  });
  await part('Number fields', async () => {
    // Number fields: a ">" inside a view! attribute once ended the tag and printed the code as text.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1automod')}`);
    await page.waitForSelector('.step input', { timeout: 5000 }).catch(() => failed.push('automod: no number field'));
    await settle(page);
    if (/num\(\)/i.test(await page.innerText('body'))) failed.push('automod: number field shows source code');
  });
  await part('Tab under the top bar', async () => {
    // Shift+Tab from the bottom of a long page scrolls each field in at the top: the sticky top bar must not cover it.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1filters/spam_text')}`);
    await page.waitForSelector('main .step input', { timeout: 5000 });
    await settle(page);
    await page.locator('main input, main select, main button').last().focus();
    await settle(page);
    for (let i = 0, hid = 0; i < 40 && !hid; i++) {
      await page.keyboard.press('Shift+Tab');
      await settle(page);
      const r = await page.evaluate(() => {
        const e = document.activeElement;
        if (!e || !e.closest('main')) return null;
        return { top: e.getBoundingClientRect().top, bar: document.querySelector('header').getBoundingClientRect().bottom, what: `${e.tagName} ${e.getAttribute('aria-label') || ''}` };
      });
      if (r && r.top < r.bar) { hid = 1; failed.push(`tab: ${r.what} got focus under the top bar (top ${Math.round(r.top)}, bar ends ${Math.round(r.bar)})`); }
    }
  });
  await part('Tickets', async () => {
    // Tickets: the button card shows a preview, the panel editor adds a panel, and the Publish panels, list and stats cards show.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1tickets')}`);
    // Waits: count right after goto ran before the page had loaded.
    await page.locator('h3', { hasText: 'The ticket button' }).waitFor({ timeout: 5000 }).catch(() => failed.push('tickets: no ticket button card'));
    await page.locator('.dmsg', { hasText: 'Open a ticket' }).waitFor({ timeout: 5000 }).catch(() => failed.push('tickets: no ticket button preview'));
    await page.click('summary:text-is("More buttons and forms")', { timeout: 5000 }).catch(() => failed.push('tickets: no More buttons and forms section'));
    await page.click('button.add:has-text("Add panel")', { timeout: 5000 }).catch(() => failed.push('tickets: no Add panel button'));
    // The first panel Add makes is the #open-a-ticket button: a label members understand, not "New panel".
    if (!(await shows(page.locator('details summary', { hasText: 'Create ticket' })))) failed.push('tickets: Add panel made no panel');
    // The message keeps the look of the ticket.panel entry (Default messages), so it is never a bare title.
    if (!(await shows(page.locator('.dmsg', { hasText: 'Need a hand from the staff' })))) failed.push('tickets: Add panel left the message without text');
    if (!(await shows(page.locator('.msgprev button', { hasText: 'Edit this message' })))) failed.push('tickets: no Edit this message button to Default messages');
    for (const t of ['Publish panels', 'Last 30 days']) if (!(await shows(page.locator('h2', { hasText: t })))) failed.push(`tickets: no ${t} card`);
    await page.click('.bar >> text=Cancel', { timeout: 5000 }).catch(() => failed.push('tickets: no Unsaved changes bar after Add panel'));
    // Publish panels: the channel box opens the list of channels on click and filters as you type (the shared picker).
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1tickets/publish')}`);
    pub = page.locator('.card', { has: page.locator('h2', { hasText: 'Publish panels' }) }).locator('.lp input');
    await pub.click();
    await page.locator('.lpl li[role=option]').nth(1).waitFor({ timeout: 5000 }).catch(() => failed.push('tickets: Publish panels channel box lists no channels'));
    await settle(page);
    all = await page.locator('.lpl li[role=option]').count();
    await pub.fill('zzzz-no-such');
    if (!(await shows(page.locator('.lpl li', { hasText: 'No match' })))) failed.push('tickets: Publish panels channel box does not filter');
    await pub.fill('');
    if ((await until(() => page.locator('.lpl li[role=option]').count(), (n) => n === all)) !== all) failed.push('tickets: Publish panels channel box lost its list after clearing the search');
    await page.keyboard.press('Escape');
  });
  await part('Picker in a dialog', async () => {
    // A picker in a dialog: the open list is drawn on top of the dialog, fully inside the window, never cut at the dialog's edge.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1feeds')}`);
    await page.click('button:has-text("Add new feed")', { timeout: 5000 }).catch(() => failed.push('picker in dialog: no Add new feed button'));
    for (const [w, h] of [[1400, 900], [390, 500]]) {
      await page.setViewportSize({ width: w, height: h });
      await page.locator('.modal .lp input').first().click();
      await page.locator('.lpl li[role=option]').first().waitFor({ timeout: 5000 }).catch(() => failed.push(`picker in dialog: no list at ${w}`));
      await settle(page);
      const r = await page.evaluate(() => {
        const l = document.querySelector('.lpl'); if (!l) return null;
        const b = l.getBoundingClientRect(), f = document.querySelector('.modal .lp input').getBoundingClientRect();
        const top = document.elementFromPoint(b.left + b.width / 2, b.top + Math.min(b.height / 2, 20));
        return { inside: b.top >= 0 && b.bottom <= innerHeight && b.left >= 0 && b.right <= innerWidth, onTop: !!top && !!top.closest('.lpl'), gap: Math.min(Math.abs(b.top - f.bottom), Math.abs(f.top - b.bottom)) };
      });
      if (!r || !r.inside || !r.onTop || r.gap > 12) failed.push(`picker in dialog: list not fully visible, on top and attached at ${w}x${h} (${JSON.stringify(r)})`);
      await page.keyboard.press('Escape');
    }
    await page.setViewportSize({ width: 1400, height: 900 });
  });
  await part('Feeds', async () => {
    // A webhook feed: each event type may have its own channel under Advanced; an empty one says it uses the feed's channel.
    await page.locator('.modal details.more summary', { hasText: 'More options' }).click();
    await page.selectOption('#feed-source', 'gitlab');
    if (!(await shows(page.locator('.modal details.more summary', { hasText: 'Advanced' })))) failed.push('feeds: a webhook feed has no Advanced part');
    await page.locator('.modal details.more summary', { hasText: 'Advanced' }).click();
    if ((await until(() => page.locator('.modal .lp input[placeholder="Feed channel"]').count(), (n) => n >= 4)) < 4) failed.push('feeds: Advanced shows no "Feed channel" box for each switched-on event');
    if (!(await until(() => page.locator('#feed-main').isChecked(), Boolean))) failed.push('feeds: "Only the main branch" is not on for a new webhook feed');
    await page.selectOption('#feed-source', 'rss');
    await settle(page);
    if (!(await gone(page.locator('.modal details.more summary', { hasText: 'Advanced' })))) failed.push('feeds: an RSS feed shows the Advanced event channels');
    // A saved GitHub webhook feed: Change opens with the channel list closed and has the Advanced part with "Only the main branch".
    await page.selectOption('#feed-source', 'github_hook');
    await page.fill('#feed-target', 'https://github.com/e2e/webhook-feed');
    await page.locator('.modal .lp input').first().click();
    await page.locator('.lpl li[role=option]').nth(1).click({ timeout: 5000 }).catch(() => failed.push('feeds: no channel to pick'));
    await page.locator('.modal button', { hasText: 'Add feed' }).click();
    await page.locator('.modal button', { hasText: 'Done' }).click({ timeout: 10000 }).catch(() => failed.push('feeds: no setup window after a GitHub webhook feed was added'));
    await page.locator('button[aria-label^="edit "][aria-label*="webhook-feed"]').first().click({ timeout: 5000 }).catch(() => failed.push('feeds: no Edit button on the new webhook feed'));
    for (const [w, h] of [[1400, 900], [390, 700]]) {
      if (w !== 1400) { await page.keyboard.press('Escape'); await page.setViewportSize({ width: w, height: h }); await page.locator('button[aria-label^="edit "][aria-label*="webhook-feed"]').first().click(); }
      await listShut(`feeds: Change dialog at ${w}`);
    }
    await page.setViewportSize({ width: 1400, height: 900 });
    // Keyboard: a key in the closed picker opens its list.
    await page.keyboard.press('Backspace');
    if (!(await shows(page.locator('.lpl')))) failed.push('feeds: a key in the closed picker does not open its list');
    await page.keyboard.press('Escape');
    if (!(await shows(page.locator('.modal details.more summary', { hasText: 'Advanced' })))) failed.push('feeds: the Change dialog of a saved GitHub webhook feed has no Advanced part');
    else {
      await page.locator('.modal details.more summary', { hasText: 'Advanced' }).click();
      if (!(await shows(page.locator('#feed-main')))) failed.push('feeds: the Change dialog of a saved GitHub webhook feed has no "Only the main branch" switch');
    }
    await page.keyboard.press('Escape');
    // A saved GitLab webhook feed has the same Advanced part: the main-branch switch (on) and a channel box per event.
    await page.click('button:has-text("Add new feed")', { timeout: 5000 }).catch(() => failed.push('feeds: no Add new feed button for GitLab'));
    await page.locator('.modal details.more summary', { hasText: 'More options' }).click();
    await page.selectOption('#feed-source', 'gitlab');
    await page.fill('#feed-target', 'https://gitlab.com/e2e/gitlab-feed');
    await page.locator('.modal .lp input').first().click();
    await page.locator('.lpl li[role=option]').nth(1).click({ timeout: 5000 }).catch(() => failed.push('feeds: no channel to pick for GitLab'));
    await page.locator('.modal button', { hasText: 'Add feed' }).click();
    await page.locator('.modal button', { hasText: 'Done' }).click({ timeout: 10000 }).catch(() => failed.push('feeds: no setup window after a GitLab webhook feed was added'));
    await page.locator('button[aria-label^="edit "][aria-label*="gitlab-feed"]').first().click({ timeout: 5000 }).catch(() => failed.push('feeds: no Edit button on the new GitLab feed'));
    if (!(await shows(page.locator('.modal details.more summary', { hasText: 'Advanced' })))) failed.push('feeds: the Change dialog of a saved GitLab webhook feed has no Advanced part');
    else {
      await page.locator('.modal details.more summary', { hasText: 'Advanced' }).click();
      if (!(await until(() => page.locator('#feed-main').isChecked().catch(() => false), Boolean))) failed.push('feeds: the Change dialog of a saved GitLab webhook feed has no "Only the main branch" switch, or it is off');
      if ((await until(() => page.locator('.modal .lp input[placeholder="Feed channel"]').count(), (n) => n >= 4)) < 4) failed.push('feeds: the Change dialog of a saved GitLab webhook feed shows no "Feed channel" box for each event');
    }
    await page.keyboard.press('Escape');
  });
  await part('Discord logs', async () => {
    // Discord logs: "Set channel for all types" opens a dialog whose first field is a picker.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1logging/discord')}`);
    await page.locator('button', { hasText: 'Set channel for all types' }).first().click({ timeout: 5000 }).catch(() => failed.push('discord logs: no Set channel for all types button'));
    await listShut('discord logs: Pick a channel dialog');
    await page.keyboard.press('Escape');
  });
  await part('Bot messages', async () => {
    // Bot messages: the grouped list, a message opens in the editor, Revert asks first.
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1bot_messages')}`);
    // Six main areas, all closed at first; an area opens to its sub-groups, a sub-group to its messages.
    await page.locator('button.card.hub', { hasText: 'Moderation' }).first().waitFor({ timeout: 5000 }).catch(() => failed.push('bot messages: no Moderation area'));
    await settle(page);
    if ((await page.locator('button.card.hub:not(.sub)').count()) !== 6) failed.push('bot messages: not 6 main areas');
    if (await page.locator('.mrow').count()) failed.push('bot messages: an area is open at first');
    // Nothing on the page starts left of the window or makes it scroll sideways (a cut-off left edge),
    // closed and with an area and a sub-group open. Hidden tips (opacity 0) do not count.
    noCut = async (when) => {
      for (const w of [390, 1400]) {
        await page.setViewportSize({ width: w, height: 900 });
        await settle(page);
        const cut = await page.evaluate(() => [...document.querySelectorAll('main *')].filter((e) => { const r = e.getBoundingClientRect(); return r.width > 0 && e.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && (r.left < -0.5 || r.right > innerWidth + 0.5); }).length + (document.documentElement.scrollWidth > innerWidth ? 1 : 0));
        if (cut) failed.push(`bot messages: ${cut} parts cut off at ${w} px (${when})`);
      }
      await page.setViewportSize({ width: 1400, height: 900 });
    };
    await noCut('closed');
    // The recovery texts are never listed (nobody may change them).
    await settle(page);
    for (const t of ['Dashboard 2FA setup code', 'Rescue key expired']) { await page.locator('input[aria-label="search messages"]').fill(t); if (!(await gone(page.locator('.mrow', { hasText: t })))) failed.push(`bot messages: ${t} is listed`); }
    await page.locator('input[aria-label="search messages"]').fill('');
    await page.click('button.card.hub:not(.sub):has-text("Security")');
    await page.click('button.card.hub.sub:has-text("Anti-nuke")');
    if (!(await shows(page.locator('.chip', { hasText: 'Security' })))) failed.push('bot messages: no security text chip');
    await noCut('Security open');
    await page.click('button.card.hub:not(.sub):has-text("Security")');
    await page.click('button.card.hub:not(.sub):has-text("Moderation")');
    await page.click('button.card.hub.sub:has-text("Punishment DMs")');
    await page.click('.mrow .nm b:text-is("Ban")', { timeout: 5000 }).catch(() => failed.push('bot messages: no Ban row'));
    // The editor is open on the left and the preview on the right.
    await page.locator('.msplit .mview .dmsg').first().waitFor({ timeout: 5000 }).catch(() => failed.push('bot messages: no preview beside the message'));
    await page.locator('.ed[aria-label="Title"]').first().waitFor({ timeout: 5000 }).catch(() => failed.push('bot messages: Ban did not open in the editor'));
    await settle(page);
    if (await page.locator('button', { hasText: 'Add button row' }).count()) failed.push('bot messages: the editor offers buttons');
    await page.click('button.back:has-text("Default messages")', { timeout: 5000 }).catch(() => failed.push('bot messages: no way back'));
    // Buttons Brim adds: drawn once with a notice, not pressable, and the preview follows what is typed.
    search = page.locator('input[aria-label="search messages"]');
    await search.fill('Giveaway message (running)');
    await page.click('.mrow .nm b:text-is("Giveaway message (running)")', { timeout: 5000 }).catch(() => failed.push('bot messages: no running giveaway row'));
    await page.locator('.mview .dbtn.added', { hasText: 'Enter' }).waitFor({ timeout: 5000 }).catch(() => failed.push('bot messages: the Enter button is not drawn in the preview'));
    await settle(page);
    if ((await page.locator('.added-note').count()) !== 1) failed.push('bot messages: the notice for added buttons is not shown once');
    here = page.url();
    await page.locator('.mview .dbtn.added').first().click();
    await settle(page);
    if (page.url() !== here || (!(await gone(page.locator('[role="dialog"]'))))) failed.push('bot messages: pressing the drawn Enter button did something');
    await page.locator('.ed[aria-label="Description"]').first().click({ position: { x: 5, y: 5 } });
    await page.keyboard.press('Escape');
    await page.keyboard.type(' ZZtyped');
    if (!(await shows(page.locator('.mview .embed', { hasText: 'ZZtyped' })))) failed.push('bot messages: the preview does not follow typing');
    if ((await until(() => page.locator('.added-note').count(), (n) => n === 1)) !== 1) failed.push('bot messages: the notice shows twice while editing');
    await page.click('button.back:has-text("Default messages")', { timeout: 5000 }).catch(() => failed.push('bot messages: no way back from the running giveaway'));
    await page.locator('[role="dialog"] button:text-is("Discard changes")').click({ timeout: 1000 }).catch(() => {});
    // Search finds a message by name or text; a group folds shut and a search opens it again.
    find = page.locator('input[aria-label="search messages"]');
    await find.fill('zzqqxx');
    await page.locator('text=No messages found.').waitFor({ timeout: 5000 }).catch(() => failed.push('bot messages: no empty state for a search with no hits'));
    await find.fill('ban');
    if (!(await shows(page.locator('.mrow .nm b:text-is("Ban")')))) failed.push('bot messages: search does not find Ban');
    await find.fill('');
    await page.click('button.card.hub.sub:has-text("Punishment DMs")');
    // The group eases shut, then its rows go.
    await page.locator('.mrow .nm b:text-is("Ban")').first().waitFor({ state: 'detached', timeout: 3000 }).catch(() => failed.push('bot messages: a folded group still shows its messages'));
    await find.fill('ban');
    if (!(await shows(page.locator('.mrow .nm b:text-is("Ban")')))) failed.push('bot messages: a search does not open a folded group');
    await find.fill('');
    // A message that is wrong without its variable says that it must keep it.
    await find.fill('Staff reply');
    await page.click('.mrow .nm b:text-is("Staff reply")', { timeout: 5000 }).catch(() => failed.push('bot messages: no Staff reply row'));
    await page.locator('.note.req-text').waitFor({ timeout: 5000 }).catch(() => failed.push('bot messages: no notice on the staff reply'));
    await settle(page);
    if (await page.locator('.note.req-text.bad').count()) failed.push('bot messages: the default staff reply is marked as missing its variable');
    if (!(await page.locator('.note.req-text button.chip.copyvar:has-text("{tk_reply}")').count())) failed.push('bot messages: the key variable has no copy chip');
    await page.click('button.back:has-text("Default messages")', { timeout: 5000 }).catch(() => failed.push('bot messages: no way back from the staff reply'));
    // A greeting can be all your own words: the line above the editor says so, and the save goes through.
    await find.fill('Greeting message');
    await page.click('.mrow .nm b:text-is("Greeting message")', { timeout: 5000 }).catch(() => failed.push('bot messages: no Greeting message row'));
    await page.locator('.ed[aria-label="Description"]').first().click({ timeout: 5000 }).catch(() => failed.push('bot messages: the greeting did not open'));
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('Hello, tell us what we can help with.');
    if (!(await shows(page.locator('p.muted', { hasText: 'in place of the greeting text' })))) failed.push('bot messages: no line about the greeting text it replaces');
    await settle(page);
    if (await page.locator('.note.req-text').count()) failed.push('bot messages: the greeting still demands a variable');
    await page.locator('button:text-is("Save")').first().click({ timeout: 5000 }).catch(() => failed.push('bot messages: no Save on the greeting'));
    if (!(await shows(page.locator('text=Saved!')))) failed.push('bot messages: a greeting in own words is not saved');
    await page.click('button.back:has-text("Default messages")', { timeout: 5000 }).catch(() => failed.push('bot messages: no way back from the greeting'));
    await find.fill('');
    psql(`delete from bot_messages where key = 'ticket.greeting'`);
    // Cancel on a changed setting puts dropdowns back too: a plain `selected=` attribute stops counting once the user has picked.
  });
  await part('Cases', async () => {
    // Cases (review): a row opens the case page; an edit, a new proof and a removed proof show there.
    cg = links[0].replace(/^#\/(\d+)\/.*/, '$1');
    psql(`delete from cases where guild_id = ${cg}; insert into cases (guild_id, case_no, kind, user_id, mod_id, reason) values (${cg}, 1, 'ban', 200000000000000042, 200000000000000007, 'spam'); insert into case_proofs (guild_id, case_no, kind, body, added_by, verified, channel_id, message_id, sent_at, files) values (${cg}, 1, 'text', 'free nitro at example.test', 1, true, 300000000000000001, 5, now(), '{a.png}')`);
    await page.goto(`${base}/#/${cg}/cases`);
    await page.click('.caselist a.card', { timeout: 5000 }).catch(() => failed.push('cases: no case row'));
    await page.waitForSelector('.proofs .chip:text-is("Verified")', { timeout: 5000 }).catch(() => failed.push('cases: case page shows no verified proof'));
    await page.click('.casepage button:text-is("Edit")').catch(() => failed.push('cases: no Edit button'));
    await page.fill('.casepage input[aria-label="reason"]', 'e2e reason');
    await page.selectOption('.casepage select[aria-label="case state"]', 'closed');
    await page.click('.casepage button:text-is("Save")');
    await page.waitForSelector('.edits >> text=Reason: spam → e2e reason', { timeout: 5000 }).catch(() => failed.push('cases: the edit is not in the history'));
    await settle(page);
    if (!(await page.locator('.edits >> text=State: Active → Closed').count())) failed.push('cases: closing is not in the history');
    await page.fill('.casepage input[aria-label="new proof"]', 'https://example.com/proof.png');
    await page.click('.casepage button.add:has-text("Add proof")');
    await page.waitForSelector('.proofs a[href="https://example.com/proof.png"]', { timeout: 5000 }).catch(() => failed.push('cases: the new proof is not listed'));
    await settle(page);
    if ((await page.inputValue('.casepage input[aria-label="new proof"]')) !== '') failed.push('cases: the proof box kept its text after a good add');
    await page.screenshot({ path: `${out}/case_page.png`, fullPage: true });
    await page.setViewportSize({ width: 390, height: 844 });
    await page.screenshot({ path: `${out}/case_page_phone.png`, fullPage: true });
    await settle(page);
    if (await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)) failed.push('cases: the case page is wider than a phone');
    await page.goto(`${base}/#/${cg}/cases`);
    await page.waitForSelector('.caselist a.card', { timeout: 5000 }).catch(() => failed.push('cases: no rows on a phone'));
    await page.screenshot({ path: `${out}/case_list_phone.png`, fullPage: true });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.screenshot({ path: `${out}/case_list.png`, fullPage: true });
    await page.click('.caselist a.card');
    await page.click('.proofs li:has(a[href="https://example.com/proof.png"]) button:text-is("Remove")', { timeout: 5000 }).catch(() => failed.push('cases: no Remove on a proof'));
    await page.click('.modal button:text-is("Remove")');
    await page.waitForSelector('.edits >> text=Removed a proof (link)', { timeout: 5000 }).catch(() => failed.push('cases: the removed proof is not in the history'));
    if (psql(`select count(*) from scheduled_jobs where guild_id = ${cg} and kind = 'case_log'`) !== '3') failed.push('cases: not one mod log entry per change');
    if (psql(`select count(*) from case_edits where guild_id = ${cg} and (old_value like '%example.com%' or new_value like '%example.com%')`) !== '0') failed.push('cases: the history kept a removed proof');
    await page.goto(`${base}/${links[0].replace(/^(#\/\d+\/).*/, '$1logging')}`);
    // No wait here on purpose: a change made right after the page loaded once got its bar hidden again (ui/pitfalls/shown-before-the-first-answer.md).
    drop = page.locator('.lp input').first();
    // Wait for the channel options too: the list has only "none" until the channel list arrives.
    await drop.click();
    await page.locator('.lpl li:nth-child(2)').first().waitFor({ timeout: 5000 }).catch(() => failed.push('cancel: no channel dropdown on logging'));
    await page.keyboard.press('Escape');
    await settle(page);
    was = await drop.inputValue();
    await drop.click();
    await settle(page);
    other = await page.locator('.lpl li').evaluateAll((os, w) => os.map((o) => o.textContent).find((v) => v !== w), was);
    if (other !== undefined) await page.locator('.lpl li', { hasText: other }).first().dispatchEvent('mousedown');
    await page.click('.bar >> text=Cancel', { timeout: 5000 }).catch(() => failed.push('cancel: no Unsaved changes bar'));
    await settle(page);
    if ((await drop.inputValue()) !== was) failed.push(`cancel: dropdown kept ${other}, saved is ${was}`);
  });
  await part('Giveaways', async () => {
    // Giveaways: a template is saved from the Start form (its name box opens above the form), used
    // to start a giveaway, and the giveaway is duplicated; a plan with a schedule is saved.
    psql(`update guild_config set config = config || jsonb_build_object('giveaways', jsonb_build_object('enabled', true)) where guild_id = ${gid} and version = (select max(version) from guild_config where guild_id = ${gid})`);
    await page.goto(`${base}/#/${gid}/giveaways`);
    // The Giveaways page shows the message as members see it, with the Enter button Brim adds, and the shared Edit this message button under it.
    await page.click('.tabs button:has-text("Messages")', { timeout: 5000 }).catch(() => failed.push('giveaways: no Messages tab'));
    await page.locator('.msgswitch .dmsg .dbtn.added', { hasText: 'Enter' }).waitFor({ timeout: 8000 }).catch(() => failed.push('giveaways: no live preview with the Enter button'));
    await page.click('.tabs button:has-text("Winners post")', { timeout: 3000 }).catch(() => failed.push('giveaways: no Winners post switch'));
    await page.locator('.msgswitch .dbtn.added', { hasText: 'Claim' }).waitFor({ timeout: 8000 }).catch(() => failed.push('giveaways: the Winners post preview has no Claim button'));
    await settle(page);
    if (!(await page.locator('.msgswitch .msgprev button', { hasText: 'Edit this message' }).count())) failed.push('giveaways: no Edit this message button under the preview');
    // The open tab stays in the address, so after a reload the Messages tab is still open.
    await page.reload();
    await page.click('.tabs button:has-text("Giveaways")', { timeout: 5000 }).catch(() => failed.push('giveaways: no Giveaways tab'));
    pickGeneral = async () => { await page.getByPlaceholder('choose a channel').first().click(); await page.locator('[role=option]', { hasText: '#general' }).first().dispatchEvent('mousedown'); };
    await page.locator('button.add:has-text("Start a giveaway"):not([disabled])').first().click({ timeout: 10000 }).catch(async () => { failed.push('giveaways: Start a giveaway is off'); await page.screenshot({ path: `${out}/giveaway_off.png` }); });
    await pickGeneral();
    await page.fill('#gw-prize', 'Steam key');
    await page.fill('#gw-length', '2h');
    await page.click('button:text-is("Save as template")');
    await page.locator('.card.ask input').fill('Steam night', { timeout: 3000 }).catch(() => failed.push('giveaways: no name box for the template'));
    // The box must be on top: a click on its Save reaches it (a box under the form would not).
    await page.locator('.card.ask button:text-is("Save")').click({ timeout: 3000 }).catch(() => failed.push('giveaways: the template name box is under the form'));
    await page.waitForSelector('.rcard:has-text("Steam night"), li:has-text("Steam night")', { timeout: 5000 }).catch(() => failed.push('giveaways: saved template not listed'));
    await page.locator('button:text-is("Use")').first().click();
    await settle(page);
    if ((await page.inputValue('#gw-prize')) !== 'Steam key') failed.push('giveaways: Use did not fill the prize');
    await pickGeneral();
    await page.click('button:text-is("Start")');
    await page.waitForSelector('text=Giveaway saved', { timeout: 5000 }).catch(() => failed.push('giveaways: the start was refused'));
    await page.locator('button:text-is("Duplicate")').first().click({ timeout: 5000 }).catch(() => failed.push('giveaways: no Duplicate button'));
    await settle(page);
    if ((await page.inputValue('#gw-length').catch(() => '')) !== '2h') failed.push('giveaways: Duplicate did not copy the length');
    await page.screenshot({ path: `${out}/giveaway_duplicate.png` });
    await page.click('.modal button:text-is("Cancel")');
    // Show older: 27 ended giveaways, the page shows 25 and the button loads the other 2.
    psql(`insert into giveaways (guild_id, channel_id, prize, created_by, winners, status, ends_at, ended_at, winner_ids, past_winners) select ${gid}, 1, 'Seeded prize', 1, 1, 'ended', now() - interval '2 days', now() - (n || ' hours')::interval, '{11}', '{12,11}' from generate_series(1, 27) n`);
    await page.reload();
    await page.locator('li.card:has-text("Seeded prize")').first().waitFor({ timeout: 8000 }).catch(() => failed.push('giveaways: seeded ended giveaways not listed'));
    // A winner who lost the place in a reroll stays on the row, and the current winner is not there.
    const lost = await until(() => page.locator('li.card:has-text("Seeded prize")').first().locator('.row.person:not(:has(button))').count(), (n) => n === 1);
    if (lost !== 1) failed.push(`giveaways: ${lost} replaced winners shown, not 1`);
    await page.click('button:text-is("Show older")', { timeout: 3000 }).catch(() => failed.push('giveaways: no Show older button'));
    // The click fetches the next page: wait for its rows before counting.
    await page.waitForFunction(() => [...document.querySelectorAll('li.card')].filter((c) => c.textContent.includes('Seeded prize')).length === 27, null, { timeout: 8000 }).catch(() => failed.push('giveaways: Show older did not load the other 2 ended giveaways'));
    await settle(page);
    await page.screenshot({ path: `${out}/giveaway_show_older.png` });
    psql(`delete from giveaway_plans where guild_id = ${gid}`);
    psql(`delete from giveaways where guild_id = ${gid}`);
  });
  await part('Voice', async () => {
    // Voice: the page opens from the sidebar, and a create channel row is added and removed.
    await page.goto(`${base}/#/${gid}/voice`);
    await page.waitForSelector('text=Use Temporary channels', { timeout: 8000 }).catch(() => failed.push('voice: no page'));
    await page.locator('button.add:has-text("Create a voice channel")').click({ timeout: 5000 }).catch(() => failed.push('voice: no Create a voice channel button'));
    if ((await until(() => page.locator('input[aria-label="member limit"]').count(), (n) => n >= 1)) < 1) failed.push('voice: the new create channel row is not shown');
    await page.screenshot({ path: `${out}/voice_page.png` });
    await page.locator('.card.fq button.ghost:has-text("Remove")').first().click({ timeout: 5000 }).catch(() => failed.push('voice: no Remove button'));
  });
  await part('Setup wizard', async () => {
    // The first screen offers two ways and has no side menu; "Choose myself" walks four steps of
    // cards that are clicked on and off, each with a folded Advanced part. Nothing is saved here.
    // The settings are those of a new server, whatever the parts before this one saved.
    const config = (u) => u.pathname === `/api/guilds/${gid}/config`;
    await page.route(config, (r) => r.fulfill({ json: { config: {}, version: 0 } }));
    await openSetup();
    await settle(page);
    if ((await page.locator('button.setup-way').count()) !== 2) failed.push('wizard: the first screen does not offer two ways');
    if (await page.locator('nav:visible').count()) failed.push('wizard: the side menu shows');
    await page.screenshot({ path: `${out}/setup_start.png` });
    await openSetup(1);
    await settle(page);
    const card = page.locator('.pickcard', { hasText: 'Raider List' });
    const was = await card.getAttribute('aria-pressed');
    await card.click();
    if ((await until(() => card.getAttribute('aria-pressed'), (v) => v !== was)) === was) failed.push('wizard: a card did not turn off or on');
    await page.locator('.setup-adv > summary').click();
    await settle(page);
    await page.waitForSelector('.setup-adv >> text=How members verify', { timeout: 8000 }).catch(() => failed.push('wizard: Advanced shows no How members verify'));
    // The next step starts folded again, at the top of the page.
    await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
    await page.locator('.setup-acts button:text-is("Next")').click();
    await page.waitForSelector('.setup h1:has-text("staff")', { timeout: 8000 });
    await settle(page);
    if (await page.locator('.setup-adv[open]').count()) failed.push('wizard: Advanced stays open on the next step');
    if (await page.evaluate(() => window.scrollY)) failed.push('wizard: the next step does not start at the top');
    await page.locator('.setup-acts button:text-is("Back")').click();
    await page.waitForSelector('.setup h1:has-text("join")', { timeout: 8000 });
    await page.screenshot({ path: `${out}/setup_advanced.png`, fullPage: true });
    // A reload stays on the step with the choice.
    await page.reload();
    await page.waitForSelector('.setup .pickcard', { timeout: 8000 }).catch(() => failed.push('wizard: a reload left the step'));
    if ((await until(() => card.getAttribute('aria-pressed'), (v) => v !== was)) === was) failed.push('wizard: a reload lost the choice');
    await openSetup(4);
    await settle(page);
    for (const name of ['Tickets', 'Temporary voice', 'Greetings', 'Sticky roles']) {
      if (!(await page.locator('.pickcard', { hasText: name }).count())) failed.push(`wizard: the last step has no ${name} card`);
    }
    // Greetings has its channel picked here; without one (and no system channel) Set up waits.
    await page.locator('.pickcard', { hasText: 'Greetings' }).click();
    await settle(page);
    if (!(await shows(page.locator('.setup-pick input')))) failed.push('wizard: Greetings shows no channel picker');
    else if (!(await page.locator('.setup-acts button:text-is("Set up")').isDisabled())) failed.push('wizard: Set up does not wait for a greetings channel');
    await page.screenshot({ path: `${out}/setup_extras.png` });
    await page.locator('.pickcard', { hasText: 'Greetings' }).click();
    await page.locator('header a:text-is("Close setup")').click();
    await discardSetup();
    await page.waitForSelector('nav a', { timeout: 8000 }).catch(() => failed.push('wizard: Close setup did not leave the wizard'));
    await settle(page);
    await page.evaluate((g) => localStorage.removeItem(`setup:${g}`), gid);
    await page.unroute(config);
  });
  await part('After an invite', async () => {
    // Discord sends the person back after the invite, before the bot has seen the server: the page
    // waits and then opens the setup by itself. A person with no access reads who can set Brim up.
    const g2 = '100000000000000002';
    const back = async (who) => {
      const c = await context(browser, { viewport: { width: 1400, height: 900 } });
      await c.addCookies([{ name: 'oauth_state', value: 's', url: base }]);
      const p = await c.newPage();
      await p.goto(`${base}/auth/callback?code=${who}.${g2}&state=s`);
      return { c, p };
    };
    psql(`delete from guild_owners where guild_id = ${g2}`);
    const { c, p } = await back('x');
    try {
      await p.waitForSelector('.card.empty h2:text-is("Waiting for Brim to join")', { timeout: 15000 }).catch(() => failed.push('invite: the page does not wait for Brim'));
      // No settle: the page shows the loading sign for as long as it waits.
      await p.screenshot({ path: `${out}/invite_waiting.png` });
    } finally {
      psql(`insert into guild_owners (guild_id, owner_id) values (${g2}, 200000000000000001) on conflict do nothing`);
    }
    await p.waitForSelector('button.setup-way', { timeout: 15000 }).catch(() => failed.push('invite: the setup did not open when Brim had joined'));
    await p.waitForSelector('header .setup-server:text-is("Second Server")', { timeout: 8000 }).catch(() => failed.push('invite: the setup does not name the server'));
    await settle(p);
    await p.screenshot({ path: `${out}/invite_setup.png` });
    await c.close();
    const other = await back('none');
    await other.p.waitForSelector('.card.empty >> text=Only the server owner', { timeout: 15000 }).catch(() => failed.push('invite: a person with no access does not read who can set Brim up'));
    await settle(other.p);
    await other.p.screenshot({ path: `${out}/invite_no_access.png` });
    await other.c.close();
  });
  await part('Forms', async () => {
    // Forms: a starter opens the editor, a question is changed and added (the pop-up preview gets a
    // second page), the form is saved, switched off, answered (a row seeded here) and the response accepted.
    psql(`delete from forms where guild_id = ${gid}`);
    psql(`delete from form_templates where guild_id = ${gid}`);
    await page.goto(`${base}/#/${gid}/forms`);
    await page.waitForSelector('text=No forms yet', { timeout: 8000 }).catch(() => failed.push('forms: no empty state'));
    await page.locator('button.add:has-text("New form")').first().click({ timeout: 5000 }).catch(() => failed.push('forms: no New form button'));
    await page.locator('button.big:has-text("Staff application")').click({ timeout: 5000 }).catch(() => failed.push('forms: no Staff application starter'));
    await page.waitForSelector('#fm-name', { timeout: 5000 }).catch(() => failed.push('forms: the editor did not open'));
    await settle(page);
    if ((await page.inputValue('#fm-name').catch(() => '')) !== 'Staff application') failed.push('forms: the starter did not fill the name');
    if ((await page.locator('.fq').count()) !== 5) failed.push('forms: the staff starter should show 5 questions');
    // Only the Pop-up way is built, so the editor opens on the pop-up preview.
    if (!(await page.locator('.fmodal h3:has-text("Staff application")').count())) failed.push('forms: no pop-up preview');
    // A mouse drag from the grip lifts the question and moves it; the preview follows. Then it goes back.
    firstQ = (await page.locator('.fq .fqt').first().innerText()).trim();
    dragQ = async (from, to) => {
      await page.locator('.fq .grip').nth(from).scrollIntoViewIfNeeded();
      await settle(page);
      const g = await page.locator('.fq .grip').nth(from).boundingBox(), t2 = await page.locator('.fq').nth(to).boundingBox();
      await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
      await page.mouse.down();
      await page.mouse.move(g.x + 10, t2.y + t2.height / 2, { steps: 20 });
      if ((await until(() => page.locator('.fq.moving').count(), (n) => n === 1)) !== 1) failed.push('forms: the dragged question is not lifted');
      await page.mouse.up();
      await settle(page);
    };
    await dragQ(0, 1);
    await settle(page);
    if ((await page.locator('.fq .fqt').nth(1).innerText().catch(() => '')).trim() !== firstQ) failed.push('forms: dragging a question did not move it');
    if (!(await page.locator('.fprev label').nth(1).innerText().catch(() => '')).includes(firstQ)) failed.push('forms: the preview did not follow the new order');
    await dragQ(1, 0);
    await settle(page);
    if ((await page.locator('.fq .fqt').first().innerText().catch(() => '')).trim() !== firstQ) failed.push('forms: the question did not go back');
    // On a short screen a row held at the bottom edge scrolls the page and goes to the end; held at the top edge it goes back.
    await page.setViewportSize({ width: 1400, height: 560 });
    {
      const grabAndHold = async (idx, y, ms) => {
        await page.locator('.fq .grip').nth(idx).scrollIntoViewIfNeeded();
        await settle(page);
        const g = await page.locator('.fq .grip').nth(idx).boundingBox();
        await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
        await page.mouse.down();
        await page.mouse.move(g.x + 10, g.y + 150, { steps: 10 });
        await settle(page);
        const s0 = await page.evaluate(() => window.scrollY);
        await page.mouse.move(g.x + 10, y, { steps: 10 });
        await page.waitForTimeout(ms); // e2e-lint: the drag is held this long on purpose (edge scroll speed)
        await settle(page);
        const s1 = await page.evaluate(() => window.scrollY);
        await page.mouse.up();
        await settle(page);
        return [s0, s1];
      };
      await page.evaluate(() => window.scrollTo(0, 0));
      const [d0, d1] = await grabAndHold(0, 545, 1500);
      if (d1 <= d0) failed.push(`forms: the page did not scroll at the bottom edge (${d0} -> ${d1})`);
      await settle(page);
      const n = (await page.locator('.fq').count()) - 1;
      if ((await page.locator('.fq .fqt').nth(n).innerText().catch(() => '')).trim() !== firstQ) failed.push('forms: a row held at the bottom edge did not go to the end');
      const [u0, u1] = await grabAndHold(n, 15, 2500);
      if (u1 >= u0) failed.push(`forms: the page did not scroll at the top edge (${u0} -> ${u1})`);
      await settle(page);
      if ((await page.locator('.fq .fqt').first().innerText().catch(() => '')).trim() !== firstQ) failed.push('forms: a row held at the top edge did not go back to the start');
    }
    await page.setViewportSize({ width: 1400, height: 900 });
    await page.locator('.fq').first().locator('button:text-is("Edit")').click();
    await page.locator('.fq .fqb input[maxlength="45"]').first().waitFor({ timeout: 3000 }).catch(() => failed.push('forms: a question did not open'));
    await page.locator('.fq .fqb input[maxlength="45"]').first().fill('Your time zone?');
    await page.locator('.chipset button:text-is("Pop-up")').click();
    await page.locator('.fmodal h3:has-text("Staff application")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: no pop-up preview'));
    await page.locator('button.add:has-text("Add question")').click();
    await page.locator('.fmodal').waitFor({ timeout: 3000 });
    await settle(page);
    if (!(await page.locator('.fview .chip:has-text("Page 2")').count())) failed.push('forms: six questions should make two pop-up pages');
    // The switch under the chips turns the picked way off and on.
    await page.locator('#fm-way').uncheck();
    if (await until(() => page.locator('#fm-way').isChecked(), (v) => !v)) failed.push('forms: the way switch did not turn off');
    await page.locator('#fm-way').check();
    // Website: a second way on shows "Button opens" and the switch for banned and quarantined people.
    await page.locator('.chipset button:text-is("Website")').click({ timeout: 3000 }).catch(() => failed.push('forms: no Website chip'));
    await page.locator('#fm-way').check();
    await page.locator('#fm-opens').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: two ways on show no Button opens'));
    await settle(page);
    if (!(await page.locator('#fm-outcasts').count())) failed.push('forms: no switch for banned and quarantined people');
    await page.locator('#fm-way').uncheck();
    await settle(page);
    if (!(await gone(page.locator('#fm-opens')))) failed.push('forms: one way on still shows Button opens');
    await page.locator('.chipset button:text-is("DM")').click({ timeout: 3000 }).catch(() => failed.push('forms: no DM chip'));
    await page.locator('.chipset button:text-is("Pop-up")').click({ timeout: 3000 });
    // The new question opens by itself.
    await page.locator('.fq').last().locator('.fqb input[maxlength="45"]').fill('Anything else?');
    await page.screenshot({ path: `${out}/forms_editor.png` });
    await page.click('.tabs button:text-is("Advanced")');
    await page.fill('#fm-age', '3');
    await page.dispatchEvent('#fm-age', 'change');
    await page.waitForSelector('text=Advanced: 1 setting on', { timeout: 3000 }).catch(() => failed.push('forms: no Advanced summary line'));
    await page.locator('h2:text-is("Roles and pings")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: no Roles and pings card'));
    await page.locator('h2:text-is("Tickets")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: no Tickets card'));
    await settle(page);
    if (!(await page.locator('#fm-tk').isDisabled())) failed.push('forms: the ticket switch should be off-limits while Tickets is off');
    // The channel for a planned form: none by default, a picker for a picked channel, and a plain note for one Brim makes.
    await page.locator('h2:text-is("Channel for this form")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: no Channel for this form card'));
    await page.locator('button.chip:text-is("Pick a channel")').click({ timeout: 3000 }).catch(() => failed.push('forms: no Pick a channel choice'));
    if (!(await shows(page.locator('[aria-label="channel for this form"] ~ .row label:text-is("Channel")')))) failed.push('forms: no channel picker for a picked channel');
    await page.locator('button.chip:text-is("Brim makes one")').click({ timeout: 3000 }).catch(() => failed.push('forms: no Brim makes one choice'));
    if (!(await shows(page.locator('p.hint:has-text("is removed when the form closes")')))) failed.push('forms: the made channel note is missing');
    await page.screenshot({ path: `${out}/forms_channel.png` });
    await page.locator('button.chip:text-is("None")').first().click({ timeout: 3000 }).catch(() => {});
    await page.locator('h2:text-is("Messages Brim sends")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: no Messages Brim sends card on Advanced'));
    await page.locator('.dmsg .md .emo').first().waitFor({ timeout: 5000 }).catch(() => failed.push('forms: no message preview with its emoji on Advanced'));
    await page.locator('.dmsg .dbtn:text-is("Accept"), .dmsg button:has-text("Accept")').first().waitFor({ timeout: 5000 }).catch(() => failed.push('forms: the review post preview does not draw Accept'));
    await page.screenshot({ path: `${out}/forms_advanced.png` });
    await page.click('.tabs button:text-is("Review")');
    await settle(page);
    if (!(await gone(page.locator('h2:text-is("Messages Brim sends")')))) failed.push('forms: the message previews belong on Advanced, not Review');
    await page.screenshot({ path: `${out}/forms_review.png` });
    await page.locator('button:text-is("Save")').first().click();
    await page.waitForSelector('text=Saved.', { timeout: 5000 }).catch(() => failed.push('forms: the save was refused'));
    if (psql(`select count(*) from forms where guild_id = ${gid} and body->'who'->>'min_age_days' = '3'`) !== '1') failed.push('forms: the saved form is not in the database');
    await page.click('button:text-is("Save as template")');
    await page.locator('.card.ask button:text-is("Save")').click({ timeout: 3000 });
    await page.waitForSelector('text=Template saved.', { timeout: 5000 }).catch(() => failed.push('forms: the template was not saved'));
    await page.click('button.back:has-text("Forms")');
    await page.waitForSelector('li.card:has-text("Staff application")', { timeout: 5000 }).catch(() => failed.push('forms: the saved form is not listed'));
    await page.screenshot({ path: `${out}/forms_list.png` });
    await page.locator('li.card:has-text("Staff application") input.sw').click();
    await settle(page);
    if ((await until(() => psql(`select open from forms where guild_id = ${gid}`), (v) => v === 'f')) !== 'f') failed.push('forms: the Accepting switch did not turn the form off');
    await page.click('.tabs button:text-is("Templates")');
    await page.waitForSelector('li.card:has-text("Staff application") button:text-is("Use")', { timeout: 3000 }).catch(() => failed.push('forms: the template is not listed'));
    await page.click('.tabs button:text-is("Panels")');
    await page.locator('h2:text-is("Panels")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: no Panels tab'));
    await page.locator('button:has-text("New panel")').first().click({ timeout: 3000 }).catch(() => failed.push('forms: no New panel button'));
    await page.locator('h2:text-is("New panel")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: the panel editor did not open'));
    await page.screenshot({ path: `${out}/forms_panels.png` });
    await page.click('button.back:has-text("Panels")');
    await page.click('.tabs button:text-is("Forms")');
    psql(`insert into form_responses (form_id, guild_id, number, user_id, status, answers, via) select id, guild_id, 1, 123, 'open', jsonb_build_object('q1', 'UTC+1', 'q2', 'I like to help.'), 'web' from forms where guild_id = ${gid}; update forms set next_number = 2 where guild_id = ${gid}`);
    await page.reload();
    await page.locator('li.card:has-text("Staff application") button:text-is("Responses")').click({ timeout: 8000 }).catch(() => failed.push('forms: no Responses button'));
    await page.locator('table.data tbody tr').first().click({ timeout: 5000 }).catch(() => failed.push('forms: no response row'));
    await page.locator('.modal :text("I like to help.")').waitFor({ timeout: 3000 }).catch(() => failed.push('forms: the response does not show its answers'));
    await page.screenshot({ path: `${out}/forms_response.png` });
    await page.locator('.modal button:text-is("Accept")').click();
    await page.locator('.card.ask button:text-is("Accept")').click({ timeout: 3000 });
    await page.waitForSelector('text=Accepted.', { timeout: 5000 }).catch(() => failed.push('forms: the response was not accepted'));
    if (psql(`select status from form_responses where guild_id = ${gid}`) !== 'accepted') failed.push('forms: the response is not accepted in the database');
    psql(`delete from forms where guild_id = ${gid}`);
    psql(`delete from form_templates where guild_id = ${gid}`);
  });
  await part('Reaction roles', async () => {
    // Reaction roles: a post with a menu is made, saved and posted; the Overview says nothing yet. A role
    // left off its menu shows the "Remove role from members or Keep" row, and Keep takes the row away.
    psql(`delete from reaction_posts where guild_id = ${gid}`);
    psql(`delete from rr_dropped_roles where guild_id = ${gid}`);
    await page.goto(`${base}/#/${gid}/reaction_roles`);
    await page.waitForSelector('text=No posts yet', { timeout: 8000 }).catch(() => failed.push('reaction roles: no empty state'));
    await page.locator('button.add:has-text("New post")').first().click({ timeout: 5000 }).catch(() => failed.push('reaction roles: no New post button'));
    await page.locator('input[placeholder="only you see it"]').fill('Pick your games').catch(() => failed.push('reaction roles: no name field'));
    await page.locator('input[aria-label="add a role"]').first().click({ timeout: 5000 }).catch(() => failed.push('reaction roles: no role picker'));
    await page.locator('[role="option"]:has-text("Gamer")').first().click({ timeout: 5000 }).catch(() => failed.push('reaction roles: Gamer not offered'));
    await page.locator('input[aria-label="add a role"]').first().click({ timeout: 5000 }).catch(() => {});
    await page.locator('[role="option"]:has-text("Artist")').first().click({ timeout: 5000 }).catch(() => failed.push('reaction roles: Artist not offered'));
    await page.waitForSelector('.dmsg', { timeout: 5000 }).catch(() => failed.push('reaction roles: no preview of the post'));
    await page.screenshot({ path: `${out}/reaction_roles_editor.png`, fullPage: true });
    await page.locator('button:text-is("Save")').click({ timeout: 5000 }).catch(() => failed.push('reaction roles: no Save button'));
    await page.waitForSelector('text=Saved.', { timeout: 8000 }).catch(() => failed.push('reaction roles: the post was not saved'));
    if (psql(`select count(*) from reaction_posts where guild_id = ${gid}`) !== '1') failed.push('reaction roles: the post is not in the database');
    // A role Brim may not offer (Boss is above Brim's role) is refused at save.
    await page.locator('li.card:has-text("Pick your games") button:text-is("Edit")').click({ timeout: 5000 }).catch(() => failed.push('reaction roles: no Edit button'));
    await page.locator('input[aria-label="add a role"]').first().click({ timeout: 5000 }).catch(() => {});
    await page.locator('[role="option"]:has-text("Boss")').first().click({ timeout: 5000 }).catch(() => failed.push('reaction roles: Boss not offered'));
    await page.locator('button:text-is("Save")').click({ timeout: 5000 }).catch(() => {});
    await page.waitForSelector('text=not below Brim', { timeout: 5000 }).catch(() => failed.push('reaction roles: a role above Brim was not refused'));
    if (psql(`select count(*) from reaction_posts where guild_id = ${gid} and menus::text like '%400000000000000008%'`) !== '0') failed.push('reaction roles: a role above Brim was saved');
    // A role that left its menu: the Overview asks what to do with its members.
    psql(`delete from reaction_posts where guild_id = ${gid}`);
    psql(`insert into rr_dropped_roles (guild_id, role_id) values (${gid}, 400000000000000004) on conflict do nothing`);
    await page.goto(`${base}/#/${gid}/overview`);
    await page.waitForSelector('text=Members hold a role no reaction role menu offers any more', { timeout: 10000 }).catch(() => failed.push('reaction roles: no left-over role row'));
    await page.locator('button:text-is("Remove role from members")').first().waitFor({ timeout: 3000 }).catch(() => failed.push('reaction roles: no Remove role from members button'));
    await page.locator('.chk:has-text("Members hold a role no reaction role menu") button:text-is("Keep")').first().click({ timeout: 3000 }).catch(() => failed.push('reaction roles: no Keep button'));
    await page.locator('.card.ask button:text-is("Keep")').click({ timeout: 3000 }).catch(() => {});
    await page.waitForFunction(() => !document.body.innerText.includes('Members hold a role no reaction role menu offers any more'), null, { timeout: 8000 }).catch(() => failed.push('reaction roles: Keep did not take the row away'));
    psql(`delete from reaction_posts where guild_id = ${gid}`);
    psql(`delete from rr_dropped_roles where guild_id = ${gid}`);
  });
  await part('Recommended setup', async () => {
    // A line of the recommended setup can be kept: it leaves the list and the row counts it as fine.
    await page.goto(`${base}/#/${gid}/overview`);
    await settle(page);
    lines = page.locator('.chk ul.lines li');
    before = await lines.count();
    if (before > 0) {
      // More than 5 lines fold, closed by default; the list stays open after a Keep.
      const fold = page.locator('.chk details.lines').first();
      if (await fold.count()) {
        if (await lines.first().isVisible()) failed.push('overview: a long setup list is open by default');
        await fold.locator('summary').click();
      }
      await lines.first().locator('button:text-is("Keep")').click({ timeout: 3000 }).catch(() => failed.push('overview: a setup line has no Keep button'));
      await page.locator('.card.ask button:text-is("Keep")').click({ timeout: 3000 }).catch(() => {});
      await page.waitForFunction((n) => document.querySelectorAll('.chk ul.lines li').length < n, before, { timeout: 8000 }).catch(() => failed.push('overview: Keep did not take the setup line away'));
      if (psql(`select count(*) from overview_kept where guild_id = ${gid}`) === '0') failed.push('overview: the kept line is not in the database');
      if ((await fold.count()) && !(await lines.first().isVisible())) failed.push('overview: the setup list shut after a Keep');
      psql(`delete from overview_kept where guild_id = ${gid}`);
    }
  });
  await part('Leaving a page', async () => {
    // Leaving a page while its requests run (or fail, as while the dashboard restarts) must not read disposed signals.
    // The two modes share no state, so each runs in its own tab at the same time.
    await Promise.all(['slow', 'fail'].map(async (mode) => {
      const tab = await ctx.newPage();
      const errs = [];
      tab.on('pageerror', (e) => errs.push(`pageerror: ${e.message}`));
      tab.on('console', (m) => m.type() === 'error' && !runnerNet(m.text()) && errs.push(`console: ${m.text()}`));
      await tab.goto(`${base}/${links[0]}`);
      await tab.waitForFunction(() => document.body.innerText.trim().length >= 40, null, { timeout: 5000 }).catch(() => {});
      errs.length = 0;
      await tab.route('**/api/**', async (r) => { await new Promise((ok) => setTimeout(ok, 800)); mode === 'slow' ? r.continue() : r.abort(); });
      for (const h of links) { await tab.evaluate((x) => (location.hash = x), h); await tab.waitForTimeout(1200); } // e2e-lint: the next page opens while the requests of this one still run
      await settle(tab);
      await tab.unroute('**/api/**');
      const crash = errs.filter((e) => /disposed|unreachable|panicked/.test(e));
      if (crash.length) failed.push(`page switch (${mode}): ${crash[0]}`);
      await tab.close();
    }));
  });
  await part('Statistics', async () => {
    // Statistics: premade graphs show once their kind was counted; a graph is added, moved, hidden and the
    // page reset to the premade ones. Rows are seeded here for this server (the counts are written by the bot).
    {
      const db = process.env.DATABASE_URL;
      const sql = (q) => require('child_process').execFileSync('psql', [db, '-q', '-c', q]);
      sql(`delete from stat_layout where guild_id = ${gid}; delete from stat_daily where guild_id = ${gid} and kind in ('ban', 'kick', 'timeout');
         insert into stat_daily (guild_id, day, kind, feature, n) select ${gid}, current_date - d, k, f, 3 + d % 5 from generate_series(0, 40) d, (values ('ban', 'staff'), ('ban', 'automod'), ('kick', 'automod'), ('timeout', 'automod'), ('timeout', 'automod_heat')) t(k, f)`);
      await page.goto(`${base}/#/${gid}/stats`);
      await page.waitForSelector('.stat-card .chart', { timeout: 15000 }).catch(() => failed.push('stats: no graph card shows for a server with counts'));
      await settle(page);
      const titles = async () => page.$$eval('.stat-card h3', (hs) => hs.map((h) => h.textContent));
      const first = (await titles())[0];
      if (first !== 'All actions') failed.push(`stats: the first premade graph is ${first}`);
      if ((await titles()).includes('Join Raid')) failed.push('stats: Join Raid shows for a server that never had a raid');
      if (!(await page.locator('.stat-card .chart.donut').count())) failed.push('stats: the Auto Mod ring does not show');
      if (!(await titles()).includes('Timeouts by source')) failed.push('stats: the Timeouts by source graph does not show');
      await page.click('button.add');
      await page.selectOption('#stat-topic', 'ban');
      await page.selectOption('#stat-shown', 'split');
      await page.selectOption('#stat-graph', 'pie');
      await page.fill('#stat-title', 'E2E bans');
      await page.click('.stat-form >> text=Save');
      await page.waitForSelector('.stat-card:has-text("E2E bans")', { timeout: 10000 }).catch(() => failed.push('stats: a saved graph does not show'));
      await page.locator('.stat-card').first().locator('button:has-text("Hide")').click();
      await page.waitForFunction(() => document.querySelector('.stat-card h3')?.textContent !== 'All actions', null, { timeout: 10000 }).catch(() => failed.push('stats: Hide leaves the graph'));
      await page.locator('.stat-card').nth(1).locator('button[aria-label="Move up"]').click();
      await settle(page);
      await page.click('.tabs >> text=Recent');
      await page.waitForSelector('.stat-recent li, .card.empty', { timeout: 10000 }).catch(() => failed.push('stats: the Recent tab shows nothing'));
      await page.click('.tabs >> text=Staff activity');
      await page.waitForSelector('table.stats, .card.empty', { timeout: 10000 }).catch(() => failed.push('stats: the Staff activity tab shows nothing'));
      await settle(page);
      if ((await page.$$eval('main .tabs a', (as) => as.map((a) => a.textContent).join())) !== 'Server,Staff activity,Recent') failed.push('stats: the page has not its three tabs');
      if ((await page.$eval('nav a.on', (a) => a.textContent).catch(() => '')) !== 'Moderation') failed.push('stats: the Staff activity tab has no selected menu link');
      await page.fill('input[aria-label="search settings"]', 'staff activity');
      await page.locator('.search .results a', { hasText: 'Statistics · Staff activity' }).waitFor({ timeout: 5000 }).catch(() => failed.push('search: the Staff activity tab is not found'));
      await page.fill('input[aria-label="search settings"]', '');
      await page.click('.tabs >> text=Server');
      await page.waitForSelector('.stat-card', { timeout: 10000 }).catch(() => failed.push('stats: the Server tab shows no graph again'));
      await page.click('text=Reset to default');
      await page.click('button:has-text("Reset"):not(:has-text("default"))');
      await page.waitForFunction(() => document.querySelector('.stat-card h3')?.textContent === 'All actions' && !document.body.innerText.includes('E2E bans'), null, { timeout: 10000 }).catch(() => failed.push('stats: Reset to default does not bring back the premade graphs'));
      sql(`delete from stat_layout where guild_id = ${gid}; delete from stat_daily where guild_id = ${gid} and kind in ('ban', 'kick', 'timeout')`);
    }
  });
  await part('Log out everywhere', async () => {
    // Last, as it ends this login: "Log out everywhere" in the account menu ends every login of the person.
    await page.goto(`${base}/#/`);
    await page.click('summary[aria-label="account menu"]');
    await page.click('header >> text=Log out everywhere');
    await page.locator('button', { hasText: 'Log out everywhere' }).last().click();
    await settle(page);
    if ((await page.evaluate(async () => (await fetch('/api/me')).status)) !== 401) failed.push('Log out everywhere: the login still works');
  });
  await browser.close();
  if (failed.length) { console.log('FAIL\n' + failed.join('\n')); process.exit(1); }
  console.log('PASS');
})();
