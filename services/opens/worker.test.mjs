// node --experimental-sqlite --test services/opens/worker.test.mjs
// Runs the Worker against real SQLite through a small D1 adapter.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { beforeEach, mock, test } from "node:test";

const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");
const SCHEMA = read("schema.sql");
const ORIGIN = "https://opens.example.com";
const TTL = 365 * 24 * 60 * 60;
const START = 1_800_000_000;
const V1 = "application/vnd.spoke.opens+json";
const V2 = "application/vnd.spoke.opens.v2+json";
const GIF = Buffer.from(
  "47494638396101000100800000000000ffffff21f90401000000002c00000000010001000002024401003b",
  "hex",
);

class D1 {
  sqlite = new DatabaseSync(":memory:");
  queries = new Set();
  calls = 0;
  failing = false;

  constructor() {
    this.sqlite.exec(SCHEMA);
  }

  prepare(sql) {
    this.queries.add(sql);
    const execute = (values) => {
      this.calls++;
      if (this.failing) throw new Error("D1_ERROR: private storage detail");
      const named = Object.fromEntries(
        values.map((v, i) => [`?${i + 1}`, v instanceof ArrayBuffer ? new Uint8Array(v) : v]),
      );
      const results = this.sqlite.prepare(sql).all(named);
      const { n } = this.sqlite.prepare("SELECT changes() AS n").get();
      return { success: true, results, meta: { changes: n } };
    };
    return {
      bind: (...values) => ({
        execute: () => execute(values),
        run: async () => execute(values),
        first: async () => execute(values).results[0] ?? null,
      }),
    };
  }

  async batch(statements) {
    this.sqlite.exec("BEGIN IMMEDIATE");
    try {
      const results = statements.map((s) => s.execute());
      this.sqlite.exec("COMMIT");
      return results;
    } catch (error) {
      this.sqlite.exec("ROLLBACK");
      throw error;
    }
  }

  rows() {
    return this.sqlite.prepare("SELECT * FROM events ORDER BY expires").all();
  }

  fill(count, expires) {
    this.sqlite
      .prepare(
        `WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < ?)
         INSERT INTO events (id, expires)
         SELECT randomblob(32), ? FROM ids`,
      )
      .run(count, expires);
  }
}

let worker;
let db;
let time;
let copy = 0;

function at(seconds) {
  time = seconds;
  mock.timers.setTime(seconds * 1000);
}

beforeEach(async () => {
  mock.timers.reset();
  mock.timers.enable({ apis: ["Date"], now: START * 1000 });
  time = START;
  db = new D1();
  // A fresh module has fresh isolate budgets.
  ({ default: worker } = await import(`./worker.mjs?copy=${copy++}`));
});

const key = (byte) => {
  const raw = Buffer.alloc(32, byte);
  return {
    token: raw.toString("base64url"),
    id: createHash("sha256").update(raw).digest("base64url"),
  };
};

async function call(path, { method = "GET", headers = {}, origin = ORIGIN, env = { DB: db } } = {}) {
  const pending = [];
  const request = new Request(origin + path, { method, headers });
  const response = await worker.fetch(request, env, { waitUntil: (p) => pending.push(p) });
  const early = pending.length;
  await Promise.all(pending);
  return {
    status: response.status,
    headers: Object.fromEntries(response.headers),
    body: Buffer.from(await response.arrayBuffer()),
    deferred: early,
  };
}

const send = (method, token, headers = {}) =>
  call("/v1/events", { method, headers: { authorization: `Bearer ${token}`, ...headers } });
const load = (id, agent) =>
  call(`/v1/p/${id}.gif`, { headers: agent === undefined ? {} : { "user-agent": agent } });
const view = async (token, accept = V2) => {
  const reply = await send("GET", token, { accept });
  assert.equal(reply.status, 200);
  return JSON.parse(reply.body);
};

test("lifecycle keeps the first load, latest load and original expiry", async () => {
  const { token, id } = key(0xe9);
  const created = await send("PUT", token);
  assert.equal(created.status, 204);
  assert.equal(created.body.length, 0);
  const expiresAt = START + TTL;
  assert.deepEqual(await view(token), {
    firstLoadAt: null,
    lastLoadAt: null,
    lastLoadSource: null,
    expiresAt,
  });

  at(START + 5);
  await load(id, "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)");
  at(START + 9);
  await load(id, "Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
  const loaded = {
    firstLoadAt: START + 5,
    lastLoadAt: START + 9,
    lastLoadSource: "computer",
    expiresAt,
  };
  assert.deepEqual(await view(token), loaded);
  // A late write with an older clock cannot move the latest load back.
  at(START + 7);
  await load(id, "");
  assert.deepEqual(await view(token), loaded);
  at(START + 20);
  assert.equal((await send("PUT", token)).status, 204);
  assert.deepEqual(await view(token), loaded);

  for (let i = 0; i < 2; i++) assert.equal((await send("DELETE", token)).status, 204);
  await load(id);
  assert.equal((await send("GET", token)).status, 404);
  assert.deepEqual(db.rows(), []);
});

test("each response shape needs its exact Accept value", async () => {
  const { token, id } = key(0x7a);
  await send("PUT", token);
  at(START + 2);
  await load(id, "GoogleImageProxy");
  const legacy = { firstLoadAt: START + 2, expiresAt: START + TTL };
  const v1 = { ...legacy, lastLoadAt: START + 2 };
  for (const version of ["2", "1", "2, 2", "12"]) {
    const reply = await send("GET", token, { accept: V1, "Spoke-Opens-Version": version });
    assert.equal(reply.headers["content-type"], V1);
    assert.deepEqual(JSON.parse(reply.body), version === "2" ? { ...v1, lastLoadSource: "proxy" } : v1);
  }
  const plain = await send("GET", token, { "Spoke-Opens-Version": "2" });
  assert.deepEqual(JSON.parse(plain.body), legacy);
  for (const [accept, type, body] of [
    [undefined, "application/json", legacy],
    ["*/*", "application/json", legacy],
    [`${V1};q=0`, "application/json", legacy],
    [`${V2};q=0`, "application/json", legacy],
    [`${V1}, ${V2}`, "application/json", legacy],
    [V1, V1, v1],
    [V1.toUpperCase(), V1, v1],
    [V2, V2, { ...v1, lastLoadSource: "proxy" }],
  ]) {
    const reply = await send("GET", token, accept ? { accept } : {});
    assert.equal(reply.headers["content-type"], type);
    assert.match(reply.headers["cache-control"], /no-store/);
    assert.deepEqual(JSON.parse(reply.body), body);
  }
});

test("expiry is exact and a new registration starts clean", async () => {
  const { token, id } = key(1);
  await send("PUT", token);
  at(START + 1);
  await load(id);
  at(START + TTL - 1);
  assert.equal((await send("GET", token)).status, 200);
  at(START + TTL);
  await load(id);
  assert.equal(db.rows()[0].last_load, START + 1);
  assert.equal((await send("GET", token)).status, 404);
  assert.equal((await send("PUT", token)).status, 204);
  assert.deepEqual(await view(token), {
    firstLoadAt: null,
    lastLoadAt: null,
    lastLoadSource: null,
    expiresAt: START + 2 * TTL,
  });
});

test("every image GET is identical whatever happens", async () => {
  const live = key(2);
  await send("PUT", live.token);
  const expected = await load(live.id);
  assert.equal(expected.status, 200);
  assert.deepEqual(expected.body, GIF);
  assert.equal(expected.headers["content-type"], "image/gif");
  assert.match(expected.headers["cache-control"], /no-store/);
  const same = ({ deferred: _a, ...actual }) => {
    const { deferred: _b, ...wanted } = expected;
    assert.deepEqual(actual, wanted);
  };

  same(await load(key(3).id));
  same(await load("invalid"));
  same(await load("a/b"));
  const before = db.calls;
  same(await call(`/v1/p/${live.id}.gif?user=1`));
  // Valid encoding, but not the canonical one.
  same(await load(`${key(0).token.slice(0, 42)}B`));
  assert.equal(db.calls, before);

  db.failing = true;
  same(await load(live.id));
  same(await call(`/v1/p/${live.id}.gif`, { env: {} }));
  db.failing = false;
  for (let i = 0; i < 200; i++) same(await load(live.id));
  assert.ok(db.calls - before < 130);
  // The image budget leaves the sender API available.
  assert.equal((await send("GET", live.token)).status, 200);
});

test("the image response does not wait for storage", async () => {
  let finish;
  const env = {
    DB: { prepare: () => ({ bind: () => ({ run: () => new Promise((r) => (finish = r)) }) }) },
  };
  const pending = [];
  const response = await worker.fetch(new Request(`${ORIGIN}/v1/p/${key(1).id}.gif`), env, {
    waitUntil: (p) => pending.push(p),
  });
  assert.equal(response.status, 200);
  assert.equal(pending.length, 1);
  finish();
  await pending[0];
});

test("HEAD has the image headers, no body and no write", async () => {
  const { token, id } = key(4);
  await send("PUT", token);
  const before = db.calls;
  const head = await call(`/v1/p/${id}.gif`, { method: "HEAD" });
  assert.equal(db.calls, before);
  const get = await load(id);
  assert.equal(head.status, 200);
  assert.equal(head.body.length, 0);
  assert.deepEqual(head.headers, get.headers);
  assert.equal(head.headers["content-length"], "43");
});

test("requests in one second write once", async () => {
  const { token, id } = key(5);
  await send("PUT", token);
  await load(id, "GoogleImageProxy");
  await load(id, "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)");
  assert.equal((await view(token)).lastLoadSource, "proxy");
});

test("capabilities must be canonical, single and secret", async () => {
  const { token, id } = key(0);
  for (const authorization of [
    undefined,
    "Bearer",
    `Basic ${token}`,
    "Bearer short",
    `Bearer ${token}=`,
    `Bearer ${token.slice(0, 42)}B`,
    `Bearer ${token.slice(0, 42)}+`,
    `Bearer  ${token}`,
    `Bearer ${token}, Bearer ${token}`,
  ]) {
    const reply = await call("/v1/events", {
      method: "PUT",
      headers: authorization ? { authorization } : {},
    });
    assert.equal(reply.status, 401, authorization);
    assert.equal(reply.headers["www-authenticate"], "Bearer");
  }
  assert.equal(db.calls, 0);
  const lower = await call("/v1/events", {
    method: "PUT",
    headers: { authorization: `bearer ${token}` },
  });
  assert.equal(lower.status, 204);
  assert.deepEqual(Buffer.from(db.rows()[0].id).toString("base64url"), id);
  // The public ID grants nothing.
  assert.equal((await send("GET", id)).status, 404);
  assert.equal((await send("DELETE", id)).status, 204);
  assert.equal((await send("GET", token)).status, 200);
});

test("routing refuses plaintext, queries, bodies and other methods", async () => {
  const { token, id } = key(6);
  const headers = { authorization: `Bearer ${token}` };
  const put = (path, extra = {}) => call(path, { method: "PUT", headers, ...extra });
  assert.equal((await put("/v1/events", { origin: "http://opens.example.com" })).status, 403);
  assert.equal((await put("/v1/events?a=1")).status, 404);
  assert.equal((await put("/v1/events?")).status, 404);
  assert.equal((await put("/v1/events/")).status, 404);
  assert.equal((await put("/")).status, 404);
  assert.equal((await put(`/v1/p/${id}.gif`)).status, 405);
  assert.equal((await call("/v1/events", { method: "POST", headers })).status, 405);
  assert.equal(
    (await put("/v1/events", { headers: { ...headers, "content-length": "5" } })).status,
    404,
  );
  assert.equal(db.calls, 0);
  assert.equal(
    (await put("/v1/events", { headers: { ...headers, "content-length": "0" } })).status,
    204,
  );
});

test("storage failures give a bare 503 and change nothing", async () => {
  const { token } = key(7);
  await send("PUT", token);
  const before = db.rows();
  db.failing = true;
  for (const method of ["PUT", "GET", "DELETE"]) {
    const reply = await send(method, token);
    assert.equal(reply.status, 503);
    assert.equal(reply.body.length, 0);
  }
  await assert.rejects(worker.scheduled({}, { DB: db }), { message: "cleanup failed" });
  db.failing = false;
  assert.deepEqual(db.rows(), before);
});

test("registration windows spare existing events and recover", async () => {
  for (let i = 0; i < 60; i++) assert.equal((await send("PUT", key(i).token)).status, 204);
  assert.equal((await send("PUT", key(60).token)).status, 429);
  assert.equal((await send("PUT", key(0).token)).status, 204);
  at(START + 60);
  assert.equal((await send("PUT", key(60).token)).status, 204);

  for (let i = 61; i < 180; i++) {
    if (i === 120) at(START + 120);
    assert.equal((await send("PUT", key(i).token)).status, 204);
  }
  assert.equal(db.rows().length, 180);
  at(START + 180);
  assert.equal((await send("PUT", key(180).token)).status, 429);
  assert.equal((await send("DELETE", key(1).token)).status, 204);
  db.sqlite.exec(SCHEMA);
  at(START + 3599);
  assert.equal((await send("PUT", key(180).token)).status, 429);
  at(START + 3600);
  assert.equal((await send("PUT", key(180).token)).status, 204);
});

test("revocation frees storage, never the registration allowance", async () => {
  for (let i = 0; i < 60; i++) {
    assert.equal((await send("PUT", key(i).token)).status, 204);
    assert.equal((await send("DELETE", key(i).token)).status, 204);
  }
  assert.equal(db.rows().length, 0);
  const changes = () => db.sqlite.prepare("SELECT total_changes() n").get().n;
  const charged = changes();
  assert.equal((await send("PUT", key(61).token)).status, 429);
  assert.equal(changes(), charged);
  at(START + 60);
  assert.equal((await send("PUT", key(61).token)).status, 204);
});

test("repeat loads cannot exhaust the allowance for first loads or revocation", async () => {
  const a = key(1);
  const b = key(2);
  const c = key(3);
  for (const { token } of [a, b, c]) assert.equal((await send("PUT", token)).status, 204);
  await load(a.id);
  db.sqlite.exec("UPDATE allowance SET repeated = 399, initial = 799");
  at(START + 1);
  await load(a.id);
  at(START + 2);
  await load(a.id);
  await load(b.id);
  await load(c.id);
  const latest = async ({ token }) => JSON.parse((await send("GET", token, { accept: V2 })).body).lastLoadAt;
  assert.equal(await latest(a), START + 1);
  assert.equal(await latest(b), START + 2);
  assert.equal(await latest(c), null);
  for (let i = 0; i < 130; i++) await send("GET", a.token);
  assert.equal((await send("DELETE", a.token)).status, 204);
  at(START + 3600);
  await load(c.id);
  await load(b.id);
  assert.equal(await latest(b), START + 3600);
  assert.equal(await latest(c), START + 3600);
});

test("the sender budget returns 429", async () => {
  const { token } = key(8);
  const codes = [];
  for (let i = 0; i < 130; i++) codes.push((await send("GET", token)).status);
  assert.deepEqual([codes[127], codes[128]], [404, 429]);
  at(START + 1);
  assert.equal((await send("GET", token)).status, 404);
});

test("cleanup is bounded and keeps live events", async () => {
  db.fill(5_200, START);
  db.fill(3, START + 1);
  await worker.scheduled({}, { DB: db });
  assert.equal(db.calls, 10);
  assert.equal(db.rows().length, 203);
  await worker.scheduled({}, { DB: db });
  assert.equal(db.calls, 11);
  assert.deepEqual(db.rows().map((r) => r.expires), [START + 1, START + 1, START + 1]);
});

test("every query uses an index", async () => {
  const { token, id } = key(9);
  await send("PUT", token);
  await send("GET", token);
  await load(id);
  await send("DELETE", token);
  await worker.scheduled({}, { DB: db });
  assert.equal(db.queries.size, 5);
  for (const sql of db.queries) {
    const plan = db.sqlite.prepare(`EXPLAIN QUERY PLAN ${sql}`).all().map((r) => r.detail);
    assert.ok(plan.some((step) => step.includes("SEARCH events")), sql);
    assert.ok(!plan.some((step) => step.includes("SCAN events")), plan.join("\n"));
    if (/^\s*(INSERT|UPDATE)/.test(sql)) {
      assert.ok(plan.some((step) => step.includes("SEARCH allowance")), plan.join("\n"));
      assert.ok(!plan.some((step) => step.includes("events_expires")), plan.join("\n"));
    }
  }
});

test("nothing about the requester is stored, returned or logged", async () => {
  const spies = ["log", "info", "warn", "error", "debug"].map((m) =>
    mock.method(console, m, () => {}),
  );
  const { token, id } = key(10);
  await send("PUT", token);
  const reply = await call(`/v1/p/${id}.gif`, {
    headers: {
      "user-agent": "Mozilla/5.0 (Linux; Android 15; FictionalModel) Mobile",
      "cf-connecting-ip": "192.0.2.7",
      cookie: "a=b",
      referer: "https://mail.example.com/fictional",
    },
  });
  db.failing = true;
  await load(id);
  db.failing = false;
  for (const spy of spies) {
    assert.equal(spy.mock.callCount(), 0);
    spy.mock.restore();
  }
  assert.ok(!("set-cookie" in reply.headers) && !("location" in reply.headers));
  assert.deepEqual(
    db.rows().map((row) => ({ ...row, id: Buffer.from(row.id).toString("base64url") })),
    [{ id, first_load: START, last_load: START, last_source: "phone", expires: START + TTL }],
  );
});

const KHTML = "AppleWebKit/537.36 (KHTML, like Gecko)";
const SOURCES = {
  proxy: [
    "Mozilla/5.0 (Windows NT 5.1; rv:11.0) Gecko Firefox/11.0 (via ggpht.com GoogleImageProxy)",
    "YahooMailProxy; https://help.yahoo.com/kb/yahoo-mail-proxy-SLN28749.html",
  ],
  agent: [
    `Mozilla/5.0 ${KHTML}; compatible; ChatGPT-User/1.0; +https://openai.com/bot`,
    "Mozilla/5.0 (compatible; Claude-User/1.0; +Claude-User@anthropic.com)",
    `Mozilla/5.0 ${KHTML}; compatible; Perplexity-User/1.0; +https://perplexity.ai/perplexity-user`,
  ],
  scanner: [
    "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
    `Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) ${KHTML} (compatible; bingbot/2.0)`,
    "Slackbot-LinkExpanding 1.0 (+https://api.slack.com/robots)",
    `Mozilla/5.0 (Windows NT 6.1; WOW64) ${KHTML} Chrome/100.0 Safari/537.36 BingPreview/1.0b`,
    "Barracuda Sentinel (EE)",
    "facebookexternalhit/1.1",
  ],
  tablet: [
    "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148",
    "Mozilla/5.0 (Android 14; Tablet; rv:130.0) Gecko/130.0 Firefox/130.0",
  ],
  phone: [
    "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148",
    `Mozilla/5.0 (Linux; Android 10; K) ${KHTML} Chrome/130.0.0.0 Mobile Safari/537.36`,
    `Mozilla/5.0 (Linux; Android 11; CUBOT NOTE 20) ${KHTML} Chrome/130.0 Mobile Safari/537.36`,
  ],
  computer: [
    `Mozilla/5.0 (Windows NT 10.0; Win64; x64) ${KHTML} Chrome/130.0.0.0 Safari/537.36`,
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
    "Mozilla/5.0 (X11; Ubuntu; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0",
    `Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) ${KHTML} Chrome/130.0.0.0 Safari/537.36`,
    "Mozilla/4.0 (compatible; MSIE 7.0; Windows NT 10.0; Tablet PC 2.0)",
  ],
  unknown: [
    undefined,
    "",
    "Mozilla/5.0",
    "curl/8.0",
    "python-requests/2.32",
    `Mozilla/5.0 (Linux; Android 14; K) ${KHTML} Chrome/130.0.0.0 Safari/537.36`,
    "Dalvik/2.1.0 (Linux; U; Android 14; Pixel)",
    `Mozilla/5.0 (X11; Linux x86_64) ${KHTML} HeadlessChrome/130.0.0.0 Safari/537.36`,
    "Mozilla/5.0 (Windows NT 10.0; en-US) WindowsPowerShell/5.1",
    "Mozilla/5.0 (Windows NT 10.0; Example/1.0; +https://example.com/fetch)",
    `Mozilla/5.0 (Windows NT 10.0; Win64; x64; Xbox; Xbox One) ${KHTML} Edge/44.0`,
    `Mozilla/5.0 (Windows NT 10.0) ${"x".repeat(512)}`,
  ],
};

test("sources come only from explicit markers", async () => {
  const { token, id } = key(11);
  await send("PUT", token);
  for (const [source, agents] of Object.entries(SOURCES)) {
    for (const agent of agents) {
      at(time + 1);
      await load(id, agent);
      const event = await view(token);
      assert.equal(event.lastLoadAt, time);
      assert.equal(event.lastLoadSource, source, agent);
    }
  }
});

test("separate copies keep independent loads and deleting one leaves the other live", async () => {
  const first = key(1);
  const second = key(2);
  for (const copy of [first, second]) assert.equal((await send("PUT", copy.token)).status, 204);

  // Identical request times must not coalesce updates to different copies.
  at(START + 5);
  await Promise.all([load(first.id, SOURCES.agent[0]), load(second.id, SOURCES.phone[0])]);
  assert.equal((await view(first.token)).lastLoadSource, "agent");
  assert.equal((await view(second.token)).lastLoadSource, "phone");

  assert.equal((await send("DELETE", first.token)).status, 204);
  at(START + 15);
  await Promise.all([load(first.id, SOURCES.phone[0]), load(second.id, SOURCES.proxy[0])]);
  assert.equal((await send("GET", first.token)).status, 404);
  assert.deepEqual(await view(second.token), {
    firstLoadAt: START + 5,
    lastLoadAt: START + 15,
    lastLoadSource: "proxy",
    expiresAt: START + TTL,
  });
});

test("the example configuration keeps logs and extra hostnames off", () => {
  const config = JSON.parse(read("wrangler.example.jsonc").replace(/^\s*\/\/.*$/gm, ""));
  assert.equal(config.workers_dev, false);
  assert.equal(config.preview_urls, false);
  assert.equal(config.observability.enabled, false);
  assert.equal(config.observability.logs.enabled, false);
  assert.equal(config.logpush, false);
  assert.equal(config.tail_consumers, undefined);
  assert.equal(config.triggers.crons.length, 1);
  assert.equal(config.d1_databases[0].binding, "DB");
});
