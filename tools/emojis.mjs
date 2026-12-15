// Emoji tooling. SVGs in assets/icons are the source; PNGs are only made in memory.
//   node tools/emojis.mjs check [names...] [--sheet out.png]  validate SVGs, report ink bbox/weight, draw a contact sheet
//   node tools/emojis.mjs upload [--replace] [names...]       upload missing icons as application emojis; --replace makes every (or the named) icon new
// Needs Playwright with Chromium (preinstalled in the cloud env). upload needs DISCORD_TOKEN and DISCORD_CLIENT_ID.
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
const { chromium } = createRequire(import.meta.url)('playwright');

const DIR = new URL('../assets/icons/', import.meta.url);
// Orange gradient left to right. Pass, fail and caution icons end in green, red or amber instead of rust.
const STOPS = [['0', '#FFC27A'], ['0.55', '#F07F22'], ['1', '#D4581A']];
const MEANING = [['0', '#FFC27A'], ['0.4', '#F07F22']];
const ENDS = ['#3BA55D', '#ED4245', '#FFD23F'];
const args = process.argv.slice(2);
const cmd = args.shift();
const sheetAt = args.includes('--sheet') ? args.splice(args.indexOf('--sheet'), 2)[1] : null;
const replace = args.includes('--replace');
const only = args.filter(a => !a.startsWith('--'));
const names = readdirSync(DIR).filter(f => f.endsWith('.svg')).map(f => f.slice(0, -4))
  .filter(n => !only.length || only.includes(n)).sort();
const src = n => readFileSync(new URL(`${n}.svg`, DIR), 'utf8');

// Banner words are one row of emojis cut between letters: their gradient runs over the whole row, and the letters may touch the edges.
const BANNER = /^(congrats|congratulations)_\d+$/;
function lint(n, s) {
  const bad = [];
  if (!/^[a-z0-9_]{2,32}$/.test(n)) bad.push('bad name');
  if (!s.startsWith('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128" width="128" height="128" fill="none"')) bad.push('root');
  if (/<(text|image|filter|style|script|foreignObject|metadata)\b|xmlns:(?!xlink)|class=|<!--|<\?xml|data:|font|inkscape|sodipodi/i.test(s)) bad.push('forbidden content');
  if (n === 'spacer') return /^<svg[^>]*(\/>|>\s*<\/svg>)$/.test(s.trim()) ? bad : [...bad, 'spacer must be empty'];
  const grads = [...s.matchAll(/<linearGradient\b[^>]*>/g)];
  if (grads.length !== 1) bad.push(`${grads.length} gradients`);
  else if (!grads[0][0].includes(`id="${n}-grad"`) || !(BANNER.test(n) ? /gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="\d+" y2="0"/ : /gradientUnits="userSpaceOnUse" x1="16" y1="64" x2="112" y2="64"/).test(grads[0][0])) bad.push('gradient attrs');
  const stops = [...s.matchAll(/<stop offset="([\d.]+)" stop-color="(#[0-9A-Fa-f]{6})"\/>/g)].map(m => [m[1], m[2].toUpperCase()]);
  const ok = JSON.stringify(stops) === JSON.stringify(STOPS) ||
    (stops.length === 3 && JSON.stringify(stops.slice(0, 2)) === JSON.stringify(MEANING) && stops[2][0] === '1' && ENDS.includes(stops[2][1]));
  if (!ok) bad.push('stops');
  if (/#(?!FFC27A|F07F22|D4581A|3BA55D|ED4245|FFD23F)[0-9a-f]{3,6}\b|fill="(?!none|url|#)|stroke="(?!none|url)|rgb\(/i.test(s.replace(/<mask[\s\S]*?<\/mask>/g, ''))) bad.push('color outside gradient');
  if (/\d\.\d{2,}/.test(s.replace(/(offset|opacity)="[\d.]+"/g, ''))) bad.push('>1 decimal');
  if (/stroke-width="([0-9.]+)"/.test(s) && [...s.matchAll(/stroke-width="([0-9.]+)"/g)].some(m => +m[1] < 10)) bad.push('stroke <10');
  if (Buffer.byteLength(s) > 2600) bad.push(`${Buffer.byteLength(s)} bytes`);
  return bad;
}

async function withPage(f) {
  const b = await chromium.launch();
  try { return await f(await b.newPage()); } finally { await b.close(); }
}

// Renders an SVG to a 128px PNG, also returning alpha bbox and mean opacity ("ink").
async function raster(page, s, px = 128) {
  return page.evaluate(async ([s, px]) => {
    const img = new Image();
    img.src = 'data:image/svg+xml;base64,' + btoa(unescape(encodeURIComponent(s)));
    await img.decode();
    const c = document.createElement('canvas'); c.width = c.height = px;
    const g = c.getContext('2d'); g.drawImage(img, 0, 0, px, px);
    const d = g.getImageData(0, 0, px, px).data;
    let x0 = px, y0 = px, x1 = -1, y1 = -1, ink = 0;
    for (let i = 0; i < px * px; i++) {
      const a = d[i * 4 + 3]; ink += a;
      if (a > 24) { const x = i % px, y = (i / px) | 0; x0 = Math.min(x0, x); y0 = Math.min(y0, y); x1 = Math.max(x1, x); y1 = Math.max(y1, y); }
    }
    return { png: c.toDataURL('image/png').split(',')[1], box: x1 < 0 ? null : [x0, y0, x1 + 1, y1 + 1], ink: Math.round(ink / 255 / (px * px) * 100) };
  }, [s, px]);
}

async function check() {
  let fails = 0;
  const rows = await withPage(async page => {
    const out = [];
    for (const n of names) {
      const s = src(n), bad = lint(n, s);
      const { box, ink } = await raster(page, s);
      if (n !== 'spacer' && !/^(bar_|branch_|line_vertical|congrats_|congratulations_)/.test(n) && box && (box[0] < 11 || box[1] < 11 || box[2] > 117 || box[3] > 117)) bad.push(`outside safe area ${box}`);
      if (bad.length) fails++;
      out.push(`${bad.length ? 'FAIL' : 'ok  '} ${n.padEnd(22)} box=${box} ink=${ink}% ${bad.join(', ')}`);
    }
    if (sheetAt) await sheet(page);
    return out;
  });
  console.log(rows.join('\n'));
  console.log(`${names.length} icons, ${fails} failing`);
  process.exitCode = fails ? 1 : 0;
}

// Contact sheet: each icon at 22 px on Discord dark, darker, light and the four button colors, plus 48 and 128 px.
async function sheet(page) {
  const bgs = ['#313338', '#1E1F22', '#FFFFFF', '#5865F2', '#248046', '#DA373C', '#4E5058'];
  const uri = n => 'data:image/svg+xml;base64,' + Buffer.from(src(n)).toString('base64');
  const html = `<body style="margin:0;font:11px sans-serif;background:#313338;color:#ddd;width:1100px">${names.map(n => `
    <div style="display:inline-flex;align-items:center;gap:4px;width:540px;height:56px">
      <span style="width:120px;overflow:hidden">${n}</span>
      ${bgs.map(b => `<span style="background:${b};padding:3px;border-radius:3px"><img src="${uri(n)}" width="22" height="22" style="display:block"></span>`).join('')}
      <img src="${uri(n)}" width="48" height="48"></div>`).join('')}</body>`;
  await page.setContent(html);
  await page.screenshot({ path: sheetAt, fullPage: true });
  console.log(`sheet: ${sheetAt}`);
}

async function upload() {
  const { DISCORD_TOKEN: token, DISCORD_CLIENT_ID: app } = process.env;
  if (!token || !app) throw new Error('DISCORD_TOKEN and DISCORD_CLIENT_ID must be set');
  const sleep = s => new Promise(f => setTimeout(f, s * 1000));
  // Retries a 429 (after its retry_after), a 502/503/504 and a network error, up to 5 times.
  const api = async (method, path, body) => {
    for (let t = 1; ; t++) {
      let r, text = '';
      try {
        r = await fetch(`https://discord.com/api/v10/applications/${app}/emojis${path}`, {
          method, headers: { authorization: `Bot ${token}`, 'content-type': 'application/json' }, body: body && JSON.stringify(body),
        });
        text = await r.text();
      } catch (e) { r = null; text = String(e.cause?.code ?? e.message); }
      if (r?.ok) return r.status === 204 ? null : JSON.parse(text);
      const short = text.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 120);
      const retry = !r || r.status === 429 || [502, 503, 504].includes(r.status);
      if (!retry || t >= 5) throw new Error(`${method} ${path || '/'}: ${r?.status ?? 'network'} ${short}`);
      let wait = 2 ** t;
      if (r?.status === 429) try { wait = JSON.parse(text).retry_after ?? 1; } catch { wait = +r.headers.get('retry-after') || 1; }
      console.log(`retry ${t} ${method} ${path || '/'} in ${wait}s (${r?.status ?? 'network'})`);
      await sleep(wait);
    }
  };
  const have = new Map((await api('GET', '')).items.map(e => [e.name, e.id]));
  const done = { replaced: 0, created: 0 }, failed = [];
  await withPage(async page => {
    for (const n of names) {
      if (have.has(n) && !replace) continue;
      try {
        // The new PNG is ready before the old emoji is deleted.
        const { png } = await raster(page, src(n));
        if (have.has(n)) await api('DELETE', `/${have.get(n)}`);
        const e = await api('POST', '', { name: n, image: `data:image/png;base64,${png}` });
        done[have.has(n) ? 'replaced' : 'created']++;
        console.log(`${have.has(n) ? 'replaced' : 'created'} ${n} ${e.id}`);
      } catch (e) { failed.push(n); console.log(`FAILED ${n}: ${e.message}`); }
    }
  });
  console.log(`replaced ${done.replaced}, created ${done.created}, failed ${failed.length}`);
  if (failed.length) {
    console.log(`rerun for the failed ones only (a deleted one is created again): node tools/emojis.mjs upload --replace ${failed.join(' ')}`);
    process.exitCode = 1;
  } else console.log('done; restart the bot so it loads the new ids');
}

await ({ check, upload }[cmd] ?? (() => { console.error('usage: node tools/emojis.mjs check|upload'); process.exit(2); }))();
