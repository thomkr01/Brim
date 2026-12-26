// Fails when the dashboard leaves the shared size scale (crates/dashboard/ui/pitfalls/sizes-and-page-width.md).
//   node tools/ui-sizes.mjs
// - style.css: every font-size, padding and border-radius uses a token (var(--fs-*), var(--space-*), var(--radius-*)),
//   0, a percentage or em (relative to a token). Custom property definitions (--x: 26px) are where new sizes are named.
// - style.css and design/bundle.css: every spacing (margin, padding, gap, offsets) is 4 px or a multiple of 4 (owner decision 2026-11-20), as a px value or a --space-N token. Box sizes, borders, radii and em values are not spacings.
// - style.css: font-size uses only the five text sizes plus the phone title and the strong (600) variant of ui (page-title, page-title-phone, figure, section-title, ui, caption; the style guide page #/ui lists them).
// - style.css: a page-wide max-width (800 px or more) is var(--w-wide), the one page width.
// - style.css: the screen scale --z never goes above 1.25.
// - style.css: an svg inside a box gets no size of its own; the box (.i) has the size and the svg fills it at 100% (ui pitfall
//   "Icon drawn outside its box"). Only the QR code, which is no icon, has a fixed svg size.
// - src/*.rs: no `<div class="head">` or `class="tabs"` outside common.rs (Head and PageTabs are the only header and tab row); style.css: the .tabs rules keep the orange underline on the open tab and no filled pill (tabs are fixed by the owner 2026-11-20).
// - src/*.rs: no fixed style="..." attribute; a page uses a class. A computed style (a colour, a position) is fine.
// - src/*.rs: no button whose text starts with "+" and no `label="+..."` outside common.rs (AddButton is the one add button; the number steppers' "+" with aria-label="more" are controls, not add buttons); no dashed wide button.
// - src/*.rs: every <table> has class "data" (the table card: one header style, labelled rows on a phone; owner decision 2026-11-20).
// - style.css: `.cards` is the column flow (Cards in common.rs), never a CSS grid or CSS columns (owner decisions 2026-11-20 "no empty spaces",
//   2026-12-15 "as short as possible"); Cards takes no hand weights.
// - src/*.rs: no menu dots (⋮, ⋯, icon "more") outside common.rs: MENU_DOTS is the one mark of a row menu (design README, "Row menu").
// - src/*.rs: no `type="color"` input outside colorpick.rs: ColorField is the one colour box (design README, "Colour picker").
// - src/*.rs and style.css: every folded part shows FoldArrow from common.rs; no other arrow turns (design README, "Fold arrow").
// - src/*.rs: a `.pick` (a short scroll box of chips) never holds rows; a list of rows is `.rows` (ui pitfall "Rows in a chip box ran out of their cards").
// - src/*.rs: no <datalist> or list= input, and no <select> for a channel, role or category: ListPick in form.rs is the one picker (crates/dashboard/ui/pitfalls/shared-part-made-again.md; only the time zone box in msgrules.rs may keep its list).
import { readFileSync, readdirSync } from 'node:fs';

const UI = new URL('../crates/dashboard/ui/', import.meta.url);
const bad = [];
// Channel Setup's channel list is compact on purpose and is free of the 4 px scale and the padding tokens
// (owner decision 2026-11-21, crates/dashboard/ui/pitfalls/sizes-and-page-width.md): only its row rules.
const CS_LIST = /^\.cs \.(tr|slot|nm)\b/;
// Comments are blanked (newlines kept, so line numbers stay right).
const css = readFileSync(new URL('style.css', UI), 'utf8').replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' '));
css.split('\n').forEach((line, i) => {
  if (CS_LIST.test(line)) return;
  for (const m of line.matchAll(/(?:^|[;{\s])(font|font-size|padding[a-z-]*|border[a-z-]*radius)\s*:([^;}]*)/g)) {
    const raw = m[2].replace(/var\([^)]*\)/g, '');
    if (/\d(px|rem|pt|vh|vw|vmin|vmax|dvh|ch)\b/.test(raw)) bad.push(`style.css:${i + 1}: ${m[1]}:${m[2].trim()} is not a token`);
  }
});
for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
  const sel = m[1].trim();
  if (!/(^|[\s>,])svg(\s*,|$)/.test(sel) || sel === '.qr svg') continue;
  for (const d of m[2].matchAll(/(?:^|[;\s])(width|height)\s*:([^;}]*)/g)) {
    if (d[2].trim() !== '100%') bad.push(`style.css:${css.slice(0, m.index).split('\n').length}: ${sel} sets ${d[1]}:${d[2].trim()}; size the icon box (.i), not its svg`);
  }
}
const SPACING = /(?:^|[;{\s])((?:margin|padding|gap|row-gap|column-gap|top|left|right|bottom|inset|scroll-margin|scroll-padding)[a-z-]*)\s*:([^;}]*)/g;
for (const file of ['style.css', 'design/bundle.css']) {
  readFileSync(new URL(file, UI), 'utf8').replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, ' ')).split('\n').forEach((line, i) => {
    if (file === 'style.css' && CS_LIST.test(line)) return;
    for (const m of line.matchAll(SPACING)) {
      for (const n of m[2].matchAll(/(?<![\w.-])(-?\d+(?:\.\d+)?)px|--space-(\d+)/g)) {
        const v = Number(n[1] ?? n[2]);
        if (v % 4) bad.push(`${file}:${i + 1}: ${m[1]}:${m[2].trim()} is not 4 px or a multiple of 4`);
      }
    }
  });
}
// Screen scale: one `zoom` (the :root rule) and no bare vw/vh, which the browser does not zoom (design/README.md, "Screen scale").
css.split('\n').forEach((line, i) => {
  if (/(^|[;{\s])zoom\s*:/.test(line) && !/--z\b/.test(line)) bad.push(`style.css:${i + 1}: zoom is set only on #app from var(--z)`);
  if (/(?<![\w.-])\d+(?:\.\d+)?(vh|vw)\b/.test(line.replace(/--v[wh]:[^;]*;/g, ''))) bad.push(`style.css:${i + 1}: a bare vw/vh is not zoomed; use calc(N * var(--vw)) or var(--vh)`);
});
const SIZES = new Set(['page-title', 'page-title-phone', 'figure', 'section-title', 'ui', 'ui-strong', 'caption']);
css.split('\n').forEach((line, i) => {
  for (const m of line.matchAll(/(?:^|[;{\s])font(?:-size)?\s*:[^;}]*?var\(--fs-([a-z-]+)[,)]/g)) {
    if (!SIZES.has(m[1])) bad.push(`style.css:${i + 1}: font-size var(--fs-${m[1]}) is not one of the five text sizes`);
  }
});
// A page-wide max-width (800 px or more) is var(--w-wide); smaller ones (dialogs, previews) are free.
css.split('\n').forEach((line, i) => {
  for (const m of line.matchAll(/(?<![-\w(])max-width\s*:\s*(\d+)px/g)) {
    if (+m[1] >= 800) bad.push(`style.css:${i + 1}: max-width ${m[1]}px, use var(--w-wide)`);
  }
});
// The screen scale stops at 1.25 (from 1920 px up): a full-page zoom above that made 2560 px look zoomed in (owner decision 2026-11-21).
for (const m of css.matchAll(/--z\s*:\s*([\d.]+)/g)) if (+m[1] > 1.25) bad.push(`style.css: --z:${m[1]} is above 1.25; the scale stops at 1920 px (ui/pitfalls/sizes-and-page-width.md)`);
// Every rule (inside media queries too) whose selector's last part is .cards itself, not something inside it.
for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
  if (m[1].split(',').some((sel) => /\.cards(?![\w-])[^\s>+~]*$/.test(sel.trim())) && /display:\s*grid|grid-template/.test(m[2])) bad.push(`style.css: "${m[1].trim()}" makes .cards a grid; it is the two-column flow (Cards in common.rs), so cards move up with no holes`);
  // The window's column count is --cols and Cards places the cards; CSS columns would place them by themselves.
  if (/\.cards\b/.test(m[1]) && /column-count|columns\s*:/.test(m[2])) bad.push(`style.css: "${m[1].trim()}" makes .cards CSS columns; set --cols and let Cards (common.rs) place the cards`);
}
// Cards places each card by its real height (common.rs `place`): no page gives a card a hand weight or a hand split.
// A `.pick` holds chips. Rows in it (a row of fields per entry) were cut off or ran out of the card on narrow screens.
for (const f of readdirSync(new URL('src/', UI)).filter((n) => n.endsWith('.rs'))) {
  const lines = readFileSync(new URL(`src/${f}`, UI), 'utf8').split('\n');
  lines.forEach((line, i) => {
    const at = line.search(/<div class="pick"/);
    if (at < 0) return;
    // Follow the open <div>s from the pick's own tag until it closes.
    let depth = 0;
    for (let j = i; j < Math.min(lines.length, i + 40); j++) {
      const text = j === i ? line.slice(at) : lines[j];
      for (const m of text.matchAll(/<div\b[^>]*>|<\/div>/g)) {
        if (m[0] === '</div>') { if (--depth === 0) return; continue; }
        if (depth > 0 && /class="row"/.test(m[0])) { bad.push(`src/${f}:${i + 1}: rows inside a .pick; a list of rows is <div class="rows">`); return; }
        depth++;
      }
    }
  });
}
if (!/pub fn Cards\(cards: Vec<AnyView>\)/.test(readFileSync(new URL('src/common.rs', UI), 'utf8'))) bad.push('src/common.rs: Cards takes the cards only (Vec<AnyView>); the column of a card comes from its real height, never from a hand weight');
const tabRules = css.split('\n').flatMap((l) => [...l.matchAll(/(\.tabs[^{}]*)\{([^}]*)\}/g)]);
if (!tabRules.some((m) => /\.tabs [^{]*\.on\b/.test(m[1]) && /border-bottom-color:\s*var\(--primary\)/.test(m[2]))) bad.push('style.css: the open .tabs tab lost its orange underline (border-bottom-color:var(--primary)); tabs are fixed by the owner');
for (const m of tabRules) if (/background:\s*var\(--(primary|b2)\)/.test(m[2]) || /radius-card/.test(m[2])) bad.push(`style.css: .tabs rule "${m[1].trim()}" has a filled or boxed look; tabs are an underline row`);
// A page outside the Messages module shows a message only through MessagePreview (discord.rs), owner decision
// 2026-12-15 "uniform all over". Allowed: the message editor itself and the form question pages (they show the
// form, not a message Brim keeps).
const OWN_PREVIEW_OK = new Set(['discord.rs', 'embeds.rs', 'botmsgs.rs', 'landing.rs', 'formedit.rs', 'styleguide.rs']);
for (const f of readdirSync(new URL('src/', UI))) {
  if (!f.endsWith('.rs')) continue;
  if (!OWN_PREVIEW_OK.has(f) && /discord::bot\(|\bpreview_box\(/.test(readFileSync(new URL(`src/${f}`, UI), 'utf8'))) bad.push(`src/${f}: draws a message preview itself; use MessagePreview from discord.rs`);
  readFileSync(new URL(`src/${f}`, UI), 'utf8').split('\n').forEach((line, i) => {
    if (f !== 'common.rs' && /class="(head|tabs)"/.test(line)) bad.push(`src/${f}:${i + 1}: use Head / PageTabs from common.rs, not a hand-written head or tab row`);
    if (/\bstyle=["']/.test(line)) bad.push(`src/${f}:${i + 1}: fixed style="..." attribute, use a class`);
    if (f !== 'common.rs' && !/aria-label="more"/.test(line) && (/>"\+[^"]*"<\/button>/.test(line) || /\blabel="\+/.test(line))) bad.push(`src/${f}:${i + 1}: a "+" button, use AddButton from common.rs`);
    if (/<table\b/.test(line) && !/<table class="(?:[^"]*\s)?data(?=[\s"])/.test(line)) bad.push(`src/${f}:${i + 1}: a table without class "data", use the table card (table.data inside a card)`);
    if (f !== 'common.rs' && /"(⋮|⋯)"|icon\("more"\)/.test(line)) bad.push(`src/${f}:${i + 1}: menu dots of its own, use MENU_DOTS from common.rs`);
    if (f !== 'colorpick.rs' && /type="color"/.test(line)) bad.push(`src/${f}:${i + 1}: a system colour input, use ColorField from colorpick.rs`);
    if (f !== 'msgrules.rs' && /<datalist\b|<input[^>]*\slist=/.test(line)) bad.push(`src/${f}:${i + 1}: a datalist input, use ListPick from form.rs (the one picker)`);
    if (/<select\b[^>]*(channel|role|categor)/i.test(line) && !/aria-label="Raider List category"|CATEGORIES/.test(line)) bad.push(`src/${f}:${i + 1}: a select for a channel, role or category, use ListPick from form.rs (the one picker)`);
    if (/class="[^"]*\bdashed\b/.test(line)) bad.push(`src/${f}:${i + 1}: dashed wide button, use AddButton from common.rs`);
  });
}
// Fold arrow (design system, owner 2026-12-15 "Build it into system design"): every part that folds open and shut shows
// FoldArrow from common.rs (down closed, up open). A <details> that is not a menu (rowmenu, ico, menu) has it in its
// summary; no other rule turns an arrow (`.chev`, a summary or aria-expanded arrow), and the down arrow icon is only drawn
// by FoldArrow.
for (const f of readdirSync(new URL('src/', UI))) {
  if (!f.endsWith('.rs')) continue;
  const src = readFileSync(new URL(`src/${f}`, UI), 'utf8');
  for (const m of src.matchAll(/<details\b/g)) {
    if (/^<details[^>]*class="(rowmenu|ico|menu)/.test(src.slice(m.index, m.index + 200))) continue;
    if (/\/\/[^\n]*$/.test(src.slice(src.lastIndexOf('\n', m.index), m.index))) continue; // a comment names the tag
    const end = src.indexOf('</summary>', m.index);
    if (end < 0 || !src.slice(m.index, end).includes('FoldArrow')) bad.push(`src/${f}:${src.slice(0, m.index).split('\n').length}: a folded part without FoldArrow in its summary (common.rs, the one fold arrow)`);
  }
  if (f !== 'common.rs' && /icon\("dropdown"\)/.test(src)) bad.push(`src/${f}: draws the down arrow itself; use FoldArrow from common.rs`);
}
css.split('\n').forEach((line, i) => {
  for (const rule of line.split('}')) {
    const [sel = '', body = ''] = rule.split('{');
    if (/rotate\(/.test(body) && /\.chev\b|summary|aria-expanded/.test(sel) && !/\.fold\b/.test(sel)) bad.push(`style.css:${i + 1}: ${sel.trim()} turns its own arrow; use FoldArrow (the .fold rule)`);
  }
});
if (bad.length) {
  console.error(bad.join('\n'));
  console.error('Use the size tokens (design/tokens.css, the --fs-* line at the top of style.css) and classes.');
  process.exit(1);
}
