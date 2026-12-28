// Fails when the dashboard puts something in its place by hand instead of centring it by layout
// (crates/dashboard/ui/pitfalls/placed-by-hand.md, design README "Centring").
//   node tools/ui-centring.mjs
// The check reads the style rules and the page code. It never measures a screen.
// - vertical-align: only keywords, on any element. A number or em is a hand-set baseline nudge.
// - position:relative with top, bottom, left or right: a nudge.
// - A negative margin on a control, icon, chip, tab or row: a nudge.
// - float:left or float:right on any element: use a flex row with margin-left:auto. Only a picture that the text flows around may float.
// - ::before and ::after get every rule above. A zero-height line break in a flex row is no exception: it gets the row gap, not a negative margin.
// - src/*.rs: an inline style (style="..." or style=format!(...)) sets no hand position: vertical-align, float, margin, top, left,
//   right, bottom or transform with a fixed number. A position computed from a value ({x}) is an anchor (a popup at the pointer).
// - A hover that moves the box (translate or scale): hover is a layer (outline or colour), never a jump.
// - position:absolute with top/left/right/bottom offsets on an icon, a button or a chip, other than the listed corners.
// - A rule that sets padding, min-width or line-height on `button` and is at least as strong as the icon-only rule:
//   it reaches icon-only buttons and makes them ovals. (Cause of the oval cross, 2026-12-13.)
// - Every shared part that holds content is a flex or grid box centred on both axes (REQUIRED below).
// - src/*.rs: an icon-only button has the class `ib`; a close or remove cross is the CloseButton part, never a hand-written button with icon("close").
// - A rule that spaces its letters and centres them has the same space on the left (padding-left or text-indent):
//   the last letter has a space after it, so the text sits left of the middle.
// - The pages the server makes itself (a <style> in crates/dashboard/src): each takes the shared LABEL_CSS, which ends the box of
//   a label or button at its letters. A font with uneven space above and below them put the text above the middle (2026-12-28).
// UI_ROOT can point at another copy of the ui folder (used to count the fails on main).
import { readFileSync, readdirSync } from 'node:fs';

const UI = process.env.UI_ROOT ? new URL(`file://${process.env.UI_ROOT.replace(/\/?$/, '/')}`) : new URL('../crates/dashboard/ui/', import.meta.url);
const bad = [];
const kinds = {};
const fail = (kind, where, text) => {
  kinds[kind] = (kinds[kind] || 0) + 1;
  bad.push(`${where}: [${kind}] ${text}`);
};

const raw = readFileSync(new URL('style.css', UI), 'utf8');
// --- parse leaf rules (selector, declarations, line) -----------------------------------------------------------
const parse = (text) => {
  const css = text.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '));
  const rules = [];
  const stack = [];
  let start = 0;
  let line = 1;
  const lineAt = (idx) => css.slice(0, idx).split('\n').length;
  for (let i = 0; i < css.length; i++) {
    const c = css[i];
    if (c === '{') {
      const sel = css.slice(start, i).trim();
      stack.push({ sel, at: i, leaf: true, start });
      if (stack.length > 1) stack[stack.length - 2].leaf = false;
      start = i + 1;
    } else if (c === '}') {
      const top = stack.pop();
      if (top && top.leaf && !top.sel.startsWith('@')) {
        const body = css.slice(top.at + 1, i);
        const decls = {};
        for (const d of body.split(';')) {
          const k = d.indexOf(':');
          if (k > 0) decls[d.slice(0, k).trim().toLowerCase()] = d.slice(k + 1).trim();
        }
        const media = stack.filter((s) => s.sel.startsWith('@media')).map((s) => s.sel).join(' ');
        rules.push({ sel: top.sel, decls, line: lineAt(top.at), media });
      }
      start = i + 1;
    } else if (c === ';' && stack.length === 0) start = i + 1;
  }
  return rules;
};
const rules = parse(raw);

// --- selector specificity (a, b, c) ----------------------------------------------------------------------------
function spec(sel) {
  let a = 0, b = 0, c = 0;
  const s = sel.replace(/::?(?:not|is|where|has)\(([^()]*(?:\([^()]*\)[^()]*)*)\)/g, (m, inner) => {
    if (/^::?where/.test(m)) return ' ';
    const parts = inner.split(',').map((p) => spec(p.replace(/^[>+~\s]+/, '')));
    parts.sort((x, y) => y[0] - x[0] || y[1] - x[1] || y[2] - x[2]);
    const p = parts[0] || [0, 0, 0];
    a += p[0]; b += p[1]; c += p[2];
    return ' ';
  });
  a += (s.match(/#[\w-]+/g) || []).length;
  b += (s.match(/\.[\w-]+|\[[^\]]*\]|:(?!:)[\w-]+(?:\([^)]*\))?/g) || []).length;
  c += (s.replace(/\[[^\]]*\]/g, '').match(/(?:^|[\s>+~])[a-z][\w-]*/gi) || []).length + (s.match(/::[\w-]+/g) || []).length;
  return [a, b, c];
}
const ge = (x, y) => x[0] - y[0] || x[1] - y[1] || x[2] - y[2];
const lastCompound = (sel) => sel.trim().split(/\s*[>+~]\s*|\s+/).pop();
const flat = (v) => (v || '').replace(/var\([^)]*\)/g, 'V').trim();
const num = /(^|[\s(])-?\d*\.?\d+(px|em|rem)\b/;

// Places where a hand position is the right thing, with the reason. Keep this list short.
const ALLOW = [
  // A close cross in the top right corner of its box: a corner anchor, not an alignment nudge.
  [/^\.embed \.x$/, 'corner anchor of the embed close'],
  // The knob sits inside the switch track by flex; the thumbnail slot and the popup anchors are anchors.
  [/^\.thumbslot|\.popbg|\.pop$|\.cpop$|^\.toast|^\.dialog|^\.ovl|^\.modal/, 'anchored layer'],
  // The mascot pose beside a card text: a picture that the text flows around.
  [/^\.pose-side$/, 'picture in the text flow'],
  // Stars and decorative layers of the front page and login are art, not content.
  [/^\.star|\.stars|\.sky|\.scene|\.glow|^\.bg\b/, 'decor'],
];
const allowed = (sel) => ALLOW.some(([re]) => re.test(sel));

const ICONISH = /(\.i\b|\bsvg\b|\.emo\b|\.ico\b|\bbutton\b|\.chip\b|\.mini\b|\.tchip\b|\.tabs\b|\.sw\b|\.helpq\b|\.tip\b|\bnav\b|\.btn\b|\.ghost\b|\.dbtn\b|\.frow\b|\.row\b|\.line\b|\bh3\b|\bsummary\b|\.rcard\b|\.close\b)/;

const ICON_ONLY = rules.find((r) => /^button\.ghost\.ib$/.test(r.sel));
const iconSpec = spec('button.ghost.ib');
// Without the icon-only rule every button rule reaches icon-only buttons (the rule sits after the end of the file).
const iconIdx = ICON_ONLY ? rules.indexOf(ICON_ONLY) : Infinity;

rules.forEach((r, idx) => {
  const where = `style.css:${r.line}`;
  const sels = r.sel.split(/,(?![^()]*\))/).map((s) => s.trim());
  const d = r.decls;
  for (const sel of sels) {
    if (allowed(sel)) continue;
    // vertical-align
    const va = d['vertical-align'];
    if (va && !/^(baseline|middle|top|bottom|text-top|text-bottom|sub|super|inherit|initial)$/.test(va)) {
      fail('hand baseline offset', where, `${sel} { vertical-align:${va} }`);
    }
    // relative nudges
    if (d.position === 'relative' && ['top', 'bottom', 'left', 'right'].some((k) => d[k] && !/^(0|auto)(px)?$/.test(d[k])) && ICONISH.test(sel)) {
      fail('relative nudge', where, `${sel} { position:relative; ${['top', 'bottom', 'left', 'right'].filter((k) => d[k]).map((k) => `${k}:${d[k]}`).join('; ')} }`);
    }
    // negative margins on parts that hold content
    for (const k of ['margin', 'margin-top', 'margin-bottom', 'margin-left', 'margin-right']) {
      if (d[k] && /(^|\s)-\d*\.?\d+(px|em)\b/.test(flat(d[k])) && ICONISH.test(sel)) fail('negative margin', where, `${sel} { ${k}:${d[k]} }`);
    }
    // floats inside rows
    if (/^(left|right)$/.test(d.float || '')) fail('float in a row', where, `${sel} { float:${d.float} }`);
    // hover that moves the box
    if (/:hover/.test(sel) && !/\.bubble\b/.test(sel) && /translate|scale/.test(d.transform || '')) fail('hover moves the box', where, `${sel} { transform:${d.transform} }`);
    // absolute offsets on small parts
    if (d.position === 'absolute' && /(\.i\b|\bsvg\b|\bbutton\b|\.chip\b|\.helpq\b|\.tip\b|\.emo\b|\.sw\b)/.test(lastCompound(sel)) && ['top', 'bottom', 'left', 'right'].some((k) => d[k] && num.test(flat(d[k])))) {
      if (!/translate\(-50%/.test(d.transform || '')) fail('absolute offset', where, `${sel} { position:absolute; ${['top', 'bottom', 'left', 'right'].filter((k) => d[k]).map((k) => `${k}:${d[k]}`).join('; ')} }`);
    }
    // a button rule that reaches icon-only buttons
    if (iconSpec && /^button\b|\bbutton(\.[\w-]+)*$/.test(lastCompound(sel).replace(/:[\w-]+(\([^)]*\))?/g, '')) && !/:has\(|:not\(\.ib\)/.test(sel) && rules.indexOf(r) !== iconIdx) {
      const sets = ['padding', 'padding-left', 'padding-right', 'padding-top', 'padding-bottom', 'min-width', 'line-height'].filter((k) => k in d);
      if (sets.length && !/\.seg\b|\.cal\b|\.tabs\b|\.close\b/.test(sel)) {
        const mine = spec(sel);
        const beaten = ICON_ONLY && (ge(iconSpec, mine) > 0 || (ge(iconSpec, mine) === 0 && iconIdx > idx));
        if (!beaten) fail('button rule reaches icon-only buttons', where, `${sel} { ${sets.map((k) => `${k}:${d[k]}`).join('; ')} } is as strong as the icon-only rule`);
      }
    }
  }
});

// --- shared parts that hold content must centre on both axes -------------------------------------------------------
const REQUIRED = [
  [/^:where\(button\.ib\)$/, 'icon-only button', ['flex', 'center', 'center']],
  [/^button\.close$/, 'close control', ['flex', 'center', 'center']],
  [/^input\[type=checkbox\]\.sw$/, 'switch track', ['flex', 'center', null]],
  [/^nav a:not\(\.srv\):has\(> \.i\)/, 'sidebar row', ['flex', 'center', null]],
  [/^a\.btn$/, 'link button', ['flex', 'center', 'center']],
  [/^\.qrbox$/, 'QR part (button in its middle)', ['grid', 'center', 'center']],
  [/^\.modal \.card\.ask ul$/, 'list in a dialog', ['grid', 'center', 'center']],
];
for (const [re, name, [disp, ai, jc]] of REQUIRED) {
  const hit = rules.filter((r) => r.sel.split(/,(?![^()]*\))/).some((s) => re.test(s.trim())));
  const ok = hit.some((r) => /flex|grid/.test(r.decls.display || '') && /center/.test(r.decls['align-items'] || r.decls['place-items'] || '') && (!jc || /center/.test(r.decls['justify-content'] || r.decls['place-items'] || '')));
  if (!ok) fail('shared part not centred by layout', 'style.css', `${name}: needs display:flex, align-items:center${jc ? ', justify-content:center' : ''}`);
}
// A row of buttons (class `acts`, the foot of a window) has a gap: without the rule its buttons touch.
if (!rules.some((r) => r.sel.split(/,(?![^()]*\))/).some((s) => s.trim() === '.acts') && /flex/.test(r.decls.display || '') && (r.decls.gap || r.decls['column-gap']))) fail('buttons touching', 'style.css', '.acts: needs display:flex and a gap');

// --- spaced letters, and the pages the server makes itself ------------------------------------------------------------
const spaced = (list, file, centred) => {
  for (const r of list) {
    const gap = r.decls['letter-spacing'];
    if (!gap || !/^\.?\d/.test(gap) || !/[1-9]/.test(gap)) continue;
    if (!centred && !/center/.test(r.decls['text-align'] || '')) continue;
    if (![r.decls['padding-left'], r.decls['text-indent']].includes(gap)) fail('spaced text left of the middle', `${file}:${r.line}`, `${r.sel} { letter-spacing:${gap} }: needs padding-left or text-indent of ${gap}`);
  }
};
spaced(rules, 'style.css', false);
{
  const DASH = new URL('../src/', UI);
  let label = null;
  for (const f of readdirSync(DASH).filter((n) => n.endsWith('.rs'))) {
    const text = readFileSync(new URL(f, DASH), 'utf8');
    label ??= text.match(/const LABEL_CSS: &str =\s*"([^"]*)"/)?.[1] ?? null;
    for (const m of text.matchAll(/<style>([\s\S]*?)<\/style>/g)) {
      const at = `src/${f}:${text.slice(0, m.index).split('\n').length}`;
      if (!/^\{(LABEL_CSS|css)\}/.test(m[1]) || !text.includes('LABEL_CSS')) fail('page without the shared label rule', at, 'start its <style> with LABEL_CSS (verify.rs)');
      const page = parse(m[1].replace(/^\{\w+\}/, '').replaceAll('{{', '{').replaceAll('}}', '}'));
      spaced(page, at, page.some((r) => /center/.test(r.decls['text-align'] || '')));
    }
  }
  const trims = parse(label ?? '').some((r) => ['button', '.tag'].every((s) => r.sel.split(',').includes(s)) && r.decls['text-box'] === 'trim-both cap alphabetic');
  if (!trims) fail('shared part not centred by layout', 'src/verify.rs', 'LABEL_CSS: button and .tag need text-box:trim-both cap alphabetic');
}

// --- page code -------------------------------------------------------------------------------------------------------
const SRC = new URL('src/', UI);
for (const f of readdirSync(SRC).filter((n) => n.endsWith('.rs'))) {
  const text = readFileSync(new URL(f, SRC), 'utf8');
  text.split('\n').forEach((line, i) => {
    if (f === 'common.rs' && /class=format!\("close/.test(line)) return;
    if (/<button[^>]*>\{crate::icons::icon\("close"\)\}<\/button>|<button\b/.test(line) && /icon\("close"\)/.test(line)) fail('hand-written close cross', `src/${f}:${i + 1}`, 'use CloseButton (common.rs)');
  });
}
// A close cross written on more than one line.
for (const f of readdirSync(SRC).filter((n) => n.endsWith('.rs'))) {
  if (f === 'common.rs') continue;
  const text = readFileSync(new URL(f, SRC), 'utf8');
  for (const m of text.matchAll(/<button\b(?:(?!<button\b)[\s\S])*?>\s*\{crate::icons::icon\("close"\)\}\s*<\/button>/g)) {
    const line = text.slice(0, m.index).split('\n').length;
    if (!bad.some((b) => b.startsWith(`src/${f}:${line}:`))) fail('hand-written close cross', `src/${f}:${line}`, 'use CloseButton (common.rs)');
  }
}

// An inline style sets no hand position: a fixed number on a position property. A value computed from a variable
// (`left:{x}px`) is an anchor and stays.
for (const f of readdirSync(SRC).filter((n) => n.endsWith('.rs'))) {
  const text = readFileSync(new URL(f, SRC), 'utf8');
  for (const m of text.matchAll(/style=(?:"([^"]*)"|(?:move \|\| )?(?:\{[^"]*)?format!\("([^"]*)")/g)) {
    const style = m[1] ?? m[2];
    for (const d of style.split(';')) {
      const k = d.indexOf(':');
      if (k < 0) continue;
      const [prop, val] = [d.slice(0, k).trim(), d.slice(k + 1).trim()];
      if (!/^(vertical-align|float|margin(-[a-z]+)?|top|left|right|bottom|transform|inset)$/.test(prop) || val.includes('{')) continue;
      if (/-?\d*\.?\d+(px|em|rem|%)?\b/.test(val) && !/^0(px)?$/.test(val) || /^(left|right)$/.test(val)) fail('hand position in an inline style', `src/${f}:${text.slice(0, m.index).split('\n').length}`, `style ${prop}:${val}; use a class that centres by layout`);
    }
  }
}

// An icon-only button carries the class `ib` (the one icon-only rule in style.css). CSS cannot tell a button
// that holds only an icon from one that holds an icon and text, so the page code says it.
for (const f of readdirSync(SRC).filter((n) => n.endsWith('.rs'))) {
  const text = readFileSync(new URL(f, SRC), 'utf8');
  for (const m of text.matchAll(/<button\b((?:(?!<button\b)[\s\S])*?)>\s*\{(?:\w+::)*icon\([^)]*\)\}\s*<\/button>/g)) {
    if (/\bib\b|\bclose\b/.test(m[1])) continue;
    fail('icon-only button without class ib', `src/${f}:${text.slice(0, m.index).split('\n').length}`, 'add class "ib"');
  }
}

// A dialog (`.card.ask`) centres its lines by text-align:center. `.link` alone is a block (the card link
// rule), so a text link put straight into the dialog sat at its left edge (2FA reset link, 2026-12-16).
// A text link in a dialog sits inside a sentence (`<p>`) with the class `info`, the inline link rule.
{
  const ask = rules.filter((r) => r.sel.split(/,(?![^()]*\))/).some((x) => x.trim() === '.modal .card.ask'));
  if (!ask.some((r) => /center/.test(r.decls['text-align'] || ''))) fail('shared part not centred by layout', 'style.css', 'dialog (.modal .card.ask): needs text-align:center');
  const inText = rules.filter((r) => r.sel.split(/,(?![^()]*\))/).some((x) => x.trim() === 'p > button.link.info'));
  if (!inText.some((r) => r.decls.display === 'inline')) fail('shared part not centred by layout', 'style.css', 'text link (p > button.link.info): needs display:inline');
  for (const f of readdirSync(SRC).filter((n) => n.endsWith('.rs'))) {
    const lines = readFileSync(new URL(f, SRC), 'utf8').split('\n');
    let inAsk = false;
    lines.forEach((line, i) => {
      if (/class="card ask"/.test(line)) inAsk = true;
      else if (/class="acts"/.test(line)) inAsk = false;
      if (!inAsk) return;
      for (const m of line.matchAll(/<button class="link([^"]*)"/g)) {
        if (!/\binfo\b/.test(m[1]) || !/<p\b[^>]*>(?:(?!<\/p>).)*$/.test(line.slice(0, m.index))) fail('text link outside its sentence', `src/${f}:${i + 1}`, 'put a dialog text link in its <p> with class "link info"');
      }
    });
  }
}

// The QR code's blur filter paints it on its own layer, over plain boxes in the same grid cell, so its
// Show button was there but hidden (2026-12-16). A browser hit test did not see it; this rule does.
{
  const lift = rules.filter((r) => r.sel.split(/,(?![^()]*\))/).some((x) => x.trim() === '.qrbox > button'));
  if (!lift.some((r) => r.decls.position === 'relative' && /^[1-9]/.test(r.decls['z-index'] || ''))) fail('shared part not centred by layout', 'style.css', 'QR Show button (.qrbox > button): needs position:relative and a z-index over the blurred code');
}

if (bad.length) {
  console.error(bad.join('\n'));
  console.error(`\nui-centring: ${bad.length} places set by hand. By kind:`);
  for (const [k, n] of Object.entries(kinds).sort((a, b) => b[1] - a[1])) console.error(`  ${n}  ${k}`);
  process.exit(1);
}
console.log('ui-centring: no hand-set position, every shared part centres by layout');
