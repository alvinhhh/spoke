# Optional image-load service

Spoke offers a [Cloudflare Worker](../services/opens/worker.mjs) at
`https://spoke-open.alvinhua.ng`. Tracking is off by default. A sender
can use that service, run their own or leave it disabled.

`spoke-open-service` is the standalone Unix alternative. Build it separately with
`cargo build --locked --release -p spoke-open-service`. The apps do not need
the executable or a local listener. Run the synthetic tests with
`cargo test --locked -p spoke-open-service`.

One event represents one outgoing message. A load means someone or something
fetched an image. Mail privacy proxies, security scanners, previews and forwarded
copies can trigger it. Image blocking, caching and outages can hide loads.
There is no evidence of who read a message, whether anyone read it, or when.
Incoming mail has separate [image settings](privacy.md#remote-content-and-read-receipts).
A voluntary read receipt is a separate action by a recipient and never uses
this service.

## Protocol

Use a dedicated HTTPS origin with a valid certificate, normal certificate and
hostname verification, no redirects, no cookies and no credentials in URLs.
Generate 32 independent cryptographically random bytes per message on the
sender's device. Encode those bytes as unpadded base64url for the secret
capability. Encode the SHA-256 digest of the **raw bytes** the same way for the
public ID. Each string is 43 characters. Include only the public image URL in
the message. Anyone with that URL can cause a load. Only the capability grants
access to the corresponding status and revocation.

Send a single `Authorization: Bearer <capability>` header to `/v1/events`.
Use empty bodies, no query strings and no transfer encoding.

| Request | Result |
| --- | --- |
| `PUT /v1/events` | 204. Creates an event for up to 365 days on Spoke or 14 days on the Unix service. Retries leave its expiry and load times unchanged. |
| `GET /v1/events` | 200 with load times and expiry (see below). Missing, revoked and expired events return 404. |
| `DELETE /v1/events` | 204. Deletes the event, including both load times. Repeated deletion succeeds. |
| `GET /v1/p/{id}.gif` | No authorization. Records the first and most recent requests. Always returns the same uncached 200 transparent 1×1 GIF, including for missing IDs and failed writes. |
| `HEAD /v1/p/{id}.gif` | Same image headers, no body or load. |

Send `Accept: application/vnd.spoke.opens+json` with the authenticated GET for
both load times. Values are integer Unix seconds in UTC. Both loads are null
until the first request. Further requests update the latest time. Neither implementation keeps a per-message count or a list of intervening visits.

```json
{"firstLoadAt":1798876800,"lastLoadAt":1798876860,"expiresAt":1800000000}
```

Add `Spoke-Opens-Version: 2` to the same request to also receive
`lastLoadSource` when supported. A client requiring that field can ask
for `application/vnd.spoke.opens.v2+json`. It describes the last request,
using a broad hint from the user agent such as `phone`, `tablet`, `computer`,
`proxy`, `scanner` or `agent`. Null or `unknown` means no reliable hint.
A proxy can hide a device and any client can change its identification.

Clients that omit the Accept header get only `firstLoadAt` and `expiresAt`. Older
services also return this shorter response. In that case, the first request
is the only known load.

Malformed or missing authorization returns 401. A request limit returns 429.
Capacity or storage failures return 503 on the sender API. On timeout the
operation may already have completed. Retry transient errors with backoff.
Serialize operations for each message. Stop pending registrations before
revoking. Never reuse an expired or deleted capability. There are no tombstones,
so a fresh PUT with that secret would create a new event.

If registration fails, omit the pixel. A failed poll means status is unavailable.
An unconfirmed deletion can remain active until expiration. The provider cannot
recover a lost capability or reconstruct loads missed during downtime.

## Cloudflare Worker

The database holds a digest, expiration, first and latest load times and a
category for the last load. Cloudflare handles IP addresses and request
headers in transit. Worker request logging, previews and workers.dev are
disabled. Leave logging off and keep cookies, analytics and redirects off this
hostname. Never use the image endpoint for application sign-in.

The Worker rejects expired IDs immediately. A scheduled task removes expired
rows every five minutes when available. A successful revocation deletes its
row. Cloudflare [Time Travel](https://developers.cloudflare.com/d1/platform/limits/)
can retain recovery copies for up to seven more days on the free plan.

To run a separate instance, use a dedicated hostname and D1 database. Copy
[the example](../services/opens/wrangler.example.jsonc) to a private directory
with the Worker and schema. Name the configuration `wrangler.jsonc` and replace
the hostname, database name and ID. Apply [the schema](../services/opens/schema.sql)
before deploying. It can be applied again without resetting the counters.
Run `node --experimental-sqlite --test services/opens/worker.test.mjs`
from the repository root to test the protocol without making network requests.

One database row counts successful registrations and loads across the whole
service. Fixed UTC windows allow 60 registrations per minute and 180 per hour.
Deleting an image does not free a registration slot. First and repeat loads
have separate hourly budgets of 800 and 400. Extra requests still get the GIF,
but do not change the recorded time. Status and revocation need no load quota.

At capacity the service admits 4,320 new images a day, or 1,576,800 in 365 days.
New registrations use three row writes each. A recorded load or a deletion
uses two. At steady state that is up to 79,200 row writes per day, including
one expiration per registration. Bursts of revocations, delayed cleanup and other
apps on the account can use the remaining capacity. The [D1 limits](https://developers.cloudflare.com/d1/platform/pricing/)
and [Workers request limit](https://developers.cloudflare.com/workers/platform/limits/)
are shared. If either is exhausted, lookups, deletion and recording may be
unavailable until reset. Retry an unconfirmed revocation.

## Unix service

* Use one instance under a dedicated unprivileged account. Give it a private
  local data directory owned by that account (mode 0700, trusted parent path,
  no shared ACLs). Run `spoke-open-service /path/to/private-directory` with
  umask 077. The process binds only to `127.0.0.1:8787`. Isolate it with the
  reverse proxy on a trusted host or in a private network namespace.
* Terminate TLS at that same-host proxy. Do not expose or forward a public
  plaintext port. Reject plaintext requests without redirecting. Validate the
  host and overwrite `X-Forwarded-Proto` with exactly one `https` value on
  verified TLS traffic. The upstream requires this marker (403 otherwise).
  Local callers can forge it, so prevent untrusted access to the listener.
  Use HTTP/1.1 upstream. Preserve methods, especially HEAD. Forward
  Authorization only on the sender endpoint. Reject request bodies and
  queries. Strip cookies, referrers, client IP and forwarding headers before
  adding the protocol marker. Strip User-Agent too unless you want a broad
  source label. If so, forward it only for public image requests.
* Disable access logging, request dumps, tracing, analytics, caching, link
  inspection and URL-bearing errors at every layer, including hosting
  infrastructure. Disable core dumps. Do not use a CDN or image optimizer.
  TLS terminators can see connection metadata, paths and bearer credentials.
  Use only a trusted operator. The binary emits no request logs.
* Keep the host clock accurate. The private mode-0600 `events.sqlite3` stores
  the digest, first and most recent load times, last source category and expiry. The database is
  unencrypted. Use encrypted storage and exclude the directory and journals
  from backups, snapshots and sync. Expiry checks take effect exactly at the
  deadline. Cleanup runs at startup, every minute and on new registrations.
  Downtime or storage failures delay physical cleanup. SQLite secure deletion
  does not guarantee erasure of historical filesystem copies.
* Apply aggregate connection and request limits at the proxy. The service caps
  active connections at 64, each at five seconds, with one request per
  connection, an 8 KiB HTTP buffer and 32 headers. It allows 256 database
  requests per second and 60 new registration attempts per minute in shared
  fixed windows. These counters reset on restart. There is a hard cap of
  100,000 events. Registration is open to any capability holder, so a single
  caller can exhaust shared capacity. Monitor availability and disk space
  without collecting request data.
