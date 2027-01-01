# Spoke AI

## Integration API

All times are UTC Unix seconds. All wire values use serde camelCase. Save preferences, profiles, counters and pending suggestions only in encrypted account storage. Load them by the active account, never by sender or thread alone.

```rust
use spoke_ai::{Settings, Route, Task, suggest, analyze, search_filters};

// Explicit local opt-in for this account. Settings::new alone is disabled.
let mut settings = Settings::new(&account.id);
settings.route = Route::Local;
let analysis = analyze(&settings, &account, &messages)?;
let mut proposal = suggest(&settings, &account, &messages, &draft, Task::Reply, None, now)?;
proposal.body = edited_text; // review separately from the compose buffer
let reviewed = proposal.apply(&settings, &account, &messages, &draft, now)?;
let filters = search_filters("unread from:alex@example.test with attachments");
```

- Pass `&spoke_model::Account`, the complete current `&[Message]` for **one** thread, and `&Draft` with matching account and `thread_id`. Use an empty slice and no thread for new mail. Reload current records for apply, including unsaved composer edits. Apply returns an updated Draft with revision incremented, changing only body and revision. Save with compare-and-swap against the prior revision. Drop the proposal to cancel. No send or mailbox mutation is performed here.
- `Task::Reply`, `Task::Compose(String)`, `Task::Shorten`, `Task::Expand`, `Task::Tone(Tone::Formal)`, `Task::Tone(Tone::Brief)`, `Task::Regenerate`, `Task::Translate(String)`. Local templates cannot translate and return `Error::Unsupported`. The optional argument before now is `Option<&StyleProfile>`.
- `Analysis { summary: Vec<Fact>, classification: Classification, quote: Option<Quote> }`. Fact has `kind, text, source`. Classification has `category, reason, source`. Quote has `amount` (e.g. USD 650) and `source`. Suggestion has `body, sources: Vec<Source>, expires_at`. Source has `account_id, thread_id, message_id, revision`. Resolve links by all four fields inside the active account.
- `search_filters(&str) -> Filters` has `from: Option<String>, unread: bool, starred: bool, has_attachment: bool, text: String`. Display the filters and residual text before executing a search within the selected mailbox.
- `StyleProfile::derive(&account, &selected_sent, recipient: Option<&str>, consent: bool)` returns a local editable profile. Pass only user-selected Sent records. Drop and delete it to erase.
- `settings.predraft` has `enabled, paused, daily_limit, excluded_senders`. Call `predraft(&mut settings, &account, &messages, &draft, profile, now, foreground_busy: bool)` only for newly arrived threads, under an account lock. Persist the updated settings and proposal atomically on success. Pause or yield whenever a foreground request is pending.
- `Route::{Disabled, Local, ChatGptPlan, Codex, ClaudeCode}`. Label Local **Local templates and extracts**. All external routes are unavailable in production. Switching to Disabled disconnects. Discard pending suggestions on disconnect or route change. Errors never trigger a fallback.

## Local behavior

- Local assistance is deterministic. It runs synchronously without a model, network, files, tools or account credentials. Show the existing text beside the proposal. Render both as plain text. Require an explicit replacement action and separate sending action. Treat serialized proposals as private application state and accept only the edited body from the client. Never deserialize a proposal, settings or tool request from an email or model output.
- Local replies ask for clarification. A recognized USD correction supersedes the older amount. Ambiguous prices can be omitted. Review extracted amounts against the linked message. English keyword rules classify the latest message and return up to 12 linked excerpts in reverse order. A category and its reason are heuristics. Only the original message is evidence. Local compose recognizes "Ask for …" and otherwise uses the supplied text. Rewrite actions use simple substitutions or framing, so shortening may leave text unchanged. Regenerate selects an alternate reply template.
- Style derivation accepts at most 50 selected Sent messages from the account or its aliases. For a recipient-specific profile each example must be addressed to that recipient alone. The editable `greeting` and `paragraphBreak` preferences reflect opening lines. Inspect `examples` as greeting categories. Raw names, quotations, signatures and message bodies are never copied into profiles. Forwarding, quoted text and signature detection uses plain-text separators and the configured signature. Unmarked boundaries cannot be recognized reliably. Delete pending suggestions when erasing a profile.
- Pre-drafting defaults off with a zero cap. Only unread Inbox requests from other senders qualify. Supply exclusions as email addresses. The counter uses UTC days and counts successful proposals. Trigger at most once per incoming revision. The caller owns serialization, persistence, deduplication and foreground scheduling. Proposals expire after 15 minutes. Account changes, new mail, changed content, message revisions and unsaved edits invalidate them. Opening an unread message alone does not invalidate it unless its provider revision changes.

## External protocol boundaries

This crate handles request and response formats. The [engine](../core/src/) applies mailbox permissions and routes approved text to the selected [model provider](../../docs/endpoints.md), [ChatGPT plan](../../docs/chatgpt-api.md) or [local connector](../../docs/handoff-api.md). The native app owns credential storage. Keep OAuth parameters, message content, read codes and model events out of logs.

### ChatGPT plan

[Registration and sign-in](https://developers.openai.com/siwc/token-sharing-open-source/sign-in) describes the public client flow. `plan::Attempt` prepares the loopback URL, random state, nonce and S256 PKCE. `callback` consumes one attempt, validates the callback and state, and returns the token exchange form. The [desktop implementation](../../docs/chatgpt-api.md) binds the listener and verifies the returned identity. Callback scopes alone grant no access.

`check_grant` checks expiry and the two invocation scopes in the token response. `catalog` selects visible models in server order. [Models and inference](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) specifies authenticated GET /v1/models and POST /v1/responses. A catalog entry alone proves no entitlement. `probe` formats a fixed synthetic request with streaming enabled and storage disabled. `Stream::event` consumes decoded SSE JSON, keeps text provisional until completion, and rejects failed or interrupted responses. Drop on cancellation or EOF. Only a successful turn could verify the selected model for that request. No probes run here. Before any live use show the selected account, plan usage and limits, disclosure of content leaving the device, cancellation and disconnect controls.

### Codex

The [plan app-server guide](https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server) documents a child-only ACCESS_TOKEN from the app's plan authorization. [Codex authentication](https://developers.openai.com/codex/auth) also supports separately billed credentials. This crate never inspects local login files or inherits a running session. `codex::ARGS` and `Session` describe a strict subset of the [stdio protocol](https://developers.openai.com/codex/app-server) for one fixed synthetic turn. Each Write value is one JSON line. The session demands a fresh ephemeral thread, the selected provider and model, and matching thread and turn IDs. It rejects tool requests and unexpected frames. A read-only sandbox and refusing approval requests cannot prevent reads or execution of already-allowed tools. The [desktop transport](../../docs/local-codex.md) is gated on independent filesystem, process, network, configuration, tool and history isolation. Do not switch to direct plan use without a separate user choice.

### Claude Code handoff

[Claude Code MCP](https://code.claude.com/docs/en/mcp) supports a local stdio server. [Anthropic's authentication restrictions](https://code.claude.com/docs/en/legal-and-compliance) rule out routing requests through users' consumer credentials. There is no automated Claude invocation or Claude.ai sign-in. The intended user initiates a handoff inside their own unmodified Claude Code session. Its other capabilities are outside this connector's control.

The [desktop connector](../handoff/README.md) exposes two [MCP tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools). `read_approved_context` returns one approved plain text conversation. For connected accounts the caller must provide the code from the current request. `return_proposed_draft` accepts one reply with the matching handoff ID. The host rechecks consent, mailbox, sender, message revisions and draft. The channel closes on completion, revocation or a five-minute timeout. A Gmail handoff requires an additional training confirmation for each preview.

### Release requirements

Before any external route can receive real messages, verify per-provider eligibility, data minimization, retention, human access, training controls, revocation and billing. Require explicit consent to the specific account, provider and data disclosed. Check [Google Limited Use](https://developers.google.com/workspace/workspace-api-user-data-developer-policy), [restricted scope verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification), [Microsoft API terms](https://learn.microsoft.com/en-us/legal/microsoft-apis/terms-of-use) and [Apple privacy rules](https://developer.apple.com/app-store/review/guidelines/#privacy). No generalized training or mail telemetry.

Run `cargo test --offline -p spoke-ai` with dependencies cached. Tests use synthetic records and in-memory protocol frames.
