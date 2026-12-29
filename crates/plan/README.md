# spoke-plan

Direct ChatGPT plan sign-in and gated drafting for Spoke, in Rust. It follows OpenAI's [token sharing for open-source apps](https://developers.openai.com/siwc/token-sharing-open-source), as read on 24 December 2026.

The protocol tests use synthetic accounts, messages, and responses. They do not establish live service behavior.

## What the app supplies

- **Host ID.** Create `urn:uuid:` plus a version 4 UUID once, save it before the first sign-in, and pass the same value to `HostId::parse` on every launch. This crate never creates or replaces it.
- **Secret store.** Implement `SecretStore` over protected, device-only storage that is excluded from backup and sync. This crate does not encrypt records itself.
  - `save` must be atomic and durable before it returns. Refresh tokens rotate, so a lost write signs the user out.
  - Report a locked store as `StoreError::Locked`. Returning `None` means the record does not exist.
  - Don't call back into this crate from inside the store.
  - Records are several kilobytes. A Windows Credential Manager entry holds 2,560 bytes, so use a DPAPI-protected file there.
- **System browser.** Never use an embedded web view, and never log the authorization URL. On Windows it is kept under the 2,081 characters the system can open.
- **Worker thread.** Every call that takes a `CancelToken` blocks. `cancel()` works from any thread.
- **macOS sandbox entitlements.** The local callback needs both `network.client` and `network.server`.

Save the `connection.id` with the Spoke account. It is not a secret.

## Calls

There is a compile-checked example at the top of `src/lib.rs`.

| Call | Network | Notes |
| --- | --- | --- |
| `begin_sign_in(SignIn::new(account))` | Yes | Opens the local callback and builds the page to show |
| `begin_sign_in(SignIn::again(account, id))` | Yes | Same ChatGPT account and workspace |
| `begin_sign_in(SignIn::enable_plan_use(account, id))` | Yes | Always shows consent. Use only from settings |
| `PendingSignIn::finish` | Yes | Waits up to 15 minutes for the browser |
| `connection`, `session` | No | Read a saved connection |
| `Session::models` | Yes | The account's model list, in OpenAI's order |
| `Session::verify_model` | **Uses the plan** | One fixed request without user content |
| `Session::preview_sample`, `approve` | No | Show the preview in full. Approve only from the user's button |
| `Session::draft` | **Uses the plan** | Streams text for one approved sample |
| `Session::preview_mail`, `MailPreview::is_current` | No | Capture the connected mailbox request and check whether it still applies |
| `Session::draft_mail` | **Uses the plan** | Consumes one preview and returns the completed reply text |
| `usage`, `set_usage_controls`, `resume_after_limit` | No | Local pause switch, request cap, and limit state |
| `sign_out`, `forget` | Yes | `forget` also deletes the registration. Use it when the Spoke account is removed |

Things that are easy to miss:

- `finish` can succeed with status `plan_access_missing`. The user is signed in but did not allow plan use.
- Streamed text is provisional. Discard it if `draft` returns an error.
- An approval works once and expires after five minutes.
- One model request runs at a time on each connection. The default cap is 20 per launch.
- Models must be listed and checked again after each launch or sign-in.
- Signing out waits for a renewal already in progress, so that the newest token is the one revoked. On a dead network that can take about a minute.

## Connected mailboxes

The host app checks mailbox opt-in and provider policy before calling `preview_mail(model, instructions, input)`. Show the destination, account, model and both exact strings for review. Keep the opaque `MailPreview` in memory. Discard it if the user edits the content, changes accounts, or withdraws permission.

Only an explicit user action may call `draft_mail(preview, cancel)`. Check current policy and `preview.is_current(&session)` before accepting approval. The transport checks the login, verified model and deadline again before submission. A failed or cancelled attempt consumes the preview. Ask for a new review before trying again. Never run this in the background or switch providers automatically.

Treat the returned text as an untrusted suggestion for the user to review. This crate cannot send email. Setting `store: false` makes no guarantee about retention or training.

## Serialized values

Tests pin these display shapes. The mail preview cannot be cloned or serialized.

```json
{"connection": {"id": "plan_…", "account": {"id": "sample-inbox", "kind": "sample"},
  "label": "alex@sample.example", "tag": "AAAA", "email": "alex@sample.example",
  "email_verified": true, "name": "Alex Rivera", "status": "ready"},
 "show_plan_welcome": true}
```

```json
{"status": {"state": "ready"}, "controls": {"paused": false, "max_requests": 20},
 "requests_started": 1, "last_request": {"input_tokens": 11, "output_tokens": 3},
 "manage_usage_url": "https://chatgpt.com/settings/usage"}
```

- **Connection status:** `signed_out`, `plan_access_missing`, `ready`
- **Usage state:** `ready`, `paused`, `cap_reached`, `limit_reached`, `not_eligible`, `wait_until` (with `unix`)
- **Events:** `{"type":"started"}`, `{"type":"text","delta":"…"}`
- **Revocation:** `confirmed`, `not_needed`, `unconfirmed`

`tag` tells apart two workspaces that share one email address.

## Errors

```json
{"kind": "usage_limit_reached", "recovery": "manage_usage",
 "message": "ChatGPT usage limit reached.", "reason": null, "connection": null,
 "http": {"status": 429, "code": "subscription_sharing_usage_limit_exceeded",
  "param": null, "request_id": "req_…", "body": "error_object", "retry_after_secs": null}}
```

Choose what to show from `recovery`:

| `recovery` | What to offer |
| --- | --- |
| `none` | Nothing. The user stopped it |
| `retry` | Try again, after `retry_after_secs` if present |
| `sign_in` | Sign in. If `connection` is set, use `SignIn::again` so the registration is reused |
| `enable_plan_usage` | Turn on plan use with `SignIn::enable_plan_use` |
| `manage_usage` | Open `manage_usage_url`, then call `resume_after_limit` when the user wants to retry |
| `adjust_controls` | Spoke's own pause switch or request cap |
| `choose_model` | List models again and choose one |
| `review_again` | Show the content again and ask for a new approval |
| `explain` | Explain the restriction. Repeating the request won't help |
| `report` | An integration problem. Report it with `request_id` |

Some cases need their own handling:

- If `reason` is `not_sent`, a local control or an earlier limit stopped the request before anything left the device. `usage()` says what is blocking it, and until when.
- `identity_rejected` with reason `time` usually means the device clock is wrong. Ask the user to check it.
- If `sign_out` or `forget` returns `secret_store`, call it again. The stored record still holds tokens until that succeeds.
- If revocation is `unconfirmed`, the tokens are gone from this device but may still work. Point the user to the app's entry in ChatGPT settings.

## What the interface must show

From OpenAI's [interface guidelines](https://developers.openai.com/siwc/ui-ux-guidelines):

- A "Continue with ChatGPT" button that follows their branding.
- "You're using your ChatGPT plan" with a "Got it" button, once, when `show_plan_welcome` is true.
- "Using ChatGPT plan" and a "Manage usage" link near the composer.
- "Manage usage" as the main action when a limit is reached. Never switch to another way of paying without asking.

## What is enforced

**Sign-in**
- The `openidconnect` crate handles PKCE, `state`, `nonce`, and ID token signatures. There is no custom cryptography.
- ID tokens must be RS256 and match the issuer, audience, authorized party, nonce, access token, and time, with 60 seconds of clock tolerance.
- The callback listens on `127.0.0.1` only. Requests with the wrong host, path, method, or `state` are ignored and can't end the attempt.
- Identity and plan permission are separate. Both plan scopes must be in the token response.

**Credentials**
- Each record belongs to one connection, Spoke account, and account kind. Opening it for another fails.
- A record copied to a device with another host ID keeps its registration but loses its session.
- A different ChatGPT account or workspace never replaces the saved one.
- A renewal runs to the end and is saved before use, even if the caller cancels.
- Requests go only to `auth.openai.com` and `api.openai.com`, over HTTPS, without following redirects.
- Nothing reads API keys, other apps' sign-ins, or their files.
- The crate never logs. Its network library can log host names at debug level, but not headers or bodies.
- Errors carry fixed text plus codes that match known shapes, never text written by the server.

**Model requests**
- Both account kinds can check a listed model with the same fixed, content-free probe.
- Sample accounts can draft only from the built-in conversations. Connected mailboxes use the separate mail preview and draft calls.
- Requests use a single user message in an input array, `stream: true`, `store: false` and no tools. A tool call or changed served model invalidates the reply.
- Only catalog calls, probes and sample drafts retry once after a 401. Mail drafts make at most one submission.

## Not supported

| Feature | Why |
| --- | --- |
| Automated drafting | Each request requires user review and approval |
| Tools, images, files, WebSocket, saved conversations | Drafts use plain text and a single streaming request |
| A server-side output limit | OpenAI rejects `max_output_tokens` here. This crate stops reading at 32 KB, but the plan may still be charged |
| Remote or hosted machines | They need a different sign-in setup |
| OpenAI's native mobile sign-in | It is a separate product with pre-registered links, and its docs don't cover plan use |
| Codex app server | An alternative route that needs a separate program |
| `force_reconsent` | OpenAI must approve it first |
| Two Spoke processes sharing one record | Tolerated, but renewing at the same moment can sign the user out |
| Company proxies that inspect TLS | Only bundled Mozilla certificates are trusted. Proxy environment variables work, but system proxy settings are not read |

Clearing secrets from memory is best effort, because the network and JSON libraries keep their own temporary copies.

## Check against the real service before release

These need a real account, so they have not been done:

1. A first sign-in, a returning sign-in, and turning on plan use later.
2. Whether the callback includes `iss`. OpenAI's metadata says so, but the documented example leaves it out. A wrong value is refused today. If it is always sent, require it.
3. A renewal after an hour, a sign-out, and disconnecting Spoke in ChatGPT settings.
4. A model check and a draft, to confirm the event format and the `store` value echoed back.
5. A usage limit error, both before and during a stream.
6. The format of `earliest_refresh_at`, which is undocumented. It is used only when it is a plausible Unix time.
7. The local callback on iOS and Android, where the app may be suspended while the browser is open.

## Tests

```sh
cargo test -p spoke-plan
```

No test uses the network, a real account, or a stored key. One ignored test checks the production client against OpenAI's public metadata, without signing in:

```sh
cargo test -p spoke-plan --lib -- --ignored
```
