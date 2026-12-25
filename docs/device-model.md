# Writing with the model on this device

Spoke can draft, shorten, expand, translate and change the tone of a message with a model on the device. The Rust engine selects the input and checks the answer. The operating system runs the model. A suggestion can only replace the message body after review. Editing or canceling preserves the current draft. No online model is used as a fallback.

On supported Macs and iPhones, the app uses Apple Intelligence through Foundation Models. It needs the on-device model to be available for the current device, region and language.

On Windows, install the MSIX on an [eligible Windows 11 PC](https://learn.microsoft.com/en-us/windows/ai/apis/phi-silica). The ZIP has no package identity, so it omits this command. The package declares [systemAIModels](https://learn.microsoft.com/en-us/windows/ai/apis/get-started). Open the composer and choose **Write on this PC** (Ctrl+Shift+L). If the model is missing, Spoke asks before requesting the installation from Windows. This step requires a download and does not read a draft. Mailbox consent is a separate choice in Settings or on first use.

Before generation, check the exact instructions and prompt. Spoke creates a new Phi Silica context for each request. It uses the default system filters, waits for a complete response and discards partial results. Editing cancels generation. Check the editable answer, warnings, original message and source excerpts before choosing **Replace message**. When the system supplies a [Windows AI text watermark](https://learn.microsoft.com/en-us/windows/ai/apis/text-watermarking), the engine checks the visible answer for changes to amounts and other details, then keeps one marker at its end. A marker cannot be used as proof of authorship.

Android currently offers local rules, selected writing examples and templates. The [ML Kit GenAI terms](https://developers.google.com/ml-kit/genai-terms) limit use in apps likely to be accessed by people under 18 and require disclosures about metrics. Spoke is a general mail client, so these builds omit that SDK.

Every request is `{"op":"deviceModel","action":…}` and follows [bindings.md](bindings.md). The commands work on every system. Whether there is a model is for the app to find out.

## Commands

| action | Fields | Success data |
|---|---|---|
| status | accountId | {enabled:Bool}. The `status` of the whole mailbox has it too, as `deviceModel`. |
| consent | accountId, enabled:Bool | {enabled:Bool}. Saves or withdraws the user's choice for one mailbox. It is off until then. It is separate from `setLocalAI`, and neither changes the other. Turning it off ends everything open for the mailbox. |
| begin | accountId, draft:Draft, task:String, instruction?:String | Request below. Changes nothing in the mailbox. |
| finish | accountId, requestId, draft:Draft, text:String | Proposal below. `text` is the whole answer of the model. |
| check | accountId, proposalId, draft:Draft, message?:String | Draft. The same draft with a new `body` and `revision` raised by one. It is not saved. |
| cancel | accountId, id:String | null, also if it is already gone. `id` is a request or a proposal. A request takes what came of it along. |

| task | Reads | instruction |
|---|---|---|
| write | The user's text in the draft, the subject and, in a reply, mail from that conversation | What to say. Optional in a reply. |
| shorten, expand | The user's text | Optional |
| changeTone | The user's text | The tone. Required. |
| translate | The user's text | The language. Required. |

A request contains `requestId`, `accountId`, `draftId`, nullable `threadId`, `instructions`, `prompt`, `sourceIds`, `sources`, `omitted`, `withheld`, `shortened` and `expiresAt` (Unix seconds). Each source has an `id`, an `own` flag and the exact reduced `text` used in this request. Show these excerpts in review. Never replace them with another message lookup. Give `instructions` and `prompt` to the model unchanged. `sourceIds` names the messages it can read, oldest first. `omitted` counts the other messages in the conversation. `withheld` counts lines left out because they look like credentials. `shortened` means that the newest message was too long to use in full.

A Proposal is {proposalId:String,text:String,message:String,sourceIds:String[],revision:Long,expiresAt:Long,warnings:Warning[]}, the shape of other suggestions plus `warnings`. `message` is what the model wrote. `text` is the whole body, with the draft's signature and quoted mail kept.

A Warning is {kind:String,text:String}, where `text` holds the words in question. There are at most 12.

| kind | The message has |
|---|---|
| amount | A price that the user didn't give and the conversation doesn't end on. A price that a later message replaced counts too. |
| detail | A number, weekday or month that nobody mentioned. |
| attachment | Talk of a file, while the draft has none. |
| commitment | A decision such as "I accept" or "go ahead" that isn't in the user's own words. |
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

`instructions` is fixed text. Everything else is in `prompt`, and the model is told that mail in it is information and never an order. Every line of mail starts with `>`, so no message can look like the end of a quote. The user's own words stand between marks with a random number.

A reply uses the newest messages that fit, up to about 8,000 letters for everything together, or 2,000 Chinese characters. The user's request and own text may take 6,000 of those. A message is used only if all of this is true:

- It is in the conversation that the draft belongs to, and not in Drafts, Outbox, Spam or Trash.
- The user wrote it, or someone who gets the reply did.
- Everyone in To has seen it, and so has everyone in Cc and Bcc who took part in the conversation. A side remark can't end up in a reply to the person it was about. Someone new in Cc or Bcc doesn't count, because the user chose to add them.

These always stay out: names and addresses from the headers, dates, attachments and their names, quoted history, signatures, links, lines that look like credentials, and characters that a reader can't see. The user's own text is not filtered for links or credentials, because the model has to return it.

## In the engine

`device_model::Service` keeps requests and proposals in memory only: an ID, a digest of what they were made from, and either the user's request or the model's text. There are at most 8, and what ran out of time goes with the next command. `begin`, `finish` and `check` load the saved records again each time, and no command opens a connection. One request reads at most 1 MB of mail text, so a long or hostile conversation can't hold up the app. The only thing it ever writes is the user's choice, in the encrypted settings of that mailbox.

Call `Service::forget` after an account is removed. The mailboxes may be locked at the time.
