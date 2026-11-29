// Tests of the count Worker on Cloudflare's local runner (Miniflare) with a local D1.
// Run: cd tools/count-worker && npm ci && node test.mjs
import { Miniflare } from "miniflare";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { createHmac, randomBytes } from "node:crypto";
import { shape, odd, pickOutliers, LIMITS } from "./worker.js";

const OWNER = "owner-key-for-tests";
const MARK = "mark-key-for-tests";
const HOST = "host-key-for-tests";
const mf = new Miniflare({
  modules: true,
  scriptPath: new URL("./worker.js", import.meta.url).pathname,
  d1Databases: ["DB"],
  bindings: { OWNER_KEY: OWNER, MARK_KEY: MARK, HOST_KEYS: JSON.stringify({ "my VPS": HOST }) },
  compatibilityDate: "2026-08-01",
});
const db = await mf.getD1Database("DB");
for (const stmt of readFileSync(new URL("./schema.sql", import.meta.url), "utf8").replace(/--.*$/gm, "").split(";").map((s) => s.trim()).filter(Boolean)) {
  await db.prepare(stmt).run();
}

const h = (key, text) => createHmac("sha256", key).update(text).digest("hex");
const day = (back) => new Date(Date.now() - back * 86400_000).toISOString().slice(0, 10);
const copy = () => ({ id: randomBytes(16).toString("hex"), secret: randomBytes(32).toString("hex") });
async function send(c, rows, { version = "v1.2.3", mark = true, host = null, secret = c.secret } = {}) {
  const body = JSON.stringify({ version, rows });
  const headers = { "x-brim-install": c.id, "x-brim-secret": secret, "content-type": "application/json" };
  if (mark) headers["x-brim-mark"] = h(MARK, version);
  if (host) headers["x-brim-sig"] = h(host, c.id + "\n" + body);
  const r = await mf.dispatchFetch("http://w/in", { method: "POST", headers, body });
  return { status: r.status, body: await r.json() };
}
async function ownerGet(path) {
  const r = await mf.dispatchFetch("http://w" + path, { headers: { authorization: "Bearer " + OWNER } });
  return { status: r.status, body: await r.json() };
}
async function ownerPost(path) {
  const r = await mf.dispatchFetch("http://w" + path, { method: "POST", headers: { authorization: "Bearer " + OWNER } });
  return r.status;
}
async function total(grp, kind, d = day(1)) {
  const r = await db.prepare("SELECT n FROM totals WHERE grp = ? AND day = ? AND kind = ?").bind(grp, d, kind).first("n");
  return r ?? 0;
}
const base = (d, bans, servers = 2, members = 500) => [
  [d, "ban", "staff", bans, 1],
  [d, "servers_total", "bot", servers, servers],
  [d, "members_total", "discord", members, servers],
];
let passed = 0;
async function test(name, f) {
  await f();
  passed++;
  console.log("ok - " + name);
}

await test("pure checks", () => {
  assert.equal(shape({ version: "v1", rows: [] }), "too many rows");
  assert.equal(shape({ version: "v1", rows: [["2020-01-01", "ban", "staff", 1, 1]] }), "bad day");
  assert.equal(shape({ version: "v1", rows: [[day(1), "Ban", "staff", 1, 1]] }), "bad name");
  assert.equal(shape({ version: "v1", rows: [[day(1), "ban", "staff", 1e12, 1]] }), "bad number");
  assert.equal(shape({ version: "v1", rows: [[day(1), "ban", "staff", 1, 1], [day(1), "ban", "staff", 2, 1]] }), "a row twice");
  assert.equal(shape({ version: "v1", rows: base(day(1), 3) }), null);
  assert.equal(odd(base(day(1), 3), {}), null);
  assert.equal(odd([[day(1), "ban", "staff", 3, 9], [day(1), "servers_total", "bot", 2, 2]], {}), "more servers in a row than the copy has");
  assert.equal(odd(base(day(1), 900), {}), "more actions on members than members");
  assert.equal(odd(base(day(1), 1, 2, 50_000), { members_total: 500 }), "a sudden jump in members_total");
  const rows = [1, 2, 2, 3, 2].map((n, i) => ({ install: "i" + i, kind: "ban", n, servers: 1 }));
  assert.deepEqual(pickOutliers(rows), []);
  rows.push({ install: "bad", kind: "ban", n: 900, servers: 1 });
  assert.deepEqual(pickOutliers(rows), [["bad", "far above the other copies in ban"]]);
});

const mine = copy();
const other = copy();
await test("a verified and an other copy count apart", async () => {
  assert.equal((await send(mine, base(day(1), 3), { host: HOST, mark: false })).status, 200);
  assert.equal((await send(other, base(day(1), 5))).status, 200);
  assert.equal(await total("verified", "ban"), 3);
  assert.equal(await total("other", "ban"), 5);
});

await test("a resend sets, never adds", async () => {
  for (let i = 0; i < 3; i++) await send(other, base(day(1), 5));
  assert.equal(await total("other", "ban"), 5);
  await send(other, base(day(1), 7));
  assert.equal(await total("other", "ban"), 7);
});

await test("a restore that sends fewer days keeps the days it does not send", async () => {
  await send(other, base(day(2), 4));
  await send(other, base(day(1), 7));
  assert.equal(await total("other", "ban", day(2)), 4);
  assert.equal(await total("other", "ban", day(1)), 7);
});

await test("a wrong secret is refused", async () => {
  assert.equal((await send(other, base(day(1), 99), { secret: "0".repeat(64) })).status, 401);
  assert.equal(await total("other", "ban"), 7);
});

await test("a send without the release mark is held, and Count lets it in", async () => {
  const dev = copy();
  const r = await send(dev, base(day(1), 2), { mark: false });
  assert.equal(r.body.held, true);
  assert.equal(await total("other", "ban"), 7);
  assert.equal(await ownerPost(`/owner/installs/${dev.id}/count`), 200);
  assert.equal(await total("other", "ban"), 9);
  // The same reason does not hold it again.
  assert.equal((await send(dev, base(day(1), 3), { mark: false })).body.held, false);
  assert.equal(await total("other", "ban"), 10);
  assert.equal(await ownerPost(`/owner/installs/${dev.id}/drop`), 200);
  assert.equal(await total("other", "ban"), 7);
  assert.equal((await send(dev, base(day(1), 3))).status, 403);
});

await test("odd numbers hold a copy and take it out of the total", async () => {
  const liar = copy();
  await send(liar, base(day(1), 4));
  assert.equal(await total("other", "ban"), 11);
  const r = await send(liar, base(day(1), 4000));
  assert.equal(r.body.held, true);
  assert.equal(await total("other", "ban"), 7);
  const list = (await ownerGet("/owner/installs")).body;
  assert.equal(list[0].full, liar.id);
  assert.equal(list[0].held, "more actions on members than members");
  await ownerPost(`/owner/installs/${liar.id}/drop`);
});

await test("a copy that changes its signature is held", async () => {
  const r = await send(mine, base(day(1), 3), { mark: true });
  assert.equal(r.body.held, true);
  assert.equal(await total("verified", "ban"), 0);
  await ownerPost(`/owner/installs/${mine.id}/count`);
  assert.equal(await total("verified", "ban"), 3);
});

await test("the owner's own copy leaves the totals", async () => {
  const r = await ownerGet(`/owner/totals?own=${mine.id}`);
  assert.equal(r.status, 200);
  assert.equal(await total("verified", "ban"), 0);
  const ban = r.body.rows.find((x) => x[0] === "verified" && x[2] === "ban");
  assert.equal(ban[4], 0);
  // A later read from the cursor has nothing new.
  const again = await ownerGet(`/owner/totals?after=${encodeURIComponent(JSON.stringify(r.body.after))}`);
  assert.equal(again.body.rows.length, 0);
});

await test("a day that does not exist and a number below zero", async () => {
  assert.equal(shape({ version: "v1", rows: [["2026-02-30", "ban", "staff", 1, 1]] }), "bad day");
  const neg = copy();
  assert.equal((await send(neg, [[day(1), "ban", "staff", -5, 1]])).body.held, true);
  assert.equal(await total("other", "ban"), 7);
  await ownerPost(`/owner/installs/${neg.id}/drop`);
});

await test("a new other copy with many servers is held, a verified one is not", async () => {
  const big = copy();
  assert.equal((await send(big, base(day(1), 1, 900, 90_000))).body.held, true);
  await ownerPost(`/owner/installs/${big.id}/drop`);
  const bigMine = copy();
  assert.equal((await send(bigMine, base(day(1), 1, 900, 90_000), { host: HOST, mark: false })).body.held, false);
  await ownerPost(`/owner/installs/${bigMine.id}/drop`);
});

await test("owner routes need the owner key", async () => {
  const r = await mf.dispatchFetch("http://w/owner/totals", { headers: { authorization: "Bearer nope" } });
  assert.equal(r.status, 401);
  assert.equal((await ownerGet("/owner/export")).status, 200);
});

await test("budgets: other copies run out, verified copies still send", async () => {
  await db.prepare("DELETE FROM meta WHERE k <> 'seq'").run();
  const codes = [];
  for (let i = 0; i < LIMITS.newOtherPerDay + 2; i++) codes.push((await send(copy(), base(day(1), 1))).status);
  assert.equal(codes.filter((c) => c === 200).length, LIMITS.newOtherPerDay);
  assert.equal(codes.at(-1), 429);
  await db.prepare("INSERT INTO meta (k, v) VALUES (?, ?) ON CONFLICT (k) DO UPDATE SET v = excluded.v").bind("rows/other/" + day(0), LIMITS.otherRowsPerDay).run();
  assert.equal((await send(other, base(day(1), 8))).status, 429);
  assert.equal((await send(copy(), base(day(1), 1), { host: HOST })).status, 200);
  await db.prepare("DELETE FROM meta WHERE k <> 'seq'").run();
});

await test("load: 200 copies send 1,920 rows each at the same time", async () => {
  await db.prepare("DELETE FROM meta").run();
  const many = Array.from({ length: 200 }, copy);
  const rows = [];
  for (let d = 1; d <= 320; d++) {
    rows.push([day(d), "ban", "staff", 1, 1], [day(d), "kick", "staff", 1, 1], [day(d), "timeout", "staff", 1, 1]);
    rows.push([day(d), "raid", "join_raid", 1, 1], [day(d), "servers_total", "bot", 2, 2], [day(d), "members_total", "discord", 500, 2]);
  }
  const page = rows.slice(0, 2000);
  const t0 = Date.now();
  const res = await Promise.all(many.map((c) => send(c, page, { host: HOST })));
  assert.ok(res.every((r) => r.status === 200), JSON.stringify(res.find((r) => r.status !== 200)));
  const kicks = await total("verified", "kick", day(50));
  assert.equal(kicks, 200 + 0);
  console.log(`  200 pages of ${page.length} rows in ${Date.now() - t0} ms`);
  // The owner reads it all page by page, also when far more rows than one read share a change.
  let after = null, seen = 0, reads = 0;
  for (;;) {
    const q = after ? `?after=${encodeURIComponent(JSON.stringify(after))}` : "";
    const r = await ownerGet("/owner/totals" + q);
    seen += r.body.rows.length;
    reads++;
    after = r.body.after;
    if (!r.body.more) break;
    assert.ok(reads < 50, "the read moves on");
  }
  const all = await db.prepare("SELECT count(*) AS c FROM totals").first("c");
  assert.equal(seen, all);
});

await test("a resend that changes nothing writes no row", async () => {
  const c = copy();
  await send(c, base(day(1), 2), { host: HOST });
  const before = await db.prepare("SELECT max(changed) AS m FROM totals").first("m");
  await send(c, base(day(1), 2), { host: HOST });
  const after = await db.prepare("SELECT max(changed) AS m FROM totals").first("m");
  assert.equal(after, before);
});

await mf.dispose();
console.log(`${passed} tests passed`);
