// Optional Cloudflare Worker for the image-load protocol in docs/open-service.md.
// It never logs, and stores no address, user agent or request history.
// Keep the default export alone: the runtime treats named exports as entrypoints.

const TTL = 365 * 24 * 60 * 60;
const OPENS_V1 = "application/vnd.spoke.opens+json";
const OPENS_V2 = "application/vnd.spoke.opens.v2+json";
const GIF = Uint8Array.from(
  atob("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw=="),
  (c) => c.charCodeAt(0),
);

const HEADERS = {
  "cache-control": "private, no-store, no-cache, max-age=0, must-revalidate",
  pragma: "no-cache",
  expires: "0",
  "x-content-type-options": "nosniff",
};

// One indexed counter lookup even when the service is full. The trigger on
// events charges successful inserts, including reuse following expiry.
const REGISTER = `
  INSERT OR REPLACE INTO events (id, expires)
  SELECT ?1, ?2 + ${TTL} FROM allowance
  WHERE id = 1
    AND (minute < CAST((?2 + ${TTL}) / 60 AS INTEGER) OR registrations_minute < 60)
    AND (hour < CAST((?2 + ${TTL}) / 3600 AS INTEGER) OR registrations_hour < 180)
    AND NOT EXISTS (SELECT 1 FROM events WHERE id = ?1 AND expires > ?2)`;
const STATUS = `
  SELECT first_load, last_load, last_source, expires
  FROM events WHERE id = ?1 AND expires > ?2`;
const REVOKE = "DELETE FROM events WHERE id = ?1";
// At most one write per event per second, however often the image is fetched.
const LOAD = `
  UPDATE events SET
    first_load = COALESCE(first_load, ?2), last_load = ?2, last_source = ?3
  WHERE id = ?1 AND expires > ?2 AND (last_load IS NULL OR last_load < ?2)
    AND EXISTS (
      SELECT 1 FROM allowance WHERE id = 1
        AND (load_hour < CAST(?2 / 3600 AS INTEGER)
          OR CASE WHEN events.last_load IS NULL THEN initial < 800 ELSE repeated < 400 END))`;
const CLEANUP_ROWS = 500;
const CLEANUP_ROUNDS = 10;
const CLEANUP = `
  DELETE FROM events WHERE id IN
    (SELECT id FROM events WHERE expires <= ?1 ORDER BY expires LIMIT ${CLEANUP_ROWS})`;

const now = () => Math.floor(Date.now() / 1000);

// Best-effort aggregate limits for this isolate. They hold no caller identity.
// Separate budgets keep an image flood from blocking status and revocation.
function budget(limit) {
  let second = 0;
  let count = 0;
  return () => {
    const current = now();
    if (current !== second) {
      second = current;
      count = 0;
    }
    return ++count <= limit;
  };
}
const allowLoad = budget(128);
const allowSender = budget(128);
const allowRevoke = budget(128);

// The final character of an unpadded 32-byte value carries two zero bits.
function decode(text) {
  if (!/^[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$/.test(text)) return null;
  const binary = atob(text.replaceAll("-", "+").replaceAll("_", "/"));
  return Uint8Array.from(binary, (c) => c.charCodeAt(0)).buffer;
}

// Duplicate headers arrive joined by commas and fail the strict token check.
async function authorizedId(request) {
  const match = /^bearer ([^ ]+)$/i.exec(request.headers.get("authorization") ?? "");
  const secret = match && decode(match[1]);
  return secret && crypto.subtle.digest("SHA-256", secret);
}

const PROXY = /(?:image|mail)proxy\b/i;
const AGENT =
  /\b(?:chatgpt-user|claude-user|perplexity-user|mistralai-user|gemini-deep-research)\b/i;
// Cubot is a phone brand.
const SCANNER =
  /(?<!\bcu)bot\b|(?:crawler|spider|scanner)\b|\b(?:barracuda sentinel|bingpreview|censysinspect|facebookexternalhit|skypeuripreview)\b/i;
// Automation without a stated purpose, and devices outside the categories.
const UNCLASSIFIED =
  /headless|phantomjs|puppeteer|playwright|selenium|lighthouse|powershell|\+https?:|\b(?:xbox|smart-?tv|crkey|tesla|vr)\b/i;

// Only explicit markers count. Anything ambiguous stays unknown.
function classify(agent) {
  if (!agent || agent.length > 512 || /[^\x20-\x7e]/.test(agent)) return "unknown";
  if (PROXY.test(agent)) return "proxy";
  // Agents first: their contact URLs often contain "bot".
  if (AGENT.test(agent)) return "agent";
  if (SCANNER.test(agent)) return "scanner";
  if (UNCLASSIFIED.test(agent)) return "unknown";
  const android = /\bandroid\b/i.test(agent);
  if (/\bipad\b/i.test(agent) || (android && /\btablet\b/i.test(agent))) return "tablet";
  if (/\b(?:iphone|windows phone)\b/i.test(agent)) return "phone";
  // Android without "Mobile" may be a tablet, a television or an app.
  if (android) return /\bmobile\b/i.test(agent) ? "phone" : "unknown";
  if (/\b(?:windows nt|macintosh|cros)\b|\bx11;.*\blinux\b/i.test(agent)) return "computer";
  return "unknown";
}

function empty(status) {
  const headers = { ...HEADERS, "content-type": "text/plain" };
  if (status === 401) headers["www-authenticate"] = "Bearer";
  return new Response(null, { status, headers });
}

function pixel(method) {
  return new Response(method === "HEAD" ? null : GIF, {
    headers: {
      ...HEADERS,
      "content-type": "image/gif",
      "content-length": String(GIF.length),
    },
  });
}

async function recordLoad(env, id, source) {
  try {
    await env.DB.prepare(LOAD).bind(id, now(), source).run();
  } catch {
    // The image must not reveal storage failures.
  }
}

async function register(db, id) {
  const time = now();
  // One transaction. Retries find the live event and leave it unchanged.
  const [, found] = await db.batch([
    db.prepare(REGISTER).bind(id, time),
    db.prepare(STATUS).bind(id, time),
  ]);
  return empty(found.results.length ? 204 : 429);
}

async function status(db, id, accept, version) {
  const row = await db.prepare(STATUS).bind(id, now()).first();
  if (!row) return empty(404);
  const type = accept?.trim().toLowerCase();
  const v2 = type === OPENS_V2;
  const body = { firstLoadAt: row.first_load };
  if (v2 || type === OPENS_V1) body.lastLoadAt = row.last_load;
  if (v2 || (type === OPENS_V1 && version === "2")) body.lastLoadSource = row.last_source;
  body.expiresAt = row.expires;
  return new Response(JSON.stringify(body), {
    headers: {
      ...HEADERS,
      "content-type": v2 ? OPENS_V2 : type === OPENS_V1 ? OPENS_V1 : "application/json",
    },
  });
}

async function sender(request, env) {
  const { method, headers } = request;
  if (!["PUT", "GET", "DELETE"].includes(method)) return empty(405);
  const id = await authorizedId(request);
  if (!id) return empty(401);
  if (!(method === "DELETE" ? allowRevoke() : allowSender())) return empty(429);
  if (method === "PUT") return register(env.DB, id);
  if (method === "GET") {
    return status(env.DB, id, headers.get("accept"), headers.get("spoke-opens-version"));
  }
  await env.DB.prepare(REVOKE).bind(id).run();
  return empty(204);
}

export default {
  async fetch(request, env, ctx) {
    const { method, headers, url } = request;
    const { protocol, pathname } = new URL(url);
    // Refuse plaintext for every path. A redirect would hide the mistake.
    if (protocol !== "https:") return empty(403);
    const clean =
      !url.includes("?") &&
      !headers.has("transfer-encoding") &&
      (headers.get("content-length") ?? "0") === "0";

    const image = /^\/v1\/p\/(.*)\.gif$/.exec(pathname);
    if (image) {
      if (method !== "GET" && method !== "HEAD") return empty(405);
      const id = method === "GET" && clean ? decode(image[1]) : null;
      // Write after responding, so timing does not reveal whether an ID exists.
      if (id && allowLoad()) {
        ctx.waitUntil(recordLoad(env, id, classify(headers.get("user-agent"))));
      }
      return pixel(method);
    }

    if (pathname !== "/v1/events" || !clean) return empty(404);
    try {
      return await sender(request, env);
    } catch {
      return empty(503);
    }
  },

  async scheduled(_event, env) {
    const time = now();
    try {
      for (let round = 0; round < CLEANUP_ROUNDS; round++) {
        const { meta } = await env.DB.prepare(CLEANUP).bind(time).run();
        if (meta.changes < CLEANUP_ROWS) return;
      }
    } catch {
      // Mark the run as failed without exposing storage details.
      throw new Error("cleanup failed");
    }
  },
};
