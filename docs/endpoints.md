# Composer endpoints

The native command uses `op: "endpoint"`, an `accountId` and an `action`. Run it on a worker.
Only sample mailboxes are eligible. Use fictional content in drafts, instructions and edits too.
The engine can check mailbox provenance, but it cannot tell whether a person pasted real mail.
Keep this route disabled for real mail until the provider and data-use review is complete.

An endpoint has a `provider`, a `baseUrl` and a `model`. The built-in providers are
`openai`, `anthropic`, `gemini`, `mistral`, `xai`, `deepseek`, `ollama` and `lmStudio`.
Omit the base for a built-in provider. For `openaiCompatible` or `anthropicCompatible`, supply
the API prefix. A bare origin defaults to `/v1`. Remote bases require HTTPS.
`loopback` describes the first connection. Even a local daemon can forward text and incur
charges. This command offers no verified on-device mode.

## Setup and vault access

1. Call `status` to read `eligible`, `sampleOnly`, `enabled`, `endpoint`, `endpointId` and
   `loopback`. The endpoint and ID are null until configured. Mail works without setup.
2. Call `inspect` with an `endpoint` to validate a candidate without connecting. The model
   may be empty. The same fields describe the canonical candidate. Here `enabled` means it
   matches the saved selection. Show the mailbox, provider, canonical base and possible charges.
3. Optionally offer `discover` on explicit request. Supply the inspected `endpoint`,
   `endpointId`, `apiKey` and both confirmations. This makes one model-list request without mail.
   The result contains `models` and `endpointId`. Discard it if the user changed endpoints.
   The list does not establish generation access.
4. Call `setup` with the chosen `endpoint` including its model and both confirmations.
   Only the validated endpoint and its identifier are saved. Setup returns status and makes
   no network request. Replacing a selection invalidates outstanding approvals and proposals.
5. Call `disconnect` to clear the selection and pending composer work. It returns status.
   The host must also delete the corresponding vault entry on disconnect, replacement with
   a different endpoint ID or mailbox removal. Capture the old identifier before clearing it.

Both confirmations mean `confirmCloud: true` and `confirmBilling: true`. Obtain explicit
approval for possible cloud processing and charges at setup and again for each network action,
including loopback. No operation tries a second provider, switches models or retries a failure.

The host owns credential storage. Bind vault entries to the mailbox and opaque `endpointId`,
which covers the mailbox generation, account, provider and canonical base across model changes.
Validate the destination before reading the matching key. Pass `apiKey` only to `discover` and
`submit`. It may be omitted for loopback. Pass no credentials in URLs, model names or settings.
Keep payloads out of logs, diagnostics and telemetry. The Rust command wraps the key in a
zeroizing string. Hosts must also manage their own buffers and serialized copies.

## One proposed change

1. Call `preview` with the saved `endpointId`, the complete current `draft`, `task` and optional
   `instruction`. Tasks are `write`, `shorten`, `expand`, `changeTone` and `translate`.
   Tone and translation require an instruction. Only writing can include the subject and
   selected conversation excerpts. The model receives no attachment fields.
2. Show the mailbox, `endpoint` including model and base, `loopback`, and the full
   `instructions` and `prompt` returned by the preview. These are the exact two text inputs.
   For local review, match the returned `accountId`, `threadId` and `draftId` to the open
   draft. Each `sources` entry holds an `id`, `own` flag and the exact reduced `text`
   included in this request, oldest first. Preserve these excerpts during review. Require
   their IDs to match `sourceIds` in order in both the preview and the proposal. Tasks
   based only on draft text return empty lists. The model receives no review metadata.
   The preview also returns `sourceIds`, `omitted`, `withheld`, `shortened`, `requestId`,
   `endpointId` and `expiresAt` in Unix seconds. The source IDs stay local.
3. After fresh approval call `submit` with the two IDs, current `draft`, both confirmations
   and the matching key. The approval lasts three minutes and takes one attempt. Any change
   to the selection, draft, sending identity or source revisions requires a new preview.
   The engine releases the mailbox lock during the single blocking request and checks again
   when the response arrives.
4. Show the separate proposal and compare it with the current draft. The result has
   `proposalId`, `message`, `text` including the retained signature and quoted tail, `sourceIds`,
   `revision`, `expiresAt` and `warnings`. Warnings flag possible unsupported details.
   They cannot verify every claim. Keep unsaved edits visible throughout generation.
5. On acceptance call `check` with `proposalId`, the full current `draft` and optionally an edited
   `message` without the retained tail. This consumes the proposal, checks for changes and
   returns a new draft with the revision incremented. Apply it only if the editor still
   matches the submitted draft. Saving and sending remain separate user actions.

Approvals and proposals reside in memory. Each draft has one slot, with eight slots across
mailboxes. New previews replace older work for that draft and the oldest slot is evicted at
capacity. Proposals expire after fifteen minutes. Call `cancel` with `id` set to a request ID
or proposal ID to discard work. A request ID also cancels its resulting proposal. Use the
host cancellation flag for an active operation, including discovery. A blocking network call
may continue until timeout. Discarding its response cannot undo transmission or charges.
