# Optional image-load service

`spoke-open-service` is a standalone Unix binary. Build it separately with
`cargo build --locked --release -p spoke-open-service`. The apps do not need
the executable or a local listener. Run the synthetic tests with
`cargo test --locked -p spoke-open-service`.

One event represents one outgoing message. A load means someone or something
fetched an image. Mail privacy proxies, security scanners, previews and forwarded
copies can trigger it. Image blocking, caching and outages can hide loads.
There is no evidence of who read a message, whether anyone read it, or when.
Keep incoming remote content blocked by default. A voluntary read receipt is a
separate action by a recipient and never uses this service.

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
| `PUT /v1/events` | 204. Creates a 14-day event. Retries leave its expiry and load times unchanged. |
| `GET /v1/events` | 200 with load times and expiry (see below). Missing, revoked and expired events return 404. |
| `DELETE /v1/events` | 204. Deletes the event, including both load times. Repeated deletion succeeds. |
| `GET /v1/p/{id}.gif` | No authorization. Records the first and most recent requests. Always returns the same uncached 200 transparent 1×1 GIF, including for missing IDs and failed writes. |
| `HEAD /v1/p/{id}.gif` | Same image headers, no body or load. |

Send `Accept: application/vnd.spoke.opens+json` with the authenticated GET for
both load times. Values are integer Unix seconds in UTC. Both loads are null
until the first request. Further requests update the latest time. The service
keeps no request count or list of intervening visits.

```json
{"firstLoadAt":1798876800,"lastLoadAt":1798876860,"expiresAt":1800000000}
```

Clients that omit the header get only `firstLoadAt` and `expiresAt`. Older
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

## Operator requirements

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
  queries. Strip cookies, referrers, user agents, client IP and forwarding
  headers before adding the protocol marker.
* Disable access logging, request dumps, tracing, analytics, caching, link
  inspection and URL-bearing errors at every layer, including hosting
  infrastructure. Disable core dumps. Do not use a CDN or image optimizer.
  TLS terminators can see connection metadata, paths and bearer credentials.
  Use only a trusted operator. The binary emits no request logs.
* Keep the host clock accurate. The private mode-0600 `events.sqlite3` stores
  the digest, first and most recent load times if known, and expiry. The database is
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
