# Composer endpoints

The native command uses `op: "endpoint"`, an `accountId` and an `action`. Run it on a worker.
The user chooses a provider for each mailbox. A mail sign-in never grants permission
to share text with a model.

## Use a cloud provider

1. In Settings, choose the mailbox and open **Model provider**.
   On Android, select the mailbox under **Model providers**.
2. Choose the service. Enter a model name or request a model list. Check the address
   before entering an API key. Listing models contacts the service without sending mail.
3. Save the provider for this mailbox. Each writing request has its own preview. Check
   the destination, text and possible charges. The provider can retain the text under
   its own terms. Use an approved service for work mail.
4. In a draft, choose **Ask a model**. Review the suggestion before inserting it.
   Only the sender can send the message.

An API key can incur charges even if you pay for a chat subscription. Spoke never
switches to a paid API on its own. For Gmail, see [Gmail](#gmail).

An endpoint has a `provider`, a `baseUrl` and a `model`. The built-in providers are
`openai`, `anthropic`, `gemini`, `mistral`, `xai`, `deepseek`, `ollama` and `lmStudio`.
Omit the base for a built-in provider. For `openaiCompatible` or `anthropicCompatible`, supply
the API prefix. A bare origin defaults to `/v1`. Remote bases require HTTPS.

## Gmail

Spoke v1.0.2 keeps Gmail writing local. In source builds you can choose OpenAI or Anthropic
with an API key. On Mac and Windows you can also sign in with a ChatGPT plan or hand a
reply to Claude Code. Each option starts off. The mail connection gives the model no Gmail
password, token, mailbox search or permission to send.

Use an account for yourself or your organization. Keep model training and feedback
sharing off. Spoke cannot verify settings in another service. If you cannot confirm the
settings, use an on-device model.

- **ChatGPT**. In Settings → Data Controls, turn off **Improve the model for everyone**.
  Check [OpenAI’s training and feedback controls](https://help.openai.com/en/articles/5722486-how-your-data-is-used-to-improve-model-performance).
- **Claude Code**. Use a private session connected directly to Anthropic. Check
  [Claude’s model improvement and history settings](https://code.claude.com/docs/en/data-usage).
  Keep other tools out of this session. Review the excerpts, then copy the one-time request.
- **API key**. Use the built-in OpenAI or Anthropic option. Check the organization’s
  data-sharing settings. Spoke refuses remote custom URLs for Gmail.
- **Local server**. Use a model on this device and disable forwarding in the server.

Check the preview each time. For a cloud request, confirm the provider will keep that text
out of training. Do not submit the conversation as feedback. The provider may still retain
service logs. [What is shared](privacy.md) · [Google review](registration.md#cloud-ai)

## Use a local model

1. Start a model server on the device running Spoke. For Ollama, [disable cloud features](https://docs.ollama.com/faq#how-can-i-disable-ollama-cloud-features) with `OLLAMA_NO_CLOUD=1` in the server environment and restart it. Run `ollama list` to find an installed model.
2. In Settings, select the mailbox and open the local model settings. Choose the server, then select an installed model. A phone's localhost refers to the phone itself.
3. In a draft, choose the local model from the writing tools. Review the text and the destination before approving the request. Edit the result before inserting it.

Spoke converts `localhost` to `127.0.0.1` before connecting. Local servers use literal
loopback addresses (`127.0.0.0/8` or `[::1]`) without DNS, proxies or redirects. A model
name containing `:cloud` or `-cloud` is rejected on loopback. `loopback` describes only
the first connection. A local program can forward requests or incur charges. Check its
settings and turn off forwarding before use.

## Setup and vault access

1. Call `status` before setup. Connected Gmail returns `gmailDirectOnly: true`.
   For a remote request require the built-in `openai` at `https://api.openai.com/v1`
   or `anthropic` at `https://api.anthropic.com/v1`. A local server still needs a
   numeric loopback address. Other accounts return `gmailDirectOnly: false`.
   Older engines can return `localOnly: true`. Never upgrade that answer to cloud access.
   A saved remote address without approval for this mailbox’s provider returns
   `eligible: false`, `enabled: false` and `sampleOnly: true`. Show it only for removal
   or replacement. Require a fresh key and approval to enable it. Test mailboxes always
   have `sampleOnly: true`. The `endpoint` and `endpointId` are null until configured.
   Mail works without setup.
2. Call `inspect` with an `endpoint` to validate a candidate without connecting. The model
   may be empty. The same fields describe the canonical candidate. Here `enabled` means it
   matches the saved selection and is eligible. Stop before vault access or discovery if
   ineligible. Show the mailbox, provider, canonical base, forwarding risk and possible charges.
3. Optionally offer `discover` on explicit request. Supply the inspected `endpoint`,
   `endpointId`, `apiKey` and both confirmations. This makes one model-list request without mail.
   The result contains `models` and `endpointId`. Discard it if the user changed endpoints.
   The list does not establish generation access.
4. Call `setup` with the chosen `endpoint` including its model and both confirmations.
   Save the address, model, identifier and the mail provider covered by cloud consent. Setup returns status and makes
   no network request. Replacing a selection invalidates outstanding approvals and proposals.
5. Call `disconnect` to clear the selection and pending composer work. It returns status.
   The host must also delete the corresponding vault entry on disconnect, replacement with
   a different endpoint ID or mailbox removal. Capture the old identifier before clearing it.

Both confirmations mean `confirmCloud: true` and `confirmBilling: true`. Obtain explicit
approval for processing and possible charges at setup and again for each network action.
For a local server, ask the user to confirm that the model runs locally without forwarding. No operation tries a second provider, switches models or retries a failure.

The host owns credential storage. Bind vault entries to the mailbox and opaque `endpointId`,
which covers the mailbox generation, account, provider and canonical base across model changes.
Validate the destination before reading the matching key. Pass `apiKey` only to `discover` and
`submit`. It may be omitted for loopback. Pass no credentials in URLs, model names or settings.
Keep payloads out of logs, diagnostics and telemetry. The Rust command wraps the key in a
zeroizing string. Hosts must also manage their own buffers and serialized copies.

## ChatGPT plan

On Mac and Windows, [sign in with ChatGPT](chatgpt-api.md) for the chosen mailbox and verify a model. This path works independently of any saved API key or server.

1. Call `endpoint` with `action: "previewPlan"`, `accountId`, the verified `model` slug, `draft`, `task` and optional `instruction`. The result has the same draft, text, expiry and source fields as `preview` below. Instead of `endpoint`, `endpointId` and `loopback`, it contains `service: "chatgpt"`, `model`, `identity` (a label and connection tag) and `cost`. Reject an unexpected account, model, connection tag or destination.
2. Show the mailbox, ChatGPT identity, OpenAI as the destination, model, cost and both text inputs. Ask separately for permission to share the text and use the plan. Do not send children’s personal information.
3. For connected Gmail, also ask for the [training confirmation](#gmail) and pass `confirmNoTraining: true` on that request only. After approval, call `submitPlan` with `accountId`, `requestId`, the unchanged `draft`, `confirmCloud: true` and `confirmBilling: true`. Pass no API key or server fields. Submit within three minutes of the preview. Each approval works once. You have fifteen minutes to review a returned suggestion. A failed request requires a fresh review.
4. Handle `check` and `cancel` as below. An edit, replacement request, changed source, pause or sign-out invalidates the earlier approval. No draft request is retried automatically.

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
   and the matching key. For connected Gmail with `loopback: false`, require a fresh
   [training confirmation](#gmail) and include `confirmNoTraining: true` on `submit` only.
   A missing confirmation consumes the preview. The approval lasts three minutes and takes one attempt. Any change
   to the selection, draft, sending identity or source revisions requires a new preview.
   The engine releases the mailbox lock during the single blocking request and checks again
   when the response arrives.
4. Show the separate proposal and compare it with the current draft. The result has
   `proposalId`, `message`, `text` including the retained signature and quoted tail, `sourceIds`,
   `revision`, `expiresAt` and `warnings`. Warnings flag possible unsupported details.
   These warnings cover the original suggestion. Editing the message does not send it
   back to the provider or refresh the warnings. Keep unsaved edits visible throughout generation.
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
