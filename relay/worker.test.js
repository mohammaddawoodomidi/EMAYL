// Run with:  node --test relay/
import test from "node:test";
import assert from "node:assert/strict";
import worker from "./worker.js";

// Values made by the program itself (see `tracking.rs`, test `interop_with_the_relay`).
const SECRET = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
const TOKEN = "AAECAwQFBgcICQoLDA0OD-JTWWy_koaPHGxgK5XEqXM";
const ASK = "7ce2c219330ec51d5d4313447e8fdeac8490688244b3a4d86f75b76ed8a1a4d3";

function kv() {
  const m = new Map();
  return {
    m,
    async get(k, type) {
      const v = m.get(k);
      return v === undefined ? null : type === "json" ? JSON.parse(v) : v;
    },
    async put(k, v) {
      m.set(k, v);
    },
  };
}
const setup = () => ({ EMAYL_SECRET: SECRET, OPENS: kv() });
const call = (env, path, init = {}, t = 1_000) =>
  worker.fetch(new Request(`https://relay.example.net${path}`, init), env, {}, () => t);

test("a signed token is noted and the picture is returned", async () => {
  const env = setup();
  const r = await call(env, `/o/${TOKEN}.gif`);
  assert.equal(r.status, 200);
  assert.equal(r.headers.get("Content-Type"), "image/gif");
  assert.match(r.headers.get("Cache-Control"), /no-store/);
  assert.equal(new TextDecoder().decode((await r.arrayBuffer()).slice(0, 6)), "GIF89a");
  assert.deepEqual(JSON.parse(env.OPENS.m.get(`o:${TOKEN}`)), {
    first: 1000, last: 1000, n: 1, auto: false,
  });
  await call(env, `/o/${TOKEN}.gif`, {}, 1_050);
  assert.deepEqual(JSON.parse(env.OPENS.m.get(`o:${TOKEN}`)), {
    first: 1000, last: 1050, n: 2, auto: false,
  });
});

test("tokens nobody signed look the same from outside and store nothing", async () => {
  const env = setup();
  const forged = TOKEN.slice(0, 42) + (TOKEN.endsWith("A") ? "B" : "A");
  for (const t of [forged, "A".repeat(43)]) {
    const r = await call(env, `/o/${t}.gif`);
    assert.equal(r.status, 200);
    assert.equal(r.headers.get("Content-Type"), "image/gif");
  }
  assert.equal(env.OPENS.m.size, 0);
});

test("a provider's picture loader is marked automatic, and one real fetch clears the mark", async () => {
  const env = setup();
  await call(env, `/o/${TOKEN}.gif`, { headers: { "User-Agent": "Mozilla/5.0 (via ggpht.com GoogleImageProxy)" } });
  assert.equal(JSON.parse(env.OPENS.m.get(`o:${TOKEN}`)).auto, true);
  await call(env, `/o/${TOKEN}.gif`, { headers: { "User-Agent": "Thunderbird" } }, 1_100);
  assert.equal(JSON.parse(env.OPENS.m.get(`o:${TOKEN}`)).auto, false);
});

test("HEAD requests are not openings; other methods are refused", async () => {
  const env = setup();
  assert.equal((await call(env, `/o/${TOKEN}.gif`, { method: "HEAD" })).status, 200);
  assert.equal(env.OPENS.m.size, 0);
  assert.equal((await call(env, `/o/${TOKEN}.gif`, { method: "POST" })).status, 405);
});

test("asking needs the key and returns only what was asked for", async () => {
  const env = setup();
  await call(env, `/o/${TOKEN}.gif`);
  const path = `/api/opens?tokens=${TOKEN},${"B".repeat(43)},short`;
  assert.equal((await call(env, path)).status, 401);
  assert.equal((await call(env, path, { headers: { Authorization: "Bearer " + "0".repeat(64) } })).status, 401);
  const ok = await call(env, path, { headers: { Authorization: `Bearer ${ASK}` } });
  assert.equal(ok.status, 200);
  assert.deepEqual(await ok.json(), [{ t: TOKEN, first: 1000, last: 1000, n: 1, auto: false }]);
});

test("unknown paths and a missing setup give plain refusals", async () => {
  const env = setup();
  assert.equal((await call(env, "/")).status, 404);
  assert.equal((await call(env, "/o/short.gif")).status, 404);
  assert.equal((await call({ OPENS: kv() }, `/o/${TOKEN}.gif`)).status, 500);
});
