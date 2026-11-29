// The one count of every copy of Brim: a Cloudflare Worker with a D1 database (binding DB).
// Copies send numbers per day (POST /in); the owner's dashboard reads the totals (GET /owner/*).
// Secrets: OWNER_KEY (the owner's dashboard), MARK_KEY (the release mark), HOST_KEYS (JSON
// {"name": "key"}: the keys of the owner's own machines). Setup: DEPLOY.md "Shared counts".

const NAME = /^[a-z][a-z0-9_]{0,39}$/;
const DAY = /^\d{4}-\d{2}-\d{2}$/;
const ID = /^[0-9a-f]{32}$/;
const SECRET = /^[0-9a-f]{64}$/;
const RELEASE = /^v\d{1,4}\.\d{1,4}\.\d{1,6}$/;
export const LIMITS = {
  body: 1 << 20, // bytes of one page
  rows: 2000, // rows of one page
  pairs: 300, // kind and cause pairs of one install and day
  pagesPerHour: 20, // of one install
  rowsPerInstallDay: 20_000, // rows one install may write in a day
  // Rows all other (not verified) copies together may write in a day. The free plan writes
  // 100,000 rows a day: the rest is kept for the verified copies, so a flood never stops them.
  otherRowsPerDay: 50_000,
  newOtherPerDay: 100, // new other copies a day
  nMin: -1_000_000,
  nMax: 100_000_000,
  firstDay: "2026-01-01",
  membersPerServer: 30_000_000,
  newServers: 500, // a new other copy with more servers than this is held until the owner looks
  jump: 10, // a level that grows more than this many times in a day
  outlier: 20, // a rate more than this many times the middle value of the other installs
  outlierMinInstalls: 5,
  readRows: 20_000, // rows of one owner read
};
// The levels: one value a day, set, never a sum of events.
const LEVELS = ["servers_total", "servers_ever", "servers_active_30d", "members_total"];
// Actions on members: never more in a day than the members the copy has.
const ON_MEMBERS = ["ban", "kick", "timeout", "raid_caught"];
// An install counts in its group's totals.
const COUNTED = "EXISTS (SELECT 1 FROM installs WHERE id = ?4 AND held IS NULL AND own = 0)";
// The next number of the change counter, in the same batch as the change: the owner's reads
// follow the order in which changes were saved.
const SEQ = "(SELECT v FROM meta WHERE k = 'seq')";

const enc = new TextEncoder();
const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
async function hmac(key, text) {
  const k = await crypto.subtle.importKey("raw", enc.encode(key), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return hex(await crypto.subtle.sign("HMAC", k, enc.encode(text)));
}
const sha256 = async (text) => hex(await crypto.subtle.digest("SHA-256", enc.encode(text)));
// Compares two hex strings in a time that does not depend on where they differ.
function same(a, b) {
  if (typeof a !== "string" || typeof b !== "string" || a.length !== b.length) return false;
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return d === 0;
}
const json = (v, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const no = (status, error) => json({ error }, status);
const now = () => Math.floor(Date.now() / 1000);
const dayOf = (back) => new Date(Date.now() - back * 86400_000).toISOString().slice(0, 10);
const realDay = (d) => DAY.test(d) && new Date(d + "T00:00:00Z").toISOString().slice(0, 10) === d;
const seqStep = (db) => db.prepare("INSERT INTO meta (k, v) VALUES ('seq', 1) ON CONFLICT (k) DO UPDATE SET v = v + 1");

export default {
  async fetch(req, env) {
    const url = new URL(req.url);
    try {
      if (req.method === "POST" && url.pathname === "/in") return await receive(req, env);
      if (url.pathname.startsWith("/owner/")) return await owner(req, env, url);
      return no(404, "not found");
    } catch (e) {
      console.log("count: " + (e && e.message));
      return no(500, "server error");
    }
  },
};

// Checks the shape of a page. Returns the reason it is refused, or null.
export function shape(body) {
  if (!body || typeof body !== "object" || !Array.isArray(body.rows)) return "no rows";
  if (typeof body.version !== "string" || body.version.length > 40) return "bad version";
  if (body.rows.length === 0 || body.rows.length > LIMITS.rows) return "too many rows";
  const last = dayOf(-1);
  const pairs = new Map();
  for (const r of body.rows) {
    if (!Array.isArray(r) || r.length !== 5) return "bad row";
    const [day, kind, feature, n, servers] = r;
    if (typeof day !== "string" || !realDay(day) || day < LIMITS.firstDay || day > last) return "bad day";
    if (typeof kind !== "string" || !NAME.test(kind) || typeof feature !== "string" || !NAME.test(feature)) return "bad name";
    if (!Number.isSafeInteger(n) || n < LIMITS.nMin || n > LIMITS.nMax) return "bad number";
    if (!Number.isSafeInteger(servers) || servers < 0 || servers > LIMITS.nMax) return "bad servers";
    const k = day + "/" + kind + "/" + feature;
    if (pairs.has(k)) return "a row twice";
    pairs.set(k, true);
    const c = (pairs.get(day) || 0) + 1;
    if (c > LIMITS.pairs) return "too many kinds in a day";
    pairs.set(day, c);
  }
  return null;
}

// Numbers that cannot be true together, per day of the page. Returns the reason or null.
// `before` holds the last stored value of each level before the page (none: a new copy).
export function odd(rows, before, { isNew = false, verified = false } = {}) {
  const days = new Map();
  for (const [day, kind, , n, servers] of rows) {
    if (n < 0) return "a number below zero";
    const d = days.get(day) || { lv: {}, maxServers: 0, onMembers: 0 };
    if (LEVELS.includes(kind)) d.lv[kind] = (d.lv[kind] || 0) + n;
    else {
      d.maxServers = Math.max(d.maxServers, servers);
      if (ON_MEMBERS.includes(kind)) d.onMembers += n;
    }
    days.set(day, d);
  }
  const last = { ...before };
  for (const day of [...days.keys()].sort()) {
    const { lv, maxServers, onMembers } = days.get(day);
    const total = lv.servers_total;
    if (total !== undefined) {
      if (maxServers > total) return "more servers in a row than the copy has";
      if ((lv.servers_active_30d || 0) > total) return "more active servers than servers";
      if (lv.members_total !== undefined && total > 0 && lv.members_total / total > LIMITS.membersPerServer) return "more members per server than Discord allows";
      if (isNew && !verified && total > LIMITS.newServers) return "a new copy with many servers";
    }
    if (lv.members_total !== undefined && onMembers > lv.members_total) return "more actions on members than members";
    for (const k of ["servers_total", "members_total"]) {
      if (lv[k] === undefined) continue;
      if (last[k] >= 10 && lv[k] > last[k] * LIMITS.jump) return "a sudden jump in " + k;
      last[k] = lv[k];
    }
  }
  return null;
}

// Adds (sign 1) or takes away (sign -1) all stored rows of an install from its group's totals,
// only while the install counts. Run it after the change counter step of the same batch.
function moveAll(db, install, grp, sign) {
  return db
    .prepare(
      `INSERT INTO totals (grp, day, kind, feature, n, servers, changed)
       SELECT ?1, day, kind, feature, ?2 * n, ?2 * servers, ${SEQ} FROM rows WHERE install = ?4 AND ?3 AND ${COUNTED}
       ON CONFLICT (grp, day, kind, feature) DO UPDATE SET n = n + excluded.n,
         servers = servers + excluded.servers, changed = excluded.changed`,
    )
    .bind(grp, sign, 1, install);
}

// Takes one from a daily budget. False when it is used up.
async function spend(db, key, n, max) {
  const v = await db.prepare("INSERT INTO meta (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = v + ?2 RETURNING v").bind(key, n).first("v");
  return v <= max;
}

async function receive(req, env) {
  const id = req.headers.get("x-brim-install") || "";
  const secret = req.headers.get("x-brim-secret") || "";
  if (!ID.test(id) || !SECRET.test(secret)) return no(401, "no install");
  if (Number(req.headers.get("content-length") || 0) > LIMITS.body) return no(413, "page too big");
  const db = env.DB;
  let inst = await db.prepare("SELECT * FROM installs WHERE id = ?").bind(id).first();
  if (inst && !same(inst.secret_hash, await sha256(secret))) return no(401, "wrong secret");
  if (!inst && (await db.prepare("SELECT 1 FROM dropped WHERE id = ?").bind(id).first())) return no(403, "dropped");
  const t = now();
  const hour = Math.floor(t / 3600);
  if (inst && inst.hour === hour && inst.pages >= LIMITS.pagesPerHour) return no(429, "too many pages this hour");

  const text = await req.text();
  if (enc.encode(text).length > LIMITS.body) return no(413, "page too big");
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    return no(400, "not json");
  }
  const bad = shape(body);
  if (bad) return no(400, bad);

  // Verified: signed with one of the owner's host keys. The key itself is never sent.
  let keyName = null;
  const sig = req.headers.get("x-brim-sig") || "";
  if (sig) {
    for (const [name, key] of Object.entries(JSON.parse(env.HOST_KEYS || "{}"))) {
      if (same(sig, await hmac(key, id + "\n" + text))) keyName = name;
    }
  }
  const grp = keyName ? "verified" : "other";
  // The release mark: only official release images have it.
  const markOk = RELEASE.test(body.version) && !!env.MARK_KEY && same(req.headers.get("x-brim-mark") || "", await hmac(env.MARK_KEY, body.version));

  // Budgets: one install, and all other copies together. Verified copies never wait for others.
  const today = dayOf(0);
  if (!(await spend(db, `rows/${id}/${today}`, body.rows.length, LIMITS.rowsPerInstallDay))) return no(429, "too many rows today");
  if (!keyName && !(await spend(db, `rows/other/${today}`, body.rows.length, LIMITS.otherRowsPerDay))) return no(429, "the count is full today, try again tomorrow");
  if (!inst) {
    if (!keyName && !(await spend(db, `new/${today}`, 1, LIMITS.newOtherPerDay))) return no(429, "too many new copies today, try again tomorrow");
    inst = { id, grp, held: null, passed: "[]", own: 0 };
    await db
      .prepare("INSERT INTO installs (id, secret_hash, grp, key_name, first_at, last_at, version, hour, pages) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)")
      .bind(id, await sha256(secret), grp, keyName, t, t, body.version, hour)
      .run();
    inst.isNew = true;
  }

  // Odd numbers hold the install: its rows are kept, but out of the totals until the owner looks.
  const passed = JSON.parse(inst.passed || "[]");
  let reason = null;
  if (inst.grp !== grp) reason = "its signature changed";
  else if (grp === "other" && !markOk) reason = "not an official release build";
  else {
    const first = body.rows.reduce((m, r) => (r[0] < m ? r[0] : m), "9999");
    const before = {};
    for (const k of ["servers_total", "members_total"]) {
      before[k] = (await db.prepare("SELECT n FROM rows WHERE install = ? AND kind = ? AND day < ? ORDER BY day DESC LIMIT 1").bind(id, k, first).first("n")) ?? undefined;
    }
    reason = odd(body.rows, before, { isNew: !!inst.isNew, verified: grp === "verified" });
  }
  if (reason && passed.includes(reason)) reason = null;

  // Each step checks in the batch itself whether the install counts, so a Count or Drop that
  // runs at the same time never makes the totals miss a change.
  const rowsJson = JSON.stringify(body.rows);
  const steps = [seqStep(db)];
  if (reason) {
    steps.push(moveAll(db, id, inst.grp, -1));
    steps.push(db.prepare("UPDATE installs SET held = coalesce(held, ?) WHERE id = ?").bind(reason, id));
  } else {
    // The change of each row, before the row itself is set.
    steps.push(
      db
        .prepare(
          `INSERT INTO totals (grp, day, kind, feature, n, servers, changed)
           SELECT ?1, json_extract(j.value, '$[0]'), json_extract(j.value, '$[1]'), json_extract(j.value, '$[2]'),
             json_extract(j.value, '$[3]') - coalesce(r.n, 0), json_extract(j.value, '$[4]') - coalesce(r.servers, 0), ${SEQ}
           FROM json_each(?3) j LEFT JOIN rows r ON r.install = ?4 AND r.day = json_extract(j.value, '$[0]')
             AND r.kind = json_extract(j.value, '$[1]') AND r.feature = json_extract(j.value, '$[2]')
           WHERE ?2 AND ${COUNTED}
             AND (r.n IS NULL OR r.n <> json_extract(j.value, '$[3]') OR r.servers <> json_extract(j.value, '$[4]'))
           ON CONFLICT (grp, day, kind, feature) DO UPDATE SET n = n + excluded.n,
             servers = servers + excluded.servers, changed = excluded.changed`,
        )
        .bind(inst.grp, 1, rowsJson, id),
    );
  }
  steps.push(
    db
      .prepare(
        `INSERT INTO rows (install, day, kind, feature, n, servers)
         SELECT ?1, json_extract(value, '$[0]'), json_extract(value, '$[1]'), json_extract(value, '$[2]'),
           json_extract(value, '$[3]'), json_extract(value, '$[4]') FROM json_each(?2) WHERE true
         ON CONFLICT (install, day, kind, feature) DO UPDATE SET n = excluded.n, servers = excluded.servers
         WHERE n <> excluded.n OR servers <> excluded.servers`,
      )
      .bind(id, rowsJson),
  );
  const servers = body.rows.filter((r) => r[1] === "servers_total").sort((a, b) => (a[0] < b[0] ? 1 : -1))[0];
  steps.push(
    db
      .prepare(
        `UPDATE installs SET last_at = ?, version = ?, servers_now = coalesce(?, servers_now),
           pages = CASE WHEN hour = ? THEN pages + 1 ELSE 1 END, hour = ? WHERE id = ?`,
      )
      .bind(t, body.version, servers ? servers[3] : null, hour, hour, id),
  );
  await db.batch(steps);
  const held = await db.prepare("SELECT held FROM installs WHERE id = ?").bind(id).first("held");
  return json({ ok: true, held: held !== null });
}

// The owner's routes: only with the owner key.
async function owner(req, env, url) {
  const auth = req.headers.get("authorization") || "";
  if (!env.OWNER_KEY || !same(auth, "Bearer " + env.OWNER_KEY)) return no(401, "owner only");
  const db = env.DB;
  const path = url.pathname;
  if (req.method === "GET" && path === "/owner/totals") {
    // The owner's main copy says which install it is: its numbers come from its own database.
    const own = url.searchParams.get("own") || "";
    if (ID.test(own)) {
      const inst = await db.prepare("SELECT grp, own FROM installs WHERE id = ?").bind(own).first();
      if (inst && !inst.own) {
        await db.batch([seqStep(db), moveAll(db, own, inst.grp, -1), db.prepare("UPDATE installs SET own = 1 WHERE id = ?").bind(own)]);
      }
    }
    await outliers(env);
    // The cursor is the last row read: (change number, group, day, kind, cause).
    let after = [0, "", "", "", ""];
    try {
      const a = JSON.parse(url.searchParams.get("after") || "null");
      if (Array.isArray(a) && a.length === 5) after = a;
    } catch {
      /* from the start */
    }
    const { results } = await db
      .prepare(
        `SELECT grp, day, kind, feature, n, servers, changed FROM totals
         WHERE (changed, grp, day, kind, feature) > (?, ?, ?, ?, ?)
         ORDER BY changed, grp, day, kind, feature LIMIT ${LIMITS.readRows}`,
      )
      .bind(...after)
      .all();
    const last = results[results.length - 1];
    return json({
      after: last ? [last.changed, last.grp, last.day, last.kind, last.feature] : after,
      more: results.length === LIMITS.readRows,
      rows: results.map((r) => [r.grp, r.day, r.kind, r.feature, r.n, r.servers]),
    });
  }
  if (req.method === "GET" && path === "/owner/installs") {
    const { results } = await db.prepare("SELECT id, grp, key_name, first_at, last_at, version, servers_now, held, own FROM installs ORDER BY held IS NULL, last_at DESC LIMIT 1000").all();
    return json(results.map((r) => ({ ...r, id: r.id.slice(0, 8), full: r.id })));
  }
  if (req.method === "GET" && path === "/owner/export") {
    const all = {};
    for (const t of ["installs", "rows", "totals", "dropped"]) {
      const cols = t === "installs" ? "id, grp, key_name, first_at, last_at, version, servers_now, held, passed, own" : "*";
      all[t] = (await db.prepare(`SELECT ${cols} FROM ${t}`).all()).results;
    }
    return json(all);
  }
  const m = path.match(/^\/owner\/installs\/([0-9a-f]{32})\/(count|drop)$/);
  if (req.method === "POST" && m) {
    const [, id, what] = m;
    const inst = await db.prepare("SELECT grp, held, passed FROM installs WHERE id = ?").bind(id).first();
    if (!inst) return no(404, "no such install");
    if (what === "count") {
      if (inst.held === null) return json({ ok: true });
      const passed = JSON.parse(inst.passed || "[]");
      passed.push(inst.held);
      await db.batch([
        seqStep(db),
        db.prepare("UPDATE installs SET held = NULL, passed = ? WHERE id = ?").bind(JSON.stringify(passed), id),
        moveAll(db, id, inst.grp, 1),
      ]);
      return json({ ok: true });
    }
    await db.batch([
      seqStep(db),
      moveAll(db, id, inst.grp, -1),
      db.prepare("DELETE FROM rows WHERE install = ?").bind(id),
      db.prepare("DELETE FROM installs WHERE id = ?").bind(id),
      db.prepare("INSERT OR IGNORE INTO dropped (id) VALUES (?)").bind(id),
    ]);
    return json({ ok: true });
  }
  return no(404, "not found");
}

// Once a day: an other copy whose rate per server is far above the middle value of the other
// copies is held. The day judged is two days back: a copy sends a day only after it ended and
// was folded (an hour after midnight). Verified copies are never judged by other copies.
async function outliers(env) {
  const db = env.DB;
  const day = dayOf(2);
  if (!(await spend(db, "outliers/" + day, 1, 1))) return;
  // The budgets of earlier days are no longer needed.
  await db.prepare("DELETE FROM meta WHERE k <> 'seq' AND substr(k, -10) < ?").bind(dayOf(3)).run();
  const { results } = await db
    .prepare(
      `SELECT r.install, r.kind, sum(r.n) AS n, s.n AS servers FROM rows r
       JOIN installs i ON i.id = r.install AND i.held IS NULL AND i.own = 0 AND i.grp = 'other'
       JOIN rows s ON s.install = r.install AND s.day = r.day AND s.kind = 'servers_total'
       WHERE r.day = ? AND s.n > 0 AND r.kind NOT IN ('servers_total', 'servers_ever', 'servers_active_30d', 'members_total')
       GROUP BY r.install, r.kind`,
    )
    .bind(day)
    .all();
  for (const [install, reason] of pickOutliers(results)) {
    const inst = await db.prepare("SELECT grp, passed FROM installs WHERE id = ?").bind(install).first();
    if (!inst || JSON.parse(inst.passed || "[]").includes(reason)) continue;
    await db.batch([seqStep(db), moveAll(db, install, inst.grp, -1), db.prepare("UPDATE installs SET held = coalesce(held, ?) WHERE id = ?").bind(reason, install)]);
  }
}

// Rows of {install, kind, n, servers} -> [install, reason] for each rate far above the middle.
export function pickOutliers(rows) {
  const byKind = new Map();
  for (const r of rows) {
    if (!byKind.has(r.kind)) byKind.set(r.kind, []);
    byKind.get(r.kind).push({ install: r.install, rate: r.n / r.servers });
  }
  const out = new Map();
  for (const [kind, list] of byKind) {
    if (list.length < LIMITS.outlierMinInstalls) continue;
    const rates = list.map((x) => x.rate).sort((a, b) => a - b);
    const mid = rates[Math.floor(rates.length / 2)];
    if (mid <= 0) continue;
    for (const x of list) if (x.rate > mid * LIMITS.outlier && !out.has(x.install)) out.set(x.install, "far above the other copies in " + kind);
  }
  return [...out];
}
