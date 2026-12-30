# Writing with the model on this device

Spoke can draft, shorten, expand, translate and change the tone of a message with a model on the device. The Rust engine selects the input and checks the answer. Apple and Windows use system models. The optional Android build runs a model file in a separate process. A suggestion can only replace the message body after review. Editing or canceling preserves the current draft. No online model is used as a fallback.

On supported Macs and iPhones, the app uses Apple Intelligence through Foundation Models. It needs the on-device model to be available for the current device, region and language.

On Windows, install the MSIX on an [eligible Windows 11 PC](https://learn.microsoft.com/en-us/windows/ai/apis/phi-silica). The ZIP has no package identity, so it omits this command. The package declares [systemAIModels](https://learn.microsoft.com/en-us/windows/ai/apis/get-started). Open the composer and choose **Write on this PC** (Ctrl+Shift+L). If the model is missing, Spoke asks before requesting the installation from Windows. This step requires a download and does not read a draft. Mailbox consent is a separate choice in Settings or on first use.

Before generation, check the exact instructions and prompt. Spoke creates a new Phi Silica context for each request. It uses the default system filters, waits for a complete response and discards partial results. Editing cancels generation. Check the editable answer, warnings, original message and source excerpts before choosing **Replace message**. When the system supplies a [Windows AI text watermark](https://learn.microsoft.com/en-us/windows/ai/apis/text-watermarking), the engine checks the visible answer for changes to amounts and other details, then keeps one marker at its end. A marker cannot be used as proof of authorship.

## Android

In a [build with the local writer](../native/android/README.md#on-device-writing), open **Settings → On-device model**. On Android 14 or later, choose **Download Qwen3 0.6B** (331 MiB), or use **Choose model file** on Android 10 or later. Use files from a source you trust. Importing a file does not verify its author. You can compare its SHA-256 in Settings. Model files are shared across mailboxes on this installation. Permission to use them is separate for each mailbox.

In the composer choose **Write on this device**, select the task and review the input. Check which parts of the conversation are included. Compare the result with the draft, especially who is asking whom, dates, prices and translated terms. The small model can get these wrong even when there is no warning.

If the suggestion matches the existing message, **Replace message** stays disabled. Edit the suggestion or choose **Start over**. The app also calls out a suggestion that repeats the instructions or their opening sentence. Canceling or dismissing the review leaves the draft intact.

The CPU worker gets a read-only model descriptor, instructions and the approved prompt. Android runs each request in a new isolated process without the app's network or storage permissions. The worker has no mail interface. It returns text or a failure and exits. The app stops waiting after 125 seconds. A small model may still run out of memory or context on a particular phone. No model is included in the app.

The optional download uses the [LiteRT community export](https://huggingface.co/litert-community/Qwen3-0.6B-int4/tree/677c3daa175e7950962460ef052355a7f92e3049) of [Qwen3 0.6B](https://huggingface.co/Qwen/Qwen3-0.6B). Spoke checks all 347,251,840 bytes against SHA-256 `2df6821ec12702dafd33915e7a1a1adc7c4b053f3672fd9555dfaf3a114c4139` before installing. The app stores the model outside Android backups. **Remove model** affects all mailboxes and leaves drafts in place.

## Shared interface

Every request is `{"op":"deviceModel","action":…}` and follows [bindings.md](bindings.md). The commands work on every system. Whether there is a model is for the app to find out.

## Commands

| action | Fields | Success data |
|---|---|---|
| status | accountId | {enabled:Bool}. The `status` of the whole mailbox has it too, as `deviceModel`. |
| consent | accountId, enabled:Bool | {enabled:Bool}. Saves or withdraws the user's choice for one mailbox. It is off until then. It is separate from `setLocalAI`, and neither changes the other. Turning it off ends everything open for the mailbox. |
| begin | accountId, draft:Draft, task:String, instruction?:String, compact?:Bool | Request below. Changes nothing in the mailbox. |
| finish | accountId, requestId, draft:Draft, text:String | Proposal below. `text` is the whole answer of the model. |
| check | accountId, proposalId, draft:Draft, message?:String | Draft. The same draft with a new `body` and `revision` raised by one. It is not saved. |
| cancel | accountId, id:String | null, also if it is already gone. `id` is a request or a proposal. A request takes what came of it along. |

| task | Reads | instruction |
|---|---|---|
| write | The user's text in the draft, the subject and, in a reply, mail from that conversation | What to say. Optional in a reply. |
| shorten, expand | The user's text | Optional |
| changeTone | The user's text | The tone. Required. |
| translate | The user's text | The language. Required. |

Android asks for `compact: true`. This caps the combined draft and instruction at 1,600 weighted text units and budgets 2,200 for those plus subject and conversation. The default limits are 6,000 and 8,000. These estimates do not guarantee a token count. A draft that exceeds the limit is rejected. For a short instructed reply to incoming mail, the quoted history precedes the user's request.

A request contains `requestId`, `accountId`, `draftId`, nullable `threadId`, `instructions`, `prompt`, `sourceIds`, `sources`, `omitted`, `withheld`, `shortened` and `expiresAt` (Unix seconds). Each source has an `id`, an `own` flag and the exact reduced `text` used in this request. Show these excerpts in review. Never replace them with another message lookup. Give `instructions` and `prompt` to the model unchanged. `sourceIds` names the messages it can read, oldest first. `omitted` counts the other messages in the conversation. `withheld` counts lines left out because they look like credentials. `shortened` means that the newest message was too long to use in full.

A Proposal is {proposalId:String,text:String,message:String,sourceIds:String[],revision:Long,expiresAt:Long,warnings:Warning[]}, the shape of other suggestions plus `warnings`. `message` is what the model wrote. `text` is the whole body, with the draft's signature and quoted mail kept.

A Warning is {kind:String,text:String}, where `text` holds the words in question. There are at most 12.

| kind | What to check |
|---|---|
| amount | A price that the user didn't give and the conversation doesn't end on. A price that a later message replaced counts too. |
| detail | A number, weekday or month that nobody mentioned. |
| originalDetail | A weekday, price or number from the draft that Spoke could not match in a rewrite. Check the original wording. The model may have spelled out a number or used an unfamiliar weekday name. A new amount or number gets its own warning in place of omission warnings for that type. |
| attachment | Talk of a file, while the draft has none. |
| commitment | An unsupported agreement, offer or promise. A request such as “Can you collect the tickets?” does not authorize “I can collect them” or “I’ll pick them up.” The check distinguishes some common English offers from promises and catches phrases such as “go ahead” and “that works for us.” A later instruction to withhold approval overrides an earlier approval in the draft. |
| link | A link, address or file name that wasn't given. |
| placeholder | A note in square brackets that the user has to replace. |

Warnings find only what they know to look for. Show them as things to check, and never the lack of them as approval.

## Flow

1. Explain which text the model reads and where it runs. The user enables it for one mailbox with `consent`.
2. The user picks a task in the composer. Call `begin` with the draft on screen, saved or not.
3. Give the request to the model. If it fails or the user stops it, call `cancel`. Text that is still arriving is not checked yet, so don't offer to use it.
4. When the model is done, call `finish` with its whole answer and the draft on screen. Show `message` beside the user's draft, with the warnings and the messages it is based on. The user may edit it.
5. When the user accepts it, call `check` with the draft and the edited text as `message`. That can be the message alone or the whole new body, because the signature and quoted mail are added only if the text doesn't end with them yet. Without `message`, the proposal is taken as it is. Apply the returned draft as an edit and save it with `save`.
6. When the user turns it down or closes the composer, call `cancel`.

- For `begin` and `finish`, the files of the draft may have empty `data`, but each needs its entry. `check` needs the complete draft, or it would lose files.
- The subject, files and schedule may change until `check`. Reading, starring, labeling and archiving mail change nothing either.
- Any change to the text, the recipients, the sender, the signature or the mail in the conversation ends the request or proposal. So does a newer saved copy of the draft, or sending it.
- Each draft has one request or proposal. A new `begin` replaces it.

## Errors

| Code | Meaning |
|---|---|
| denied | It is off for this mailbox. |
| conflict | Something changed since `begin`, the draft on screen is older than the saved one, the draft is in the outbox, or files are missing. Start again with `begin`. |
| unavailable | There is no such request or proposal. It was used, cancelled, replaced or ran out of time, or the app was restarted. |
| wrongAccount | The mailbox is gone, or it didn't make this draft. |
| invalid | For `begin`: nothing to work on, no tone or language, more text than the model can take, or a reply with a missing or unreadable recipient. For `finish`: the model returned no usable text. For `check`: the edited text is empty. The proposal stays then. |

A request works for one `finish`, even if that fails. A proposal works for one successful `check`. The model has 5 minutes to answer, and the user has 15 minutes to decide.

## What the model reads

`instructions` contains fixed text for the task. The user's text and the selected mail go in `prompt`. Each line of incoming mail starts with `>`, and the model is told to treat quoted text as information only. Full prompts put random markers around the user's words. Compact rewrites put the requested change before the draft and leave out the conversation and subject. A compact new message with no draft or history puts the quoted subject, if present, before the user's instructions.

A reply uses the newest messages that fit, up to about 8,000 letters for everything together, or 2,000 Chinese characters. The user's request and own text may take 6,000 of those. A message is used only if all of this is true:

- It is in the conversation that the draft belongs to, and not in Drafts, Outbox, Spam or Trash.
- The user wrote it, or someone who gets the reply did.
- Everyone in To has seen it, and so has everyone in Cc and Bcc who took part in the conversation. A side remark can't end up in a reply to the person it was about. Someone new in Cc or Bcc doesn't count, because the user chose to add them.

These always stay out: names and addresses from the headers, dates, attachments and their names, quoted history, signatures, links, lines that look like credentials, and characters that a reader can't see. The user's own text is not filtered for links or credentials, because the model has to return it.

## In the engine

`device_model::Service` keeps requests and proposals in memory only: an ID, a digest of what they were made from, and either the user's request or the model's text. There are at most 8, and what ran out of time goes with the next command. `begin`, `finish` and `check` load the saved records again each time, and no command opens a connection. One request reads at most 1 MB of mail text, so a long or hostile conversation can't hold up the app. The only thing it ever writes is the user's choice, in the encrypted settings of that mailbox.

Call `Service::forget` after an account is removed. The mailboxes may be locked at the time.
