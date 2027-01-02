# Native interface v1

Rust owns the state machine. Swift, Kotlin and C# own typed request and result values. Implementations encode a UTF-8 JSON envelope and decode it to typed structs. All keys use lower camel case, including IDs (accountId). Null and omitted optional fields have the same meaning. Times are signed 64-bit Unix seconds. The account ID plus thread ID is the row identity. IDs are opaque UTF-8 strings. Do not concatenate them.

The synchronous C primitives below run on workers only. Native async wrappers serialize local edits, keep refresh on a distinct queue, debounce searches and reject responses after a change of account, query or generation. Request IDs are positive integers, unique per handle until completion. Calling cancel is best effort. Drop stale responses even if work completed before cancellation. Never log payloads. Secrets are supplied directly by native credential stores. Close after outstanding calls finish. A call returning after close is discarded. Nothing in this library sends telemetry.

List and thread requests have separate read-only SQLCipher connections. Both can run during provider writes. A page reads coverage flags and rows in one transaction per account. The unified list merges those snapshots, so two accounts can reflect slightly different instants. The returned `version` is sampled before the reads begin. Poll `changes` starting at that version, even if the request overlapped sync. A repeated update is safe. On `reset`, reload the active scope without reusing older rows. Account removal waits for existing readers before discarding their handles.

```c
const char *spoke_build(void);
uint64_t spoke_open_connected(const char *directory, const char *key_base64);
uint64_t spoke_open(const char *directory, const char *key_base64);
char *spoke_call(uint64_t handle, uint64_t request_id, const char *json);
void spoke_cancel(uint64_t handle, uint64_t request_id);
uint8_t spoke_try_stop_delivery(uint64_t handle);
void spoke_close(uint64_t handle);
void spoke_free(char *result);
```

Before opening a mailbox, require the library identifier to equal "spoke.v1.mail".
Dedicated benchmarks require "spoke.v1.benchmark" and the mobile callback test requires
"spoke.v1.callback". The C build identifier is borrowed static storage. Do not free it.
The Android equivalent is Native.buildKind().

Open real mailboxes with `spoke_open_connected` (`Native.openConnected` on Android). It rejects `sample` and leaves any test mailboxes from earlier versions unopened and unchanged. Tests, benchmarks and the iOS demo use `spoke_open` in separate directories. Each demo session creates a fresh temporary directory and encryption key. Exiting the demo closes that handle and removes its files and settings.

Supply an absolute app-private directory and a device-specific 32-byte random key, standard padded base64. A zero handle means opening failed. Never replace a key on failure to open existing data. Strings are NUL-terminated, copied before return. Free each non-null result from spoke_call exactly once with spoke_free. The JNI class org.spoke.mail.Native (Kotlin object with external instance functions) provides open(String,String):Long, call(Long,Long,String):String, cancel(Long,Long) and close(Long). Library name spoke. Rust contains panic guards. Success is {"ok":true,"data":VALUE}. Failure is {"ok":false,"error":"code"}. Typical error codes are invalid, unavailable, conflict, uncertain, cancelled, wrongAccount, offline, unauthorized, unsent, storage, internal. Show functional messages, never raw diagnostics.

At the final quit decision, macOS calls `spoke_try_stop_delivery` after saving edits and resolving prompts. It returns immediately. Zero means a delivery is in progress or the handle table is busy. Retry later. One prevents new deliveries on this handle until it closes. Call `spoke_close` for cleanup.

## Operations

All requests have an op field. Fields listed with ? are optional. A unit response is null. Model definitions are in ../crates/model/src/lib.rs. Use its field names converted to lower camel case. All arrays are non-null.

| op | Fields | Success data |
|---|---|---|
| accounts | | Account[] (empty shows login) |
| sample | | Account[] (isolated `spoke_open` handles only, idempotent, no delivery) |
| list | accountId?, view? (inbox, unreadInbox, archive, all, starred, sent, trash, snoozed, important, needsReply, waiting, newsletters, followUps, reminders), query?, limit? (1–200), offset? | Page below. Any nonempty search covers all mail. |
| thread | accountId, threadId | Message[] oldest first. Each message carries a `contentVersion` for summary checks. The latest non-draft carries `composeVersion` and sets `canReplyAll` if Reply all adds recipients. Files have empty data and matching `attachmentInfo` entries. |
| inboxCounts | accountId (optional) | Unread conversation totals for the inbox and four groups, plus coverage |
| folderBadges | accountId (optional) | Draft and Outbox counts (`drafts`, `outbox`) and `blocked` if a send failed or is unconfirmed. No message content. |
| savedSearches | accountId (optional) | [{name,query,accountIds}]. Combine identical entries only when every selected mailbox has a copy. |
| editSavedSearch | accountIds, name, query, remove | null. Save or remove only the named copies. A different query under the same name returns conflict. |
| contactContext | accountId, threadId | [Contact and thread follow-ups](#contact-and-thread-follow-ups) or null |
| contactMessages | accountId, sourceThreadId, threadId, email | Visible messages in a related conversation, oldest first |
| attachment | accountId, messageId, index, fileVersion | The selected version of one file with base64 data |
| markViewedRead | accountId, threadId, messages:[{id:String, revision:String}] | Receipt with changed 0 or 1. Only unread messages matching a loaded ID and revision count. Skips drafts and missing bodies. |
| mutate | keys:ThreadKey[], action:Mutation | Receipt below |
| snooze | keys:ThreadKey[], until | Receipt |
| undo | receipt:String | null |
| compose | accountId, threadId?, mode (new, reply, replyAll, forward), sender?, expectedSource? | A fresh Draft with a unique ID, revision 0, sending account and signature |
| beginReply | accountId, threadId, mode (reply or replyAll), sender?, expectedSource? | {draft:Draft,resumed:Bool,recipientsChanged:Bool,otherReply?:String}. Run on the edit queue for an interactive reply. |
| replySource | accountId, threadId, draftId | {message:Message,newer:Int,earlier:Int}. Read the original on demand. |
| replyConversation | accountId, threadId, draftId, messageId? | {messages:Message[],more:Bool}. Read a page of cached messages for a reply. |
| senderOptions | accountId, draftId? | {accountId:String,email:String,addresses:String[],previousSender?:String}. Primary address first. |
| copyFromPrimary | accountId, draftId, sender, expectedRevision | A separate saved Draft using the primary address. Requires an explicit choice and a revoked sender. |
| identity | accountId, draft | The sending address bound to this draft. Confirm it belongs to the account before enabling Send. |
| save | draft:Draft, expectedRevision?:Long | Persisted Draft. Increment revision on every edit. |
| recoverDraft | draft:Draft, sender:String, recoveryId?:String, restoreDelivery?:Selection, undoDiscard?:Bool | Save a separate unscheduled copy and return the persisted Draft. |
| mailboxOverview | accountId?, draftAccountId?, limit?, offset?, includePreview?:Bool, includeSavedSearches?:Bool | {drafts:DraftPage,delivery:Map<AccountId,DeliveryIssues>,outbox:Outbox[],searches:Map<String,String>,savedSearches?:[{name,query,accountIds}]} |
| draftRows | accountId?, limit?, offset?, includePreview?:Bool | {rows:DraftRow[],more:Bool} |
| draftCc | accountId, draftId, expectedRevision | {accountId, draftId, revision, ccPreview} |
| openDraft | accountId, draftId | Draft |
| threadDraftRows | accountId, threadId, limit?, offset?, includePreview?:Bool | {rows:DraftRow[],more:Bool} |
| openThreadDraft | accountId, threadId, draftId, expectedRevision, requireSingle:Bool | {draft:Draft,resumed:true,recipientsChanged:Bool,replyContext:{sender:String,parentVerified:Bool,preview:String}} |
| drafts | accountId? | Draft[] |
| discard | accountId, draftId, expectedRevision?:Long | null |
| queue | draft:Draft, sender:String, expectedRevision?:Long, acknowledgeMissing?:Bool, undoSeconds?:Int | Outbox item. Pass the From address shown at confirmation. A missing or changed address blocks delivery. Only simulations accept an omitted address. |
| queueAndDone | Same fields as queue, for a bound reply | Outbox item. After submission, archive only the Inbox messages captured at queue time. Cancellation leaves them in place. |
| readerImages | accountId, action, action-specific fields | [Incoming images](#incoming-images) and formatting. Pass the message and layout version for image requests and sender image permissions. |
| openActivity | accountId?, statusOnly?:Bool, refresh?:Bool | [Recent outgoing image loads](tracking.md#recent-activity). Use at most one flag. |
| outbox | accountId? | Outbox item[] |
| cancelSend | accountId, draftId, ticket?:String, expectedRevision?:Long | Recover the queued draft before pickup. |
| rescheduleSend | accountId, draftId, ticket:String, until:Long | Change the delivery time and return the updated outbox item. |
| sendState | accountId, draftId, ticket:String | State of this exact send or `withdrawn` if missing or replaced. |
| tick | | null. Process local due work. |
| followUp | accountId, action, action-specific fields | [List, dismiss, reschedule or undo](#contact-and-thread-follow-ups) |
| reminders | accountId | Local follow-ups in all states with draftId, threadId, due and state |
| dismiss | accountId, draftId | null. Dismiss an active follow-up |
| reminderAlerts | action, action-specific fields | [Per-mailbox notification decisions](#follow-up-alerts) |
| changes | since:Long | {version:Long,keys:ThreadKey[],reset:Bool,draftMarkersOnly:Bool}. Refresh lists but keep the open conversation in place when only a reply draft badge changed. A reset, a mixed batch or an absent flag requires the usual refresh. |
| remove | accountId, discardUnsent?:Bool | null, error unsent requires explicit confirmation. Then remove tokens. |
| mailSettings | email | Local [server suggestions](mail-servers.md). Returns provider, settings, optional pop3Settings and restriction. No network requests. |
| serverSettings | accountId | Saved incoming and outgoing settings for a standard account, without a password. |
| prepareStandard | settings, appPassword, expectedId? | {account:Account, receipt:String?} after both servers accept the credentials. |
| resumeStandard | accountId, receipt | Resume incoming mail and SMTP after saving a replacement password. Returns null. |
| connectStandard | settings, appPassword, expectedId? | Older clients only. Returns Account and resumes sync immediately. |
| syncStandard | accountId, appPassword, background?:Bool | Sync the account using its stored IMAP or POP3 and SMTP settings. |
| connect | provider (gmail or graph), token:String, expectedId?:String | Account verified by profile. Token lives only in memory. |
| sync | accountId, token:String | {more:Bool,changed:Int,checked?:Int,incomplete?:Bool,partial?:Bool,resumeAt?:Int64} for one page. Graph checks overdue inbox mail first, then continues the saved folder rotation. A partial result means one folder failed while other folders can still load. Gmail can return a time to resume the import. |
| checkReplies | accountId and exactly one of token:String or appPassword:String (incoming only) | Read incoming mail using the mailbox’s own provider. Uses the background page and time limits, with no submission, draft upload or remote mailbox edits. The response has the same shape as sync. Never fall back to sync if this operation fails. |
| backgroundSync | accountId, token:String | Same response as sync. Call once per mailbox per background wake. Checks the inbox before resuming other folders, using up to eight pages and a 20-second HTTP budget. Commits each completed page separately. A write interrupted after dispatch can require reconciliation. |
| remoteSearch | accountId, token:String, query:String | {more:Bool,changed:Int,incomplete:Bool,limited?:Bool}. Relist even if changed is zero. |
| loadMessage | accountId, threadId, messageId, messageRevision and exactly one of token:String or appPassword:String (incoming only) | {more:false,changed:Int,readerImageVersion?:String}. Refresh the selected thread and search results on success. |
| chatgpt | accountId, action, action-specific fields | [ChatGPT sign-in, models and usage](chatgpt-api.md), desktop only |
| handoff | action, action-specific fields | [Claude Code connector](handoff-api.md), desktop only |
| getAI | accountId | Mailbox settings with route and pre-draft preferences |
| setPredraft | accountId, enabled, paused, dailyLimit, excludedSenders | null. Requires local assistance and a limit of 0–100 per day |
| predraft | accountId, threadId | Proposal when eligible. Does not create a draft or change the mailbox |
| searchFilters | accountId, text | Interpreted search, for display before use |
| deviceModel | accountId, action, action-specific fields | [On-device writing](device-model.md#commands). `begin` accepts `compact` for smaller contexts. The app shows the exact input, runs local inference and returns proposed text to `finish` for review. |
| setLocalAI | accountId, enabled:Bool | null. Only after consent. |
| suggest | accountId, threadId, instruction:String, draft:Draft | Suggestion below. Do not apply automatically. |
| summary | accountId, threadId, messages?:{id:String,revision:String,contentVersion:String,bodyMissing?:Bool}[] | Suggestion with source references. Pass the displayed messages in thread order, excluding drafts and outbox items. Echo each `contentVersion` from the reader and set `bodyMissing` for `spoke:body-unavailable`. A changed body or sender returns `conflict` even when the provider revision is unchanged. |
| googleStart | clientId:String | {url:String,session:String} opens system browser on desktop |
| googleFinish | session:String | {accessToken:String,refreshToken:String,expiresAt:Long} waits for loopback on worker |
| googleRefresh | clientId:String, refreshToken:String | same token object |

A Page is {rows:Row[],more:Bool,incomplete:Bool,offline:Bool,offlineAccounts?:String[],version:Long,canTryRelated?:Bool}. `offline` means all mailboxes in the selected scope are disconnected. If only some are disconnected, `offlineAccounts` lists their IDs and `incomplete` stays true. Keep connected accounts available for mail checks and formatted message loads.

A Row is {accountId:String,threadId:String,sender:String,subject:String,preview:String,at:Long,unread:Bool,starred:Bool,count:Int,hasAttachments:Bool,hasDraft:Bool,category:String,reason:String,folder:String,inInbox:Bool,searchMatch?:SearchMatch,related?:Bool}. A Receipt is {receipt:String,changed:Int,changedKeys?:ThreadKey[]}. If only part of a mutation or snooze batch changed, `changedKeys` lists the affected conversations. Match by account and thread ID, regardless of order. For a full batch use the original keys. A zero count has no Undo action. An Outbox item is {accountId:String,draftId:String,subject:String,toPreview?:String,due:Long,state:String,ticket?:String,threadId?:String,doneAfterSend:Bool} where state is queued, sending, uncertain, failed or submitted. A Suggestion is {text:String,sourceIds:String[],revision:Long}. A Mutation is {"kind":"archive"}, {"kind":"trash"}, {"kind":"move","folder":"inbox"}, {"kind":"star","value":true}, {"kind":"read","value":true} or {"kind":"label","label":"Travel","value":true}.

The Done folder uses `archive` on the wire. It includes conversations with at least one archived message and no message in Inbox. The latest message can be in Sent. Use `inInbox` to decide whether to offer Done. For Undo Send retain the exact account, draft and ticket from the queue result. Never substitute a newer ticket for the same draft.

For a binding smoke test, use `spoke_open` in an isolated directory. Call sample, list(limit 2), thread, mutate(archive), undo, list, compose(reply), save, close and reopen, drafts. First row is work/quote, corrected price USD 650. Personal/renewal is in newsletters and searchable across accounts. Never pass real credentials into sample mode.

## Mailbox progress

Use each account’s `status` to explain older mail in a combined inbox. `historyPending` marks an unfinished listing. `historyMessages` counts messages on this device while it runs. After a listing restarts, `historyChecked` counts messages checked even when the local total stays the same. `historyStalled` reports a scheduled pause or repeated failures to list mail, check a folder or discover folders. One account can have both flags when another folder is making progress. A single transient error does not require manual action.

When Outlook rechecks several folders together, `historyChecked` includes work already finished in the other folders. A pause can hide the count until a folder resumes. The count clears when the last recheck finishes. A new listing for an expired folder starts its own count over.

When available, `historyTotal` is the mailbox size Gmail reported at the account check for the last saved page. Display it as a separate count, such as “1,200 on device · 9,100 in Gmail”. Show a combined total only when every contributing mailbox has a size and all are importing or all are rechecking. Omit the extra number when the displayed counts match. Messages can arrive, move or disappear during a listing. Only the provider cursor determines completion.

When a listing repeatedly expires or loops through the same pages, the engine pauses that listing and keeps checking for recent mail. If a page of Gmail or Outlook changes expires, the engine retries once from the last complete checkpoint. An expired checkpoint or a second expiry during that replay starts a fresh listing.

A scheduled pause sets `historyStalled`. If scheduled pauses explain all the stalled folders, `historyRetryAfter` gives the earliest retry time in Unix seconds. When `folderListPaused` is true, that time applies to checking Outlook's folder list. Refreshing the Inbox cannot shorten the wait. Show the pause until that time and omit the failure warning and Retry action. An independent folder failure still takes priority. Use this time for display only. Other folders, new mail and queued sends keep their usual schedule. Only a mailbox-wide read pause returns `resumeAt`.

The list’s `incomplete` flag also covers missing bodies and gaps in search. It can remain true after all listings finish. Keep those warnings in search and account details. Use `checked` on a sync response to recognize a productive recheck when `changed` is zero. A page that lists a message but cannot read it can commit its ID for a later repair. That repair retains any usable cached copy and has its own retry time.

For Gmail and Outlook, `checkReplies` and `backgroundSync` report `changed` and `checked` across the entire call. A quiet final page does not erase an earlier recheck. Treat `partial` as a missed read. It can mean the window ended before any page was read or that a folder failed and did not recover during the call.

If Outlook discovers a folder just before the window closes, `incomplete` remains true until its listing finishes. An interruption during the first folder search sets `folderListPaused` while waiting for another attempt. A search still in progress or a recheck after a folder disappears does not by itself indicate a pause.

When Outlook restarts a listing, Spoke checks each continuation item against its current metadata. It can reuse a complete local copy if the account, folder, revision and message state still match. The engine checks that copy again when saving the page. A missing item stays on the device until the provider confirms its removal.

A quiet foreground response can include `historyReady: true` when Outlook has a saved listing ready to continue. A client with time left in its refresh round can request another page if `more` and `incomplete` are both true. Keep the usual page limit, interruption rules and provider pauses. The hint expires with the round.

## Gmail import pauses

When a full listing page has to wait, `status.historyResumeAt` gives the earliest time the current read allowance can fit it, in Unix seconds. Spoke omits this estimate during a running sync because the page may use less than it reserved. Show the time only for a pending listing and only while it is ahead of the clock. This local wait does not indicate a folder failure or prevent a smaller check for new mail. A check can save part of a change record and resume with the remaining arrivals after a restart.

When the next page would exceed the mailbox’s local read budget, the engine returns `more: false`, `incomplete: true` and `resumeAt` in Unix seconds. Keep the inbox marked incomplete. Schedule the next read for that mailbox at or after that time. Other accounts can continue. A background call can include changes from pages it finished before the pause.

The encrypted mailbox retains a rolling minute of page costs across restarts. The budget leaves room for sending, edits and search. A [provider rate limit](https://developers.google.com/workspace/gmail/api/reference/quota) can still arrive separately. Honor the provider’s retry time.

During a Gmail import, a new message with an unreadable body can appear with verified headers. An individual message that also fails its metadata check can be deferred while other deliveries appear. A completed check for new mail can retry one missing message, giving confirmed deliveries priority and leaving room for the next check. These short retries alternate between asking for the full message first and giving headers the entire time allowance. They do not increase the backoff for full-length reads. The saved listing can finish while individual messages still need repair.

An Inbox row first seen through search can carry an `inboxCandidate` value until Gmail confirms the delivery. A confirmed row carries `inboxArrival` with its original observation number, even if search and sync finish in the opposite order. Compare these numbers only within the same engine session. Moving old mail to Inbox does not establish a delivery.

## Standard mailbox credentials

For custom IMAP and POP3 providers, review the incoming and SMTP server names, usernames, ports and encryption choices before accepting either credential. The default is one shared app password. **Use a different password for sending** lets the user supply a separate SMTP app password.

Use `prepareStandard` for both Add Account and Sign In Again. Pass the existing ID when reconnecting. A new mailbox has a null receipt. Remove only that new mailbox if the password cannot be saved, preserving unsent mail.

An existing mailbox returns a receipt even through Add Account. Leave the old credential in place on cancellation or save failure. Once replacement succeeds, call `resumeStandard` with the returned ID and receipt, even if the form has closed. A receipt works once for that mailbox, expires after five minutes and is replaced by the next successful check. Keep it in memory. If confirmation fails, keep the mailbox and ask the user to sign in again.

`prepareStandard`, `connectStandard` and `syncStandard` accept `appPassword` as a string for a shared password or `{incoming:String,outgoing:String}` for separate passwords. `incoming` is the IMAP or POP3 password and `outgoing` is the SMTP password. Supply only the incoming password as a string to `checkReplies` and `loadMessage`.

Keep the shared password or both separate passwords in one protected native credential record per mailbox. Read them from that record for each operation. Keep passwords out of the mail database.

## Incoming images

A thread message may contain `readerHtml`, a bounded fragment of supported text, structure and styling. Rebuild it without sender scripts, forms, navigation or external resource access. The `body` is always the plain text fallback. A `spoke-image://local/N` reference names a picture by index. A `data-spoke-link` value identifies a slot in `formattedLinks`, an optional array of `{slot,host,url}`. Slots may have gaps. Offer only validated destinations for review and recheck the current message and content version before acting.

A thread message may include `pictures: {version, sender?, items}`. Each item has a UTF-16 `offset`, `alt` and `remote` flag. Keep the original zero-based index when hiding quoted content. The layout contains neither URLs nor file bytes. Local pictures include MIME parts and supported PNG, JPEG, single-frame GIF and static WebP images encoded in HTML. The latter have no attachment entry. Load both through the picture index, even when remote images are off. The same index on another message or after a refresh can refer to a different image.

For repeated remote artwork, `sameAs` is the zero-based index of the first item with the identical stored URL. Keep each placement, link and caption. Within one authorized load of this message and version, readers can reuse the first requested copy while counting each placement against display limits. Never fetch a hidden item just because it is referenced or reuse a result after permission changes.

Use `readerImages` with the receiving account. Run it off the UI thread.

| Action | Additional fields | Result |
|---|---|---|
| `status` | — | `{always,senders,formatted,formattedSenders?}` for settings |
| `policy` | `messageId, version` | `{allowed,onceOnly}` for this message |
| `load` | `messageId, version, index, once?` | `{data}` containing a base64 image, up to 4 MiB decoded |
| `setMailbox` | `always` | Updated settings |
| `setFormatted` | `formatted` | Updated settings |
| `setFormattedSender` | `sender, allowed` | Add or remove one address for formatted mail. Image permissions are independent. |
| `allowSender` | `messageId, version` | Adds this message’s image sites to those already allowed for the sender. Returns updated settings. |
| `removeSender` | `sender` | Updated settings |

Both switches default to on when unset. Preserve stored choices. With formatting off, the engine omits the fragment and supplies `formatSender` if a sender exception is available. Display embedded files locally. For remote items, query `policy` only for a message the user opened and can see. Load automatically only if `allowed` is true and `onceOnly` is false. A sender exception checks the From address and the HTTPS origins. Only a user choosing **Load images once** can set `once: true`. Drop this choice on leaving the message. Never offer to save an image exception for Junk or Trash.

Limit decoded dimensions and memory before display. Discard images after a selection or version change. If `imagesScanned` is missing or false and the message has image counts or supported files, the reader may offer to refresh it with `loadMessage`. Use the new layout after the refresh.

For an older copy with `needsHtmlRefresh`, the visible reader may request the original once per explicit visit. A message that already has a layout needs both `needsHtmlRefresh` and `canRequestHtml` for automatic recovery. An earlier reader could omit a button while keeping the other links. Spoke checks the destinations in the text against the saved layout before requesting the original.

Version 2 could hide an entire receipt table marked as decorative. When only text and a remote image count remain, the reader can refresh the layout on open if formatting is allowed. Image permissions still apply. After a successful check, reopening the message uses the saved result even if the original only yielded text.

If the automatic request fails with `offline` or `rateLimited`, allow one retry after the same mailbox starts and completes a successful read. A failed folder (`partial`) or a page deferred until `resumeAt` does not count. A healthy read can still have `incomplete` set while older mail is arriving. Before retrying, check the opened copy, visibility, provider pause and display permissions again. Never schedule a retry for a manual request.

With only `canRequestHtml`, offer **Refresh formatting** in message details for a text copy or a saved layout with `htmlVersion` 1 through 3. A short text alternative may have no trace of a missing button. Versions 2 and 3 omitted some pictures encoded directly in HTML. A blank copy can request recovery through `needsHtmlRefresh`. Revealing a saved layout through a sender exception does not request this optional refresh.

If `htmlRefreshIssue` is present (`notFound`, `tooLarge` or `unavailable`), keep the saved text or layout visible and offer a manual retry. Keep optional layout retries inside details. After a refresh, allow automatic image loading only for the same open request, account, conversation and message, with a matching returned `readerImageVersion` and a fresh policy check.

## Online search and message details

The bare `is:related` operator expands up to six unquoted English words in a local search. For online search, the provider receives the original search terms without the operator or its alternatives. Related terms match whole words or phrases in the subject, body and attachment names. Field filters, quoted text and numbers stay literal. With no other terms, the operator leaves the current view unchanged.

An empty first page with `canTryRelated: true` means the vocabulary has alternatives. Offer to add the flag. It does not guarantee a match.

If a related search also comes up empty, `shorterQuery` can suggest a local search that matched in the same mailbox selection. Show the words in a button, such as **Try “photo credit”**. Replace the query only on request and dismiss the offer when the search or mailbox changes. The suggestion drops one word from three to five plain English words. Searches with other filters, quotes or numbers never get this suggestion.

The list returns ordinary matches across the selected mailboxes first, followed by additional conversations with `related: true`. Within each group, the newest conversation comes first. A missing flag means false. Use `searchMatch` to highlight the words found in the message and preserve the latest preview. Keep the stored query intact for pagination, saved searches and account changes.

A cached search can return a `searchMatch` on a conversation. Its `messageId`, `at`, `folder` and `earlier` describe the source of the match. The row's sender, date and preview still describe the latest message. A match in a draft is labelled separately. A true `quoted` flag means the first body match falls inside detected quoted or forwarded text. The engine uses HTML quote formatting, plain-text quote markers and recognizable reply headers. It cannot infer every boundary in pasted text. The flag defaults to false when absent. It can be true even in the latest message.

Display `text` as plain text. The `field` is `body`, `subject`, `sender`, `recipients`, `filename` or `provider`. The `highlights` array gives `{start, length}` pairs in UTF-16 units in the excerpt. The optional `bodyRange` identifies the first hit in the full message. Verify the account, conversation, message, timestamp and original substring before highlighting. Quoted passages, drafts and earlier matches never select a reply target. Show the latest delivered preview alongside them when previews are enabled.

Use one `remoteSearch` per eligible Gmail or Microsoft mailbox. IMAP and POP3 use local search. Show cached results while the request runs. Repeat the same request for a mailbox that returned `more`. Its encrypted checkpoint can hold unprocessed message IDs, a provider cursor and a bounded list of individual messages to retry. The engine loads the remaining matches before retrying messages that encountered a server error. A failed account can be retried without restarting the others. Cancel outstanding reads when the query or mailbox changes and ignore any late responses for the previous selection.

`incomplete` covers pending pages, missing bodies and provider limits at the time of the call. `limited` marks a provider cap, an approximate filter or message IDs the provider could not return after retries. A later `list` reads current coverage, including bodies recovered since the last search. A row with `searchMatch.field` equal to `provider` has no matching passage to highlight yet. Attachment searches may show a provider match before the file list is available. Display the source and let the reader open the exact message. Local search can replace the provisional result when the body arrives.

For a missing body use `loadMessage` with the selected message’s ID and revision as strings. Pass a current OAuth token for Gmail or Microsoft, or only the incoming app password as a plain string for the registered IMAP or POP3 server. This read cannot advance sync, submit a draft or drain the outbox. A stale selection, changed identity or missing message requires a fresh read. A completed download may also change the set of matching rows.

A message in `thread` may contain `webLinks`, an array of unique destinations with `{start,length,host,url}`. The optional `repeats` array contains later start offsets of the same exact address, in order. Offsets and lengths use UTF-16 code units in the visible plain text. Rust returns at most 32 distinct literal HTTPS destinations and 32 more occurrences across the first 256 KiB of each message. Drafts and unavailable bodies have none. Validate every range, including repeats, against the text and reject overlaps. All visible copies lead to the same entry in the review list. Display the destination for review. Before copying or opening a link recheck the account, thread, message, revision and exact text range. Never fetch a preview.

## Draft recovery and sending identity

Capture the latest delivered message when offering Reply, Reply all or Forward. Pass its `id` and `composeVersion` as `expectedSource` with fields `id` and `version`. Keep that same pair through sender selection, draft review and retries. Omit it for a new message.

The engine checks the target before resuming a draft or copying attachments. A missing version, different message, changed recipients, edited text or replaced files can return `replyTargetChanged`. Refresh the conversation and let the user choose again. Read and star changes alone leave the version intact. Omitting the entire `expectedSource` field selects the latest stored message at execution time.

An inbox row has `hasDraft` when the same mailbox has a reply in Drafts for that conversation. Queuing or discarding the last such reply removes the mark. Inbox previews never use the text of an unsent draft. A mark can refer to a reply to an older message or a draft that needs attention.

When a message has attachments, `attachmentInfo` contains a byte count (`bytes`) and an opaque `version` for each attachment in the same order. A `null` entry means the file is unavailable. Keep its position, disable Save for that file and leave the other files accessible. A zero-byte file has a version and can still be saved. Keep the selected version, account, message ID and zero-based index together while a file chooser is open. Pass the original version as `fileVersion`. If the message changes, do not substitute a new file at the same index. The engine returns `conflict` for replaced contents and `unavailable` if the file is gone. Reopen the message and ask the user to select the file again. Do not write to the destination on failure.

The version covers the account, position, name, media type and decoded bytes. Read flags and folder changes alone do not change it. A version is a consistency check. Access still requires an open mailbox. Use matching native apps and engine libraries. Older clients that omit `fileVersion` need an update to save files.

Use `senderOptions` to display From addresses for one mailbox. The primary is `email`. A Gmail mailbox can also offer verified send-as addresses. Display the mailbox alongside a shared address. Two accounts can legitimately offer the same From. Never infer the account from that address or use it to select writing examples. For new mail omit the sender to use the primary. For replies omit it to select the receiving identity when unambiguous.

On reopen, check `identity` against the options for that draft. A saved draft keeps its bound From after revocation. Only that draft reports the unavailable address as `previousSender`. Disable sending, keep editing and offer a copy from the primary address. After the user chooses it, flush pending edits and pass the original From and acknowledged revision to `copyFromPrimary`. Verify the new ID, primary identity, original thread and message contents before replacing the editor. The original stays in Drafts. The copy starts at revision 1 with no schedule, reminder, tracking or submission. Evidence of a previous delivery can still put the copy on hold. An editor that lost its original can use `recoverDraft` to save the text under its original identity before making this choice.

Use `beginReply` for Reply and Reply All. The engine first resolves the sending identity for the latest message, excluding provider drafts. If it returns `chooseSender`, ask which address to use and retry with that address. One matching saved reply reopens with all its edits, files, signature, revision and scheduled times. A change to a read flag alone does not prevent resuming. The destination account, sender, reply mode, parent and message content must still match. The sender may have moved the original to a different folder. A changed provider ID is acceptable only in the same account and thread with a matching nonempty Message-ID and content stamp. The stamp covers the sender, recipients, references, date, subject, text and attachment names and types. Downloaded file bytes are stored separately. Older drafts without this information, ambiguous matches and sync conflicts require individual review.

If the original is unavailable or changed, offer **Review conversation**. The user can also review newer messages without changing the reply target. Keep **Cached conversation** separate from **Original message**. Never substitute the first or last result for an unverified source.

`replyConversation` requires a live draft origin in the supplied mailbox and thread. It returns up to eight cached non-draft messages, newest first. Timestamp ties sort by descending UTF-8 message ID. Omit `messageId` for the first page. For older messages, pass the exact final ID from the previous page when `more` is true. An invalid or removed cursor yields `conflict`. Start again from the newest page. No available conversation yields `unavailable`. This read excludes Bcc and file data. File versions work as in `replySource`. It does not mark mail read, change recipients or revise the draft.

If `otherReply` is present, both flags are false. Pause before opening an editor. Offer **Open Drafts** for `drafts` or `withdrawn`, **Open Outbox** for `outbox` or `uncertain`, plus **New reply** and **Cancel**. A reply in flight, an uncertain result or a withdrawn attempt may already have reached the recipient. For `withdrawn`, also advise checking Sent. A definite refusal permits resuming after the user cancels the queued send, provided no earlier delivery remains in doubt. Later proof of delivery takes precedence over a refusal. Reject unknown warnings and inconsistent flags.

If `recipientsChanged` is true, obtain a decision before opening the saved reply. Address comparison ignores order, display names and case within a field. Moving someone between To, Cc and Bcc counts as a change. Continue reissues `beginReply` and verifies the same draft, revision and recipients. New reply calls `compose` once with the selected sender. Cancel leaves both the original draft and the mailbox alone. Ignore late responses after switching mailbox or conversation. Neither operation sends mail or saves a new draft on its own.

`replySource` returns one verified cached message. The `newer` and `earlier` counts exclude provider drafts and verified copies of the original and follow the same date and ID ordering as the thread. A missing original or an older draft with no saved link returns `unavailable`. A replacement with different content returns `conflict`. Never substitute the newest mail in either case. Display the sender and plain text separately from the editor. It returns the same versioned file references as the thread reader. To save a file, pass its version and message identity to the attachment command. No file is added to the draft. The original lookup omits Bcc addresses and file contents, makes no remote request and never changes the draft or the original's read state.

A Gmail or Microsoft provider profile can return `addressChanged` for the original subject after a rename. Interactive sign-in is required to create the offer. Fetch `status` for that mailbox. If `addressChange` is present, display `previousAddress` and `newAddress` together. Only on explicit confirmation send `confirmAddress` with that same `accountId`, `previousAddress`, `newAddress` and `challenge`. The offer expires at `expiresAt`, 15 minutes after verification. Retry `syncBusy` once sync ends. A conflict needs a fresh sign-in. Reload the accounts and From addresses before reconnecting.

Queued messages stop for review. Uncertain attempts remain on hold until reconciled. The old address is excluded from reply-all recipients on older correspondence. It gives no current send-as rights. For a self-copy from a previous identity with no matching Sent evidence, the composer leaves recipients empty for manual addressing. A new owner of that address receives a separate encrypted mailbox.

`mailboxOverview` reads the first draft page, delivery warnings and queue together. An `accountId` restricts the entire response to that mailbox. The legacy `searches` map stays empty in the unified view. Set `includeSavedSearches` to get the same mailbox choices as `savedSearches` in this read. Use `draftAccountId` to narrow just the drafts while reading a unified queue. The two IDs must agree when both are present. The page has the same limits and preview rules as `draftRows`. Use `draftRows` to continue paging.

`savedSearches` returns one choice per mailbox when copies match only part of the selection. Use each choice’s `accountIds` for opening, searching online and removing it. Discard the choices on an account change. `editSavedSearch` checks every copy before writing. Saving an identical copy leaves it alone. Removal requires the same name and query in each target. Reload after a storage error because mailboxes commit separately.

In Outbox, show `toPreview` under the subject when present. It contains only the To field, truncated after 500 characters with an ellipsis. Older engines can omit this field. Keep it out of notifications and logs. Use the account, draft ID and ticket to change a pending send. The full saved envelope determines delivery.

`draftRows` returns the draft and account IDs, revision, modification time, subject, To and flags for Cc, Bcc and attachments. For a visible Drafts page, request `includePreview: true` to add an optional one-line excerpt of up to 160 characters. Keep it out of background reads and drop it when leaving the list. No attachment contents or copied addresses are included. Use `openDraft` for the full draft and check the revision against the version displayed before acting on a row. Resolve its sender with `identity`. A `chooseSender` response requires an explicit authorized sender on a new compose call. Use `signature` to update future drafts.

**Show Cc** calls `draftCc` only for the draft the user chose. It returns up to 500 Unicode scalar values from Cc and adds an ellipsis if truncated. The response never includes Bcc. Check the mailbox, draft ID and revision before displaying it. Discard the preview when the user dismisses it, leaves Drafts or changes accounts, or when the row changes. If the draft has changed, refresh the list instead of opening a different revision.

**Open draft** uses `threadDraftRows` to list saved replies to this conversation within the receiving mailbox. The page limits match `draftRows`. Request metadata first. If exactly one row exists, pass its ID and revision to `openThreadDraft` with `requireSingle: true`. If several exist, show previews for this conversation alone. Only an explicit selection permits `requireSingle: false`. With `includePreview: true` this list also returns optional `ccPreview` and `bccPreview` fields. Each contains up to 500 characters with an ellipsis if more follow. Clear these values with the excerpt when leaving the picker.

The engine rechecks the mailbox, thread, revision, number of choices and pending delivery risks in one snapshot. It holds a draft for review when the provider reports a version the client cannot identify. An interrupted upload alone still permits offline editing. A provider move can change a message ID without changing its contents. The original message and the reply mode still have to match before the engine can skip recipient review. A newer message or a change to Reply-To also triggers review. The original text and addresses are preserved.

On `recipientsChanged` or copied or blind recipients, show the complete saved addresses from the draft. `replyContext` supplies the saved From address, a short excerpt, and whether the original message could be verified. If verification failed, explain that the comparison is unavailable. Before continuing, repeat the same open request and compare the draft, sender and review context with the ones displayed. For conflicts, offer Drafts and Outbox. Never start a new reply on failure. Leaving a conversation cancels any pending open, including a choice or confirmation.

A reply needs text or an attachment. `queue` returns `emptyReply` before writing to the outbox if the only text is a signature delimiter or a delimited signature that was a mailbox default during editing. The check also covers blank replies and recovered replies that lost their parent message. Line endings and surrounding whitespace do not count. The client keeps the editor open. The same check applies to scheduled replies. Saving a draft, attaching a file without text or composing a new message with only a subject still works.

Pass `expectedRevision` on save, discard, queue and suggestion application. Use `-1` until the first save and the last acknowledged revision thereafter, including zero for an existing draft. This field remains optional for older bindings. The engine checks it in the write transaction. A lost save response can be retried with the same revision and identical payload. A higher edit count alone never proves that the version on disk was seen. If another editor saved first, keep the local text available. Never carry a send confirmation to another draft.

When a synced draft disappears, `queue` returns `draftMissing`. The earlier copy may have been deleted or sent elsewhere. This warning survives **Upload again** and taking back an uncertain send, even if `deliveryIssues` shows no remaining upload problem. Keep the editor open, offer to check Sent and never retry automatically.

To proceed, wait for the save to finish. Ask the user to confirm that exact saved draft, then call `queue` with the returned draft, its revision as `expectedRevision` and `acknowledgeMissing: true`. Editing the message or switching drafts invalidates the confirmation.

`recoverDraft` validates the mailbox and From address and saves the local version under a new ID at revision 1. It retains the exact reply parent and delivery preferences while the old draft is active. Ordinary recovery of a removed or submitted draft produces a standalone message with image tracking and read receipts off. The original draft or send stays untouched. The copy has no scheduled send or follow-up time.

Generate a random 128-bit `recoveryId` as 32 lowercase hexadecimal digits for each recovery or undo. If the response is lost, repeat the **same** request, sender and ID. This returns the same unchanged, editable copy, even after restart or retirement of the source draft. Until that reply arrives, hold subsequent edits in the editor and suspend writes to the original. Save newer edits against the confirmed copy with `expectedRevision`. If the copy changed, was discarded or is in the outbox, stop and let the user decide whether to create a separate copy. Omitting the ID is supported for older clients and gives each call a new draft.

For **Undo Discard**, set `undoDiscard: true` with a fresh `recoveryId`, even if the editor could not read delivery options. The engine accepts this only for a retired draft outside the outbox. It checks the saved sender, conversation and original message against a temporary record. The first successful Undo keeps the original reply mode and headers only if the same message is still verifiable in the cache. A later arrival does not become the new parent. If the reply comes back without a `threadId`, show that it is a new message in Drafts. Repeating the request with the same ID returns the same copy. A different ID cannot reuse the link.

When available, include the selection shown before deletion as `restoreDelivery`. Its fields are `accountId`, `sample`, optional `origin`, `pixel` and `receipt`. The first successful copy restores only choices that were also active when the draft was deleted. A disconnected or changed service cannot receive a pixel. Missing and expired choices leave both options off. A retry must use the original selection exactly, even when the user has edited the restored copy's preferences. Check the effective choices with `tracking` and `status` and flag any difference. Never write preferences after recovery.

Every outbox item contains `accountId`, `draftId`, `subject`, `due`, `state`, `doneAfterSend` and an opaque `ticket`. Replies include `threadId`. Send the ticket shown to the user with `cancelSend`, even after a restart. If the editor knows the draft revision, also pass `expectedRevision`. Queuing the same draft again creates a different ticket. An older Undo cannot withdraw it. A missing list row does not establish submission. Ask `sendState` about the matching ticket. Only `submitted` confirms acceptance. On `withdrawn` check Drafts, Outbox and Sent before taking further action.

A queued item can include `needsSignIn: true` when the mailbox or outgoing server requires a new sign-in. An absent flag means false. Update the visible notice for that account, draft and ticket in place. Keep its original due time, Undo deadline and cancellation target. A missing item or a sign-in change alone cannot confirm delivery.

For `queue` and `queueAndDone`, `undoSeconds` accepts 5, 10, 20 or 30 and defaults to 10. Immediate sends become eligible that many seconds after queueing. A draft with `sendAt` instead uses the later of that time and ten seconds after queueing. A follow-up must fall after the resulting `due`. Changing the preference leaves existing tickets untouched.

Use `rescheduleSend` for a queued item with a ticket. Pass a Unix time at least ten seconds ahead and before any follow-up. The engine updates the draft and queue together, preserving the message ID, recipients, attachments and Done choice. Replace the row with the response and retire only the old ticket's Undo. A stale ticket, a claim by a delivery worker, or an unresolved send prevents the change. Refresh Outbox on conflict.

`deliveryIssues` with accountId returns drafts with upload problems, uncertain sends and earlier sends for a draft that has been edited. A conflicting draft can be kept as an additional copy with `keepLocal`, or discarded locally with `discard`. Resolve both using accountId and draftId. `retryDraft` retries sync after a transient error. The `missing` state means the provider no longer has the draft. It may have been sent or deleted elsewhere. Advise checking Sent. Keep the local copy editable, even after a restart. Create another copy only when the user explicitly chooses **Upload again** with `retryDraft`. A `rejected` draft remains editable. Another edit may fix it. An `unconfirmed` upload may already have succeeded and gets a lookup before any new write.

Once the provider might have accepted a send, never offer undo. A negative Sent lookup is inconclusive. To return a specific unconfirmed message to editing, warn about duplicate delivery, then pass accountId, draftId, internetId and confirmed=true to `abandon` after explicit confirmation. A later Sent match can still appear as an earlier send. The `submitted` state covers acceptance by the provider or a confirmed match. It does not guarantee receipt.

## Contact and thread follow-ups

`{"op":"list","view":"unreadInbox"}` lists unread inbox conversations in the same account scope as the count below. Omit the query to keep the filter active. A typed search such as `is:unread` searches all folders, including Done and Snoozed.

`{"op":"inboxCounts"}` returns `{inbox,important,needsReply,waiting,newsletters,incomplete}`. Omit `accountId` to combine mailboxes. Each number counts unread conversations visible in that view without a search. Snoozed mail stays out of the Inbox until it wakes. The group views span folders and honor manual corrections. When `incomplete` is true, counts include only mail already cached on this device.

`{"op":"contactContext","accountId":"work","threadId":"delivery"}` reads cached mail in one account. It returns `{name,email,recent,followUps}` or null if no correspondent qualifies. Spoke uses the latest identifiable sender outside the account, falling back to a To address only in a Sent-only thread. `recent` lists up to five other threads matching that address in From or sent To, newest first, as `{threadId,subject,at,unread}`. `followUps` covers the requested thread only.

To preview a recent conversation, pass the original thread as `sourceThreadId`, its correspondent as `email`, and the selected history entry as `threadId`. `contactMessages` checks both conversations in the same mailbox snapshot. A changed correspondent, unrelated conversation or unavailable history returns an empty array. Drafts, spam and trash stay out of the preview. This read leaves selection and unread state intact.

With an empty query, `list` view `followUps` shows active threads in due order, including upcoming items. View `reminders` shows only due threads, newest message first. Each row carries the earliest active `followUp` as `{draftId,revision,due,recipient,count}`. `count` includes all active follow-ups in the thread. `recipient` is the first To entry from a single matching Sent copy, or null if missing or ambiguous.

Fresh sample mail has two upcoming follow-ups, `work/delivery` in three hours and `personal/cake` in 24 hours.

Use `op: "followUp"` with `accountId` and one action. Send the fields at the top level.

| action | Other fields | Success data |
|---|---|---|
| list | threadId | All active follow-ups in due order, even when contactContext is null |
| dismiss | threadId, draftId, revision | `{threadId,state:"dismissed",receipt}` |
| reschedule | threadId, draftId, revision, due (future Unix seconds) | `{threadId,state:"active",receipt}` |
| undo | receipt | `{threadId,state,receipt:null}`. State is active or answered |

Pass the item's opaque string `revision` unchanged. Draft and alert revisions are separate. The standalone `dismiss` operation skips this check and offers no undo. `followUp` accepts the latest undo receipt for that item once within 30 seconds. Reload after any change, including undo. On `conflict`, refresh before asking the user to act again.

## Follow-up alerts

Use `op: "reminderAlerts"` on the currently open store. These calls run locally. They never send or schedule a message.

| action | Other fields | Success data |
|---|---|---|
| list | None | `{mailboxes:[{accountId, enabled, id, revision, notify}]}` |
| set | accountId, enabled | null. Changing alert delivery leaves the reminders themselves intact |
| acknowledge | accountId, id, revision | null. The OS accepted this exact group |

`list` is a complete snapshot. Disabled accounts and accounts with no due items have null `id` and `revision`, and `notify` is false. Otherwise the two values are independent, opaque 32-character lowercase hex strings. A change to the due group rotates the revision. Newly due reminders also rotate the ID. Rust retains acknowledgement across restarts and clock changes. The account ID and revision must never appear in OS notification data.

A new alert can wait up to 45 seconds while a change feed is delivering more pages, the provider is replacing an expired cursor or Microsoft folders still need a delta check. An Inbox delta can finish before an answer filed in another folder is visible. After a long pause, finish the interrupted rotation and recheck the earlier folders. A short wake during those rechecks continues with the remaining folders and uses spare pages to revisit the oldest checks, within the eight-page limit. The start time survives restarts. Another busy folder or page cannot keep the same alert waiting beyond that limit. The same ID stays live with `notify: false` during this wait. Check again after sync and on the normal timer. Initial backfill and queued writes do not hold up alerts. An offline mailbox uses its cached reminders.

After a successful, validated list, withdraw the store's obsolete notification IDs. Preserve its live ones. For each `notify: true`, post one generic alert using the ID in a store-specific namespace, or reuse the matching notification if present. Acknowledge only after success. Reconcile again on a stale acknowledgement (`conflict`) or removal. Do not treat a failed read as an empty snapshot. The OS can discard an alert before a crash is recovered, so a retry can still be visible twice. Never schedule a speculative alert for a future time.

## Proposal review

A suggestion returns a proposalId, expiresAt, revision, sourceIds, message, text and warnings. Show the message on its own if the editor keeps the signature and quote separately. The text field contains a full replacement body. Never append both fields.

For `suggest`, pass `hasAttachments` and omit file contents and names from the draft. This lets the local review check references to attached files. For `applySuggestion`, include the complete draft so the save retains all files. If the editor is ahead of a saved draft, `expectedRevision` is required to identify the last acknowledged save.

If the user edits a proposed message, call `suggestionWarnings` with accountId, proposalId, draft, editedBody and hasAttachments. Leave file data out. Pass only the editable text in editedBody, up to 16,384 Unicode scalar values. The response contains a list of `{kind, text}` warnings. The engine checks the current account, recipients, draft, thread and expiry, then compares the edit with the draft and cited mail on this device. It does not consume the proposal or contact a model. Ignore a response if the user has since edited or dismissed the suggestion. A clean result is no guarantee that a statement is correct.

Before accepting a suggestion, submit the latest draft with accountId and proposalId to `checkSuggestion`. This checks consent, current recipients, draft and thread state without saving. If the draft changes during the call, discard the result. After applying the reviewed body locally, save with a new revision and call `cancelSuggestion` with accountId and proposalId. On dismissal call the same cancellation operation without changing the draft. Alternatively, `applySuggestion` takes the same `expectedRevision` guard, checks and persists the complete draft with its files, increments its revision and returns it. An optional editedBody replaces the suggested message. No suggestion authorizes sending.

## Instrumented builds

Only builds compiled with the Rust `benchmark` feature accept `benchmarkSeed` and `benchmarkBackfill`. Seeding requires an empty store and creates two synthetic accounts with 25,000 messages each by default. Tests can pass `perAccount` in the range 1–25,000. The response reports `messages`, `pageSize` and `anchor`. A backfill call with `accountId` applies one page of older mail through the sync commit path and reports `next`, `messages`, `waitNs` and `holdNs`. Timing values cover the state lock. The success envelope also carries `engineNs` for time inside the Rust command, before response serialization. Shipping builds use the normal library compiled without the feature.
