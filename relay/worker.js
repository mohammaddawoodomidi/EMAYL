// EMAYL open-notice relay for Cloudflare Workers (the free plan is enough).
//
// What it does, and all it does:
//   GET /o/<token>.gif      the tiny picture a tracked message carries. If the token was signed
//                           with your secret, it notes "fetched now"; either way it answers with
//                           the same 1x1 picture. No internet address, location or browser
//                           name is stored.
//   GET /api/opens?tokens=  EMAYL asks what happened to some of its messages (needs the ask key).
//
// Settings it needs (see README.md):  a secret named EMAYL_SECRET and a KV storage named OPENS.

const GIF = Uint8Array.from(
  atob("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"),
  (c) => c.charCodeAt(0),
);
const TOKEN = /^[A-Za-z0-9_-]{43}$/;
const KEEP_SECONDS = 90 * 24 * 3600;
const MAX_TOKENS = 40;
// Picture loaders of mail providers that fetch for the reader. Apple's mail privacy protection
// cannot be told apart from a person, so it is not listed (and cannot be).
const AUTOMATIC = /GoogleImageProxy|YahooMailProxy|ggpht\.com/i;

const enc = new TextEncoder();

function fromB64Url(text) {
  const t = text.replace(/-/g, "+").replace(/_/g, "/");
  const bin = atob(t + "=".repeat((4 - (t.length % 4)) % 4));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

async function mac(secretText, data) {
  const key = await crypto.subtle.importKey(
    "raw",
    fromB64Url(secretText),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  return new Uint8Array(await crypto.subtle.sign("HMAC", key, data));
}

function sameBytes(a, b) {
  if (a.length !== b.length) return false;
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a[i] ^ b[i];
  return d === 0;
}

const hex = (bytes) => [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");

async function tokenIsOurs(secret, token) {
  if (!TOKEN.test(token)) return false;
  const raw = fromB64Url(token);
  if (raw.length !== 32) return false;
  const data = new Uint8Array([...enc.encode("open:"), ...raw.slice(0, 16)]);
  const tag = (await mac(secret, data)).slice(0, 16);
  return sameBytes(tag, raw.slice(16));
}

function picture() {
  return new Response(GIF, {
    status: 200,
    headers: {
      "Content-Type": "image/gif",
      "Cache-Control": "no-store, max-age=0",
      "X-Content-Type-Options": "nosniff",
    },
  });
}

function plain(status) {
  return new Response(null, { status, headers: { "Cache-Control": "no-store" } });
}

async function note(env, token, automatic, nowSeconds) {
  const key = `o:${token}`;
  let seen = null;
  try {
    seen = await env.OPENS.get(key, "json");
  } catch {
    seen = null;
  }
  const next =
    seen && Number.isInteger(seen.n)
      ? {
          first: seen.first,
          last: nowSeconds,
          n: Math.min(seen.n + 1, 1_000_000),
          auto: Boolean(seen.auto) && automatic,
        }
      : { first: nowSeconds, last: nowSeconds, n: 1, auto: automatic };
  await env.OPENS.put(key, JSON.stringify(next), { expirationTtl: KEEP_SECONDS });
}

async function answer(env, request, url) {
  const given = (request.headers.get("Authorization") || "").replace(/^Bearer /, "");
  const wanted = hex(await mac(env.EMAYL_SECRET, enc.encode("ask")));
  if (!sameBytes(enc.encode(given), enc.encode(wanted))) return plain(401);
  const tokens = (url.searchParams.get("tokens") || "")
    .split(",")
    .filter((t) => TOKEN.test(t))
    .slice(0, MAX_TOKENS);
  const out = [];
  for (const t of tokens) {
    const v = await env.OPENS.get(`o:${t}`, "json");
    if (v && Number.isInteger(v.n)) {
      out.push({ t, first: v.first, last: v.last, n: v.n, auto: Boolean(v.auto) });
    }
  }
  return new Response(JSON.stringify(out), {
    status: 200,
    headers: { "Content-Type": "application/json", "Cache-Control": "no-store" },
  });
}

export default {
  async fetch(request, env, ctx, now = () => Math.floor(Date.now() / 1000)) {
    if (request.method !== "GET" && request.method !== "HEAD") return plain(405);
    if (!env.EMAYL_SECRET || !env.OPENS) return plain(500);
    const url = new URL(request.url);
    const pic = /^\/o\/([A-Za-z0-9_-]{43})\.gif$/.exec(url.pathname);
    if (pic) {
      // HEAD is what some scanners send; it is not an opening.
      if (request.method === "GET" && (await tokenIsOurs(env.EMAYL_SECRET, pic[1]))) {
        const automatic = AUTOMATIC.test(request.headers.get("User-Agent") || "");
        await note(env, pic[1], automatic, now());
      }
      return picture();
    }
    if (url.pathname === "/api/opens" && request.method === "GET") {
      return answer(env, request, url);
    }
    return plain(404);
  },
};
